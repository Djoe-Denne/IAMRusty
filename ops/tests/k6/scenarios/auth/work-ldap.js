// One disposable tenant pair. The Web application creates its own keys and
// sessions. No browser receives an IAM token, a fixture cookie or an OAuth code.
import { browser } from 'k6/browser';
import { Gauge } from 'k6/metrics';
import { scenarioContract } from '../../lib/case-contract.js';
import { campaignTarget } from '../../lib/campaign-target.js';
import { directoryPhase } from '../../lib/directory-phase.js';
import { managedDirectory, validManagedFixture } from '../../lib/managed-directory.js';
import { adJourney, validAdFixture } from '../../lib/work-ad.js';
import { codeAt } from '../../lib/totp.js';
import { confirmedBrowserLogout, observeProviderInterruption } from '../../lib/browser-oauth.js';
import { browserSession, identity, json, logoutConfirmed, noStore } from '../../lib/browser-session.js';
import { observationGauges, observationSummary, recordObservation } from '../../lib/summary.js';

const adContract = __ENV.K6_CASE_ID === 'auth-work-ad-contract';
const CASE = adContract ? 'auth-work-ad-contract' : 'auth-work-ldap';
const contract = scenarioContract(CASE);
const target = campaignTarget();
const origin = target.origin;
const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
const issuer = 'https://work-orion.aiforall-local-full.svc.cluster.local:18448/work-connect/orion';
const secondIssuer = 'https://work-orion.aiforall-local-full.svc.cluster.local:18448/work-connect/nova';
const samlIssuer = 'https://work-orion.aiforall-local-full.svc.cluster.local:18448/work-connect/lyra';
const dexIssuer = 'https://work-dex.aiforall-local-full.svc.cluster.local:18449/dex';
const settings = `${origin}/account/settings`;
const directoryStatus = new Gauge('ldap_test_directory_status');
const callbackStatus = new Gauge('ldap_test_callback_status');
const domainGauges = observationGauges('ad_domain_ready', ['first', 'initial_clean', 'status', 'clean', 'marker']);
// Bounded diagnostics cross the VU/handleSummary runtime boundary as gauges.
// Only booleans, counters and observed statuses leave the browser; keys, URLs
// and response bodies stay private.
const refusalGauges = observationGauges('ldap_test_refusal', [
  'attempt', 'key', 'ch_started', 'ch_failed', 'ch_finished', 'ch_status',
  'co_started', 'co_failed', 'co_finished', 'co_error', 'co_alert', 'early_fail',
  'status', 'oracle_status', 'returned', 'signed_out', 'single', 'envelope', 'reason',
]);
const revokedMfaGauges = observationGauges('ldap_test_revoked_mfa', [
  'status', 'alert', 'started', 'failed', 'error', 'single', 'reason', 'signed_out',
]);
const federationGauges = observationGauges('work_test_federation', [
  'oidc', 'authorize', 'provider', 'post', 'status', 'callbacks', 'navigation',
  'code', 'returned', 'account', 'finish', 'enabled', 'landing', 'page', 'test', 'start',
  'challenge', 'guard', 'review',
]);
const refusalAttempts = { cancel: 1, unlinked: 2, 'same-name': 3, 'wrong-password': 4, disabled: 5 };
const refusalAttemptNames = Object.fromEntries(
  Object.entries(refusalAttempts).map(([name, value]) => [value, name]),
);
const failureErrors = { none: 0, aborted: 1, reset: 2, closed: 3, http2: 4, chunked: 5, timeout: 6, other: 7 };
const failureErrorNames = Object.fromEntries(
  Object.entries(failureErrors).map(([name, value]) => [value, name]),
);
const refusalAlerts = {
  none: 0, work_rejected: 1, work_unlinked: 2, unavailable: 3, expired: 4, throttled: 5, other: 6,
};
const refusalAlertNames = Object.fromEntries(
  Object.entries(refusalAlerts).map(([name, value]) => [value, name]),
);

function inputs() {
  try {
    const raw = open(__ENV.K6_BROWSER_FIXTURE_FILE);
    if (!raw || raw.length > 4096 || __ENV.K6_ORIGIN !== origin || !__ENV.K6_SUMMARY_PATH
        || !target.secureCookie || __ENV.K6_RUN_ID !== target.run_id) throw new Error();
    const data = JSON.parse(raw);
    if (adContract) {
      if (!validAdFixture(data, target.run_id, issuer, secondIssuer, dexIssuer)) throw new Error();
      return data;
    }
    const ids = [data.owner.id, data.organization, data.other, data.registration, data.connection,
      data.second.registration, data.second.connection, data.saml.registration, data.saml.connection,
      data.oidc.registration, data.oidc.connection, data.archive.registration, data.archive.connection,
      data.archive_org, data.archive_admin.id];
    if (data.run_id !== target.run_id || data.issuer !== issuer || !validManagedFixture(data)
        || data.saml.issuer !== samlIssuer || data.oidc.issuer !== dexIssuer
        || data.second.issuer !== secondIssuer || !/^[\w-]{43}$/.test(data.second.directory_password)
        || data.second.directory_password === data.directory_password
        || data.owner.email !== `${target.run_id}-auth-browser-logout@example.invalid`
        || typeof data.owner.password !== 'string' || !data.owner.password.length
        || data.owner.password.length > 256 || !/^[\w-]{43}$/.test(data.directory_password)
        || ids.some((id) => !uuid.test(id)) || new Set(ids).size !== ids.length) throw new Error();
    return data;
  } catch { throw new Error('LDAP_FIXTURE_INVALID'); }
}

const fixture = inputs();
const federated = adContract ? [] : [
  { ...fixture.saml, protocol: 'saml', slug: 'lyra', label: 'Lyra SAML' },
  { ...fixture.oidc, protocol: 'oidc', slug: 'vega', label: 'Vega OIDC' },
];
const scope = `/hive/api/organizations/${fixture.organization}`;
const admin = `${scope}/work-connections`;
const connection = `${admin}/${fixture.connection}`;

