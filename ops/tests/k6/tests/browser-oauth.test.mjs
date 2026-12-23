// Offline helper tests with real WebCrypto signatures; no Chromium/live verdict.
import assert from 'node:assert/strict';
import { webcrypto } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';

if (!globalThis.crypto) Object.defineProperty(globalThis, 'crypto', { value: webcrypto });
const load = async (file) => (await readFile(new URL(`../lib/${file}`, import.meta.url), 'utf8'))
  .replace("import encoding from 'k6/encoding';",
    "const encoding = { b64encode: (value) => Buffer.from(typeof value === 'string' ? value : new Uint8Array(value)).toString('base64url') };");
const keyUrl = `data:text/javascript;base64,${Buffer.from(await load('browser-key.js')).toString('base64')}`;
const source = (await load('browser-oauth.js')).replace("'./browser-key.js'", JSON.stringify(keyUrl));
const { authorization, browserOAuth, confirmedBrowserLogout, observeProviderInterruption, safeBody } = await import(
  `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`);
const metricValues = new Map();
class OfflineMetric {
  constructor(name) { this.name = name; metricValues.set(name, this); }
  add(value) { this.value = value; }
}
globalThis.__oauthMetrics = { Counter: OfflineMetric, Gauge: OfflineMetric };
const summaryUrl = `data:text/javascript;base64,${Buffer.from((await load('summary.js'))
  .replace("import { Counter, Gauge } from 'k6/metrics';",
    'const { Counter, Gauge } = globalThis.__oauthMetrics;')).toString('base64')}`;
const origin = 'https://127.0.0.1:18443';
const provider = 'https://localhost:18445/oauth/authorize';
const callback = origin + '/iam/api/auth/github/signup-callback';
const url = provider + '?' + new URLSearchParams({
  response_type: 'code', client_id: 'approved-client', state: 'opaque-state',
  redirect_uri: callback, code_challenge_method: 'S256', code_challenge: 'a'.repeat(43),
});

test('authorization pins provider, purpose, PKCE and rejects duplicate or fixture input', () => {
  assert.equal(authorization(url, provider, callback), true);
  for (const invalid of [url + '&state=another', url + '#fragment', url + '&fixture_account=other',
    url.replace('S256', 'plain'), url.replace('localhost', 'foreign.invalid'),
    url.replace('signup-callback', 'callback'), url + '&malformed=%zz']) {
    assert.equal(authorization(invalid, provider, callback), false);
  }
});

test('safe response oracle finds nested credentials without rejecting safe profile data', () => {
  assert.equal(safeBody({ state: 'authenticated', user: { id: 'public-id' } }), true);
  for (const name of ['access_token', 'refresh_token', 'id_token', 'authorization',
    'token', 'preparation_token', 'registration_token']) {
    assert.equal(safeBody({ nested: [{ [name]: 'private' }] }), false);
  }
});

