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
