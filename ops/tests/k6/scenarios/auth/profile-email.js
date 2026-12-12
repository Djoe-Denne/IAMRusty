import { scenarioContract } from '../../lib/case-contract.js';
import { browserFixture, browserSession, header, identity, json, logoutConfirmed, record } from '../../lib/browser-session.js';

const CASE = __ENV.K6_CASE_ID;
const confirm = CASE === 'auth-profile-email-confirm';
if (!confirm && CASE !== 'auth-profile-email-request') throw new Error('PROFILE_CASE_INVALID');
const contract = scenarioContract(CASE);
const { origin, account } = browserFixture('owner-omitted');
const email = `${__ENV.K6_RUN_ID}-link-omitted@example.invalid`;
const base = '/iam/api/me/email-verification';
const proof = confirm ? readProof() : undefined;

function readProof() {
  try {
    const raw = open(__ENV.K6_PROFILE_CONFIRMATION_FILE);
    if (raw.length > 256) throw new Error();
    const value = JSON.parse(raw);
    if (Object.keys(value).sort().join(',') !== 'run_id,token' || value.run_id !== __ENV.K6_RUN_ID
        || typeof value.token !== 'string' || !/^[a-zA-Z0-9_-]{43}$/.test(value.token)) throw new Error();
    return value.token;
  } catch { throw new Error('PROFILE_FIXTURE_INVALID'); }
}

export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '45s', gracefulStop: '2s' } },
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

async function addresses(browser, name) {
  const result = await browser.resource('GET', '/iam/api/me/email-addresses', undefined, name);
  const rows = json(result);
  if (result.status !== 200 || !Array.isArray(rows) || rows.length !== 2) return null;
  const primary = rows.find(row => row.email === account.email && row.is_primary && row.is_verified);
  const secondary = rows.find(row => row.email === email && row.is_primary === false);
  return primary && secondary ? { primary, secondary } : null;
}

export default async function () {
  contract.start();
  const browser = await browserSession(origin);
  try {
    record(contract, 'owner-sign-in', identity(await browser.password(account, 'profile-owner'), account, true), true);
    const session = browser.sessionCookie();
    const before = await addresses(browser, 'profile-before');
    record(contract, 'address-unverified', before?.secondary.is_verified === false, true);
    if (confirm) {
      const completed = await browser.resource('POST', `${base}/confirm`, { token: proof }, 'explicit-confirmation');
      record(contract, 'address-confirmed', completed.status === 204 && header(completed, 'Set-Cookie') === undefined, true);
      const used = await browser.resource('POST', `${base}/confirm`, { token: proof }, 'already-used');
      record(contract, 'used-link-refused', used.status === 404 && used.body === '');
    } else {
      const selected = { address_id: before.secondary.id };
      const accepted = await browser.resource('POST', `${base}/request`, selected, 'request-address-link');
      record(contract, 'link-request-accepted', accepted.status === 202, true);
      const cooling = await browser.resource('POST', `${base}/request`, selected, 'explicit-resend');
      record(contract, 'resend-cooldown', cooling.status === 429);
    }
    const after = await addresses(browser, 'profile-after');
    record(contract, 'only-selected-status', after?.primary.id === before.primary.id
      && after?.secondary.id === before.secondary.id && after?.secondary.is_verified === confirm
      && Boolean(session) && browser.sessionCookie() === session);
  } finally {
    if (browser.sessionCookie()) record(contract, 'profile-logout', logoutConfirmed(await browser.logout('profile-logout')));
  }
  contract.finish();
}

export function handleSummary(data) { return contract.summary(data); }
