// Offline protocol witness tests. HTTP, fixtures and provider are simulated;
// P-256 signatures are real. This is not a deployed LINK/campaign verdict.
import assert from 'node:assert/strict';
import { webcrypto } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';

if (!globalThis.crypto) Object.defineProperty(globalThis, 'crypto', { value: webcrypto });
const origin = 'https://127.0.0.1:18443';
const provider = 'https://localhost:18445/oauth/authorize';
const run = 'a'.repeat(32);
const kinds = ['attested', 'false', 'omitted'];
const sessionName = '__Host-oodhive_session';
const oauthName = '__Host-iam-oauth-browser';
const callback = origin + '/iam/api/auth/github/callback';
const encodingImport = "const encoding = { b64encode: (value) => Buffer.from(typeof value === 'string' ? value : new Uint8Array(value)).toString('base64url') };";
const helperSource = await readFile(new URL('../lib/browser-session.js', import.meta.url), 'utf8');
const oauthSource = await readFile(new URL('../lib/browser-oauth.js', import.meta.url), 'utf8');
const scenarioSource = await readFile(new URL('../scenarios/auth/provider-link-email.js', import.meta.url), 'utf8');
const dataUrl = (value) => `data:text/javascript;base64,${Buffer.from(value).toString('base64')}`;
const keyUrl = dataUrl((await readFile(new URL('../lib/browser-key.js', import.meta.url), 'utf8'))
  .replace("import encoding from 'k6/encoding';", encodingImport));
let sequence = 0;

function fixture() {
  return { run_id: run, accounts: Object.fromEntries(kinds.map((kind, index) => [kind, {
    id: `0000000${index + 1}-0123-4567-89ab-0123456789ab`,
    email: `${run}-owner-${kind}@example.invalid`, password: 'Only-local-test-A9!' + kind,
  }])) };
}

