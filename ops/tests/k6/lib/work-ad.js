// Real Samba AD and Kerberos-backed Dex. Only malformed evidence and an
// interrupted page use scripted responses. All users belong to this run.
import { browser } from 'k6/browser';
import { confirmedBrowserLogout } from './browser-oauth.js';
import { browserSession, identity, logoutConfirmed } from './browser-session.js';
import { adPhase } from './directory-phase.js';
import { access, grant } from './managed-directory.js';

const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
const secret = (value) => typeof value === 'string' && /^[\w-]{43}$/.test(value);

export function validAdFixture(data, run, issuer, secondIssuer, dexIssuer) {
  const ids = [data.owner.id, data.administrator.id, data.organization, data.other, data.registration,
    data.connection, data.second.registration, data.second.connection, data.source.profile_id, data.source.binding_id,
    data.oidc.registration, data.oidc.connection];
  return data.run_id === run && data.issuer === issuer && data.second.issuer === secondIssuer
    && data.oidc.issuer === dexIssuer
    && data.owner.email === `${run}-owner-attested@example.invalid`
    && data.administrator.email === `${run}-auth-browser-logout@example.invalid`
    && [data.owner, data.administrator].every(a => typeof a.password === 'string' && a.password.length && a.password.length <= 256)
    && secret(data.directory_password) && secret(data.second.directory_password)
    && data.directory_password !== data.second.directory_password
    && ids.every(id => uuid.test(id)) && new Set(ids).size === ids.length;
}

async function inBrowser(run) {
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    // Close the page and its event subscriptions before disposing the context.
    // An outstanding browser callback can keep the k6 iteration alive.
    try { return await run(page, context); }
    finally { await page.close(); }
  } finally { await context.close(); }
}

async function configure(fixture, h, provider) {
  const { expect, passwordPage, account, change, admin, retest, bound } = h;
  const actor = fixture.administrator;
  return inBrowser(async (page, context) => {
    expect('admin-session', await passwordPage(page, false, actor) && await account(page, actor));
    const list = await bound(page, 'GET', admin, null);
    for (const [profile, label, protocol] of [[fixture, 'Annuaire Orion', 'ad'], [fixture.second, 'Annuaire Nova', 'ldap']]) {
      expect(`${protocol}-registered`, list.status === 200 && list.value?.registrations?.some(
        r => r.protocol === protocol && r.registration_id === profile.registration));
      const draft = await change(page, admin, { registration_id: profile.registration, label });
      expect(`${protocol}-candidate`, draft.status === 201 && draft.value?.connection_id === profile.connection);
      const tested = await retest(page, 1, draft.etag, 'login', profile, admin, actor);
      const enabled = await change(page, `${admin}/${profile.connection}/enable`, { revision: 1 }, tested.etag);
      expect(`${protocol}-enabled`, tested.status === 200 && tested.value?.status === 'verified'
        && enabled.status === 200 && enabled.value?.fact === 'enabled');
    }
    const ref = await change(page, `${admin}/references`, { expires_at: Math.floor(Date.now() / 1000) + 600 });
    expect('organization-entry', ref.status === 201 && ref.private && secret(ref.value?.entry));
    const tab = await context.newPage();
    try { await h.activateFederated(page, tab, provider, actor); }
    finally { await tab.close(); }
    expect('admin-end', (await bound(page, 'POST', '/iam/api/browser/logout', {}, 'logout')).status === 204);
    return ref.value.entry;
  });
}

async function domainReady(provider, h) {
  // A fresh Linux profile can restart Chromium's network service after the
  // first Negotiate challenge. Only the cookie-free readiness endpoint may
  // wait for that transition. Never retry a sign-in or an OIDC callback.
  const url = provider.issuer.replace(/\/dex$/, '/kerberos-ready');
  const probe = () => inBrowser(async (page, context) => {
    const response = await page.goto(url, { waitUntil: 'domcontentloaded', timeout: 5000 });
    const ready = await page.evaluate(() => document.body.textContent === 'ready');
    return { status: response.status(), ready, clean: page.url() === url && (await context.cookies()).length === 0 };
  });
  const first = await probe();
  const initialized = first.clean && (first.status === 401 || (first.status === 200 && first.ready));
  let active = first;
  for (const delay of [250, 500, 1000]) {
    if (!initialized) break;
    if (active.status === 401) await new Promise(resolve => setTimeout(resolve, delay));
    active = await probe();
    if (!active.clean || active.status !== 401) break;
  }
  h.observeDomain({ first: first.status, initial_clean: first.clean, status: active.status,
    clean: active.clean, marker: active.ready });
  h.expect('kerberos-domain-ready', initialized && active.clean && active.status === 200 && active.ready);
}