export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '525s', gracefulStop: '3s', options: { browser: { type: 'chromium' } } } },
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
    if (location.origin !== input.origin || (!/^\/(iam|hive)\/api\//.test(input.path)
      && !/^\/manifesto\/api\/projects\/[a-f0-9-]{36}$/.test(input.path)
      && !(input.method === 'GET'
        && /^\/manifesto\/api\/projects\?owner_id=[a-f0-9-]{36}&limit=1&cursor=[01]$/.test(input.path)))) {
      throw new Error('LDAP_BROWSER_ORIGIN');
    }
    const options = { credentials: 'same-origin', redirect: 'error', cache: 'no-store' };
    const challengeBody = JSON.stringify(input.operation === 'request'
      ? { operation: 'request', method: input.method, target: input.path }
      : { operation: input.operation });
    const issueChallenge = () => fetch('/iam/api/browser/session-challenge', {
      ...options, method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: challengeBody,
    });
    let challenge = await issueChallenge();
    for (let attempt = 0; challenge.status === 503 && attempt < 3; attempt += 1) {
      await new Promise((resolve) => setTimeout(resolve, 150));
      challenge = await issueChallenge();
    }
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
    const isMutating = ['POST', 'PUT', 'PATCH', 'DELETE'].includes(input.method);
    const serializedBody = input.method === 'GET' || input.body === undefined ? undefined : JSON.stringify(input.body);
    const claims = {
      htm: input.method, htu: url, nonce, jti: crypto.randomUUID(), iat: Math.floor(Date.now() / 1000),
    };
    if (isMutating) {
      const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(serializedBody ?? ''));
      claims.payload_hash = encode(digest);
    }
    const unsigned = `${part({ typ: 'dpop+jwt', alg: 'ES256', jwk: binding.publicJwk })}.${part(claims)}`;
    const signature = await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' },
      binding.privateKey, new TextEncoder().encode(unsigned));
    const response = await fetch(url, {
      ...options, method: input.method,
      headers: { 'Content-Type': 'application/json', ...input.headers, DPoP: `${unsigned}.${encode(signature)}` },
      ...(serializedBody === undefined ? {} : { body: serializedBody }),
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

async function account(page, owner = fixture.owner) {
  const current = await bound(page, 'GET', '/iam/api/browser/account', null, 'account');
  return current.status === 200 && current.private && current.value?.id === owner.id
    && current.value.email === owner.email;
}

async function signedOut(context) {
  return !(await context.cookies()).some((cookie) => cookie.name === '__Host-oodhive_session');
}

async function directory(page, attempt = 'login', user = 'alex', profile = fixture) {
  if (!await until(page, (expected) => location.href.startsWith(`${expected}/authorize?`)
      && Boolean(document.querySelector('#password')), profile.issuer)) throw new Error('LDAP_FORM_MISSING');
  const cancel = attempt === 'cancel';
  if (!cancel) {
    await page.locator('#user').fill(user);
    await page.locator('#password').fill(attempt === 'wrong-password' ? 'invalid' : profile.directory_password);
  }
  await page.locator(`button[value="${cancel ? 'cancel' : 'login'}"]`).click({ timeout: 15000 });
}

function change(page, path, body, etag, id = crypto.randomUUID()) {
  return bound(page, 'POST', path, body, 'request', {
    'Idempotency-Key': id, ...(etag ? { 'If-Match': etag } : {}),
  });
}

async function visible(page, entry, enabled, nova = false, federation = false) {
  const choices = await page.evaluate(async (entry) => {
    const response = await fetch('/iam/api/browser/enterprise/connections', {
      method: 'POST', credentials: 'same-origin', cache: 'no-store', redirect: 'error',
      headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ entry }),
    });
    return response.status === 200 ? (await response.json()).connections : null;
  }, entry);
  return Array.isArray(choices) && choices.length === Number(enabled) + Number(nova) + (federation ? 2 : 0)
    && (!federation || federated.every((p) => choices.some((c) => c.connection_id === p.connection && c.label === p.label)))
    && (!enabled || choices.some((c) => c.connection_id === fixture.connection && c.label === 'Annuaire Orion'))
    && (!nova || choices.some((c) => c.connection_id === fixture.second.connection && c.label === 'Annuaire Nova'));
}

async function retest(page, revision, etag, attempt, profile = fixture, root = admin, owner = fixture.owner) {
  const path = `${root}/${profile.connection}`;
  const test = await change(page, `${path}/test`, { revision }, etag);
  if (test.status !== 202 || !test.etag || !uuid.test(test.value?.test_id)) throw new Error('LDAP_RETEST');
  const start = await bound(page, 'POST', '/iam/api/browser/enterprise/test/start',
    { test_id: test.value.test_id }, 'enterprise_test_start');
  if (start.status !== 200 || !start.value?.authorization_url?.startsWith(`${profile.issuer}/authorize?`)) {
    throw new Error('LDAP_RETEST_START');
  }
  await page.goto(start.value.authorization_url);
  await directory(page, attempt, 'alex', profile);
  if (!await ready(page, settings, 'main h1') || !await account(page, owner)) throw new Error('LDAP_RETEST_RETURN');
  return change(page, `${path}/tests/${test.value.test_id}/finish`, {}, test.etag);
}

async function replacement(page, entry, enabled) {
  const foreign = `/hive/api/organizations/${fixture.other}/work-connections/${fixture.connection}`;
  const refused = await change(page, `${foreign}/suspend`, {}, enabled.etag);
  expect('foreign-mutation-denied', refused.status === 403 && !refused.value?.connection_id);
  const operation = crypto.randomUUID();
  const draft = await change(page, `${connection}/revisions`,
    { label: 'Orion candidat', configuration_version: 1 }, enabled.etag, operation);
  expect('replacement-draft', draft.status === 201 && draft.value?.revision === 2
    && draft.value.generation === enabled.value.generation && draft.etag === '"5"');
  const stale = await change(page, `${connection}/suspend`, {}, enabled.etag);
  const receipt = await bound(page, 'GET', `${admin}/operations/${operation}`, null);
  expect('stale-write-preserves-winner', stale.status === 409 && receipt.status === 200
    && receipt.value?.operation_id === operation && receipt.value.fact === 'drafted' && receipt.etag === draft.etag);
  const failed = await retest(page, 2, draft.etag, 'wrong-password');
  expect('failed-replacement-test', failed.status === 200 && failed.value?.status === 'failed'
    && failed.value.reason === 'verification_failed' && failed.etag === '"7"');
  const rejected = await change(page, `${connection}/enable`, { revision: 2 }, failed.etag);
  const current = await bound(page, 'GET', connection, null);
  expect('active-survives-failed-replacement', rejected.status === 409 && current.status === 200
    && current.etag === failed.etag && current.value?.state === 'enabled' && current.value.active_revision === 1
    && current.value.generation === enabled.value.generation && current.value.test_status === 'failed'
    && current.value.configuration_versions?.length === 1 && current.value.configuration_versions[0] === 1
    && current.value.history?.some((h) => h.version === 4 && h.active_revision === 1)
    && await visible(page, entry, true));
  const restored = await change(page, `${connection}/rollback`, { revision: 1 }, current.etag);
  expect('restore-as-untested-draft', restored.status === 201 && restored.value?.fact === 'rolled_back'
    && restored.value.revision === 3 && restored.etag === '"8"'
    && (await change(page, `${connection}/enable`, { revision: 3 }, restored.etag)).status === 409);
  return restored;
}

