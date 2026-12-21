// The hosted campaign proves actual Chromium completion. Here we exercise the
// cleanup order even when page acquisition, an assertion, or page close fails.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const vm = require('node:vm');

const source = fs.readFileSync(path.join(__dirname, '../lib/work-ad.js'), 'utf8');
const wrapper = source.slice(source.indexOf('async function inBrowser('), source.indexOf('async function configure('));

test('AD browser work releases page observers before the context on every exit', async () => {
  for (const fail of ['create', 'scenario', 'close', 'none']) {
    const events = [];
    function visit(name) {
      events.push(name);
      if (fail === name) throw new Error(name);
    }
    const page = { close: async () => visit('close') };
    const context = {
      newPage: async () => { visit('create'); return page; },
      close: async () => visit('dispose'),
    };
    const browser = { newContext: async () => context };
    const inBrowser = vm.runInNewContext(`${wrapper}\ninBrowser`, { browser });
    const attempt = inBrowser(async (tab, lease) => {
      assert.equal(tab, page);
      assert.equal(lease, context);
      visit('scenario');
      return 'finished';
    });
    if (fail === 'none') assert.equal(await attempt, 'finished');
    else await assert.rejects(attempt, { message: fail });
    assert.deepEqual(events, fail === 'create' ? ['create', 'dispose'] : ['create', 'scenario', 'close', 'dispose']);
  }
});

test('only clean Kerberos readiness challenges can wait for Chromium initialization', async () => {
  const provider = { issuer: 'https://work.example.invalid/dex' };
  const readyUrl = 'https://work.example.invalid/kerberos-ready';
  const prepare = source.slice(source.indexOf('async function domainReady('), source.indexOf('async function withoutTicket('));
  for (const [responses, success] of [
    [[401, 401, 401, 200], true],
    [[401, 401, 401, 401], false],
    [[401, 200], true],
    [[200, 200], true],
    [[403], false],
    [[{ status: 401, cookie: true }], false],
    [[{ status: 200, marker: false }], false],
    [[401, { status: 401, cookie: true }], false],
    [[401, { status: 200, redirected: true }], false],
    [[401, { status: 200, marker: false }], false],
    [[401, 503], false],
  ]) {
    let opened = 0, closed = 0, observed = 0;
    const calls = [];
    const browser = { async newContext() {
      assert.equal(closed, opened);
      const sample = responses[opened++];
      assert.notEqual(sample, undefined, 'unexpected extra probe');
      const { status, cookie, redirected, marker = true } = typeof sample === 'number' ? { status: sample } : sample;
      return {
        cookies: async () => cookie ? [{}] : [],
        close: async () => { closed++; },
        newPage: async () => ({
          goto: async (url, opts) => {
            calls.push(url);
            assert.equal(opts.timeout, 5000);
            return { status: () => status };
          },
          url: () => redirected ? provider.issuer : readyUrl,
          evaluate: async () => status === 200 && marker,
          close: async () => {},
        }),
      };
    } };
    const run = vm.runInNewContext(`${wrapper}\n${prepare}\ndomainReady`, {
      browser, setTimeout: resolve => resolve(),
    });
    const attempt = run(provider, {
      observeDomain: () => { observed++; },
      expect: (name, value) => {
        assert.equal(name, 'kerberos-domain-ready');
        if (!value) throw new Error('readiness refused');
      },
    });
    if (success) await attempt;
    else await assert.rejects(attempt, /readiness refused/);
    assert.deepEqual(calls, responses.map(() => readyUrl));
    assert.equal(observed, 1);
    assert.equal(closed, responses.length);
  }
});

test('password fallback ends with a retained cookie and a refused account challenge', async () => {
  const fallback = source.slice(source.indexOf('async function withoutTicket('), source.indexOf('async function rejected('));
  const oauth = fs.readFileSync(path.join(__dirname, '../lib/browser-oauth.js'), 'utf8');
  const logout = oauth.slice(oauth.indexOf('async function confirmedBrowserLogout('), oauth.indexOf('export function authorization('));
  const origin = 'https://work.example.invalid';
  const cookie = { name: '__Host-oodhive_session', httpOnly: true, secure: true, path: '/' };
  for (const [retained, challenge, accepted] of [[true, 403, true], [false, 403, false], [true, 200, false]]) {
    let active = false;
    let probes = 0;
    const page = { goto: async () => {}, evaluate: (fn, arg) => fn(arg) };
    const context = { cookies: async () => active && retained ? [cookie] : [] };
    const run = vm.runInNewContext(`${logout}\n${fallback}\nwithoutTicket`, {
      inBrowser: callback => callback(page, context), location: { origin },
      fetch: async (target, options) => {
        assert.equal(target, '/iam/api/browser/session-challenge');
        assert.equal(JSON.parse(options.body).operation, 'account');
        probes++;
        return new Response('', { status: challenge, headers: { 'cache-control': 'no-store' } });
      },
    });
    const ok = async () => true;
    const h = {
      origin, press: ok, until: ok, passwordPage: ok, ready: ok, account: ok,
      signedOut: async ctx => !(await ctx.cookies()).length,
      submitFactor: async () => { active = true; },
      bound: async (_, method) => method === 'POST' ? { status: 204, private: true } : { status: 403 },
      expect: (name, value) => assert.ok(value, name),
    };
    const attempt = run({}, h, 'entry', {}, 'factor');
    if (accepted) await attempt;
    else await assert.rejects(attempt, /kerberos-fallback-end/);
    assert.equal(probes, Number(retained));
  }
});
