import { sleep } from 'k6';
import http from 'k6/http';
import { campaignTarget } from '../../lib/campaign-target.js';
import { scenarioContract } from '../../lib/case-contract.js';
import { authorization } from '../../lib/browser-oauth.js';
import {
  browserSession, edgeRefused, header, iamSessionRefused, identity, json, logoutConfirmed, noStore, tokenless,
} from '../../lib/browser-session.js';

const CASE = 'auth-provider-link-email';
const contract = scenarioContract(CASE);
const target = campaignTarget();
const { origin, provider, run_id: run } = target;
const kinds = ['attested', 'false', 'omitted'];
const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
const callback = `${origin}/iam/api/auth/github/callback`;
const emailsPath = '/iam/api/me/email-addresses';
const fixture = loadFixture();

export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '150s', gracefulStop: '2s' } },
  maxRedirects: 0,
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

function loadFixture() {
  try {
    if (!__ENV.K6_CAMPAIGN_FILE || !__ENV.K6_BROWSER_FIXTURE_FILE
        || __ENV.K6_ORIGIN !== origin || __ENV.K6_RUN_ID !== run
        || !/^[a-f0-9]{32}$/.test(run) || !__ENV.K6_SUMMARY_PATH) throw new Error();
    const text = open(__ENV.K6_BROWSER_FIXTURE_FILE);
    if (text.length > 8192) throw new Error();
    const value = JSON.parse(text);
    if (!value || Object.keys(value).sort().join(',') !== 'accounts,run_id'
        || value.run_id !== run || !value.accounts
        || Object.keys(value.accounts).sort().join(',') !== 'attested,false,omitted') throw new Error();
    for (const kind of kinds) {
      const account = value.accounts[kind];
      if (!account || Object.keys(account).sort().join(',') !== 'email,id,password'
          || typeof account.id !== 'string' || !uuid.test(account.id)
          || account.email !== `${run}-owner-${kind}@example.invalid`
          || typeof account.password !== 'string' || !account.password.length
          || account.password.length > 256) throw new Error();
    }
    if (new Set(kinds.map((kind) => value.accounts[kind].id)).size !== 3) throw new Error();
    return value;
  } catch { throw new Error('BROWSER_LINK_FIXTURE_INVALID'); }
}

function expect(name, condition) {
  if (!contract.check(Boolean(condition), { [name]: (value) => value })) {
    throw new Error('BROWSER_LINK_FAILED');
  }
}

function params(name, jar) {
  return { jar, headers: {}, responseType: 'text', redirects: 0, timeout: '7s', tags: { name } };
}

function queryAt(url, exact) {
  if (typeof url !== 'string' || !url.startsWith(exact + '?') || url.includes('#')) return null;
  const result = Object.create(null);
  try {
    for (const field of url.slice(exact.length + 1).split('&')) {
      const equal = field.indexOf('=');
      if (equal < 1) return null;
      const key = decodeURIComponent(field.slice(0, equal).replace(/\+/g, ' '));
      if (Object.prototype.hasOwnProperty.call(result, key)) return null;
      result[key] = decodeURIComponent(field.slice(equal + 1).replace(/\+/g, ' '));
    }
  } catch { return null; }
  return result;
}

function addresses(response) {
  const body = json(response);
  return response.status === 200 && tokenless(response) && Array.isArray(body) ? body : null;
}

function rowsEqual(left, right) {
  return left && right && left.length === right.length && left.every((row) =>
    right.some((other) => row.id === other.id && row.email === other.email
      && row.is_primary === other.is_primary && row.is_verified === other.is_verified));
}

function oauthCookieAttributes(response, value) {
  const cookie = header(response, 'Set-Cookie');
  return typeof cookie === 'string' && cookie.startsWith(`__Host-iam-oauth-browser=${value};`)
    && /;\s*Secure(?:;|$)/i.test(cookie) && /;\s*HttpOnly(?:;|$)/i.test(cookie)
    && /;\s*SameSite=Lax(?:;|$)/i.test(cookie) && /;\s*Path=\/(?:;|$)/i.test(cookie)
    && /;\s*Max-Age=600(?:;|$)/i.test(cookie) && !/;\s*Domain=/i.test(cookie);
}

async function requireFreshSignIn(owner) {
  const client = await browserSession(origin);
  try {
    expect('stale-owner-sign-in', identity(await client.password(owner, 'initial-sign-in'), owner, true));
    // The disposable hosted fixture has a 30-second Link window. Session
    // activity is still allowed but must not count as a new authentication.
    sleep(31);
    expect('stale-session-renews', (await client.renew('activity')).status === 204);
    const start = await client.githubLink('start', 'stale-link-start');
    expect('stale-link-requires-authentication', start.status === 409
      && json(start)?.error?.code === 'reauthentication_required'
      && !client.oauthCookie() && tokenless(start));
    const account = await client.account('after-stale-link');
    expect('stale-owner-still-unlinked', identity(account, owner) && json(account).github_linked === false);
  } finally {
    if (client.sessionCookie()) {
      expect('stale-logout-confirmed', logoutConfirmed(await client.logout('stale-cleanup')));
    }
  }
}