async function suspendAndResume(page, entry, draft) {
  await page.goto(`${origin}/work-connections/${fixture.organization}`);
  await press(page, 'Tester la connexion');
  await directory(page);
  expect('web-test-return', await ready(page, `${origin}/work-connections/test/complete`, 'main button'));
  await press(page, 'Terminer le test');
  const success = await until(page, (text) => document.querySelector('main [role=status]')?.textContent.includes(text),
    'Test réussi');
  const verified = await bound(page, 'GET', connection, null);
  expect('restored-draft-verified', success && verified.status === 200 && verified.value?.test_status === 'verified'
    && verified.value.revision === 3 && verified.value.active_revision === 1);
  const suspended = await change(page, `${connection}/suspend`, {}, verified.etag);
  expect('suspension-removes-choice', suspended.status === 200 && suspended.value?.fact === 'suspended'
    && suspended.value.generation === draft.value.generation + 1 && await visible(page, entry, false));
  const refused = await change(page, `${connection}/enable`, { revision: 3 }, suspended.etag);
  expect('suspension-invalidates-test', refused.status === 409);
  const fresh = await retest(page, 3, suspended.etag, 'login');
  const resumed = await change(page, `${connection}/enable`, { revision: 3 }, fresh.etag);
  expect('fresh-test-restores-choice', fresh.status === 200 && fresh.value?.status === 'verified'
    && resumed.status === 200 && resumed.value?.fact === 'enabled' && resumed.value.revision === 3
    && resumed.value.generation === suspended.value.generation + 1 && await visible(page, entry, true));
}

async function activate(page, context) {
  const list = await bound(page, 'GET', admin, null);
  expect('approved-registration', list.status === 200 && list.value?.registrations?.length === 4
    && [fixture, fixture.second, ...federated].every((p) => list.value.registrations.some((r) =>
      r.registration_id === p.registration && r.protocol === (p.protocol || 'ldap')))
    && list.value.connections.length === 0);
  const draft = await change(page, admin, { registration_id: fixture.registration, label: 'Annuaire Orion' });
  expect('inactive-draft', draft.status === 201 && draft.etag === '"1"' && draft.value?.connection_id === fixture.connection
    && draft.value.fact === 'created' && draft.value.generation === 0);
  const test = await change(page, `${connection}/test`, { revision: 1 }, draft.etag);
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
  const binding = (await context.cookies()).filter((cookie) => /^__Host-work-orion\.[A-Za-z0-9_-]{43}$/.test(cookie.name));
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
  const finish = await change(page, `${connection}/tests/${test.value.test_id}/finish`, {}, test.etag);
  expect('verified-candidate', finish.status === 200 && finish.etag === '"3"' && finish.value?.status === 'verified');
  const enabled = await change(page, `${connection}/enable`, { revision: 1 }, finish.etag);
  expect('enabled-connection', enabled.status === 200 && enabled.value?.fact === 'enabled' && enabled.etag === '"4"');
  const reference = await change(page, `${admin}/references`, { expires_at: Math.floor(Date.now() / 1000) + 600 });
  expect('organization-entry', reference.status === 201 && reference.private
    && uuid.test(reference.value?.reference_id) && /^[\w-]{43}$/.test(reference.value?.entry));
  const restored = await replacement(page, reference.value.entry, enabled);
  await suspendAndResume(page, reference.value.entry, restored);
  const second = await change(page, admin, { registration_id: fixture.second.registration, label: 'Annuaire Nova' });
  expect('different-directory-draft', second.status === 201 && second.value?.connection_id === fixture.second.connection);
  const tested = await retest(page, 1, second.etag, 'login', fixture.second);
  const activated = await change(page, `${admin}/${fixture.second.connection}/enable`, { revision: 1 }, tested.etag);
  expect('separate-authorities', tested.status === 200 && tested.value?.status === 'verified'
    && activated.status === 200 && activated.value?.fact === 'enabled' && await visible(page, reference.value.entry, true, true));
  for (const profile of federated) {
    // The operator owns the login. Each provider owns a new tab, with no
    // outstanding confirmation, old return page or listener from a predecessor.
    const tab = await context.newPage();
    try { await activateFederated(page, tab, profile); }
    finally { await tab.close(); }
  }
  return reference.value;
}

// SimpleSAMLphp posts a signed assertion. Dex can remember consent across
// visits; only interact with its own exact approval page.
async function providerReturn(page, profile, destination, selector) {
  if (profile.protocol === 'oidc' && !profile.automatic) {
    const arrived = await until(page, ({ expected, approval }) => {
      if (location.href === expected) return true;
      if (location.origin + location.pathname !== approval) return false;
      const approve = document.querySelector('input[name=approval][value=approve]');
      const button = approve?.form?.querySelector('button[type=submit]');
      if (!button || button.disabled) return false;
      button.click();
      return true;
    }, { expected: destination, approval: `${dexIssuer}/approval` });
    if (!arrived) return false;
  }
  // SAML crosses several renderer processes. Wait for the final document
  // before spending the DOM readiness budget on the framework's route.
  const landed = await page.waitForURL(destination, { waitUntil: 'domcontentloaded', timeout: 30000 })
    .then(() => true).catch(() => false);
  return landed && ready(page, destination, selector);
}

// Compare the single public connection label in the VU, using the same
// identifier as the draft and the finish endpoint. Only state codes enter
// the receipt. No arbitrary DOM text, URL or browser storage leaves the page.
function reviewState(expected) {
  if (location.href !== expected) return 0;
  const main = document.querySelector('main');
  if (!main) return 2;
  const finish = Array.from(main.querySelectorAll('button'))
    .filter(node => node.textContent.trim() === 'Terminer le test' && !node.matches(':disabled'));
  if (finish.length === 1) {
    const ids = Array.from(main.querySelectorAll('p'))
      .map(node => /^Connexion\s*:\s*([0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})$/.exec(node.textContent.trim())?.[1])
      .filter(Boolean);
    return ids.length === 1 ? ids[0] : 3;
  }
  if (main.textContent.includes('Session indisponible')) return 4;
  if (main.textContent.includes('autre session')) return 5;
  if (main.textContent.includes('expiré')) return 6;
  if (main.querySelector('[role=alert]')) return 7;
  return 8;
}

