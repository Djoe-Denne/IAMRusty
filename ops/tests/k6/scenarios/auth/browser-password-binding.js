import http from 'k6/http';
import { scenarioContract } from '../../lib/case-contract.js';
import {
  browserFixture, browserSession, edgeRefused, header, iamSessionRefused, identity,
  json, logoutConfirmed, noStore, record, tokenless,
} from '../../lib/browser-session.js';

const CASE = 'auth-browser-password-binding';
const contract = scenarioContract(CASE);
const { origin, account, phases } = browserFixture(CASE);

export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '90s', gracefulStop: '2s' } },
  maxRedirects: 0,
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

function genericRefusal(response) {
  const body = json(response);
  return response.status === 401 && noStore(response) && tokenless(response)
    && Object.keys(body).length === 1 && Object.keys(body.error || {}).length === 2
    && body.error.code === 'invalid_credentials'
    && body.error.message === 'The email address or password is incorrect.';
}

async function assertInvalidCredentials() {
  const unknown = await browserSession(origin);
  const wrong = await browserSession(origin);
  const first = await unknown.password({ ...account, email: `unknown-${account.email}` }, 'unknown-email');
  const second = await wrong.password({ ...account, password: `${account.password}-wrong` }, 'wrong-password');
  record(contract, 'same-invalid-credential-response',
    genericRefusal(first) && genericRefusal(second) && first.body === second.body);
  record(contract, 'unknown-email-no-session', !unknown.sessionCookie()
    && edgeRefused(unknown.accountWithoutProof('unknown-account')));
  record(contract, 'wrong-password-no-session', !wrong.sessionCookie()
    && edgeRefused(wrong.accountWithoutProof('wrong-account')));
}

function renewed(response) {
  return response.status === 204 && noStore(response) && header(response, 'Set-Cookie') === undefined;
}

function operator(index, name) {
  const result = http.post(`http://127.0.0.1:${phases.port}/phase`, phases.tickets[index], {
    jar: new http.CookieJar(), redirects: 0, timeout: '15s', responseType: 'none',
    headers: { 'Content-Type': 'application/octet-stream' }, tags: { name: 'verifier-operator' },
  });
  record(contract, name, result.status === 204, true);
}

async function invalidInputRefused(password, label) {
  const known = await browserSession(origin);
  const absent = await browserSession(origin);
  const first = await known.password({ ...account, password }, `${label}-known`);
  const second = await absent.password({ ...account, email: `unknown-${account.email}`, password }, `${label}-unknown`);
  return genericRefusal(first) && genericRefusal(second) && first.body === second.body
    && !known.sessionCookie() && !absent.sessionCookie();
}

async function assertVerifierOutage(owner) {
  operator(0, 'verifier-restricted');
  const independent = await browserSession(origin);
  const denied = await independent.password(account, 'provider-refusal');
  record(contract, 'verifier-outage-no-session', denied.status === 503
    && json(denied)?.error?.code === 'authentication_unavailable'
    && tokenless(denied) && noStore(denied) && !independent.sessionCookie(), true);
  // The writer witness at restoration also requires zero mismatch debits.
  record(contract, 'empty-password-uniform-refusal', await invalidInputRefused('', 'empty'), true);
  record(contract, 'oversized-password-uniform-refusal',
    await invalidInputRefused('é'.repeat(2048) + 'x', 'oversized'), true);
  record(contract, 'existing-session-independent',
    identity(await owner.account('read-during-outage'), account), true);
  operator(1, 'verifier-restored');
}

async function changePassword(owner) {
  const path = '/iam/api/auth/password/reset-authenticated';
  const originalSession = owner.sessionCookie();
  const next = `${account.password}-Updated2!`;
  const change = (current, name) => owner.resource('POST', path,
    { current_password: current, new_password: next }, name);

  const rejected = await change(`${account.password}-mistyped`, 'change-incorrect-current');
  record(contract, 'incorrect-current-password-rejected',
    rejected.status === 400 && json(rejected)?.error?.error_code === 'incorrect_current_password'
    && tokenless(rejected) && header(rejected, 'Set-Cookie') === undefined, true);

  // The original password must still work on the same account after the refusal.
  const changed = await change(account.password, 'change-password');
  record(contract, 'password-change-confirmed',
    changed.status === 200 && json(changed)?.message === 'Password has been successfully changed'
    && tokenless(changed) && header(changed, 'Set-Cookie') === undefined, true);
  const read = await owner.account('account-after-change');
  record(contract, 'password-change-keeps-session',
    owner.sessionCookie() === originalSession && identity(read, account), true);
  return next;
}

export default async function () {
  contract.start();
  const owner = await browserSession(origin);
  record(contract, 'owner-password-session', identity(await owner.password(account, 'password'), account, true)
    && Boolean(owner.sessionCookie()), true);
  record(contract, 'owner-read-before', identity(await owner.account('owner-before'), account), true);
  record(contract, 'owner-renew-before', renewed(await owner.renew('owner-renew-before')), true);

  const unbound = await browserSession(origin, owner.sessionCookie());
  record(contract, 'independent-jar-has-session-cookie', unbound.sessionCookie() === owner.sessionCookie(), true);
  record(contract, 'cookie-alone-cannot-read', edgeRefused(unbound.accountWithoutProof('unbound-read')));
  record(contract, 'cookie-alone-cannot-renew', iamSessionRefused(unbound.renewWithoutProof('unbound-renew')));
  record(contract, 'unrelated-key-cannot-read', edgeRefused(await unbound.account('wrong-key-read')));
  record(contract, 'unrelated-key-cannot-renew', iamSessionRefused(await unbound.renew('wrong-key-renew')));

  record(contract, 'owner-reads-after', identity(await owner.account('owner-after'), account));
  record(contract, 'owner-renews-after', renewed(await owner.renew('owner-renew-after')));
  await assertVerifierOutage(owner);
  await assertInvalidCredentials();
  const password = await changePassword(owner);
  record(contract, 'owner-session-cleanup', logoutConfirmed(await owner.logout('owner-cleanup')), true);

  const fresh = await browserSession(origin);
  const signedIn = await fresh.password({ ...account, password }, 'changed-password');
  record(contract, 'changed-password-signs-in', identity(signedIn, account, true), true);
  record(contract, 'one-mistake-omits-recommendation', json(signedIn).recommend_totp === undefined, true);
  record(contract, 'changed-session-cleanup', logoutConfirmed(await fresh.logout('changed-cleanup')));
  contract.finish();
}

export function handleSummary(data) { return contract.summary(data); }
