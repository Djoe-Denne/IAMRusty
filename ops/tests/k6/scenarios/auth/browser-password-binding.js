import { scenarioContract } from '../../lib/case-contract.js';
import {
  browserFixture, browserSession, edgeRefused, header, iamSessionRefused, identity,
  json, logoutConfirmed, noStore, record, tokenless,
} from '../../lib/browser-session.js';

const CASE = 'auth-browser-password-binding';
const contract = scenarioContract(CASE);
const { origin, account } = browserFixture(CASE);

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
  record(contract, 'owner-session-cleanup', logoutConfirmed(await owner.logout('owner-cleanup')));

  await assertInvalidCredentials();
  contract.finish();
}

export function handleSummary(data) { return contract.summary(data); }