async function reviewReturn(page, destination, profile, observed) {
  const rendered = await providerReturn(page, profile, destination, 'main');
  if (rendered) {
    await until(page, () => Boolean(document.querySelector('main [role=alert]'))
      || Array.from(document.querySelectorAll('main button')).some(node =>
        node.textContent.trim() === 'Terminer le test' && !node.matches(':disabled')));
  }
  const result = await page.evaluate(reviewState, destination).catch(() => 0);
  if (typeof result === 'string') {
    observed.review = result === profile.connection ? 1 : 9;
  } else {
    observed.review = result;
  }
  return rendered && observed.review === 1;
}

function observeFederatedTest(page, profile, endpoint) {
  const callback = `${origin}/iam/api/auth/${profile.slug}/test-callback?`;
  const observed = {
    oidc: profile.protocol === 'oidc', authorize: 0, provider: 0, post: 0, status: 0,
    callbacks: 0, navigation: false, code: false, returned: false, account: false, finish: 0, enabled: 0,
    landing: 0, page: 0, test: 0, start: 0, challenge: 0, guard: 0, review: 0,
  };
  page.on('response', (res) => {
    const url = res.url();
    const method = res.request().method();
    if (method === 'POST' && url === `${origin}${admin}/${profile.connection}/test`) observed.test = res.status();
    if (method === 'POST' && url === `${origin}/iam/api/browser/enterprise/test/start`) observed.start = res.status();
    if (method === 'GET' && url === `${origin}/work-connections/test/complete`) observed.landing = res.status();
    if (observed.landing && !observed.review) {
      if (method === 'POST' && url === `${origin}/iam/api/browser/session-challenge`) observed.challenge = res.status();
      if (method === 'GET' && url === `${origin}/iam/api/browser/account`) observed.guard = res.status();
    }
    if (method === 'POST' && url.startsWith(`${origin}${admin}/${profile.connection}/tests/`)
        && url.endsWith('/finish')) observed.finish = res.status();
    if (url.startsWith(endpoint) && method === 'GET') observed.authorize = res.status();
    const provider = observed.oidc ? `${dexIssuer}/approval` : 'https://localhost:18447/simplesaml/';
    if (url.startsWith(provider) && method === 'GET') observed.provider = res.status();
    if (method === 'POST' && (observed.oidc ? url.startsWith(provider) : url === `${samlIssuer}/acs`)) {
      observed.post = res.status();
    }
    if (url.startsWith(callback) && method === 'GET') {
      observed.status = res.status();
      observed.callbacks += 1;
      observed.navigation = res.request().isNavigationRequest();
      observed.code = /[?&]code=[^&]+/.test(url) && !/[?&]error=/.test(url);
    }
  });
  return observed;
}

async function selectCandidate(page, profile) {
  await page.goto(`${origin}/work-connections/${fixture.organization}`);
  const found = await until(page, (connection) => {
    const select = Array.from(document.querySelectorAll('main select'))
      .find((element) => Array.from(element.options).some(option => option.value === connection));
    if (!select || select.matches(':disabled')) return false;
    if (select.value !== connection) {
      select.value = connection;
      select.dispatchEvent(new Event('change', { bubbles: true }));
    }
    return true;
  }, profile.connection);
  if (!found || !await until(page, label =>
    document.querySelector('main section h2')?.textContent === label, profile.label)) {
    throw new Error('WORK_CANDIDATE_MISSING');
  }
}

async function activateFederated(operator, page, profile, owner = fixture.owner) {
  const path = `${admin}/${profile.connection}`;
  const draft = await change(operator, admin, { registration_id: profile.registration, label: profile.label });
  if (draft.status !== 201 || draft.value?.connection_id !== profile.connection
      || draft.value.fact !== 'created' || draft.value.generation !== 0) throw new Error('WORK_DRAFT');
  await selectCandidate(page, profile);
  const endpoint = profile.protocol === 'oidc' ? `${dexIssuer}/auth?` : `${samlIssuer}/authorize?`;
  const observed = observeFederatedTest(page, profile, endpoint);
  try {
    // The Web action owns the tab-local Test intent. Its return page is the
    // review step, and it must still identify the requested connection.
    await press(page, 'Tester la connexion');
    const destination = `${origin}/work-connections/test/complete`;
    observed.returned = await reviewReturn(page, destination, profile, observed);
    observed.page = await page.evaluate(({ base, expected }) => {
      if (location.href === expected) return 1;
      if (location.origin !== base) return 2;
      if (location.pathname === '/account/settings') return 3;
      if (location.pathname === '/work-connections/test/complete') return 4;
      if (location.pathname.startsWith('/iam/api/auth/')) return 5;
      return 6;
    }, { base: origin, expected: destination }).catch(() => 0);
    expect(`${profile.protocol}-start`, observed.test === 202 && observed.start === 200
      && [200, 302, 303, 307].includes(observed.authorize));
    observed.account = observed.page === 1 && await account(page, owner).catch(() => false);
    const pending = await bound(operator, 'GET', path, null);
    expect(`${profile.protocol}-callback`, observed.callbacks === 1 && observed.status === 303
      && observed.navigation && observed.code && observed.landing === 200 && observed.returned && observed.account
      && pending.status === 200 && pending.value?.connection_id === profile.connection
      && pending.value.test_status === 'pending' && pending.value.active_revision === null);
    await press(page, 'Terminer le test');
    const passed = await until(page, (text) =>
      document.querySelector('main [role=status]')?.textContent.includes(text), 'Test réussi');
    const verified = await bound(page, 'GET', path, null);
    if (!passed || observed.finish !== 200 || verified.status !== 200 || verified.value?.test_status !== 'verified'
        || verified.value.revision !== 1 || verified.value.active_revision !== null) throw new Error('WORK_TEST_RESULT');
    const enable = await change(page, `${path}/enable`, { revision: 1 }, verified.etag);
    observed.enabled = enable.status;
    expect(`${profile.protocol}-verified`, enable.status === 200 && enable.value?.fact === 'enabled'
      && enable.value.connection_id === profile.connection && enable.value.revision === 1);
  } finally {
    recordObservation(federationGauges, observed);
  }
}

