// Offline interpreter probe, not a hosted verdict or a second registration.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const vm = require('node:vm');
const { webcrypto } = require('node:crypto');
const root = path.dirname(__dirname);
const cases = ['auth-browser-totp', 'auth-browser-password-binding', 'auth-browser-logout',
  'auth-browser-recovery-cutoff', 'owner-attested', 'owner-false', 'owner-omitted'];
const run = 'a'.repeat(32);
const origin = 'https://127.0.0.1:18443';
const fixture = { run_id: run, accounts: cases.map((name, index) => ({
  case: name, email: `${run}-${name}@example.invalid`,
  password: 'Synthetic-Offline-Only-A9!', username: `offline_${index}`,
})) };
const sessionSource = ['browser-key.js', 'browser-session.js']
  .map((file) => fs.readFileSync(path.join(root, 'lib', file), 'utf8')).join('\n');
const scenarioSource = fs.readFileSync(path.join(root, 'scenarios/auth/browser-signup-setup.js'), 'utf8');
function script(source) {
  return source.replace(/^import .*?;\r?$/gm, '')
    .replace(/export default async function \(\)/g, 'async function runCase()')
    .replace(/export /g, '');
}

async function probe(input = fixture, mode = 'good') {
  const calls = [], checks = [], jars = [];
  function response(body, status = 200) {
    return { status, headers: { 'Cache-Control': 'no-store' }, json: () => body };
  }
  const context = {
    crypto: webcrypto, Uint8Array, Date, Set, Error,
    __ENV: { K6_CAMPAIGN_FILE: 'target', K6_BROWSER_FIXTURE_FILE: 'private',
      K6_ORIGIN: origin, K6_RUN_ID: run, K6_SUMMARY_PATH: 'private-summary' },
    open: () => JSON.stringify(input),
    campaignTarget: () => ({ origin, run_id: run }),
    encoding: { b64encode: (value) => Buffer.from(value).toString('base64url') },
    scenarioContract: () => ({
      thresholds: {}, start() {}, finish() {},
      check(value, predicates) {
        const [name, predicate] = Object.entries(predicates)[0];
        checks.push(name);
        return predicate(value);
      }, summary() { return {}; },
    }),
    http: {
      CookieJar: class {
        constructor() { jars.push(this); }
        cookiesForURL() { return mode === 'authenticated' ? { '__Host-oodhive_session': ['bad'] } : {}; }
      },
      request(method, url, body, options) {
        const payload = JSON.parse(body);
        calls.push({ method, url, payload, options });
        if (url.endsWith('/challenge')) {
          assert.ok(['signup', 'signup_complete'].includes(payload.operation));
          assert.equal(payload.public_jwk !== undefined, payload.operation === 'signup');
          return response({ nonce: `nonce-${calls.length}`, key_id: 'key', expires_in: 60 });
        }
        assert.ok(url.endsWith('/signup') || url.endsWith('/signup/complete'));
        const state = url.endsWith('/complete') ? 'verification_required' : 'username_required';
        return response(mode === 'token' ? { state, access_token: 'forbidden' } : { state },
          mode === 'status' ? 200 : 202);
      },
    },
  };
  vm.createContext(context);
  vm.runInContext(script(sessionSource) + '\n' + script(scenarioSource), context);
  await context.runCase();
  assert.equal(calls.length, cases.length * 4);
  assert.equal(jars.length, cases.length);
  assert.deepEqual(checks, cases.flatMap((name) => [`${name}-signup`, `${name}-complete`]));
  const keys = [];
  for (let index = 0; index < cases.length; index++) {
    const batch = calls.slice(index * 4, index * 4 + 4);
    const jwk = batch[0].payload.public_jwk;
    keys.push(JSON.stringify(jwk));
    assert.ok(batch.every((call) => call.options.jar === jars[index]));
    assert.equal(batch[0].payload.operation, 'signup');
    assert.equal(batch[2].payload.operation, 'signup_complete');
    assert.equal(batch[1].payload.email, fixture.accounts[index].email);
    assert.equal(batch[3].payload.username, fixture.accounts[index].username);
    const key = await webcrypto.subtle.importKey('jwk', jwk, { name: 'ECDSA', namedCurve: 'P-256' }, true, ['verify']);
    for (const offset of [1, 3]) {
      const call = batch[offset];
      const [head, body, signature] = call.options.headers.DPoP.split('.');
      assert.deepEqual(JSON.parse(Buffer.from(head, 'base64url')).jwk, jwk);
      const claims = JSON.parse(Buffer.from(body, 'base64url'));
      assert.equal(claims.htm, 'POST');
      assert.equal(claims.htu, call.url);
      assert.equal(claims.nonce, `nonce-${index * 4 + offset}`);
      assert.ok(await webcrypto.subtle.verify({ name: 'ECDSA', hash: 'SHA-256' }, key,
        Buffer.from(signature, 'base64url'), Buffer.from(`${head}.${body}`)));
    }
  }
  assert.equal(new Set(keys).size, cases.length);
}

test('signup uses separate signed sessions and refuses invalid fixtures', { timeout: 20_000 }, async () => {
  await probe();
  for (const mode of ['token', 'status', 'authenticated']) {
    await assert.rejects(probe(fixture, mode), /BROWSER_CASE_PREREQUISITE_FAILED/);
  }
  for (const alter of [
    (value) => { value.run_id = 'b'.repeat(32); },
    (value) => { value.accounts.reverse(); },
    (value) => { value.accounts[0].id = 'untrusted'; },
    (value) => { value.accounts[0].email = 'foreign@example.invalid'; },
    (value) => { value.accounts[0].username = value.accounts[1].username; },
  ]) {
    const value = structuredClone(fixture);
    alter(value);
    await assert.rejects(probe(value), /BROWSER_SIGNUP_FIXTURE_INVALID/);
  }
});
