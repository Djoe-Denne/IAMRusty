import { sleep } from 'k6';
import { hmac } from 'k6/crypto';
import { Gauge } from 'k6/metrics';
import { scenarioContract } from '../../lib/case-contract.js';
import {
  browserFixture, browserSession, edgeRefused, header, identity, json, logoutConfirmed,
  noStore, record, tokenless,
} from '../../lib/browser-session.js';

const CASE = 'auth-browser-totp';
const contract = scenarioContract(CASE);
const { origin, account } = browserFixture(CASE);
const statusPath = '/iam/api/me/totp';
const enrollmentPath = `${statusPath}/enrollment`;
const activationAccountStatus = new Gauge('totp_activation_account_status');
const logoutStatus = new Gauge('totp_logout_status');
const logoutMetadata = new Gauge('totp_logout_metadata');
const logoutDuration = new Gauge('totp_logout_duration');

export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '240s', gracefulStop: '2s' } },
  maxRedirects: 0,
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

function status(response, enabled) {
  const body = json(response);
  return response.status === 200 && body?.enabled === enabled
    && body.enrollment_available === !enabled && tokenless(response) && noStore(response)
    && Object.keys(body).sort().join(',') === 'enabled,enrollment_available';
}

function provisioning(response) {
  const body = json(response);
  if (response.status !== 201 || !noStore(response) || !tokenless(response)
      || !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(body?.enrollment_id)
      || typeof body.otpauth_uri !== 'string'
      || !body.otpauth_uri.startsWith('otpauth://totp/')) return null;
  const query = body.otpauth_uri.split('?');
  if (query.length !== 2) return null;
  const fields = {};
  for (const pair of query[1].split('&')) {
    const parts = pair.split('=');
    if (parts.length !== 2 || Object.prototype.hasOwnProperty.call(fields, parts[0])) return null;
    fields[parts[0]] = decodeURIComponent(parts[1]);
  }
  if (!/^[A-Z2-7]{32}$/.test(fields.secret)
      || (fields.algorithm !== undefined && fields.algorithm.toUpperCase() !== 'SHA1')
      || (fields.digits !== undefined && fields.digits !== '6')
      || (fields.period !== undefined && fields.period !== '30')) return null;
  return { id: body.enrollment_id, secret: fields.secret };
}

// RFC 6238, the fixed SHA-1/6-digit/30-second provisioning profile. Secrets
// and codes remain in VU memory only; never in checks, names or summaries.
function codeAt(secret, step) {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
  const key = new Uint8Array(20);
  let accumulator = 0;
  let bits = 0;
  let index = 0;
  for (const character of secret) {
    accumulator = (accumulator << 5) | alphabet.indexOf(character);
    bits += 5;
    if (bits >= 8) { bits -= 8; key[index++] = (accumulator >>> bits) & 255; }
  }
  const counter = new Uint8Array(8);
  for (let i = 7; i >= 0; i--) { counter[i] = step % 256; step = Math.floor(step / 256); }
  const digest = new Uint8Array(hmac('sha1', key.buffer, counter.buffer, 'binary'));
  const offset = digest[19] & 15;
  const binary = ((digest[offset] & 127) * 16777216) + (digest[offset + 1] << 16)
    + (digest[offset + 2] << 8) + digest[offset + 3];
  return String(binary % 1000000).padStart(6, '0');
}

function rejectedConfirmation(response, expected, code) {
  return response.status === expected && json(response)?.error?.error_code === code && tokenless(response)
    && header(response, 'Set-Cookie') === undefined;
}

function backup(response) {
  const body = json(response);
  return response.status === 200 && noStore(response) && tokenless(response)
    && header(response, 'Set-Cookie') === undefined && Object.keys(body).join(',') === 'recovery_code'
    && /^[A-Za-z0-9_-]{43}$/.test(body.recovery_code) ? body.recovery_code : null;
}