async function linkFederated(page, profile, entry) {
  await page.goto(`${settings}#work=${entry}`);
  await press(page, `Lier ${profile.label}`);
  expect(`${profile.protocol}-confirmation`, await providerReturn(page, profile, `${settings}?link=work`, 'main h1')
    && await until(page, (text) => document.querySelector('main')?.textContent.includes(text), 'Confirmer la liaison'));
  await press(page, 'Confirmer la liaison');
  expect(`${profile.protocol}-linked`, await until(page, (text) =>
    document.querySelector('main')?.textContent.includes(text), 'Compte professionnel lié.') && await account(page));
}

async function interruptedLogin(profile, entry, reason) {
  const context = await browser.newContext();
  const page = await context.newPage();
  try {
    const login = `${origin}/login?entry=${entry}`;
    await page.goto(login);
    const witnessed = await observeProviderInterruption(page, origin, profile.protocol, reason);
    await press(page, profile.label);
    const deadline = Date.now() + 15000;
    while (!witnessed() && Date.now() < deadline) await delay(50);
    const anonymous = witnessed() && await signedOut(context);
    // Return through the public entry, retaining the same browser context.
    // The following positive cases use the unmodified provider endpoints.
    await page.goto(login);
    const retry = await until(page, label => Array.from(document.querySelectorAll('main button'))
      .some(button => !button.disabled && button.textContent.trim() === label), profile.label);
    const outcome = reason === 'aborted' ? 'cancelled' : 'unreachable';
    expect(`${profile.protocol}-navigation-${outcome}`, anonymous && retry && witnessed() && await signedOut(context));
    if (profile.automatic) {
      expect('oidc-independent-password', await passwordPage(page) && await account(page));
      const ended = await bound(page, 'POST', '/iam/api/browser/logout', {}, 'logout');
      expect('oidc-password-end', await confirmedBrowserLogout(page, context, origin, ended));
    }
  } finally { try { await page.close(); } finally { await context.close(); } }
}

async function loginFederated(profile, entry, factor) {
  const context = await browser.newContext();
  const page = await context.newPage();
  try {
    const failure = factor ? null : observeFailure(page, 'complete');
    await page.goto(`${origin}/login?entry=${entry}&return_to=%2Faccount%2Fsettings`);
    await press(page, profile.label);
    const returned = await providerReturn(page, profile, `${origin}/login/complete?method=work`,
      factor ? 'main input[name=code]' : 'main [role=alert]');
    if (!factor) {
      const result = await failure(400, 'provider_authentication_failed');
      expect(`${profile.protocol}-unlinked`, returned && result.single && result.status && result.envelope
        && result.reason && await signedOut(context));
      return;
    }
    expect(`${profile.protocol}-local-factor`, returned && await signedOut(context));
    await submitFactor(page, factor);
    expect(`${profile.protocol}-return-account`, await ready(page, settings, 'main h1') && await account(page));
    const unrelated = profile.automatic ? fixture.organization : fixture.other;
    const denied = await bound(page, 'GET', `/hive/api/organizations/${unrelated}`, null);
    expect(`${profile.protocol}-no-foreign-grant`, denied.status === 403 && !denied.value?.id);
    const ended = await bound(page, 'POST', '/iam/api/browser/logout', {}, 'logout');
    expect(`${profile.protocol}-logout`, await confirmedBrowserLogout(page, context, origin, ended));
  } finally { try { await page.close(); } finally { await context.close(); } }
}

// Response headers and a rendered alert do not establish that the body is
// available through Chromium. Read only the finished, matching POST.
function observePost(page, urls, onlyStatus) {
  const completed = [];
  page.on('requestfinished', (request) => {
    if (request.method() === 'POST' && urls.includes(request.url())) {
      completed.push(request.response().catch(() => null));
    }
  });
  return async () => {
    const deadline = Date.now() + 5000;
    let responses = [];
    do {
      const observed = await Promise.all(completed);
      responses = onlyStatus ? observed.filter((r) => r?.status() === onlyStatus) : observed;
      if (responses.length) break;
      await delay(50);
    } while (Date.now() < deadline);
    const response = responses[0];
    let body;
    try {
      const text = await response?.text();
      if (text && text.length <= 16384) body = JSON.parse(text);
    } catch { /* Missing or malformed evidence must fail the envelope check. */ }
    return { single: responses.length === 1, status: response?.status(), body };
  };
}

function observeFailure(page, operation) {
  const read = observePost(page, [`${origin}/iam/api/browser/${operation}`]);
  return async (status, code) => {
    const result = await read();
    const envelope = typeof result.body?.error?.code === 'string'
      && !Object.prototype.hasOwnProperty.call(result.body, 'registration_token');
    return { single: result.single, status: result.status === status, envelope,
      reason: envelope && result.body.error.code === code,
      observed: Number.isInteger(result.status) ? result.status : 0 };
  };
}

function classifyFailure(request) {
  const text = String(request.failure()?.errorText ?? '');
  if (!text) return 'other';
  if (text.includes('ERR_ABORTED')) return 'aborted';
  if (text.includes('ERR_CONNECTION_RESET')) return 'reset';
  if (text.includes('ERR_CONNECTION_CLOSED') || text.includes('ERR_EMPTY_RESPONSE')) return 'closed';
  if (text.includes('ERR_HTTP2')) return 'http2';
  if (text.includes('ERR_INCOMPLETE_CHUNKED_ENCODING') || text.includes('ERR_CONTENT_LENGTH_MISMATCH')) return 'chunked';
  if (text.includes('ERR_TIMED_OUT')) return 'timeout';
  return 'other';
}

async function classifyAlert(page) {
  const text = await page.evaluate(() => document.querySelector('main [role="alert"]')?.textContent ?? '').catch(() => '');
  if (!text) return 'none';
  if (text.includes('compte professionnel n’a pas abouti')) return 'work_rejected';
  if (text.includes('compte professionnel n’est pas lié')) return 'work_unlinked';
  if (text.includes('momentanément indisponible')) return 'unavailable';
  if (text.includes('n’est plus valide')) return 'expired';
  if (text.includes('Trop de tentatives')) return 'throttled';
  return 'other';
}

