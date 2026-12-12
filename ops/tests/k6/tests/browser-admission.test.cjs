// Offline clock for the hosted browser Check lane. No network or IAM fixture.
const assert = require('node:assert/strict');
const { webcrypto } = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const vm = require('node:vm');

const source = ['browser-key.js', 'browser-session.js']
  .map((file) => fs.readFileSync(path.join(__dirname, '../lib', file), 'utf8')).join('\n')
  .replace(/^import .*?;\r?$/gm, '').replace(/^export /gm, '');
const account = { id: 'fixture', email: 'owner@example.invalid' };

async function afterActivation({ fallbackFrom = 3, accountStatus = 200 } = {}) {
  let now = 1000;
  let availableAt = 0;
  const calls = [];
  function reply(status, body) {
    return { status, headers: { 'Cache-Control': 'no-store' }, json: () => body };
  }
  const http = {
    CookieJar: class {},
    request(method, url, body, options) {
      calls.push(options.tags.name);
      // Either the replica answers or Check needs the shared reserved lane.
      if (calls.length >= fallbackFrom) {
        if (now < availableAt) return reply(503, null);
        availableAt = now + 25;
      }
      if (url.endsWith('/session-challenge')) {
        return reply(200, { nonce: `challenge-${calls.length}`, key_id: 'key', expires_in: 60 });
      }
      assert.equal(method, 'GET');
      assert.equal(body, null);
      if (url.endsWith('/me/totp')) return reply(200, { enabled: true });
      assert.ok(url.endsWith('/browser/account'));
      return reply(accountStatus, account);
    },
  };
  const api = vm.runInNewContext(`${source}\n({ browserSession, identity })`, {
    http, crypto: webcrypto, Uint8Array, Date: { now: () => now },
    encoding: { b64encode: (value) => Buffer.from(value).toString('base64url') },
    sleep: (seconds) => { now += seconds * 1000; },
  });
  const owner = await api.browserSession('https://example.invalid');
  const status = await owner.resource('GET', '/iam/api/me/totp', undefined, 'active-status');
  assert.equal(status.status, 200);
  const response = await owner.account('owner-account-after');
  assert.deepEqual(calls, ['active-status-challenge', 'active-status',
    'owner-account-after-challenge', 'owner-account-after']);
  return { status: response.status, admitted: api.identity(response, account), elapsed: now - 1000 };
}

test('post-activation account read can switch to IAM fallback at the challenge', async () => {
  const result = await afterActivation();
  assert.equal(result.status, 200);
  assert.equal(result.admitted, true);
});

test('consecutive factor and account reads share one bounded admission cadence', async () => {
  const result = await afterActivation({ fallbackFrom: 1 });
  assert.equal(result.status, 200);
  assert.ok(result.elapsed < 1000);
});

test('an actual account refusal or outage still fails without an extra request', async () => {
  for (const accountStatus of [403, 503]) {
    const result = await afterActivation({ accountStatus });
    assert.equal(result.status, accountStatus);
    assert.equal(result.admitted, false);
  }
});