test('a provider interruption requires a matching failed navigation and no IAM completion', async () => {
  for (const [protocol, url] of [
    ['oidc', 'https://work-dex.aiforall-local-full.svc.cluster.local:18449/dex/auth?client_id=vega'],
    ['saml', 'https://localhost:18447/simplesaml/module.php/saml/idp/singleSignOnService?SAMLRequest=synthetic'],
  ]) {
    for (const [reason, errorText] of [['aborted', 'net::ERR_ABORTED'], ['addressunreachable', 'net::ERR_ADDRESS_UNREACHABLE']]) {
      const handlers = {};
      let intercept;
      const page = {
        on: (event, listener) => { handlers[event] = listener; },
        route: async (pattern, listener) => {
          assert.ok(pattern.test(url));
          assert.ok(!pattern.test(url.replace('https://', 'https://elsewhere.invalid/')));
          assert.ok(!pattern.test(`${origin}/iam/api/browser/complete`));
          intercept = listener;
        },
      };
      const completed = await observeProviderInterruption(page, origin, protocol, reason);
      const request = { url: () => url, method: () => 'GET', isNavigationRequest: () => true,
        failure: () => ({ errorText }) };
      handlers.response({ url: () => `${origin}/iam/api/browser/enterprise/start`,
        request: () => ({ method: () => 'POST' }), status: () => 200 });
      assert.equal(completed(), false);
      await intercept({ request: () => request, abort: async value => assert.equal(value, reason) });
      assert.equal(completed(), false);
      handlers.requestfailed({ ...request, url: () => 'https://unrelated.invalid/' });
      assert.equal(completed(), false);
      handlers.requestfailed(request);
      assert.equal(completed(), true);
      handlers.request({ url: () => `${origin}/iam/api/browser/complete` });
      assert.equal(completed(), false);
      const wrong = await observeProviderInterruption(page, origin, protocol, reason);
      handlers.response({ url: () => `${origin}/iam/api/browser/enterprise/start`,
        request: () => ({ method: () => 'POST' }), status: () => 200 });
      await intercept({ request: () => request, abort: async () => {} });
      handlers.requestfailed({ ...request, failure: () => ({ errorText: 'net::ERR_TIMED_OUT' }) });
      assert.equal(wrong(), false);
    }
  }
});

test('federated logout requires confirmed termination and an inert, retained HttpOnly reference', async () => {
  const previous = globalThis.fetch;
  const location = globalThis.location;
  const receipt = { status: 204, private: true };
  const cookie = { name: '__Host-oodhive_session', httpOnly: true, secure: true, path: '/' };
  const page = { evaluate: (fn, arg) => fn(arg) };
  const context = { cookies: async () => [cookie] };
  const check = () => confirmedBrowserLogout(page, context, origin, receipt);
  const headers = { 'cache-control': 'no-store', 'content-type': 'text/plain' };
  let probes = 0;
  try {
    globalThis.location = { origin };
    globalThis.fetch = async (target, options) => {
      assert.equal(target, '/iam/api/browser/session-challenge');
      assert.equal(options.credentials, 'same-origin');
      assert.equal(options.method, 'POST');
      assert.deepEqual(JSON.parse(options.body), { operation: 'account' });
      probes++;
      return new Response('', { status: 403, headers });
    };
    for (const result of [{ ...receipt, status: 503 }, { ...receipt, private: false }]) {
      assert.equal(await confirmedBrowserLogout(page, context, origin, result), false);
    }
    for (const cookies of [[], [cookie, cookie], [{ ...cookie, httpOnly: false }], [{ ...cookie, secure: false }]]) {
      assert.equal(await confirmedBrowserLogout(page, { cookies: async () => cookies }, origin, receipt), false);
    }
    assert.equal(probes, 0);
    assert.equal(await check(), true);
    assert.equal(probes, 1);
    for (const [status, responseHeaders, body] of [
      [200, headers, ''], [503, headers, ''], [403, {}, ''], [403, headers, '{}'],
      [403, { ...headers, 'x-principal-issuer': 'unexpected' }, ''],
      [403, { ...headers, 'content-type': 'application/json' }, ''],
    ]) {
      globalThis.fetch = async () => new Response(body, { status, headers: responseHeaders });
      assert.equal(await check(), false);
    }
  } finally {
    globalThis.fetch = previous;
    if (location === undefined) delete globalThis.location;
    else globalThis.location = location;
  }
});