// Keep the oracle above unchanged. These independent listeners only explain
// whether the browser started, failed or finished each request.
function observeRefusalRequests(page) {
  const observed = {
    challenge: { started: 0, failed: 0, finished: 0, status: 0, error: 'none' },
    complete: { started: 0, failed: 0, finished: 0, status: 0, error: 'none' },
  };
  for (const operation of ['challenge', 'complete']) {
    const url = `${origin}/iam/api/browser/${operation}`;
    const state = observed[operation];
    page.on('request', (request) => {
      if (request.method() === 'POST' && request.url() === url) state.started += 1;
    });
    page.on('requestfailed', (request) => {
      if (request.method() === 'POST' && request.url() === url) {
        state.failed += 1;
        state.error = classifyFailure(request);
      }
    });
    page.on('requestfinished', (request) => {
      if (request.method() === 'POST' && request.url() === url) state.finished += 1;
    });
    page.on('response', (response) => {
      if (response.request().method() === 'POST' && response.url() === url) {
        state.status = response.status();
      }
    });
  }
  return observed;
}

async function refusal(entry, attempt, user = 'alex') {
  const context = await browser.newContext();
  // Read only a boolean before application scripts run on the return document.
  // The key itself never leaves the browser.
  await context.addInitScript(`
    window.__ldapKeyAtDocumentStart = (() => {
      try { return Boolean(window.sessionStorage.getItem('oodhive-enterprise-login-key')); }
      catch { return false; }
    })();
  `);
  const page = await context.newPage();
  const requests = observeRefusalRequests(page);
  try {
    const failure = observeFailure(page, 'complete');
    const other = attempt === 'same-name';
    const expected = attempt === 'unlinked' || other ? 'provider_authentication_failed' : 'provider_cancelled';
    await page.goto(`${origin}/login?entry=${entry}`);
    await press(page, other ? 'Annuaire Nova' : 'Annuaire Orion');
    await directory(page, attempt, user, other ? fixture.second : fixture);
    const returned = await ready(page, `${origin}/login/complete?method=work`, 'main [role="alert"]');
    const earlyFail = requests.complete.failed > 0;
    const alertKind = await classifyAlert(page);
    const key = await page.evaluate(() => window.__ldapKeyAtDocumentStart === true).catch(() => false);
    const result = await failure(400, expected);
    const anonymous = await signedOut(context);
    const observation = {
      attempt,
      key,
      ch_started: requests.challenge.started,
      ch_failed: requests.challenge.failed,
      ch_finished: requests.challenge.finished,
      ch_status: requests.challenge.status,
      co_started: requests.complete.started,
      co_failed: requests.complete.failed,
      co_finished: requests.complete.finished,
      co_error: requests.complete.error,
      co_alert: alertKind,
      early_fail: earlyFail,
      status: requests.complete.status,
      oracle_status: result.observed,
      returned: Boolean(returned),
      signed_out: anonymous,
      single: Boolean(result.single),
      envelope: Boolean(result.envelope),
      reason: Boolean(result.reason),
    };
    recordObservation(refusalGauges, observation, {
      attempt: (value) => refusalAttempts[value],
      co_error: (value) => failureErrors[value],
      co_alert: (value) => refusalAlerts[value],
    });
    if (!contract.check(result, {
      [`${attempt}-browser-return`]: () => returned,
      [`${attempt}-one-completion`]: (r) => r.single,
      [`${attempt}-iam-status`]: (r) => r.status,
      [`${attempt}-iam-envelope`]: (r) => r.envelope,
      [`${attempt}-iam-reason`]: (r) => r.reason,
      [`${attempt}-no-session`]: () => anonymous,
    })) throw new Error('LDAP_REFUSAL_FAILED');
  } finally { try { await page.close(); } finally { await context.close(); } }
}

async function outage(entry, factor) {
  const context = await browser.newContext();
  const page = await context.newPage();
  const read = observePost(page, [`${issuer}/ldap`]);
  let callbacks = 0;
  try {
    page.on('request', (req) => {
      if (req.url().startsWith(`${origin}/iam/api/auth/orion/callback`)) callbacks++;
    });
    await page.goto(`${origin}/login?entry=${entry}`);
    await press(page, 'Annuaire Orion');
    await directory(page, 'login', 'sam');
    const failed = await ready(page, `${issuer}/ldap`, 'body');
    const post = await read();
    expect('outage-no-session', failed && post.single && post.status === 503
      && post.body?.error === 'temporarily_unavailable' && callbacks === 0 && await signedOut(context));
    // Keep the directory unavailable throughout the independent password
    // journey. Only the established password and a fresh local code may win.
    expect('outage-password-requires-factor', await passwordPage(page, true) && await signedOut(context));
    await submitFactor(page, factor);
    expect('outage-password-same-account', await ready(page, settings, 'main h1') && await account(page));
    const allowed = await bound(page, 'GET', scope, null);
    const denied = await bound(page, 'GET', `/hive/api/organizations/${fixture.other}`, null);
    expect('outage-password-preserves-scope', allowed.status === 200 && allowed.value?.id === fixture.organization
      && denied.status === 403 && !denied.value?.id);
    const logout = await bound(page, 'POST', '/iam/api/browser/logout', {}, 'logout');
    expect('outage-password-logout', logout.status === 204 && logout.private);
  } finally { try { await page.close(); } finally { await context.close(); } }
}

async function exerciseDirectory(entry, factor) {
  expect('directory-renamed', directoryPhase(fixture, 'rename'));
  expect('directory-disabled', directoryPhase(fixture, 'disable'));
  await refusal(entry, 'disabled', 'sam');
  expect('directory-enabled', directoryPhase(fixture, 'enable'));
  expect('directory-outage', directoryPhase(fixture, 'outage'));
  await outage(entry, factor);
  expect('directory-restored', directoryPhase(fixture, 'restore'));
}

async function signupPage(page, entry) {
  await page.goto(`${origin}/login?entry=${entry}&return_to=%2Faccount%2Fsettings`);
  const opened = await until(page, (label) => {
    const link = Array.from(document.querySelectorAll('main a')).find((a) =>
      a.textContent.trim() === label && a.getAttribute('href') === '/signup');
    if (!link || !document.querySelector('main [role=group]')?.textContent.includes('Annuaire Nova')) return false;
    link.click();
    return true;
  }, 'Créer un compte');
  if (!opened) throw new Error('LDAP_SIGNUP_UNAVAILABLE');
  await press(page, 'Créer un compte avec Annuaire Nova');
  await directory(page, 'login', 'alex', fixture.second);
  return ready(page, `${origin}/signup/complete?method=work`, 'input[name=username]');
}

