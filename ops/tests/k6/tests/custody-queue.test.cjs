// Offline ordering and receipt checks. The hosted provider supplies the actual denial.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const vm = require('node:vm');

const source = fs.readFileSync(path.join(__dirname, '../scenarios/auth/organization-custody.js'), 'utf8');
const job = source.slice(source.indexOf('async function queuedVerification('), source.indexOf('export default'));
const editorSource = source.slice(source.indexOf('function editor('), source.indexOf('async function materials('));

test('an invalid custody receipt fails once and projects only its HTTP status', async () => {
  const observations = [];
  const body = { organization: 'org', mode: 'enterprise', generation: 1 };
  const admin = vm.runInNewContext(`${source.slice(source.indexOf('function admin('), source.indexOf('function create('))}\nadmin`, {
    endpoint: () => '/report', json: response => JSON.parse(response.body), tokenless: () => true, noStore: () => true,
    invalidStatus: { add: (...args) => observations.push(args) },
  });
  let calls = 0;
  for (const status of [0, 503, 200]) {
    const client = { resource: async () => {
      calls++;
      return { status, body: JSON.stringify({ ...body, detail: 'private-sentinel' }) };
    } };
    await assert.rejects(admin(client, 'org', 'enterprise')(), /CUSTODY_RECEIPT_INVALID/);
  }
  assert.equal(calls, 3);
  assert.deepEqual(observations, [[0], [503], [200]]);
});

test('only the foreign project permission guard may return an empty 403', async () => {
  const observations = [];
  const editor = vm.runInNewContext(`${editorSource}\neditor`, {
    projectRoot: '/manifesto/api/projects',
    editorGauges: {},
    recordObservation: (_, result) => observations.push({ ...result }),
    noStore: response => response.private,
    json: response => { try { return JSON.parse(response.body); } catch { return null; } },
    tokenless: response => response.body === '{"error":"denied"}',
    expect: (name, value) => assert.ok(value, name),
  });
  const check = (name, response) => editor({ resource: async () => response }, 'project')(name, {}, 403);
  const denied = { status: 403, body: '', private: true };
  await check('foreign-editor-denied', denied);
  await check('second-editor-denied-draft', { ...denied, body: '{"error":"denied"}' });
  await assert.rejects(check('second-editor-denied-draft', denied));
  for (const change of [{ status: 401 }, { private: false }, { body: 'invalid' }, { body: '{"token":"synthetic"}' }]) {
    await assert.rejects(check('foreign-editor-denied', { ...denied, ...change }));
  }
  assert.equal(observations.length, 6);
  assert.deepEqual(observations[1], {
    status: 403, empty: true, no_store: true, tokenless: false, content_free: true,
  });
  assert.deepEqual(observations.at(-1), {
    status: 403, empty: false, no_store: true, tokenless: false, content_free: true,
  });
});