test('browser operations use purpose-bound signed proofs, never platform authorization', async () => {
  const calls = [];
  const page = { async evaluate(_function, input) {
    calls.push(input);
    if (/\/(?:session-)?challenge$/.test(input.url)) {
      return { status: 200, noStore: true,
        body: { nonce: 'one-use-fixture-nonce', key_id: 'key', expires_in: 60 } };
    }
    return { status: 200, noStore: true, body: { state: 'signup_required' } };
  } };
  const client = await browserOAuth(page, origin);
  await client.signed('github_signup_start', 'github/signup/start');
  await client.signed('github_signup_complete', 'github/signup/complete');
  await client.signed('account', 'account', undefined, false, 'GET');
  assert.equal(calls.length, 6);
  assert.equal(calls[0].body.operation, 'github_signup_start');
  assert.equal(calls[2].body.public_jwk, undefined);
  assert.equal(calls[4].url, origin + '/iam/api/browser/session-challenge');
  assert.equal(calls[5].body, undefined);
  for (const index of [1, 3, 5]) {
    const request = calls[index];
    const [encodedHeader, encodedPayload, signature] = request.proof.split('.');
    const header = JSON.parse(Buffer.from(encodedHeader, 'base64url'));
    const claims = JSON.parse(Buffer.from(encodedPayload, 'base64url'));
    assert.equal(header.typ, 'dpop+jwt');
    assert.equal(header.alg, 'ES256');
    assert.equal(header.jwk.d, undefined);
    assert.deepEqual(header.jwk, calls[0].body.public_jwk);
    assert.equal(claims.htm, request.method);
    assert.equal(claims.htu, request.url);
    assert.equal(claims.nonce, 'one-use-fixture-nonce');
    const publicKey = await crypto.subtle.importKey('jwk', header.jwk,
      { name: 'ECDSA', namedCurve: 'P-256' }, true, ['verify']);
    assert.equal(await crypto.subtle.verify({ name: 'ECDSA', hash: 'SHA-256' }, publicKey,
      Buffer.from(signature, 'base64url'), Buffer.from(encodedHeader + '.' + encodedPayload)), true);
  }
  assert.equal(new Set([1, 3, 5].map((index) =>
    JSON.parse(Buffer.from(calls[index].proof.split('.')[1], 'base64url')).jti)).size, 3);
});

test('bodyless account GET reaches fetch across the k6 evaluate boundary', async (t) => {
  const requests = [];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    requests.push(new Request(url, options));
    return new Response(null, { status: 403 });
  });
  const page = { async evaluate(run, input) {
    // k6 exports present undefined object properties as JSON null.
    return run(JSON.parse(JSON.stringify(input, (_key, value) => value === undefined ? null : value)));
  } };
  const client = await browserOAuth(page, origin);
  const response = await client.send('/iam/api/browser/account', undefined, undefined, 'GET');
  assert.equal(response.status, 403);
  assert.equal(requests.length, 1);
  assert.equal(requests[0].method, 'GET');
  assert.equal(requests[0].body, null);
  assert.equal(requests[0].headers.has('DPoP'), false);
});

test('signed browserOAuth requests transmit the exact serialized bytes covered by payload_hash', async (t) => {
  const sent = [];
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    if (url.endsWith('/challenge')) {
      return new Response(JSON.stringify({ nonce: 'n1', key_id: 'k1', expires_in: 60 }),
        { status: 200, headers: { 'Cache-Control': 'no-store' } });
    }
    sent.push({ body: options.body, dpop: options.headers.DPoP });
    return new Response(JSON.stringify({ ok: true }),
      { status: 200, headers: { 'Cache-Control': 'no-store' } });
  });
  const page = { async evaluate(run, input) {
    return run(JSON.parse(JSON.stringify(input, (_key, value) => value === undefined ? null : value)));
  } };
  const client = await browserOAuth(page, origin);
  let calls = 0;
  const unstable = {
    toJSON() {
      calls += 1;
      return calls % 2 === 1 ? { record: 'r1', revision: 1 } : { revision: 1, record: 'r1' };
    },
  };
  await client.signed('github_start', 'github/start', { reference: unstable });
  assert.equal(sent.length, 1);
  const claims = JSON.parse(Buffer.from(sent[0].dpop.split('.')[1], 'base64url'));
  const expected = Buffer.from(await crypto.subtle.digest('SHA-256', Buffer.from(sent[0].body, 'utf8')))
    .toString('base64url');
  assert.equal(claims.payload_hash, expected);
});