async function loadScenario(value = fixture(), mutation) {
  const calls = [], checks = [], proofs = [];
  let seconds = 0;
  class CookieJar {
    values = {};
    cookiesForURL(url) { return new URL(url).hostname === '127.0.0.1' ? { ...this.values } : {}; }
    set(_url, name, value) { this.values[name] = [value]; }
  }
  function response(status, body, headers = {}) {
    return { status, headers: { 'Cache-Control': 'no-store', ...headers },
      body: body === undefined ? '' : JSON.stringify(body),
      json() { if (body === undefined) throw new Error('not JSON'); return body; } };
  }
  function rows(jar) {
    const primary = { id: `1000000${kinds.indexOf(jar.kind) + 1}-0123-4567-89ab-0123456789ab`,
      email: jar.owner.email, is_primary: true, is_verified: true };
    if (!jar.committed && !(mutation === 'preview-write' && jar.preview)) return [primary];
    if (mutation === 'primary-replaced') primary.email = `${run}-wrong@example.invalid`;
    return [primary, { id: `2000000${kinds.indexOf(jar.kind) + 1}-0123-4567-89ab-0123456789ab`,
      email: `${run}-link-${jar.kind}@example.invalid`, is_primary: false,
      is_verified: mutation === 'false-attested' ? true : jar.kind === 'attested' }];
  }
  const http = { CookieJar,
    get(url, options) { return this.request('GET', url, null, options); },
    post(url, body, options) { return this.request('POST', url, body, options); },
    request(method, url, body, options) {
      const jar = options.jar;
      const headers = options.headers || {};
      calls.push({ method, url, body, options, cookies: structuredClone(jar.values) });
      assert.equal(options.redirects, 0);
      assert.equal(Object.keys(headers).some((name) => name.toLowerCase() === 'authorization'), false);
      if (url === provider.replace('/oauth/authorize', '/observations')) {
        return response(200, { run_id: run, fixture_profile: 'hosted-link-email' });
      }
      if (url.startsWith(provider + '?')) {
        assert.deepEqual(jar.cookiesForURL(provider), {});
        assert.equal(headers.DPoP, undefined);
        const query = new URL(url).searchParams;
        const kind = query.get('fixture_account').replace('link-', '');
        assert.equal(kinds.includes(kind), true);
        assert.equal(query.get('redirect_uri'), callback);
        assert.equal(query.get('code_challenge_method'), 'S256');
        const state = mutation === 'callback-state' ? 'wrong-state' : query.get('state');
        const location = mutation === 'foreign-callback' ? 'https://foreign.invalid/callback' : callback;
        return response(303, undefined, { Location: location + '?' + new URLSearchParams({
          state, code: kind[0].repeat(43),
        }) });
      }
      if (url.startsWith(callback + '?')) {
        assert.equal(method, 'GET');
        assert.equal(headers.DPoP, undefined);
        assert.equal(jar.values[sessionName]?.[0], 'session-' + jar.kind);
        assert.equal(jar.values[oauthName]?.[0], 'n'.repeat(43));
        jar.callback = true;
        return response(303, mutation === 'callback-credentials' ? { access_token: 'forbidden' } : undefined,
          { Location: '/account/settings' });
      }
      const payload = body === null || body === undefined ? undefined : JSON.parse(body);
      if (url.endsWith('/challenge') || url.endsWith('/session-challenge')) {
        if (url.endsWith('/session-challenge') && !jar.active) {
          return response(403);
        }
        jar.nonce = 'nonce-' + calls.length;
        if (url.endsWith('/challenge')) {
          assert.equal(payload.operation, 'password');
          jar.publicJwk = payload.public_jwk;
        }
        if (payload.operation === 'request') {
          assert.equal(payload.method, 'GET');
          assert.equal(payload.target, '/iam/api/me/email-addresses');
        }
        return response(200, { nonce: jar.nonce, key_id: 'key', expires_in: 60 });
      }
      if (url.endsWith('/github/link/start') && !headers.DPoP) {
        assert.equal(jar.active, undefined);
        return response(401, { error: { code: 'session_unavailable' } });
      }
      const [encodedHeader, encodedPayload, signature] = headers.DPoP.split('.');
      const proofHeader = JSON.parse(Buffer.from(encodedHeader, 'base64url'));
      const claims = JSON.parse(Buffer.from(encodedPayload, 'base64url'));
      assert.equal(proofHeader.typ, 'dpop+jwt');
      assert.equal(proofHeader.alg, 'ES256');
      assert.deepEqual(proofHeader.jwk, jar.publicJwk);
      assert.equal(proofHeader.jwk.d, undefined);
      assert.equal(claims.htm, method);
      assert.equal(claims.htu, url);
      assert.equal(claims.nonce, jar.nonce);
      jar.nonce = undefined;
      proofs.push({ proofHeader, claims, signature, unsigned: encodedHeader + '.' + encodedPayload });
      if (url.endsWith('/password')) {
        jar.kind = kinds.find((kind) => fixture().accounts[kind].email === payload.email);
        jar.owner = fixture().accounts[jar.kind];
        assert.equal(payload.password, jar.owner.password);
        jar.authenticatedAt = seconds;
        jar.active = true;
        jar.set(origin, sessionName, 'session-' + jar.kind);
        return response(200, { state: 'authenticated', return_to: '/', user: jar.owner });
      }
      assert.equal(jar.active, true);
      if (url.endsWith('/renew')) {
        if (mutation === 'renew-is-sign-in') jar.authenticatedAt = seconds;
        return response(204);
      }
      if (url.endsWith('/account')) {
        return response(200, mutation === 'wrong-owner' && jar.committed
          ? { ...jar.owner, id: fixture().accounts.omitted.id }
          : { ...jar.owner, github_linked: Boolean(jar.committed) });
      }
      if (url.endsWith('/me/email-addresses')) return response(200, rows(jar));
      if (url.endsWith('/github/link/start')) {
        if (seconds - jar.authenticatedAt >= 30) {
          if (mutation === 'link-before-reauth') jar.committed = true;
          return response(409, { error: { code: 'reauthentication_required' } });
        }
        jar.set(origin, oauthName, 'n'.repeat(43));
        const authorizationUrl = provider + '?' + new URLSearchParams({
          response_type: 'code', client_id: 'd'.repeat(64), state: 'state-' + jar.kind,
          redirect_uri: callback, code_challenge_method: 'S256', code_challenge: 'c'.repeat(43),
        });
        return response(200, { authorization_url: authorizationUrl }, {
          'Set-Cookie': `${oauthName}=${'n'.repeat(43)}; Secure; HttpOnly; SameSite=Lax; Path=/; Max-Age=600`,
        });
      }
      if (url.endsWith('/github/link/complete')) {
        assert.equal(jar.callback, true);
        jar.preview = true;
        const body = { state: 'link_confirmation_required', provider: 'github',
          provider_login: `${run}-link-${jar.kind}`, email: `${run}-link-${jar.kind}@example.invalid` };
        if (mutation === 'credential-leak') body.access_token = 'forbidden';
        return response(200, body);
      }
      if (url.endsWith('/github/link/confirm')) {
        assert.equal(jar.preview, true);
        jar.committed = mutation !== 'confirm-no-write';
        return response(200, { state: 'linked', provider: 'github' });
      }
      if (url.endsWith('/logout')) { jar.active = false; return response(204); }
      throw new Error('unexpected offline request');
    },
  };
  globalThis.__linkHttp = http;
  globalThis.__linkSleep = (duration) => { seconds += duration; };
  globalThis.__linkTarget = { origin, provider, run_id: run };
  globalThis.__linkContract = { thresholds: {}, start() {}, finish() {},
    check(condition, predicates) { checks.push({ name: Object.keys(predicates)[0], condition }); return condition; } };
  globalThis.__ENV = { K6_CAMPAIGN_FILE: 'offline-only', K6_BROWSER_FIXTURE_FILE: 'offline-only',
    K6_ORIGIN: origin, K6_RUN_ID: run, K6_SUMMARY_PATH: 'offline-only' };
  globalThis.open = () => typeof value === 'string' ? value : JSON.stringify(value);
  const suffix = '\n// offline import ' + sequence++;
  const helper = dataUrl(helperSource
    .replace("'./browser-key.js'", JSON.stringify(keyUrl))
    .replace("import { sleep } from 'k6';", 'const sleep = globalThis.__linkSleep;')
    .replace("import http from 'k6/http';", 'const http = globalThis.__linkHttp;')
    .replace("import encoding from 'k6/encoding';", encodingImport)
    .replace("import { campaignTarget } from './campaign-target.js';",
      'const campaignTarget = () => globalThis.__linkTarget;') + suffix);
  const oauth = dataUrl(oauthSource.replace("import encoding from 'k6/encoding';", encodingImport)
    .replace("'./browser-key.js'", JSON.stringify(keyUrl)));
  const script = scenarioSource
    .replace("import { sleep } from 'k6';", 'const sleep = globalThis.__linkSleep;')
    .replace("import http from 'k6/http';", 'const http = globalThis.__linkHttp;')
    .replace("import { campaignTarget } from '../../lib/campaign-target.js';",
      'const campaignTarget = () => globalThis.__linkTarget;')
    .replace("import { scenarioContract } from '../../lib/case-contract.js';",
      'const scenarioContract = () => globalThis.__linkContract;')
    .replace("'../../lib/browser-session.js'", JSON.stringify(helper))
    .replace("'../../lib/browser-oauth.js'", JSON.stringify(oauth));
  const module = await import(dataUrl(script + suffix));
  return { module, calls, checks, proofs, helper: await import(helper) };
}

