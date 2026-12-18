// One disposable tenant pair. The Web application creates its own keys and
// sessions. No browser receives an IAM token, a fixture cookie or an OAuth code.
import { browser } from 'k6/browser';
import { Gauge } from 'k6/metrics';
import { scenarioContract } from '../../lib/case-contract.js';
import { campaignTarget } from '../../lib/campaign-target.js';
import { codeAt } from '../../lib/totp.js';
import { browserSession, identity, json, logoutConfirmed, noStore } from '../../lib/browser-session.js';

const CASE = 'auth-work-ldap';
const contract = scenarioContract(CASE);
const target = campaignTarget();
const origin = target.origin;
const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
const issuer = 'https://work-orion.aiforall-local-full.svc.cluster.local:18448/work-connect/orion';
const settings = `${origin}/account/settings`;
const directoryStatus = new Gauge('ldap_test_directory_status');
const callbackStatus = new Gauge('ldap_test_callback_status');

function inputs() {
  try {
    const raw = open(__ENV.K6_BROWSER_FIXTURE_FILE);
    if (!raw || raw.length > 4096 || __ENV.K6_ORIGIN !== origin || !__ENV.K6_SUMMARY_PATH
        || !target.secureCookie || __ENV.K6_RUN_ID !== target.run_id) throw new Error();
    const data = JSON.parse(raw);
    const ids = [data.owner.id, data.organization, data.other, data.registration, data.connection];
    if (data.run_id !== target.run_id || data.issuer !== issuer
        || data.owner.email !== `${target.run_id}-auth-browser-logout@example.invalid`
        || typeof data.owner.password !== 'string' || !data.owner.password.length
        || data.owner.password.length > 256 || !/^[\w-]{43}$/.test(data.directory_password)
        || ids.some((id) => !uuid.test(id)) || new Set(ids).size !== ids.length) throw new Error();
    return data;
  } catch { throw new Error('LDAP_FIXTURE_INVALID'); }
}

const fixture = inputs();
const scope = `/hive/api/organizations/${fixture.organization}`;
const admin = `${scope}/work-connections`;
const connection = `${admin}/${fixture.connection}`;

export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '225s', gracefulStop: '3s', options: { browser: { type: 'chromium' } } } },
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

function expect(name, value) {
  if (!contract.check(Boolean(value), { [name]: (ok) => ok })) throw new Error('LDAP_CHECK_FAILED');
}

const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function until(page, test, argument) {
  const end = Date.now() + 15000;
  do {
    // Redirects can replace the execution context between a navigation
    // event and the new document's first paint.
    if (await page.evaluate(test, argument).catch(() => false)) return true;
    await delay(100);
  } while (Date.now() < end);
  return false;
}

async function ready(page, url, selector) {
  return until(page, ({ url, selector }) => location.href === url && Boolean(document.querySelector(selector)),
    { url, selector });
}

async function press(page, text) {
  if (!await until(page, (label) => {
    const matches = Array.from(document.querySelectorAll('main button'))
      .filter((node) => !node.disabled && node.textContent.trim() === label);
    if (matches.length !== 1) return false;
    matches[0].click();
    return true;
  }, text)) throw new Error('LDAP_WEB_ACTION_UNAVAILABLE');
}

