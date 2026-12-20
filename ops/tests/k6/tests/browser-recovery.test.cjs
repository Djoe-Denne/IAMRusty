// Offline interpreter probe. The hosted campaign owns the real SQL and TLS witnesses.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const vm = require('node:vm');

const root = path.dirname(__dirname);
const source = ['lib/summary.js', 'scenarios/auth/browser-recovery-cutoff.js']
  .map(file => fs.readFileSync(path.join(root, file), 'utf8')).join('\n')
  .replace(/^import[\s\S]*?;\r?$/gm, '')
  .replace('export default async function ()', 'async function runCase()')
  .replace(/^export /gm, '');

async function exercise({ cutoffStatus = 403, cutoffDelay = 0, confirmationDelay = 1_000,
  outageStatus = 503, unsolicitedNotice = false,
  observations = [] } = {}) {
  const account = { id: 'id', email: 'account@example.invalid', password: 'Old-password' };
  const records = new Map();
  const submissions = [];
  let now = 1_000;
  let resetStarted;
  let resetReceived;
  let sequence = 0;
  const metrics = Object.create(null);
  class OfflineMetric {
    constructor(name) { this.name = name; }
    add(value) { metrics[this.name] = { values: { value } }; }
  }
  function reply(status, body = null) { return { status, body, headers: {} }; }
  const context = {
    __ENV: { K6_RUN_ID: 'run', K6_SUMMARY_PATH: 'summary' },
    Gauge: OfflineMetric, Counter: OfflineMetric, metrics,
    Date: { now: () => now },
    open: () => JSON.stringify({ run_id: 'run', token: 't'.repeat(32), new_password: 'a'.repeat(32) }),
    http: { post: () => {
      resetStarted = now;
      now += confirmationDelay;
      resetReceived = now;
      return reply(200, { message: 'confirmed' });
    } },
    sleep: (seconds) => { now += seconds * 1000; },
    browserFixture: () => ({ origin: 'https://example.invalid', account }),
    browserSession: async () => {
      const owner = ++sequence;
      return {
        password: async () => reply(200, resetReceived && unsolicitedNotice ? { ...account, recommend_totp: true } : account),
        sessionCookie: () => `session-${owner}`,
        account: async () => reply(200, account),
        prepare: async (operation, method, route, name) => ({ owner, name, preparedAt: now, validUntil: now + 60_000 }),
        submit: (proof) => {
          assert.equal(proof.owner, owner);
          assert.ok(!submissions.some((entry) => entry.proof === proof));
          submissions.push({ proof, owner, start: now });
          switch (proof.name) {
            case 'old-renewal': return reply(401);
            case 'old-cutoff': now += cutoffDelay; return reply(cutoffStatus);
            case 'old-post-bound': return reply(403);
            case 'old-unavailable': return reply(outageStatus);
            case 'fresh-account': return reply(200, account);
            default: assert.fail(proof.name);
          }
        },
      };
    },
    scenarioContract: () => ({ start() {}, finish() {}, summary() { return {}; } }),
    record: (_, name, condition, required) => {
      assert.equal(records.has(name), false);
      records.set(name, Boolean(condition));
      if (required && !condition) throw new Error(name);
    },
    edgeRefused: (response) => response.status === 403,
    iamSessionRefused: (response) => response.status === 401,
    header: (response, name) => response.headers[name],
    identity: (response) => response.status === 200 && response.body.id === account.id,
    json: (response) => response.body,
    tokenless: () => true,
  };
  const sandbox = vm.createContext(context);
  try {
    await vm.runInContext(`${source}\nrunCase()`, sandbox);
  } finally {
    const receipt = vm.runInContext('handleSummary({ metrics })["summary.cutoff.json"]', sandbox);
    if (receipt) observations.push(JSON.parse(receipt));
  }
  return { records, submissions, resetStarted, resetReceived };
}

test('cutoff uses unused proofs and measures both bounds on the reset commit', { timeout: 15_000 }, async () => {
  const { records, submissions, resetStarted, resetReceived } = await exercise();
  assert.equal(records.size, 13);
  assert.equal(submissions[0].start, resetReceived);
  assert.equal(submissions[1].start, resetStarted + 4_000);
  assert.equal(submissions[2].start, resetReceived + 5_000);
  assert.notEqual(submissions[1].owner, submissions[2].owner);
  const fresh = submissions.find(({ proof }) => proof.name === 'fresh-account');
  assert.ok(fresh, 'the new session must submit a prepared account proof');
  assert.ok(fresh.start - fresh.proof.preparedAt >= 25);
  await assert.rejects(exercise({ cutoffStatus: 200 }), /cutoff-before-five-seconds/);
  await assert.rejects(exercise({ cutoffDelay: 1_001 }), /cutoff-before-five-seconds/);
  await assert.rejects(exercise({ outageStatus: 403 }), /unavailable-authority-refuses-without-identity/);
  await assert.rejects(exercise({ unsolicitedNotice: true }), /reset-alone-omits-recommendation/);
});

test('slow hashing leaves the original five-second refusal deadline intact', async () => {
  const slow = { confirmationDelay: 1_655 };
  const { submissions, resetStarted, resetReceived } = await exercise(slow);
  assert.equal(submissions[0].start, resetReceived);
  assert.equal(submissions[1].start, resetReceived + 3_000);
  assert.equal(submissions[1].start - resetStarted, 4_655);
  assert.equal(submissions[2].start, resetReceived + 5_000);
  await assert.rejects(exercise({ ...slow, cutoffStatus: 200 }), /cutoff-before-five-seconds/);
  await exercise({ ...slow, cutoffDelay: 345 });
  await assert.rejects(exercise({ ...slow, cutoffDelay: 346 }), /cutoff-before-five-seconds/);
  const capped = await exercise({ confirmationDelay: 2_500 });
  assert.equal(capped.submissions[1].start - capped.resetStarted, 4_750);
  await assert.rejects(exercise({ confirmationDelay: 2_500, cutoffDelay: 251 }), /cutoff-before-five-seconds/);
  await assert.rejects(exercise({ confirmationDelay: 5_001 }), /cutoff-before-five-seconds/);
});

test('cutoff reports distinguish a slow denial from an admission without exposing account data', async () => {
  const observations = [];
  await assert.rejects(exercise({ observations, cutoffStatus: 200 }), /cutoff-before-five-seconds/);
  await assert.rejects(exercise({ observations, cutoffDelay: 1001 }), /cutoff-before-five-seconds/);
  const common = { case: 'auth-browser-recovery-cutoff', run_id: 'run', confirmation_ms: 1000,
    probe_start_ms: 4000, valid_proof: true };
  assert.deepEqual(observations, [
    { ...common, probe_end_ms: 4000, status: 200, edge_refused: false },
    { ...common, probe_end_ms: 5001, status: 403, edge_refused: true },
  ]);
});