test('stale Link requires fresh sign-in before explicit confirmation for the same owner', async () => {
  const result = await loadScenario();
  await result.module.default();
  const attempts = result.calls.filter(({ url }) => url.endsWith('/password'));
  assert.deepEqual(attempts.map(({ body }) => JSON.parse(body).email),
    ['attested', ...kinds].map((kind) => fixture().accounts[kind].email));
  assert.equal(result.calls.length, 81);
  assert.equal(result.checks.length, 59);
  assert.equal(new Set(result.checks.map(({ name }) => name)).size, 59);
  assert.equal(result.checks.every(({ condition }) => condition), true);
  assert.equal(result.proofs.length, 35);
  assert.equal(new Set(result.proofs.map(({ proofHeader }) => proofHeader.jwk.x)).size, 4);
  assert.equal(new Set(result.proofs.map(({ claims }) => claims.jti)).size, 35);
  for (const proof of result.proofs) {
    const key = await crypto.subtle.importKey('jwk', proof.proofHeader.jwk,
      { name: 'ECDSA', namedCurve: 'P-256' }, true, ['verify']);
    assert.equal(await crypto.subtle.verify({ name: 'ECDSA', hash: 'SHA-256' }, key,
      Buffer.from(proof.signature, 'base64url'), Buffer.from(proof.unsigned)), true);
  }
  const external = result.calls.filter(({ url }) => url.startsWith(provider + '?'));
  assert.equal(external.length, 3);
  assert.deepEqual(external.map(({ url }) => new URL(url).searchParams.get('fixture_account')),
    kinds.map((kind) => 'link-' + kind));
  const callbacks = result.calls.filter(({ url }) => url.startsWith(callback + '?'));
  assert.equal(callbacks.length, 3);
  assert.equal(callbacks.every(({ cookies }) => cookies[sessionName]?.length === 1
    && cookies[oauthName]?.length === 1), true);
  const iam = result.calls.filter(({ url }) => url.startsWith(origin + '/iam/api/'));
  const sessionChallenges = iam.filter(({ url }) => url.endsWith('/session-challenge'));
  const protectedReads = iam.filter(({ method, url }) => method === 'GET'
    && (url.endsWith('/browser/account') || url.endsWith('/me/email-addresses')));
  assert.equal(iam.length, 77);
  assert.equal(sessionChallenges.length, 34);
  assert.equal(protectedReads.length, 16);
  // Expected upstream counts only under the parent's declared route split.
  assert.equal(iam.length - sessionChallenges.length, 43);
  assert.equal(sessionChallenges.length + protectedReads.length, 50);
});