// For operations without a Web control, use a fresh same-origin challenge.
// The page signs with the existing non-exportable key identified by IAM.
// No private key, proof or cookie crosses the page boundary.
async function bound(page, method, path, body, operation = 'request', headers = {}) {
  await delay(110);
  return page.evaluate(async (input) => {
    if (location.origin !== input.origin || !/^\/(iam|hive)\/api\//.test(input.path)) {
      throw new Error('LDAP_BROWSER_ORIGIN');
    }
    const options = { credentials: 'same-origin', redirect: 'error', cache: 'no-store' };
    const challenge = await fetch('/iam/api/browser/session-challenge', {
      ...options, method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(input.operation === 'request'
        ? { operation: 'request', method: input.method, target: input.path }
        : { operation: input.operation }),
    });
    if (challenge.status !== 200) throw new Error('LDAP_SESSION_CHALLENGE');
    const { key_id: keyId, nonce } = await challenge.json();
    if (!nonce || keyId !== localStorage.getItem('oodhive-browser-session-key')) {
      throw new Error('LDAP_SESSION_CHANGED');
    }
    const read = (request) => new Promise((resolve, reject) => {
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(new Error('LDAP_BINDING_UNAVAILABLE'));
    });
    const db = await read(indexedDB.open('oodhive-browser-binding'));
    let binding;
    try { binding = await read(db.transaction('keys').objectStore('keys').get(keyId)); }
    finally { db.close(); }
    if (!binding || binding.keyId !== keyId || binding.privateKey.extractable || binding.publicJwk.d) {
      throw new Error('LDAP_BINDING_INVALID');
    }
    const encode = (bytes) => btoa(String.fromCharCode(...new Uint8Array(bytes)))
      .replace(/=/g, '').replace(/\+/g, '-').replace(/\//g, '_');
    const part = (value) => encode(new TextEncoder().encode(JSON.stringify(value)));
    const url = input.origin + input.path;
    const unsigned = `${part({ typ: 'dpop+jwt', alg: 'ES256', jwk: binding.publicJwk })}.${part({
      htm: input.method, htu: url, nonce, jti: crypto.randomUUID(), iat: Math.floor(Date.now() / 1000),
    })}`;
    const signature = await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' },
      binding.privateKey, new TextEncoder().encode(unsigned));
    const response = await fetch(url, {
      ...options, method: input.method,
      headers: { 'Content-Type': 'application/json', ...input.headers, DPoP: `${unsigned}.${encode(signature)}` },
      ...(input.method === 'GET' ? {} : { body: JSON.stringify(input.body) }),
    });
    const value = await response.json().catch(() => null);
    if (value?.access_token || value?.refresh_token || value?.id_token
        || Array.from(response.headers.keys()).some((key) => key.startsWith('x-principal-'))) {
      throw new Error('LDAP_UNEXPECTED_CREDENTIAL');
    }
    return { status: response.status, value, etag: response.headers.get('etag'),
      private: /no-store/i.test(response.headers.get('cache-control') || '') };
  }, { origin, method, path, body, operation, headers });
}

async function account(page) {
  const current = await bound(page, 'GET', '/iam/api/browser/account', null, 'account');
  return current.status === 200 && current.private && current.value?.id === fixture.owner.id
    && current.value.email === fixture.owner.email;
}

async function signedOut(context) {
  return !(await context.cookies()).some((cookie) => cookie.name === '__Host-oodhive_session');
}

async function directory(page, attempt = 'login') {
  if (!await until(page, (expected) => location.href.startsWith(`${expected}/authorize?`)
      && Boolean(document.querySelector('#password')), issuer)) throw new Error('LDAP_FORM_MISSING');
  const cancel = attempt === 'cancel';
  if (!cancel) {
    await page.locator('#user').fill('alex');
    await page.locator('#password').fill(attempt === 'wrong-password' ? 'invalid' : fixture.directory_password);
  }
  await page.locator(`button[value="${cancel ? 'cancel' : 'login'}"]`).click({ timeout: 15000 });
}