async function replaceApp(current, earlier, owner, requestId, previousCode) {
  const setup = provisioning(await current.authenticator(
    { action: 'begin', request_id: requestId }, 'prepare-replacement'));
  record(contract, 'replacement-prepared-after-sign-in', Boolean(setup), true);
  record(contract, 'owner-session-cleanup', logoutConfirmed(await owner.logout('owner-cleanup')), true);
  const result = await current.authenticator({
    action: 'confirm', enrollment_id: setup.id, code: codeAt(setup.secret, Math.floor(Date.now() / 30000)),
  }, 'confirm-replacement');
  const next = backup(result);
  record(contract, 'replacement-confirmed', Boolean(next) && next !== previousCode, true);
  record(contract, 'reauthenticated-session-retained',
    identity(await current.account('retained-account'), account), true);
  record(contract, 'other-session-ended', edgeRefused(earlier.accountChallenge('earlier-closed')), true);
  return { backup: next, app: setup };
}

async function recoverApp(current, replacement) {
  const recoveryCode = replacement.backup;
  const pending = await browserSession(origin);
  const password = await pending.password(account, 'recovery-sign-in');
  record(contract, 'replacement-remains-protected', password.status === 202
    && json(password)?.state === 'mfa_required' && !pending.sessionCookie(), true);
  const setup = provisioning(await pending.recovery(
    { action: 'recover', recovery_code: recoveryCode }, 'prepare-lost-app'));
  record(contract, 'recovery-prepared-without-session', Boolean(setup) && !pending.sessionCookie(), true);
  const step = Math.floor(Date.now() / 30000);
  const result = await pending.recovery({
    action: 'confirm', enrollment_id: setup.id, code: codeAt(setup.secret, step),
  }, 'confirm-lost-app');
  const next = backup(result);
  record(contract, 'recovery-rotates-backup', Boolean(next) && next !== recoveryCode, true);
  record(contract, 'recovery-sessionless', !pending.sessionCookie()
    && edgeRefused(pending.accountChallenge('no-implicit-sign-in')), true);
  record(contract, 'recovery-ends-previous-session',
    edgeRefused(current.accountChallenge('previous-closed')), true);
  const browser = await browserSession(origin);
  const first = await browser.password(account, 'normal-sign-in');
  record(contract, 'recovered-account-requires-new-app', first.status === 202
    && json(first)?.state === 'mfa_required' && !browser.sessionCookie(), true);
  // Confirmation consumed this app step. Wait for the next real one.
  const pause = ((step + 1) * 30000 + 1000 - Date.now()) / 1000;
  if (pause > 0) sleep(pause);
  let fresh = Math.floor(Date.now() / 30000);
  if (codeAt(replacement.app.secret, fresh) === codeAt(setup.secret, fresh)) {
    sleep(((fresh + 1) * 30000 + 1000 - Date.now()) / 1000);
    fresh = Math.floor(Date.now() / 30000);
  }
  const old = codeAt(replacement.app.secret, fresh);
  const currentCode = codeAt(setup.secret, fresh);
  const retired = await browser.mfa(old, 'retired-app');
  record(contract, 'retired-app-refused', old !== currentCode && retired.status === 400
    && json(retired)?.error?.code === 'invalid_code' && !browser.sessionCookie(), true);
  const accepted = await browser.mfa(currentCode, 'new-app');
  record(contract, 'new-app-sign-in', identity(accepted, account, true) && Boolean(browser.sessionCookie()), true);
  record(contract, 'protected-sign-in-omits-recommendation', json(accepted).recommend_totp === undefined, true);
  record(contract, 'recovered-account-read', identity(await browser.account('recovered-account'), account), true);
  return browser;
}

