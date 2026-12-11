// Real browser-protocol signup; the disposable campaign owns partial writes.
// No credentials, pending cookies, keys or account response bodies are exported.
import { scenarioContract } from '../../lib/case-contract.js';
import { campaignTarget } from '../../lib/campaign-target.js';
import { browserSession, json, noStore, record, tokenless } from '../../lib/browser-session.js';

const CASE = 'auth-browser-signup-setup';
const CASES = ['auth-browser-totp', 'auth-browser-password-binding', 'auth-browser-logout',
  'auth-browser-recovery-cutoff', 'owner-attested', 'owner-false', 'owner-omitted'];
const contract = scenarioContract(CASE);
const target = campaignTarget();

function privateAccounts() {
  try {
    if (!__ENV.K6_CAMPAIGN_FILE || !__ENV.K6_BROWSER_FIXTURE_FILE
        || __ENV.K6_ORIGIN !== target.origin || __ENV.K6_RUN_ID !== target.run_id
        || !__ENV.K6_SUMMARY_PATH) throw new Error();
    const text = open(__ENV.K6_BROWSER_FIXTURE_FILE);
    if (text.length > 4096) throw new Error();
    const value = JSON.parse(text);
    if (!value || Object.keys(value).sort().join(',') !== 'accounts,run_id'
        || value.run_id !== target.run_id || !Array.isArray(value.accounts)
        || value.accounts.length !== CASES.length) throw new Error();
    value.accounts.forEach((item, index) => {
      if (!item || Object.keys(item).sort().join(',') !== 'case,email,password,username'
          || item.case !== CASES[index]
          || item.email !== `${target.run_id}-${item.case}@example.invalid`
          || typeof item.password !== 'string' || item.password.length < 20
          || item.password.length > 256 || typeof item.username !== 'string'
          || !/^[a-z][a-z0-9_]{2,29}$/.test(item.username)) throw new Error();
    });
    if (new Set(value.accounts.map((item) => item.username)).size !== CASES.length) throw new Error();
    return value.accounts;
  } catch { throw new Error('BROWSER_SIGNUP_FIXTURE_INVALID'); }
}

const accounts = privateAccounts();
export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '90s', gracefulStop: '2s' } },
  maxRedirects: 0,
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

function pending(response, state, session) {
  const body = json(response);
  return response.status === 202 && noStore(response) && tokenless(response)
    && body?.state === state && body.user === undefined && body.registration_token === undefined
    && !session.sessionCookie();
}

export default async function () {
  contract.start();
  for (const account of accounts) {
    const session = await browserSession(target.origin);
    record(contract, `${account.case}-signup`,
      pending(await session.signup(account, 'browser-signup'), 'username_required', session), true);
    record(contract, `${account.case}-complete`,
      pending(await session.completeSignup(account.username, 'browser-signup-complete'),
        'verification_required', session), true);
  }
  contract.finish();
}

export function handleSummary(data) { return contract.summary(data); }