async function activate(page, context) {
  const list = await bound(page, 'GET', admin, null);
  expect('approved-registration', list.status === 200 && list.value?.registrations?.length === 1
    && list.value.registrations[0].registration_id === fixture.registration && list.value.connections.length === 0);
  const change = (path, body, etag) => bound(page, 'POST', path, body, 'request', {
    'Idempotency-Key': crypto.randomUUID(), ...(etag ? { 'If-Match': etag } : {}),
  });
  const draft = await change(admin, { registration_id: fixture.registration, label: 'Annuaire Orion' });
  expect('inactive-draft', draft.status === 201 && draft.etag === '"1"' && draft.value?.connection_id === fixture.connection
    && draft.value.fact === 'created' && draft.value.generation === 0);
  const test = await change(`${connection}/test`, { revision: 1 }, draft.etag);
  expect('candidate-test', test.status === 202 && test.etag === '"2"' && uuid.test(test.value?.test_id));
  const start = await bound(page, 'POST', '/iam/api/browser/enterprise/test/start',
    { test_id: test.value.test_id }, 'enterprise_test_start');
  if (start.status !== 200 || !start.value?.authorization_url?.startsWith(`${issuer}/authorize?`)) {
    throw new Error('LDAP_TEST_START');
  }
  const callback = `${origin}/iam/api/auth/orion/test-callback?`;
  const requests = [], posts = [], callbacks = [];
  page.on('request', (req) => {
    if (req.url() === `${issuer}/ldap` && req.method() === 'POST') {
      requests.push({ navigation: req.isNavigationRequest(), origin: req.headerValue('origin').catch(() => null) });
    }
  });
  page.on('response', (res) => {
    if (res.url() === `${issuer}/ldap` && res.request().method() === 'POST') posts.push(res);
    if (res.url().startsWith(callback)
        && res.request().method() === 'GET' && res.request().isNavigationRequest()) callbacks.push(res.status());
  });
  await page.goto(start.value.authorization_url);
  const binding = (await context.cookies()).filter((cookie) => cookie.name === '__Host-work-orion');
  await directory(page);
  const returned = await ready(page, settings, 'main h1');
  // Keep the entire chain observable even when an early hop fails. Only
  // booleans and status codes leave the browser; never export the Location.
  const postOrigin = await requests[0]?.origin;
  const location = await posts[0]?.headerValue('location').catch(() => null);
  directoryStatus.add(posts[0]?.status() ?? 0);
  callbackStatus.add(callbacks[0] ?? 0);
  if (!contract.check({ returned }, {
    'test-directory-binding': () => binding.length === 1 && binding[0].secure && binding[0].httpOnly,
    'test-directory-post': () => requests.length === 1 && requests[0].navigation,
    'test-directory-origin': () => postOrigin === issuer.split('/work-connect/')[0],
    'test-directory-redirect': () => posts.length === 1 && posts[0].status() === 303,
    'test-directory-code': () => typeof location === 'string' && location.startsWith(callback) && /[?&]code=[^&]+/.test(location),
    'test-callback': () => callbacks.length === 1 && callbacks[0] === 303,
    'test-settings-return': (result) => result.returned,
  })) throw new Error('LDAP_TEST_RETURN');
  expect('test-owner-unchanged', await account(page));
  const finish = await change(`${connection}/tests/${test.value.test_id}/finish`, {}, test.etag);
  expect('verified-candidate', finish.status === 200 && finish.etag === '"3"' && finish.value?.status === 'verified');
  const enabled = await change(`${connection}/enable`, { revision: 1 }, finish.etag);
  expect('enabled-connection', enabled.status === 200 && enabled.value?.fact === 'enabled' && enabled.etag === '"4"');
  const reference = await change(`${admin}/references`, { expires_at: Math.floor(Date.now() / 1000) + 600 });
  expect('organization-entry', reference.status === 201 && reference.private
    && uuid.test(reference.value?.reference_id) && /^[\w-]{43}$/.test(reference.value?.entry));
  return reference.value;
}

// A generic alert could also mean that discovery or the exchange failed.
// Check the single IAM response without exporting its body or callback URL.
function observeFailure(page, operation) {
  const responses = [];
  page.on('response', (response) => {
    if (response.url() === `${origin}/iam/api/browser/${operation}`) responses.push(response);
  });
  return async (status, code) => {
    if (responses.length !== 1 || responses[0].status() !== status) return false;
    const body = await responses[0].json().catch(() => null);
    return body?.error?.code === code && !body.registration_token;
  };
}

async function refusal(entry, attempt) {
  const context = await browser.newContext();
  const page = await context.newPage();
  try {
    const failure = observeFailure(page, 'complete');
    const expected = attempt === 'unlinked' ? 'provider_authentication_failed' : 'provider_cancelled';
    await page.goto(`${origin}/login?entry=${entry}`);
    await press(page, 'Annuaire Orion');
    await directory(page, attempt);
    const refused = await ready(page, `${origin}/login/complete?method=work`, 'main [role="alert"]');
    expect(`${attempt}-no-session`, refused && await failure(400, expected) && await signedOut(context));
  } finally { try { await page.close(); } finally { await context.close(); } }
}

