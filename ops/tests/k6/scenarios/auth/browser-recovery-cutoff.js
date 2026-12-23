// The parent holds the subscriber epoch table and checks the writer/replica
// state and Envoy forwarding independently. All browser proofs stay in memory.
import http from 'k6/http';
import { sleep } from 'k6';
import { browserFixture, browserSession, edgeRefused, header, iamSessionRefused, identity,
  json, record, tokenless } from '../../lib/browser-session.js';
import { scenarioContract } from '../../lib/case-contract.js';
import { observationGauges, observationSummary, recordObservation } from '../../lib/summary.js';

const CASE = 'auth-browser-recovery-cutoff';
const ACCOUNT = '/iam/api/browser/account';
const RENEW = '/iam/api/browser/renew';
const contract = scenarioContract(CASE);
const cutoffGauges = observationGauges('recovery_cutoff', [
  'status', 'confirmation_ms', 'probe_start_ms', 'probe_end_ms', 'valid_proof', 'edge_refused',
]);
const { origin, account } = browserFixture(CASE);
const recovery = (() => {
  try {
    const raw = open(__ENV.K6_BROWSER_RECOVERY_FILE);
    if (raw.length > 1024) throw new Error();
    const value = JSON.parse(raw);
    if (Object.keys(value).sort().join(',') !== 'new_password,run_id,token'
        || value.run_id !== __ENV.K6_RUN_ID
        || !/^[a-zA-Z0-9_-]{16,100}$/.test(value.token)
        || typeof value.new_password !== 'string' || value.new_password.length < 20
        || value.new_password.length > 256 || value.new_password === account.password) throw new Error();
    return value;
  } catch { throw new Error('BROWSER_RECOVERY_FIXTURE_INVALID'); }
})();

export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '48s', gracefulStop: '2s' } },
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

function waitUntil(timestamp) {
  const remaining = timestamp - Date.now();
  if (remaining > 0) sleep(remaining / 1000);
}

export default async function () {
  contract.start();
  const first = await browserSession(origin);
  const second = await browserSession(origin);
  record(contract, 'first-session-before-reset',
    identity(await first.password(account, 'first-session'), account, true), true);
  record(contract, 'second-session-before-reset',
    identity(await second.password(account, 'second-session'), account, true), true);
  record(contract, 'independent-sessions',
    Boolean(first.sessionCookie()) && Boolean(second.sessionCookie())
    && first.sessionCookie() !== second.sessionCookie(), true);
  record(contract, 'first-account-before-reset',
    identity(await first.account('first-account-before-reset'), account), true);
  record(contract, 'second-account-before-reset',
    identity(await second.account('second-account-before-reset'), account), true);

  const renewal = await first.prepare('renew', 'POST', RENEW, 'old-renewal', false, {});
  const cutoff = await first.prepare('account', 'GET', ACCOUNT, 'old-cutoff');
  const postBound = await second.prepare('account', 'GET', ACCOUNT, 'old-post-bound');
  const unavailable = await second.prepare('account', 'GET', ACCOUNT, 'old-unavailable');
  const beforeConfirmation = Date.now();
  const reset = http.post(origin + '/iam/api/auth/password/reset-confirm',
    JSON.stringify({ token: recovery.token, new_password: recovery.new_password }), {
      headers: { 'Content-Type': 'application/json' }, redirects: 0, timeout: '5s',
      responseType: 'text', tags: { name: 'reset-confirmation' },
    });
  const confirmationReceived = Date.now();
  record(contract, 'sessionless-confirmation',
    reset.status === 200 && typeof json(reset)?.message === 'string'
    && tokenless(reset) && header(reset, 'Set-Cookie') === undefined, true);

  record(contract, 'old-renewal-refused',
    Date.now() < renewal.validUntil
    && iamSessionRefused(first.submit(renewal, {}, 'old-renewal')), true);
  // Hashing precedes the writer commit. Allow a pre-commit replica proof
  // its three-second lifetime when the original five-second budget permits.
  // Leave 250 ms for the edge response. Never restart the deadline.
  const proofExpiry = confirmationReceived + 3_000;
  const probeAt = Math.max(beforeConfirmation + 4_000, proofExpiry);
  waitUntil(Math.min(probeAt, beforeConfirmation + 4_750));
  const firstProbe = Date.now();
  const cutoffResponse = first.submit(cutoff, undefined, 'old-cutoff');
  const firstRefusal = Date.now();
  const refused = edgeRefused(cutoffResponse);
  recordObservation(cutoffGauges, {
    status: cutoffResponse.status, confirmation_ms: confirmationReceived - beforeConfirmation,
    probe_start_ms: firstProbe - beforeConfirmation, probe_end_ms: firstRefusal - beforeConfirmation,
    valid_proof: firstRefusal < cutoff.validUntil, edge_refused: refused,
  });
  record(contract, 'cutoff-before-five-seconds',
    firstRefusal <= beforeConfirmation + 5_000 && firstRefusal < cutoff.validUntil
    && refused, true);
  waitUntil(confirmationReceived + 5_000);
  const postBoundStart = Date.now();
  record(contract, 'other-device-refused-after-five-seconds',
    postBoundStart >= confirmationReceived + 5_000 && postBoundStart < postBound.validUntil
    && edgeRefused(second.submit(postBound, undefined, 'old-post-bound')), true);

  waitUntil(confirmationReceived + 12_000);
  const outage = second.submit(unavailable, undefined, 'old-unavailable');
  record(contract, 'unavailable-authority-refuses-without-identity',
    Date.now() < unavailable.validUntil && outage.status === 503
    && json(outage) === null && header(outage, 'Set-Cookie') === undefined
    && !Object.keys(outage.headers).some((name) => name.toLowerCase().startsWith('x-principal-')), true);

  waitUntil(confirmationReceived + 24_000);
  const fresh = await browserSession(origin);
  const signedIn = await fresh.password({ ...account, password: recovery.new_password }, 'fresh-session');
  record(contract, 'new-password-signs-in', identity(signedIn, account, true), true);
  record(contract, 'reset-alone-omits-recommendation', json(signedIn).recommend_totp === undefined, true);
  const freshAccount = await fresh.prepare('account', 'GET', ACCOUNT, 'fresh-account');
  // Apply is still paused: challenge and read use the reserved writer lane.
  // Keep the second call outside that lane's 25 ms minimum admission spacing.
  sleep(0.05);
  record(contract, 'new-session-admits',
    identity(fresh.submit(freshAccount, undefined, 'fresh-account'), account), true);
  contract.finish();
}

export function handleSummary(data) {
  const summary = contract.summary(data);
  const observation = observationSummary(data, cutoffGauges, {}, ['valid_proof', 'edge_refused']);
  if (observation) {
    summary[`${__ENV.K6_SUMMARY_PATH}.cutoff.json`] = JSON.stringify({
      case: CASE, run_id: __ENV.K6_RUN_ID, ...observation,
    });
  }
  return summary;
}