test('both platform modes require their own message, search and processing controls', async () => {
  const checks = [];
  const calls = [];
  const context = {
    title: 'private-sentinel', shared: 'platform', projectRoot: '/manifesto/api/projects',
    fixture: { references: { shared: 'provider' } },
    expect: (name, value) => { assert.ok(value, name); checks.push(name); },
    advance: phase => { assert.equal(phase, 'shared-project'); calls.push(phase); },
    json: response => response.body, tokenless: () => true, noStore: () => true,
    uuid: value => !!value, crypto: { randomUUID: () => 'snapshot' },
    async create(client, org, name) {
      assert.equal(client, first);
      calls.push('create');
      return { status: 201, body: { id: 'shared', owner_id: org, name } };
    },
    admin(client, org) {
      assert.equal(client, first);
      assert.equal(org, 'platform');
      return async (action, data) => {
        calls.push(action || 'report');
        if (!action) return { reference: 'provider', phase: 'ready', dependencies: [{ version: 1, live: 10, historical: 0 }] };
        assert.equal(data.snapshot, 'snapshot');
        return { last_outcome: 'passed', snapshots: [{ id: 'snapshot', records: 10, verified_at: 'now' }] };
      };
    },
  };
  function client(mode) {
    let text;
    let post;
    return { async resource(method, url, data, name) {
      assert.equal(method, 'POST');
      assert.equal(url, `/manifesto/api/projects/${mode}/private-content`);
      assert.ok(name.startsWith(`${mode}-`));
      calls.push(`${mode}:${data.action}`);
      let body = { result: 'saved', reference: { record: `${mode}:${data.action}`, revision: 0 } };
      if (data.action === 'save_draft') text = data.text;
      if (data.action === 'read_draft') body = { result: 'draft', text };
      if (data.action === 'post_message') post = data;
      if (data.action === 'read_message') body = { ...post, result: 'message' };
      if (data.action === 'search') body = { result: 'search', matched: true };
      if (data.action === 'read_summary') body = { result: 'summary', text: 'Blue flowers opened.' };
      return { status: 200, body };
    } };
  }
  const first = client('shared');
  const run = vm.runInNewContext(`${editorSource}\n${source.slice(source.indexOf('function checked('),
    source.indexOf('async function rotation('))}\nplatformControls`, context);
  await run(first, client('dedicated'), 'dedicated');
  const actions = ['save_draft', 'read_draft', 'post_message', 'read_message', 'search',
    'prepare_summary', 'run_summary', 'read_summary'];
  assert.deepEqual(calls, ['create', 'shared-project',
    ...['shared', 'dedicated'].flatMap(mode => actions.map(action => `${mode}:${action}`)),
    'report', 'backup', 'check_backup']);
  const catalog = JSON.parse(fs.readFileSync(path.join(__dirname, '../scenarios/catalog.json'), 'utf8'));
  const entry = catalog.cases.find(item => item.id === 'auth-organization-custody');
  assert.equal(new Set(checks).size, 19);
  for (const name of checks) assert.equal(entry.checks[name], 'functional');
});

async function exercise(denial = {}, restoration = {}) {
  const events = [];
  const snapshot = 'control';
  const ready = { phase: 'ready', reference: 'scoped', snapshots: [{ id: snapshot, verified_at: 'before' }] };
  const context = {
    snapshot,
    advance(phase) { events.push(phase); },
    expect(name, value) { assert.ok(value, name); },
    async external(action, body) {
      events.push(action || 'report');
      if (!action) return ready;
      if (action === 'check_backup') {
        assert.deepEqual(Object.keys(body), ['snapshot']);
        assert.equal(body.snapshot, snapshot);
        assert.equal(events.at(-2), 'refuse-job');
        return { ...ready, phase: 'unavailable', last_outcome: 'provider_refused',
          history: [{ operation: 'check_backup' }], ...denial };
      }
      assert.equal(action, 'restore');
      assert.equal(events.at(-2), 'allow-job');
      return { ...ready, last_outcome: 'passed', history: [{ operation: 'restore' }], ...restoration };
    },
  };
  await vm.runInNewContext(`${job}\nqueuedVerification(external, snapshot)`, context);
  assert.deepEqual(events, ['report', 'refuse-job', 'check_backup', 'allow-job', 'restore']);
}

test('a queued verification only starts after withdrawal and cannot certify a new restore', async () => {
  await exercise();
  for (const bad of [{ phase: 'ready' }, { last_outcome: 'passed' }, { history: [{ operation: 'verify' }] },
    { snapshots: [] }, { snapshots: [{ id: 'control', verified_at: 'after' }] }]) {
    await assert.rejects(exercise(bad), /queued-backup-refused/);
  }
  for (const bad of [{ reference: 'different' }, { phase: 'unavailable' }, { last_outcome: 'provider_refused' }]) {
    await assert.rejects(exercise({}, bad), /queued-recovery-verified/);
  }
});