async function associate(page, entry) {
  await page.goto(`${settings}#work=${entry}`);
  await press(page, 'Lier Annuaire Orion');
  await directory(page);
  expect('link-confirmation-required', await until(page, (url) => location.href === `${url}?link=work`
    && document.querySelector('main')?.textContent.includes('Confirmer la liaison'), settings));
  await press(page, 'Confirmer la liaison');
  expect('explicit-link', await until(page, (message) => document.querySelector('main')?.textContent.includes(message),
    'Compte professionnel lié.'));
  expect('link-keeps-account', await account(page));
  const enrollment = '/iam/api/me/totp/enrollment';
  const setup = await bound(page, 'POST', enrollment, {});
  const secret = /[?&]secret=([A-Z2-7]{32})(?:&|$)/.exec(setup.value?.otpauth_uri || '')?.[1];
  if (setup.status !== 201 || !secret || !uuid.test(setup.value?.enrollment_id)) throw new Error('LDAP_FACTOR_SETUP');
  const step = Math.floor(Date.now() / 30000);
  const result = await bound(page, 'POST', `${enrollment}/confirm`, {
    enrollment_id: setup.value.enrollment_id, current_password: fixture.owner.password, code: codeAt(secret, step),
  });
  expect('real-factor-enrollment', result.status === 200 && result.private && Boolean(result.value?.recovery_code));
  return { secret, step };
}

async function passwordPage(page) {
  const response = await page.goto(`${origin}/login?return_to=%2Faccount%2Fsettings`);
  const rendered = response.status() === 200 && await until(page, (count) =>
    document.querySelectorAll('main select option').length === count && Boolean(document.querySelector('input[name=email]')), 3);
  if (!rendered) return false;
  await page.locator('input[name="email"]').fill(fixture.owner.email);
  await page.locator('input[name="password"]').fill(fixture.owner.password);
  await press(page, 'Se connecter');
  return ready(page, settings, 'main h1');
}

async function administer() {
  const context = await browser.newContext();
  const page = await context.newPage();
  try {
    expect('public-web-login', await passwordPage(page));
    expect('established-owner', await account(page));
    const reference = await activate(page, context);
    const ended = await bound(page, 'POST', '/iam/api/browser/logout', {}, 'logout');
    expect('administrator-session-ended', ended.status === 204 && ended.private);
    return reference;
  } finally { try { await page.close(); } finally { await context.close(); } }
}

async function prepare(reference) {
  const context = await browser.newContext();
  const page = await context.newPage();
  try {
    expect('link-owner-reauthenticated', await passwordPage(page) && await account(page));
    const factor = await associate(page, reference.entry);
    const ended = await bound(page, 'POST', '/iam/api/browser/logout', {}, 'logout');
    expect('prior-session-ended', ended.status === 204 && ended.private);
    return factor;
  } finally { try { await page.close(); } finally { await context.close(); } }
}

async function submitFactor(page, factor) {
  // Enrollment consumes the current step. Use a valid new code for the
  // negative case as well as the independent positive control.
  const remaining = (factor.step + 1) * 30000 + 1000 - Date.now();
  if (remaining > 0) await delay(remaining);
  await page.locator('input[name="code"]').fill(codeAt(factor.secret, Math.floor(Date.now() / 30000)));
  await press(page, 'Vérifier le code');
}