async function withoutTicket(fixture, h, entry, provider, factor) {
  await inBrowser(async (page, context) => {
    await page.goto(`${h.origin}/login?entry=${entry}`);
    await h.press(page, provider.label);
    const challenged = await h.until(page, path => location.origin + location.pathname === path
      && document.body.textContent.includes('Work sign-in is required'), `${provider.issuer}/callback/kerberos`);
    h.expect('kerberos-no-ticket', challenged && await h.signedOut(context));
    h.expect('kerberos-fallback-local-factor', await h.passwordPage(page, true) && await h.signedOut(context));
    await h.submitFactor(page, factor);
    h.expect('kerberos-fallback-account', await h.ready(page, h.settings, 'main h1') && await h.account(page));
    const denied = await h.bound(page, 'GET', `/hive/api/organizations/${fixture.organization}`, null);
    h.expect('kerberos-fallback-no-grant', denied.status === 403 && !denied.value?.id);
    const ended = await h.bound(page, 'POST', '/iam/api/browser/logout', {}, 'logout');
    h.expect('kerberos-fallback-end', await confirmedBrowserLogout(page, context, h.origin, ended));
  });
}

async function rejected(fixture, h, entry, name, user, unlinked = false) {
  const { origin, press, directory, ready, signedOut, observeFailure, observePost, expect } = h;
  await inBrowser(async (page, context) => {
    const control = name === 'same-name-other-authority';
    const outage = name === 'outage';
    const result = outage ? observePost(page, [`${fixture.issuer}/ldap`]) : observeFailure(page, 'complete');
    await page.goto(`${origin}/login?entry=${entry}`);
    await press(page, control ? 'Annuaire Nova' : 'Annuaire Orion');
    await directory(page, name, user, control ? fixture.second : fixture);
    if (outage) {
      const returned = await ready(page, `${fixture.issuer}/ldap`, 'body');
      const response = await result();
      expect(name, returned && response.single && response.status === 503
        && response.body?.error === 'temporarily_unavailable' && await signedOut(context));
      return;
    }
    const returned = await ready(page, `${origin}/login/complete?method=work`, 'main [role="alert"]');
    const receipt = await result(400, unlinked ? 'provider_authentication_failed' : 'provider_cancelled');
    expect(name, returned && receipt.single && receipt.envelope && receipt.status && receipt.reason
      && await signedOut(context));
  });
}

async function authenticate(fixture, h, entry, factor, login, name, run) {
  const { origin, settings, press, directory, ready, signedOut, submitFactor, account, expect, bound } = h;
  await inBrowser(async (page, context) => {
    await page.goto(`${origin}/login?entry=${entry}&return_to=%2Faccount%2Fsettings`);
    await press(page, 'Annuaire Orion');
    await directory(page, 'login', login, fixture);
    expect(`${name}-local-factor`, await ready(page, `${origin}/login/complete?method=work`, 'input[name=code]')
      && await signedOut(context));
    await submitFactor(page, factor);
    expect(name, await ready(page, settings, 'main h1') && await account(page));
    if (run) await run(page);
    expect(`${name}-end`, (await bound(page, 'POST', '/iam/api/browser/logout', {}, 'logout')).status === 204);
  });
}

