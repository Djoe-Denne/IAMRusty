// Isolated, fresh qualification window: source_limit=3, read_limit=1.
// Two ordinary sign-ins, two synthetic recovery acknowledgements and three
// account reads suffice. No loop, rejected password or issued credential export.
import http from 'k6/http';
import { scenarioContract } from '../../lib/case-contract.js';
import { campaignTarget } from '../../lib/campaign-target.js';
import { browserSession, header, identity, json, logoutConfirmed, record } from '../../lib/browser-session.js';

const CASE = 'auth-shared-nat-admission';
const contract = scenarioContract(CASE);
const target = campaignTarget();
const accountPath = '/iam/api/browser/account';

function colleagues() {
  try {
    if (!__ENV.K6_CAMPAIGN_FILE || !__ENV.K6_BROWSER_FIXTURE_FILE || !__ENV.K6_SUMMARY_PATH
        || !target.secureCookie || __ENV.K6_ORIGIN !== target.origin
        || __ENV.K6_RUN_ID !== target.run_id) throw new Error();
    const raw = open(__ENV.K6_BROWSER_FIXTURE_FILE);
    if (!raw || raw.length > 4096) throw new Error();
    const value = JSON.parse(raw);
    if (Object.keys(value).sort().join(',') !== 'other,owner,run_id'
        || value.run_id !== target.run_id || value.owner.id === value.other.id) throw new Error();
    for (const [user, source] of [[value.owner, 'auth-browser-logout'], [value.other, 'owner-attested']]) {
      if (Object.keys(user).sort().join(',') !== 'email,id,password'
          || typeof user.id !== 'string' || !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(user.id)
          || user.email !== `${target.run_id}-${source}@example.invalid`
          || typeof user.password !== 'string' || !user.password.length || user.password.length > 256) {
        throw new Error();
      }
    }
    return value;
  } catch { throw new Error('ADMISSION_FIXTURE_INVALID'); }
}

const { owner, other } = colleagues();
export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '80s', gracefulStop: '2s' } },
  maxRedirects: 0,
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

function recovery(tag) {
  return http.post(`${target.origin}/iam/api/auth/password/reset-request`,
    JSON.stringify({ email: `${target.run_id}-${tag}@example.invalid` }), {
      jar: new http.CookieJar(), redirects: 0, timeout: '5s', responseType: 'text',
      headers: { 'Content-Type': 'application/json' }, tags: { name: tag },
    });
}

function limited(response) {
  return response.status === 429 && /^(?:[1-9]|[1-5][0-9]|60)$/.test(header(response, 'Retry-After') || '')
    && header(response, 'Set-Cookie') === undefined
    && !Object.keys(response.headers).some((key) => key.toLowerCase().startsWith('x-principal-'));
}

async function accountRequest(session, name) {
  const prepared = await session.prepare('account', 'GET', accountPath, name);
  const jar = new http.CookieJar();
  jar.set(target.origin, '__Host-oodhive_session', session.sessionCookie(), { path: '/', secure: true });
  return ['GET', `${target.origin}${accountPath}`, null, {
    jar, redirects: 0, timeout: '5s', responseType: 'text', tags: { name },
    headers: { Origin: target.origin, 'Sec-Fetch-Site': 'same-origin', DPoP: prepared.proof },
  }];
}

async function close(session, name) {
  let confirmed = false;
  try {
    if (session.sessionCookie()) confirmed = logoutConfirmed(await session.logout(name));
  } catch { /* The disposable campaign still owns any incomplete cleanup. */ }
  record(contract, name, confirmed);
}

export default async function () {
  contract.start();
  const first = await browserSession(target.origin);
  const second = await browserSession(target.origin);
  try {
    record(contract, 'first-login', identity(await first.password(owner, 'first-login'), owner, true)
      && Boolean(first.sessionCookie()), true);
    record(contract, 'second-login', identity(await second.password(other, 'second-login'), other, true)
      && Boolean(second.sessionCookie()), true);
    const admitted = recovery('unused-first');
    record(contract, 'source-last-admitted', admitted.status === 200
      && json(admitted)?.message === 'If an account with that email exists, a password reset link has been sent.'
      && header(admitted, 'Set-Cookie') === undefined, true);
    record(contract, 'source-retry-after', limited(recovery('unused-second')), true);
    const [one, two] = http.batch([
      await accountRequest(first, 'first-read'),
      await accountRequest(second, 'second-read'),
    ]);
    record(contract, 'first-shared-read', identity(one, owner));
    record(contract, 'second-shared-read', identity(two, other));
    record(contract, 'first-budget-retry', limited(await first.account('first-next-read')));
  } finally {
    await close(first, 'first-end');
    await close(second, 'second-end');
  }
  contract.finish();
}

export function handleSummary(data) { return contract.summary(data); }