async function revokeDuringMfa(operator, factor) {
  const key = crypto.randomUUID();
  const path = `${admin}/references`;
  const result = await operator.workReference(path, { expires_at: Math.floor(Date.now() / 1000) + 600 }, 'issue-mfa', key);
  const attempt = json(result);
  expect('separate-revocable-entry', result.status === 201 && noStore(result)
    && attempt?.reference_id === key && /^[\w-]{43}$/.test(attempt?.entry));
  const context = await browser.newContext();
  const page = await context.newPage();
  try {
    const failure = observeFailure(page, 'mfa');
    await page.goto(`${origin}/login?entry=${attempt.entry}`);
    await press(page, 'Annuaire Orion');
    await directory(page);
    if (!await ready(page, `${origin}/login/complete?method=work`, 'input[name=code]')) {
      throw new Error('LDAP_REVOCATION_MFA_MISSING');
    }
    const revoked = await operator.workReference(`${path}/${key}/revoke`, {}, 'revoke-mfa', key);
    expect('revocation-after-provider', revoked.status === 200 && noStore(revoked)
      && json(revoked)?.reference_id === key && json(revoked)?.status === 'revoked');
    await submitFactor(page, factor);
    const refused = await until(page, (selector) => Boolean(document.querySelector(selector)), 'main [role=alert]');
    expect('revoked-mfa-no-session', refused && await failure(409, 'flow_unavailable') && await signedOut(context));
  } finally { try { await page.close(); } finally { await context.close(); } }
}

export default async function () {
  contract.start();
  expect('browser-version', __ENV.K6_EXPECTED_BROWSER_VERSION === '156.0.8078.73'
    && browser.version() === __ENV.K6_EXPECTED_BROWSER_VERSION);
  const reference = await administer();
  await refusal(reference.entry, 'cancel');
  await refusal(reference.entry, 'unlinked');
  // Independent, real password login in the existing k6 API client. Never
  // import its session into the browser under test.
  const operator = await browserSession(origin);
  expect('independent-admin-session', identity(await operator.password(fixture.owner, 'operator-password'),
    fixture.owner, true) && Boolean(operator.sessionCookie()));
  const factor = await prepare(reference);
  await refusal(reference.entry, 'wrong-password');
  await revokeDuringMfa(operator, factor);
  expect('independent-admin-logout', logoutConfirmed(await operator.logout('operator-end')));
  const context = await browser.newContext();
  const page = await context.newPage();
  try {
    const login = `${origin}/login?entry=${reference.entry}&return_to=%2Faccount%2Fsettings`;
    await page.goto(login);
    expect('work-choice-rendered', await until(page, (label) =>
      document.querySelector('main [role=group]')?.textContent.includes(label), 'Annuaire Orion'));
    await press(page, 'Annuaire Orion');
    await directory(page);
    expect('ldap-return', await ready(page, `${origin}/login/complete?method=work`, 'input[name=code]'));
    expect('mfa-before-session', await signedOut(context));
    await submitFactor(page, factor);
    expect('requested-page', await ready(page, settings, 'main h1'));
    expect('iam-account', !await signedOut(context) && await account(page));
    const allowed = await bound(page, 'GET', scope, null);
    expect('permitted-organization', allowed.status === 200 && allowed.value?.id === fixture.organization
      && allowed.value?.owner_user_id === fixture.owner.id);
    const denied = await bound(page, 'GET', `/hive/api/organizations/${fixture.other}`, null);
    expect('forbidden-organization', denied.status === 403 && !denied.value?.id);
    const revoked = await bound(page, 'POST', `${admin}/references/${reference.reference_id}/revoke`, {},
      'request', { 'Idempotency-Key': reference.reference_id });
    expect('reference-revoked', revoked.status === 200 && revoked.value?.status === 'revoked');
    const ended = await bound(page, 'POST', '/iam/api/browser/logout', {}, 'logout');
    expect('ldap-logout', ended.status === 204 && ended.private);
  } finally { try { await page.close(); } finally { await context.close(); } }
  contract.finish();
}

export function handleSummary(data) {
  const summary = contract.summary(data);
  for (const hop of ['directory', 'callback']) {
    const status = data.metrics[`ldap_test_${hop}_status`]?.values?.value;
    if (Number.isInteger(status)) {
      summary[`${__ENV.K6_SUMMARY_PATH}.ldap-${hop}.json`] = JSON.stringify({ case: CASE, run_id: __ENV.K6_RUN_ID, status });
    }
  }
  return summary;
}