test('invalid private fixture fails before any network request', async () => {
  const invalid = [null, { ...fixture(), run_id: 'b'.repeat(32) }, { ...fixture(), extra: true },
    ' '.repeat(8193)];
  for (const change of [
    (value) => { delete value.accounts.omitted; },
    (value) => { value.accounts.attested.id = value.accounts.false.id; },
    (value) => { value.accounts.false.email = value.accounts.attested.email; },
    (value) => { value.accounts.attested.password = ''; },
    (value) => { value.accounts.attested.password = 'x'.repeat(257); },
    (value) => { value.accounts.omitted.id = 'not-a-uuid'; },
    (value) => { value.accounts.attested.access_token = 'forbidden'; },
  ]) {
    const value = fixture(); change(value); invalid.push(value);
  }
  for (const value of invalid) {
    await assert.rejects(() => loadScenario(value), /BROWSER_LINK_FIXTURE_INVALID/);
  }
});

test('provenance, no-preview-write, committed state and verification mutations are detected', async () => {
  for (const mutation of ['callback-state', 'foreign-callback', 'preview-write',
    'confirm-no-write', 'false-attested', 'primary-replaced', 'wrong-owner', 'credential-leak',
    'callback-credentials', 'renew-is-sign-in', 'link-before-reauth']) {
    const result = await loadScenario(fixture(), mutation);
    await assert.rejects(() => result.module.default(), /^Error: BROWSER_LINK_FAILED$/);
    assert.equal(result.checks.some(({ condition }) => !condition), true, mutation);
    const cleanup = ['renew-is-sign-in', 'link-before-reauth'].includes(mutation)
      ? 'stale-logout-confirmed' : 'attested-logout-confirmed';
    assert.equal(result.checks.some(({ name, condition }) => name === cleanup && condition), true, mutation);
  }
});

test('helper rejects non-callback destinations and arbitrary LINK stages before sending', async () => {
  const result = await loadScenario();
  const client = await result.helper.browserSession(origin);
  for (const url of ['https://foreign.invalid/callback?x=1', origin + '/iam/api/auth/github/callback',
    callback + '?state=x#fragment', callback + '?state=' + 'x'.repeat(4096)]) {
    assert.throws(() => client.githubCallback(url, 'offline-invalid'), /BROWSER_CALLBACK_INVALID/);
  }
  assert.throws(() => client.githubLink('unknown', 'offline-invalid'), /BROWSER_LINK_STAGE_INVALID/);
  assert.equal(result.calls.length, 0);
});

test('mutating browser-session requests serialize the body once so payload_hash matches wire bytes', async () => {
  const result = await loadScenario();
  const captured = [];
  const originalRequest = globalThis.__linkHttp.request.bind(globalThis.__linkHttp);
  globalThis.__linkHttp.request = (method, url, body, options) => {
    if (url.endsWith('/session-challenge')) {
      return { status: 200, headers: { 'Cache-Control': 'no-store' }, body: '{}',
        json: () => ({ nonce: 'once-nonce', key_id: 'key', expires_in: 60 }) };
    }
    if (url.endsWith('/private-content')) {
      captured.push({ body, dpop: options.headers.DPoP });
      return { status: 200, headers: { 'Cache-Control': 'no-store' }, body: '{}', json: () => ({}) };
    }
    return originalRequest(method, url, body, options);
  };
  const client = await result.helper.browserSession(origin);
  let calls = 0;
  const unstableMap = {
    toJSON() {
      calls += 1;
      return calls % 2 === 1 ? { record: 'rec-1', revision: 2 } : { revision: 2, record: 'rec-1' };
    },
  };
  await client.resource('POST', '/manifesto/api/projects/p/private-content',
    { action: 'search', reference: unstableMap }, 'unstable-resource');
  await client.workReference('/manifesto/api/projects/p/private-content',
    { action: 'search', reference: unstableMap }, 'unstable-work-ref', 'op-1');
  assert.equal(calls, 2);
  assert.equal(captured.length, 2);
  for (const item of captured) {
    const claims = JSON.parse(Buffer.from(item.dpop.split('.')[1], 'base64url'));
    const expected = Buffer.from(await crypto.subtle.digest('SHA-256', Buffer.from(item.body, 'utf8')))
      .toString('base64url');
    assert.equal(claims.payload_hash, expected);
  }
});