export default async function () {
  contract.start();
  const owner = await browserSession(origin);
  record(contract, 'password-only-session', identity(await owner.password(account, 'owner-password'),
    account, true) && Boolean(owner.sessionCookie()), true);
  record(contract, 'owner-account-before', identity(await owner.account('owner-account-before'), account), true);
  const earlier = await browserSession(origin);
  record(contract, 'independent-earlier-session',
    identity(await earlier.password(account, 'earlier-session'), account, true)
      && Boolean(earlier.sessionCookie()) && earlier.sessionCookie() !== owner.sessionCookie(), true);
  record(contract, 'factor-initially-off',
    status(await owner.resource('GET', statusPath, undefined, 'initial-status'), false), true);

  const cancelled = provisioning(await owner.resource('POST', enrollmentPath, {}, 'first-enrollment'));
  record(contract, 'first-enrollment-created', Boolean(cancelled), true);
  const step = Math.floor(Date.now() / 30000);
  // Exclude BOTH accepted windows, rather than hoping 000000 is incorrect.
  const accepted = [step - 1, step, step + 1].map((value) => codeAt(cancelled.secret, value));
  const wrong = ['000000', '000001', '000002', '000003'].find((candidate) => !accepted.includes(candidate));
  record(contract, 'invalid-confirmation-refused', rejectedConfirmation(await owner.resource('POST',
    `${enrollmentPath}/confirm`, { enrollment_id: cancelled.id,
       current_password: account.password, code: wrong }, 'invalid-confirmation'), 401, 'invalid_credentials'), true);
  record(contract, 'invalid-confirmation-still-off',
    status(await owner.resource('GET', statusPath, undefined, 'invalid-status'), false), true);
  const cancel = await owner.resource('DELETE', `${enrollmentPath}/${cancelled.id}`, undefined, 'cancel-enrollment');
  record(contract, 'enrollment-cancelled', cancel.status === 204, true);
  record(contract, 'cancelled-confirmation-refused', rejectedConfirmation(await owner.resource('POST',
    `${enrollmentPath}/confirm`, { enrollment_id: cancelled.id, current_password: account.password,
       code: codeAt(cancelled.secret, Math.floor(Date.now() / 30000)) }, 'cancelled-confirmation'), 404,
  'enrollment_not_found'), true);
  record(contract, 'cancelled-factor-still-off',
    status(await owner.resource('GET', statusPath, undefined, 'cancelled-status'), false), true);

  const active = provisioning(await owner.resource('POST', enrollmentPath, {}, 'fresh-enrollment'));
  record(contract, 'fresh-enrollment-created', Boolean(active) && active.id !== cancelled.id, true);
  const activationStep = Math.floor(Date.now() / 30000);
  const activationCode = codeAt(active.secret, activationStep);
  const confirm = await owner.resource('POST', `${enrollmentPath}/confirm`, {
    enrollment_id: active.id, current_password: account.password, code: activationCode,
  }, 'valid-confirmation');
  const initialBackup = backup(confirm);
  record(contract, 'factor-activated', Boolean(initialBackup), true);
  record(contract, 'factor-status-on',
    status(await owner.resource('GET', statusPath, undefined, 'active-status'), true), true);
  const afterActivation = await owner.account('owner-account-after');
  activationAccountStatus.add(afterActivation.status);
  record(contract, 'existing-session-survives-activation', identity(afterActivation, account), true);
  const requested = await owner.authenticator({ action: 'request' }, 'request-replacement');
  const requestId = json(requested)?.request_id;
  record(contract, 'replacement-requested', requested.status === 201 && noStore(requested)
    && typeof requestId === 'string' && !json(requested)?.otpauth_uri, true);

  const fresh = await browserSession(origin);
  const password = await fresh.password(account, 'factor-password');
  const pending = json(password);
  record(contract, 'fresh-password-requires-mfa', password.status === 202
    && pending?.state === 'mfa_required' && pending.method === 'totp'
    && Object.keys(pending).sort().join(',') === 'method,state'
    && tokenless(password) && noStore(password) && !fresh.sessionCookie(), true);
  const pendingChallenge = fresh.accountChallenge('pending-account-challenge');
  record(contract, 'pending-account-challenge-refused',
    edgeRefused(pendingChallenge) && noStore(pendingChallenge), true);
  record(contract, 'pending-account-read-refused',
    edgeRefused(fresh.accountWithoutProof('pending-account-read')), true);
  // Keep the rejected activation code inside the accepted current/previous
  // window; otherwise expiry, rather than one-time consumption, could explain it.
  record(contract, 'activation-replay-within-window',
    Date.now() + 10000 < (activationStep + 2) * 30000, true);
  const replay = await fresh.mfa(activationCode, 'activation-code-replay');
  record(contract, 'activation-code-cannot-finalize', replay.status === 400
    && json(replay)?.error?.code === 'invalid_code' && tokenless(replay) && noStore(replay)
    && !fresh.sessionCookie(), true);
  const rejectedChallenge = fresh.accountChallenge('rejected-mfa-account-challenge');
  record(contract, 'rejected-mfa-still-cannot-admit',
    edgeRefused(rejectedChallenge) && noStore(rejectedChallenge), true);

  // Activation consumes its step. Wait for the NEXT real app code, not an
  // invented future code. This is a protocol clock boundary, not a retry loop.
  const wait = Math.max(0, ((activationStep + 1) * 30000 + 1000 - Date.now()) / 1000);
  if (wait > 0) sleep(wait);
  let freshStep = Math.floor(Date.now() / 30000);
  // Adjacent steps can display identical digits. One bounded extra clock
  // boundary avoids treating those digits as a discriminating fresh control.
  if (codeAt(active.secret, freshStep) === activationCode) {
    sleep(((freshStep + 1) * 30000 + 1000 - Date.now()) / 1000);
    freshStep = Math.floor(Date.now() / 30000);
  }
  record(contract, 'fresh-app-step',
    freshStep > activationStep && codeAt(active.secret, freshStep) !== activationCode, true);
  record(contract, 'fresh-code-finalizes',
    identity(await fresh.mfa(codeAt(active.secret, freshStep), 'fresh-factor'), account, true)
      && Boolean(fresh.sessionCookie()), true);
  record(contract, 'factor-session-admits-account',
    identity(await fresh.account('factor-account'), account));
  const replacement = await replaceApp(fresh, earlier, owner, requestId, initialBackup);
  const recovered = await recoverApp(fresh, replacement);
  const factorLogout = await recovered.logout('factor-cleanup');
  logoutStatus.add(factorLogout.status);
  logoutMetadata.add(Number(noStore(factorLogout)) + 2 * Number(header(factorLogout, 'Set-Cookie') !== undefined));
  logoutDuration.add(Math.round(factorLogout.timings.duration));
  record(contract, 'factor-session-cleanup', logoutConfirmed(factorLogout));
  contract.finish();
}

export function handleSummary(data) {
  const summary = contract.summary(data);
  const accountStatus = data.metrics.totp_activation_account_status?.values?.value;
  if (Number.isInteger(accountStatus)) {
    summary[__ENV.K6_SUMMARY_PATH + '.activation-account.json'] = JSON.stringify({
      case: CASE, run_id: __ENV.K6_RUN_ID, status: accountStatus,
    });
  }
  const status = data.metrics.totp_logout_status?.values?.value;
  const metadata = data.metrics.totp_logout_metadata?.values?.value;
  const durationMs = data.metrics.totp_logout_duration?.values?.value;
  if (![status, metadata, durationMs].every(Number.isInteger)) return summary;
  return {
    ...summary,
    [__ENV.K6_SUMMARY_PATH + '.factor-logout.json']: JSON.stringify({
      case: CASE, run_id: __ENV.K6_RUN_ID, status, duration_ms: durationMs,
      no_store: (metadata & 1) !== 0, sets_cookie: (metadata & 2) !== 0,
    }),
  };
}
