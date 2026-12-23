import { scenarioContract } from '../../lib/case-contract.js';
import {
  browserFixture, browserSession, edgeRefused, header, iamSessionRefused, identity, json,
  logoutConfirmed, noStore, record, tokenless,
} from '../../lib/browser-session.js';

const CASE = 'auth-browser-logout';
const contract = scenarioContract(CASE);
const { origin, account } = browserFixture(CASE);

function resources(name) {
  return [
    {
      service: 'hive', method: 'POST', path: '/hive/api/organizations',
      body: { name, slug: name, protection: { mode: 'shared', intent: crypto.randomUUID() } }, status: 200,
      belongsToAccount: (body) => body?.slug === name && body.owner_user_id === account.id,
    },
    {
      service: 'telegraph', method: 'GET', path: '/telegraph/api/notifications',
      status: 200, belongsToAccount: (body) => body?.user_id === account.id
        && Array.isArray(body.notifications),
    },
    {
      service: 'manifesto', method: 'POST', path: '/manifesto/api/projects',
      body: { name, owner_type: 'personal', visibility: 'private' }, status: 201,
      belongsToAccount: (body) => body?.name === name && body.owner_id === account.id
        && body.created_by === account.id && body.visibility === 'private',
    },
  ];
}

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

  const fixtureName = `k6-browser-${__ENV.K6_RUN_ID}`;
  for (const resource of resources(`${fixtureName}-live`)) {
    const { service, method, path, body, status, belongsToAccount } = resource;
    const response = await ended.resource(method, path, body, `${service}-before-logout`);
    record(contract, `${service}-before-logout`,
      response.status === status && belongsToAccount(json(response)) && tokenless(response)
        && header(response, 'Set-Cookie') === undefined
        && !Object.keys(response.headers).some((name) => name.toLowerCase().startsWith('x-principal-')),
      true);
  }

  // UNUSED proofs obtained while live: refusal after logout cannot be attributed
  // to a replay or inability to obtain a post-termination challenge.
  const oldAccount = await ended.prepare('account', 'GET', '/iam/api/browser/account', 'old-account');
  const oldRenew = await ended.prepare('renew', 'POST', '/iam/api/browser/renew', 'old-renew', false, {});
  const oldResources = [];
  for (const resource of resources(`${fixtureName}-ended`)) {
    const proof = await ended.prepare('request', resource.method, resource.path, `${resource.service}-old`, false, resource.body);
    oldResources.push({ service: resource.service, body: resource.body, proof });
  }
  const cookie = ended.sessionCookie();
  const logout = await ended.logout('ended-logout');
  record(contract, 'logout-confirmed', logout.status === 204 && noStore(logout), true);
  record(contract, 'logout-no-set-cookie', header(logout, 'Set-Cookie') === undefined
    && ended.sessionCookie() === cookie, true);
  record(contract, 'old-proofs-still-fresh',
    Date.now() + 10000 < Math.min(oldAccount.validUntil, oldRenew.validUntil,
      ...oldResources.map(({ proof }) => proof.validUntil)), true);
  const accountAfterLogout = ended.submit(oldAccount, undefined, 'ended-account-after');
  record(contract, 'ended-account-refused',
    Date.now() < oldAccount.validUntil && edgeRefused(accountAfterLogout));
  for (const { service, body, proof } of oldResources) {
    const response = ended.submit(proof, body, `${service}-after-logout`);
    record(contract, `${service}-after-logout`, Date.now() < proof.validUntil && edgeRefused(response));
  }
  const renewAfterLogout = ended.submit(oldRenew, {}, 'ended-renew-after');
  record(contract, 'ended-renew-refused',
    Date.now() < oldRenew.validUntil && iamSessionRefused(renewAfterLogout));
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