async function synchronize(fixture, h, page, advance) {
  const { origin, expect, bound } = h;
  const operator = await browserSession(origin);
  expect('ad-independent-operator', identity(await operator.password(fixture.administrator, 'ad-operator'),
    fixture.administrator, true) && Boolean(operator.sessionCookie()));
  const call = access(operator, fixture.organization);
  const read = () => bound(page, 'GET', `/hive/api/organizations/${fixture.organization}`, null);
  const target = { issuer: `${origin}/iam`, subject: fixture.owner.id };
  const receipt = await call('enroll', { ...fixture.source, enrollment_id: crypto.randomUUID() });
  expect('ad-enrollment', receipt.result === 'managed' && receipt.profile_id === fixture.source.profile_id
    && receipt.binding_id === fixture.source.binding_id);
  const first = await call('pull');
  const team = first.groups?.find(g => g.label === 'Research');
  expect('ad-first-import', first.state === 'complete' && first.revision === 1 && first.kind === 'Ad'
    && first.groups.length === 2 && team && first.report?.counts?.edges === 2);
  expect('ad-no-implicit-access', (await read()).status === 403);
  await grant(call, team.id, null, 'ad-rule', expect);
  const granted = await read();
  expect('ad-explicit-access', granted.status === 200 && granted.value?.id === fixture.organization);
  advance('interrupted');
  const interrupted = await call('pull');
  const retryAfter = Date.now() + 2050;
  const held = await call('check_withdrawal', target);
  expect('ad-incomplete-preserves-access', interrupted.state === 'incomplete' && interrupted.revision === 1
    && interrupted.report?.counts?.withdrawals === 0 && held.associated && held.active && !held.effective
    && (await read()).status === 200);
  advance('resumed');
  const remaining = retryAfter - Date.now();
  if (remaining > 0) await new Promise(resolve => setTimeout(resolve, remaining));
  const next = await call('pull');
  expect('ad-new-generation', next.state === 'complete' && next.revision === 2
    && next.groups?.some(g => g.id === team.id) && next.report?.counts?.edges === 1
    && next.report.counts.withdrawals === 1);
  const withdrawn = await call('check_withdrawal', target);
  expect('ad-withdrawal-on-resume', withdrawn.effective && (await read()).status === 403);
  const other = await bound(page, 'GET', `/hive/api/organizations/${fixture.other}`, null);
  expect('ad-other-organization', other.status === 200 && other.value?.id === fixture.other);
  expect('ad-operator-end', logoutConfirmed(await operator.logout('ad-operator-end')));
}

export async function adJourney(fixture, h) {
  const { account, associate, bound, expect, passwordPage } = h;
  const advance = phase => expect(`phase-${phase}`, adPhase(fixture, phase));
  const provider = { ...fixture.oidc, label: 'Vega OIDC', slug: 'vega', protocol: 'oidc', automatic: true };
  await domainReady(provider, h);
  const entry = await configure(fixture, h, provider);
  await h.interruptedLogin(provider, entry, 'addressunreachable');
  await h.loginFederated(provider, entry);
  await rejected(fixture, h, entry, 'first-use-unlinked', 'alex@example.org', true);
  const factor = await inBrowser(async page => {
    expect('employee-session', await passwordPage(page) && await account(page));
    await h.linkFederated(page, provider, entry);
    const enrolled = await associate(page, entry);
    expect('employee-end', (await bound(page, 'POST', '/iam/api/browser/logout', {}, 'logout')).status === 204);
    return enrolled;
  });
  await rejected(fixture, h, entry, 'same-name-other-authority', 'alex', true);
  await rejected(fixture, h, entry, 'wrong-password', 'alex');
  await h.loginFederated(provider, entry, factor);
  advance('unticketed');
  await withoutTicket(fixture, h, entry, provider, factor);
  advance('renamed');
  await authenticate(fixture, h, entry, factor, 'sam@example.org', 'same-account-after-rename');
  for (const [phase, assertion] of [['disabled', 'disabled-denied'], ['mutable', 'mutable-name-denied'],
    ['mismatch', 'sid-mismatch-denied'], ['rechecked', 'changed-guid-denied'],
    ['moved', 'out-of-scope-denied'], ['outage', 'outage']]) {
    advance(phase);
    await rejected(fixture, h, entry, assertion, 'sam');
  }
  advance('restored');
  await authenticate(fixture, h, entry, factor, 'sam', 'short-name-login', page => {
    advance('sealed');
    return synchronize(fixture, h, page, advance);
  });
  advance('recreated');
  await rejected(fixture, h, entry, 'replacement-unlinked', 'sam', true);
}