test('invalid challenge cannot trigger the protected operation', async () => {
  for (const invalid of [
    { status: 401, noStore: true, body: {} },
    { status: 200, noStore: false, body: { nonce: 'n', key_id: 'k', expires_in: 60 } },
    { status: 200, noStore: true, body: { nonce: 'n', key_id: 'k', expires_in: 61 } },
    { status: 200, noStore: true, body: { nonce: 'n', key_id: 'k', expires_in: 60, access_token: 'forbidden' } },
  ]) {
    let calls = 0;
    const client = await browserOAuth({ async evaluate() { calls += 1; return invalid; } }, origin);
    await assert.rejects(() => client.signed('github_start', 'github/start'),
      /BROWSER_OAUTH_CHALLENGE_FAILED/);
    assert.equal(calls, 1);
  }
});

test('linked sign-in checks both originating page and direct home through the same account', async () => {
  const checks = [];
  const destinations = [];
  const handlers = {};
  const user = { id: '01234567-0123-4567-89ab-0123456789ab', email: 'a'.repeat(32) + '@example.invalid',
    username: 'a'.repeat(32) };
  let active = false, session, oauth, currentUrl;
  const cookie = (name, value) => ({ name, value, domain: '127.0.0.1', path: '/',
    httpOnly: true, secure: true, sameSite: 'Lax' });
  const request = (url, method, headers = {}) =>
    handlers.request?.({ url: () => url, method: () => method, allHeaders: async () => headers });
  const ok = (body, status = 200) => ({ status, body, noStore: true });
  const page = {
    on(name, callback) { handlers[name] = callback; },
    url() { return currentUrl; },
    async close() {},
    async goto(url) {
      if (url.startsWith(provider + '?')) {
        request(url, 'GET');
        const path = new URL(url).searchParams.get('redirect_uri');
        request(path + '?code=private-code&state=private-state', 'GET', {
          cookie: `__Host-iam-oauth-browser=${oauth}${session ? '; __Host-oodhive_session=' + session : ''}`,
        });
        const shell = path.endsWith('signup-callback') ? '/signup/complete' : '/login/complete';
        handlers.response?.({ url: () => path + '?code=private-code&state=private-state',
          status: () => 303, allHeaders: async () => ({ location: shell, 'cache-control': 'no-store' }) });
        currentUrl = origin + shell;
      } else {
        assert.equal(url, origin + '/login');
        currentUrl = url;
        return { status: () => 200 };
      }
    },
    async evaluate(_function, input) {
      request(input.url, input.method, input.proof ? { dpop: input.proof } : {});
      if (/\/(?:session-)?challenge$/.test(input.url)) {
        if (input.url.endsWith('session-challenge') && !active) {
          return { ...ok(null, 403), isJSON: false, principalHeaders: false };
        }
        return ok({ nonce: 'one-use-fixture-nonce', key_id: 'key', expires_in: 60 });
      }
      if (input.url.endsWith('/github/signup/start') || input.url.endsWith('/github/start')) {
        if (input.url.endsWith('/github/start')) destinations.push(input.body.return_to);
        oauth = 'opaque-oauth-cookie';
        const redirect = origin + '/iam/api/auth/github/'
          + (input.url.endsWith('/signup/start') ? 'signup-callback' : 'callback');
        return ok({ authorization_url: provider + '?' + new URLSearchParams({
          response_type: 'code', client_id: 'approved-client', state: 'opaque-state',
          redirect_uri: redirect, code_challenge_method: 'S256', code_challenge: 'a'.repeat(43),
        }) });
      }
      if (input.url.endsWith('/github/signup/complete')) {
        return ok({ state: 'signup_required', email: user.email,
          email_required: false, username_suggestion: 'suggestion' });
      }
      if (input.url.endsWith('/github/signup/confirm') || input.url.endsWith('/browser/complete')) {
        active = true;
        const signup = input.url.endsWith('/signup/confirm');
        session = signup ? 'signup-session' : 'login-session';
        return ok({ state: 'authenticated', user, return_to: signup ? '/' : destinations.at(-1) });
      }
      if (input.url.endsWith('/account')) return input.proof ? ok(user)
        : { ...ok(null, 403), isJSON: false, contentType: 'text/plain', principalHeaders: false };
      if (input.url.endsWith('/logout')) { active = false; return ok(null, 204); }
      throw new Error('unexpected offline request');
    },
  };
  globalThis.__oauthBrowser = {
    version: () => '159.0.8154.112',
    async newContext() { return {
      async newPage() { return page; }, async close() {},
      async cookies() { return [
        ...(oauth ? [cookie('__Host-iam-oauth-browser', oauth)] : []),
        ...(session ? [cookie('__Host-oodhive_session', session)] : []),
      ]; },
    }; },
  };
  globalThis.__oauthTarget = { origin, provider, run_id: 'a'.repeat(32) };
  globalThis.__oauthContract = { thresholds: {}, start() {}, finish() {}, summary() { return {}; },
    check(value, predicates) {
      const name = Object.keys(predicates)[0];
      checks.push({ name, value });
      return value;
    },
  };
  globalThis.__ENV = { K6_CAMPAIGN_FILE: 'offline-only', K6_ORIGIN: origin,
    K6_RUN_ID: 'a'.repeat(32), K6_SUMMARY_PATH: 'offline-only',
    K6_EXPECTED_BROWSER_VERSION: '159.0.8154.112' };
  const helperUrl = `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`;
  const scenario = (await readFile(new URL('../scenarios/auth/oauth-browser.js', import.meta.url), 'utf8'))
    .replace("import { browser } from 'k6/browser';", 'const browser = globalThis.__oauthBrowser;')
    .replace("import { scenarioContract } from '../../lib/case-contract.js';",
      'const scenarioContract = () => globalThis.__oauthContract;')
    .replace("import { campaignTarget } from '../../lib/campaign-target.js';",
      'const campaignTarget = () => globalThis.__oauthTarget;')
    .replace("'../../lib/browser-oauth.js'", JSON.stringify(helperUrl))
    .replace("'../../lib/summary.js'", JSON.stringify(summaryUrl));
  const module = await import(`data:text/javascript;base64,${Buffer.from(scenario).toString('base64')}`);
  try { await module.default(); } catch { assert.fail(JSON.stringify(checks)); }
  assert.deepEqual(destinations, ['/status', '/']);
  assert.equal(checks.length, 37);
  assert.equal(new Set(checks.map(({ name }) => name)).size, checks.length);
  assert.equal(checks.every(({ value }) => value), true);
  const metrics = Object.fromEntries([...metricValues].map(([name, metric]) =>
    [name, { values: { value: metric.value } }]));
  const summary = module.handleSummary({ metrics });
  assert.deepEqual(JSON.parse(summary['offline-only.entry.json']), {
    case: 'auth-oauth-browser', run_id: 'a'.repeat(32), status: 200, expected_url: true, navigation: 'response',
  });
  assert.deepEqual(JSON.parse(summary['offline-only.logout.json']), {
    case: 'auth-oauth-browser', run_id: 'a'.repeat(32), phase: 'final', status: 204, no_store: true,
  });
  currentUrl = 'about:blank';
  page.goto = async () => { throw new Error('net::ERR_CONNECTION_REFUSED on a private-sentinel URL'); };
  await assert.rejects(module.default(), /AUTH_OAUTH_FAILED/);
  const failure = module.handleSummary({ metrics: Object.fromEntries([...metricValues].map(([name, metric]) =>
    [name, { values: { value: metric.value } }])) });
  assert.deepEqual(JSON.parse(failure['offline-only.entry.json']), {
    case: 'auth-oauth-browser', run_id: 'a'.repeat(32), status: 0, expected_url: false, navigation: 'refused',
  });
  assert.ok(!JSON.stringify(failure).includes('private-sentinel'));
});
