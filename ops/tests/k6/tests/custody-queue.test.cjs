// Offline ordering and receipt checks. The hosted provider supplies the actual denial.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const vm = require('node:vm');

const source = fs.readFileSync(path.join(__dirname, '../scenarios/auth/organization-custody.js'), 'utf8');
const job = source.slice(source.indexOf('async function queuedVerification('), source.indexOf('export default'));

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
