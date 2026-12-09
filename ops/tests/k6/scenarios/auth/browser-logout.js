import { scenarioContract } from '../../lib/case-contract.js';
import {
  browserFixture, browserSession, edgeRefused, header, iamSessionRefused, identity,
  logoutConfirmed, noStore, record,
} from '../../lib/browser-session.js';

const CASE = 'auth-browser-logout';
const contract = scenarioContract(CASE);
const { origin, account } = browserFixture(CASE);

export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '150s', gracefulStop: '2s' } },
  maxRedirects: 0,
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

export default async function () {
  contract.start();
  // Both independently generated keys and jars authenticate the SAME account.
  const ended = await browserSession(origin);
  const independent = await browserSession(origin);
  record(contract, 'ended-password-session', identity(await ended.password(account, 'ended-password'),
    account, true) && Boolean(ended.sessionCookie()), true);
  record(contract, 'independent-password-session',
    identity(await independent.password(account, 'independent-password'), account, true)
      && Boolean(independent.sessionCookie())
      && independent.sessionCookie() !== ended.sessionCookie(), true);
  record(contract, 'ended-account-before', identity(await ended.account('ended-account-before'), account), true);
  record(contract, 'independent-account-before',
    identity(await independent.account('independent-account-before'), account), true);
  const endedRenew = await ended.renew('ended-renew-before');
  record(contract, 'ended-renew-before', endedRenew.status === 204 && noStore(endedRenew), true);
  const otherRenew = await independent.renew('independent-renew-before');
  record(contract, 'independent-renew-before', otherRenew.status === 204 && noStore(otherRenew), true);

  // UNUSED proofs obtained while live: refusal after logout cannot be attributed
  // to a replay or inability to obtain a post-termination challenge.
  const oldAccount = await ended.prepare('account', 'GET', '/iam/api/browser/account', 'old-account');
  const oldRenew = await ended.prepare('renew', 'POST', '/iam/api/browser/renew', 'old-renew');
  const cookie = ended.sessionCookie();
  const logout = await ended.logout('ended-logout');
  record(contract, 'logout-confirmed', logout.status === 204 && noStore(logout), true);
  record(contract, 'logout-no-set-cookie', header(logout, 'Set-Cookie') === undefined
    && ended.sessionCookie() === cookie, true);
  record(contract, 'old-proofs-still-fresh',
    Date.now() + 10000 < Math.min(oldAccount.validUntil, oldRenew.validUntil), true);
  record(contract, 'ended-account-refused', edgeRefused(ended.submit(oldAccount, undefined, 'ended-account-after')));
  record(contract, 'ended-renew-refused',
    iamSessionRefused(ended.submit(oldRenew, {}, 'ended-renew-after')));
  record(contract, 'independent-account-after',
    identity(await independent.account('independent-account-after'), account));
  const survivingRenew = await independent.renew('independent-renew-after');
  record(contract, 'independent-renew-after', survivingRenew.status === 204 && noStore(survivingRenew));
  record(contract, 'independent-session-cleanup',
    logoutConfirmed(await independent.logout('independent-cleanup')));
  // No public account-deletion API exists; the admitted disposable campaign's
  // hard cleanup still owns the account and all partial-failure effects.
  contract.finish();
}

export function handleSummary(data) { return contract.summary(data); }