async function explicitSignup(entry, operator) {
  const context = await browser.newContext();
  const page = await context.newPage();
  const email = `${target.run_id}-nova@example.invalid`;
  try {
    expect('signup-preview-only', await signupPage(page, entry) && await signedOut(context)
      && await page.evaluate(() => Boolean(document.querySelector('input[name=email]:required'))));
    const cancelled = [];
    page.on('response', (res) => {
      if (res.url() === `${origin}/iam/api/browser/enterprise/signup/cancel`) cancelled.push(res.status());
    });
    await press(page, 'Annuler l’inscription');
    expect('signup-cancelled', await ready(page, `${origin}/signup`, 'main h1') && await signedOut(context)
      && cancelled.length === 1 && cancelled[0] === 204);
    expect('fresh-signup-preview', await signupPage(page, entry) && await signedOut(context));
    await page.locator('input[name=username]').fill(`nova${target.run_id.slice(0, 10)}`);
    await page.locator('input[name=email]').fill(email);
    await press(page, 'Créer mon compte');
    expect('signup-first-session', await ready(page, settings, 'main h1') && !await signedOut(context));
    const created = await bound(page, 'GET', '/iam/api/browser/account', null, 'account');
    expect('distinct-accounts', created.status === 200 && uuid.test(created.value?.id)
      && created.value.id !== fixture.owner.id && created.value.email === email);
    const denied = await bound(page, 'GET', scope, null);
    expect('signup-grants-nothing', denied.status === 403 && !denied.value?.id);
    const response = await operator.resource('POST', `${scope}/members`, {
      user_id: created.value.id, issuer: `${origin}/iam`,
      roles: [{ organization_id: fixture.organization, resource: 'organization', permissions: 'Read' }],
    }, 'read-only-member');
    const member = json(response);
    expect('read-only-member-added', response.status === 200 && member?.status === 'active'
      && member.organization_id === fixture.organization && member.user_id === created.value.id
      && member.issuer === `${origin}/iam`);
    expect('read-grant-projected', directoryPhase(fixture, 'membership'));
    const permitted = await bound(page, 'GET', scope, null);
    expect('member-read-authorized', permitted.status === 200 && permitted.value?.id === fixture.organization);
    const before = await operator.resource('GET', connection, undefined, 'before-forbidden-write');
    const version = json(before)?.version;
    if (before.status !== 200 || !Number.isSafeInteger(version)) throw new Error('LDAP_ADMIN_READ');
    const forbidden = await change(page, `${connection}/suspend`, {}, `"${version}"`);
    const after = await operator.resource('GET', connection, undefined, 'after-forbidden-write');
    expect('member-cannot-suspend', forbidden.status === 403 && after.status === 200
      && json(after)?.version === version && json(after).state === 'enabled' && await visible(page, entry, true, true, true));
    const ended = await bound(page, 'POST', '/iam/api/browser/logout', {}, 'logout');
    expect('signup-session-ended', ended.status === 204 && ended.private);
    return created.value.id;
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

async function passwordPage(page, requiresFactor = false, owner = fixture.owner) {
  const response = await page.goto(`${origin}/login?return_to=%2Faccount%2Fsettings`);
  const rendered = response.status() === 200 && await until(page, (count) =>
    document.querySelectorAll('main select option').length === count && Boolean(document.querySelector('input[name=email]')), 3);
  if (!rendered) return false;
  await page.locator('input[name="email"]').fill(owner.email);
  await page.locator('input[name="password"]').fill(owner.password);
  await press(page, 'Se connecter');
  if (requiresFactor) {
    return until(page, (selector) => Boolean(document.querySelector(selector)), 'main input[name=code]');
  }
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
    for (const profile of federated) await linkFederated(page, profile, reference.entry);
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
  factor.step = Math.floor(Date.now() / 30000);
  await page.locator('input[name="code"]').fill(codeAt(factor.secret, factor.step));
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
  const started = [], failed = [];
  let failureError = 'none';
  page.on('request', (req) => {
    if (req.method() === 'POST' && req.url() === `${origin}/iam/api/browser/mfa`) started.push(req.url());
  });
  page.on('requestfailed', (req) => {
    if (req.method() === 'POST' && req.url() === `${origin}/iam/api/browser/mfa`) {
      failed.push(req.url());
      failureError = classifyFailure(req);
    }
  });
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
    const result = await failure(409, 'flow_unavailable');
    const anonymous = await signedOut(context);
    const observation = {
      status: result.observed,
      alert: Boolean(refused),
      started: started.length,
      failed: failed.length,
      error: failureError,
      single: Boolean(result.single),
      reason: Boolean(result.reason),
      signed_out: anonymous,
    };
    recordObservation(revokedMfaGauges, observation, { error: (value) => failureErrors[value] });
    expect('revoked-mfa-no-session', refused && result.single && result.status && result.reason && anonymous);
  } finally { try { await page.close(); } finally { await context.close(); } }
}

async function concurrentLogin(page, context, login, factor) {
  const other = await context.newPage();
  const mfa = `${origin}/login/complete?method=work`;
  try {
    await Promise.all([page.goto(login), other.goto(login)]);
    expect('work-choice-rendered', await until(page, (label) =>
      document.querySelector('main [role=group]')?.textContent.includes(label), 'Annuaire Orion'));
    await Promise.all([press(page, 'Annuaire Orion'), press(other, 'Annuaire Orion')]);
    const forms = await Promise.all([page, other].map((tab) => until(tab, (url) =>
      location.href.startsWith(url) && Boolean(document.querySelector('#password')), `${issuer}/authorize?`)));
    const bindings = (await context.cookies()).filter((cookie) => /^__Host-work-orion\.[\w-]{43}$/.test(cookie.name));
    expect('two-independent-forms', forms.every(Boolean) && bindings.length === 2
      && bindings[0].name !== bindings[1].name && bindings.every((c) => c.httpOnly && c.secure));
    await directory(other, 'login', 'sam');
    expect('second-tab-mfa', await ready(other, mfa, 'input[name=code]') && await signedOut(context));
    await directory(page, 'login', 'sam');
    expect('ldap-return', await ready(page, mfa, 'input[name=code]'));
    expect('mfa-before-session', await signedOut(context));
    await submitFactor(page, factor);
    expect('requested-page', await ready(page, settings, 'main h1'));
    const winner = (await context.cookies()).find((c) => c.name === '__Host-oodhive_session');
    expect('iam-account', Boolean(winner) && await account(page));
    const readConflict = observePost(other, ['challenge', 'mfa'].map((op) => `${origin}/iam/api/browser/${op}`), 409);
    await submitFactor(other, factor);
    const alert = await ready(other, mfa, 'main [role=alert]');
    const conflict = await readConflict();
    expect('competing-login-refused', alert && conflict.single && conflict.body?.error?.code === 'flow_unavailable');
    const sessions = (await context.cookies()).filter((c) => c.name === '__Host-oodhive_session');
    expect('winning-session-preserved', sessions.length === 1 && sessions[0].value === winner.value && await account(page));
  } finally { await other.close(); }
}

export default async function () {
  contract.start();
  expect('browser-version', __ENV.K6_EXPECTED_BROWSER_VERSION === '159.0.8154.112'
    && browser.version() === __ENV.K6_EXPECTED_BROWSER_VERSION);
  if (adContract) {
    await adJourney(fixture, { origin, admin, settings, account, associate, bound, change, directory, expect,
      observeDomain: value => recordObservation(domainGauges, value),
      observeFailure, observePost, passwordPage, press, ready, retest, signedOut, submitFactor, until,
      activateFederated, interruptedLogin, loginFederated, linkFederated });
    contract.finish();
    return;
  }
  const reference = await administer();
  for (const profile of federated) {
    await interruptedLogin(profile, reference.entry, 'aborted');
    await interruptedLogin(profile, reference.entry, 'addressunreachable');
  }
  expect('test-only-writer-effects', directoryPhase(fixture, 'administration'));
  await refusal(reference.entry, 'cancel');
  await refusal(reference.entry, 'unlinked');
  for (const profile of federated) await loginFederated(profile, reference.entry);
  // Independent, real password login in the existing k6 API client. Never
  // import its session into the browser under test.
  const operator = await browserSession(origin);
  expect('independent-admin-session', identity(await operator.password(fixture.owner, 'operator-password'),
    fixture.owner, true) && Boolean(operator.sessionCookie()));
  const factor = await prepare(reference);
  await refusal(reference.entry, 'same-name');
  const nova = await explicitSignup(reference.entry, operator);
  await refusal(reference.entry, 'wrong-password');
  await revokeDuringMfa(operator, factor);
  await exerciseDirectory(reference.entry, factor);
  for (const profile of federated) await loginFederated(profile, reference.entry, factor);
  let managedEntry;
  const context = await browser.newContext();
  const page = await context.newPage();
  try {
    const login = `${origin}/login?entry=${reference.entry}&return_to=%2Faccount%2Fsettings`;
    await concurrentLogin(page, context, login, factor);
    const allowed = await bound(page, 'GET', scope, null);
    expect('permitted-organization', allowed.status === 200 && allowed.value?.id === fixture.organization
      && allowed.value?.owner_user_id === fixture.owner.id);
    const denied = await bound(page, 'GET', `/hive/api/organizations/${fixture.other}`, null);
    expect('forbidden-organization', denied.status === 403 && !denied.value?.id);
    const detail = await bound(page, 'GET', connection, null);
    const retired = await change(page, `${connection}/revoke`, {}, detail.etag);
    expect('terminal-revocation', detail.status === 200 && detail.value?.active_revision === 3
      && retired.status === 200 && retired.value?.fact === 'revoked' && await visible(page, reference.entry, false, true, true)
      && (await change(page, `${connection}/test`, { revision: 3 }, retired.etag)).status === 409
      && await account(page));
    const revoked = await bound(page, 'POST', `${admin}/references/${reference.reference_id}/revoke`, {},
      'request', { 'Idempotency-Key': reference.reference_id });
    expect('reference-revoked', revoked.status === 200 && revoked.value?.status === 'revoked');
    const current = await change(page, `${admin}/references`, { expires_at: Math.floor(Date.now() / 1000) + 600 });
    expect('fresh-managed-entry', current.status === 201 && current.private && /^[\w-]{43}$/.test(current.value?.entry));
    managedEntry = current.value.entry;
    const ended = await bound(page, 'POST', '/iam/api/browser/logout', {}, 'logout');
    expect('ldap-logout', ended.status === 204 && ended.private);
  } finally { try { await page.close(); } finally { await context.close(); } }
  await managedDirectory(operator, fixture, managedEntry, nova, {
    bound, change, directory, expect, origin, passwordPage, press, ready, retest, until,
  });
  expect('independent-admin-logout', logoutConfirmed(await operator.logout('operator-end')));
  contract.finish();
}

export function handleSummary(data) {
  const summary = contract.summary(data);
  if (adContract) {
    const readiness = observationSummary(data, domainGauges, {}, ['initial_clean', 'clean', 'marker']);
    if (readiness) {
      summary[`${__ENV.K6_SUMMARY_PATH}.domain.json`] =
        JSON.stringify({ case: CASE, run_id: __ENV.K6_RUN_ID, ...readiness });
    }
  }
  const federation = observationSummary(data, federationGauges, {},
    ['oidc', 'navigation', 'code', 'returned', 'account']);
  if (federation) {
    summary[`${__ENV.K6_SUMMARY_PATH}.federation.json`] =
      JSON.stringify({ case: CASE, run_id: __ENV.K6_RUN_ID, ...federation });
  }
  if (adContract) return summary;
  for (const hop of ['directory', 'callback']) {
    const status = data.metrics[`ldap_test_${hop}_status`]?.values?.value;
    if (Number.isInteger(status)) {
      summary[`${__ENV.K6_SUMMARY_PATH}.ldap-${hop}.json`] = JSON.stringify({ case: CASE, run_id: __ENV.K6_RUN_ID, status });
    }
  }
  const revokedMfa = observationSummary(data, revokedMfaGauges,
    { error: (value) => failureErrorNames[value] },
    ['alert', 'single', 'reason', 'signed_out']);
  if (revokedMfa) {
    summary[`${__ENV.K6_SUMMARY_PATH}.revoked-mfa.json`] = JSON.stringify({ case: CASE, run_id: __ENV.K6_RUN_ID, ...revokedMfa });
  }
  const refusal = observationSummary(data, refusalGauges,
    {
      attempt: (value) => refusalAttemptNames[value],
      co_error: (value) => failureErrorNames[value],
      co_alert: (value) => refusalAlertNames[value],
    },
    ['key', 'early_fail', 'returned', 'signed_out', 'single', 'envelope', 'reason']);
  if (refusal) {
    summary[`${__ENV.K6_SUMMARY_PATH}.refusal.json`] = JSON.stringify({ case: CASE, run_id: __ENV.K6_RUN_ID, ...refusal });
  }
  return summary;
}
