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