export default async function () {
  contract.start();
  try {
    // This jar is never the owner's jar, even though provider and IAM are loopback.
    const providerJar = new http.CookieJar();
    const observed = http.get(provider.replace(/\/oauth\/authorize$/, '/observations'),
      params('hosted-link-fixture', providerJar));
    const observations = json(observed);
    expect('hosted-link-fixture', observed.status === 200 && observations?.run_id === run
      && observations.fixture_profile === 'hosted-link-email');
    const unauthenticated = http.post(`${origin}/iam/api/browser/github/link/start`, '{}', {
      ...params('unauthenticated-link-start', new http.CookieJar()),
      headers: { Origin: origin, 'Sec-Fetch-Site': 'same-origin', 'Content-Type': 'application/json' },
    });
    expect('link-start-requires-authentication', iamSessionRefused(unauthenticated));
    expect('distinct-link-owners', new Set(kinds.map((kind) => fixture.accounts[kind].id)).size === 3);

    // The first normal Link journey must now reauthenticate this same owner.
    await requireFreshSignIn(fixture.accounts.attested);
    for (const kind of kinds) {
      const owner = fixture.accounts[kind];
      const secondary = `${run}-link-${kind}@example.invalid`;
      const client = await browserSession(origin);
      try {
        expect(`${kind}-password-session`, identity(await client.password(owner, `${kind}-password`), owner, true)
          && Boolean(client.sessionCookie()));
        const session = client.sessionCookie();
        expect(`${kind}-owner-account-before`, identity(await client.account(`${kind}-account-before`), owner));
        const before = addresses(await client.resource('GET', emailsPath, undefined, `${kind}-emails-before`));
        expect(`${kind}-owner-primary-before`, before?.length === 1 && uuid.test(before[0]?.id)
          && before[0].email === owner.email && before[0].is_primary === true && before[0].is_verified === true);

        const started = await client.githubLink('start', `${kind}-link-start`);
        const start = json(started);
        const query = queryAt(start?.authorization_url, provider);
        expect(`${kind}-link-start`, started.status === 200 && noStore(started) && tokenless(started)
          && Object.keys(start || {}).join(',') === 'authorization_url'
          && /^[a-f0-9]{64}$/.test(query?.client_id || '')
          && authorization(start?.authorization_url, provider, callback));
        const oauthCookie = client.oauthCookie();
        expect(`${kind}-link-cookie`, /^[A-Za-z0-9_-]{43}$/.test(oauthCookie || '')
          && oauthCookieAttributes(started, oauthCookie) && client.sessionCookie() === session
          && Object.keys(providerJar.cookiesForURL(provider)).length === 0);

        // The only account selector is on the approved synthetic provider's
        // authorization hop. It is not sent to IAM or the token exchange.
        const approved = http.get(`${start.authorization_url}&fixture_account=link-${kind}`,
          params(`${kind}-idp-authorize`, providerJar));
        const returned = header(approved, 'Location');
        const fields = queryAt(returned, callback);
        expect(`${kind}-link-redirect`, approved.status === 303 && fields?.state === query.state
          && /^[A-Za-z0-9_-]{43}$/.test(fields?.code || '') && Object.keys(fields || {}).length === 2
          && Object.keys(providerJar.cookiesForURL(provider)).length === 0);
        const completedCallback = client.githubCallback(returned, `${kind}-link-callback`);
        expect(`${kind}-link-callback`, completedCallback.status === 303
          && header(completedCallback, 'Location') === '/account/settings' && noStore(completedCallback)
          && completedCallback.body === ''
          && !String(header(completedCallback, 'Set-Cookie') || '').includes('__Host-oodhive_session=')
          && client.sessionCookie() === session);

        const previewed = await client.githubLink('complete', `${kind}-link-preview`);
        const preview = json(previewed);
        expect(`${kind}-link-preview`, previewed.status === 200 && noStore(previewed) && tokenless(previewed)
          && Object.keys(preview || {}).sort().join(',') === 'email,provider,provider_login,state'
          && preview.state === 'link_confirmation_required' && preview.provider === 'github'
          && preview.provider_login === `${run}-link-${kind}` && preview.email === secondary);
        const pending = addresses(await client.resource('GET', emailsPath, undefined, `${kind}-emails-pending`));
        expect(`${kind}-preview-no-write`, rowsEqual(before, pending));

        const confirmed = await client.githubLink('confirm', `${kind}-link-confirm`);
        const result = json(confirmed);
        expect(`${kind}-explicit-link`, confirmed.status === 200 && noStore(confirmed) && tokenless(confirmed)
          && Object.keys(result || {}).sort().join(',') === 'provider,state'
          && result.state === 'linked' && result.provider === 'github');
        expect(`${kind}-owner-account-after`, identity(await client.account(`${kind}-account-after`), owner));
        const after = addresses(await client.resource('GET', emailsPath, undefined, `${kind}-emails-after`));
        const primary = after?.filter((row) => row.is_primary === true) || [];
        const added = after?.filter((row) => row.email === secondary) || [];
        expect(`${kind}-primary-preserved`, primary.length === 1
          && rowsEqual(before, primary));
        expect(`${kind}-new-secondary`, after?.length === 2 && added.length === 1
          && uuid.test(added[0].id) && added[0].id !== before[0].id && added[0].is_primary === false);
        expect(`${kind}-secondary-verification`, added.length === 1 && added[0].is_verified === (kind === 'attested'));
        expect(`${kind}-session-preserved`, client.sessionCookie() === session);
      } finally {
        // Compensate a successful/ambiguous authentication even after assertion
        // failure. The parent still owns disposal of all persisted account rows.
        if (client.sessionCookie()) {
          expect(`${kind}-logout-confirmed`, logoutConfirmed(await client.logout(`${kind}-cleanup`)));
          const refused = client.accountChallenge(`${kind}-after-logout`);
          expect(`${kind}-logout-session-refused`, edgeRefused(refused) && noStore(refused));
        }
      }
    }
  } catch {
    // Never propagate provider URLs, code/state, cookies, credentials or bodies.
    throw new Error('BROWSER_LINK_FAILED');
  }
  contract.finish();
}

export function handleSummary(data) { return contract.summary(data); }
