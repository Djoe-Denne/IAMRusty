// Private campaign fixture: verify shared custody for an organization via the
// real browser-session gateway path when auth-organization-custody ran on
// another shard. Not a catalog scenario.
import { campaignTarget } from '../lib/campaign-target.js';
import { browserSession, identity, json, logoutConfirmed, noStore, tokenless } from '../lib/browser-session.js';

const target = campaignTarget();
const uuid = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;

function inputs() {
  const raw = open(__ENV.K6_BROWSER_FIXTURE_FILE);
  if (!raw || raw.length > 4096 || __ENV.K6_ORIGIN !== target.origin || __ENV.K6_RUN_ID !== target.run_id) {
    throw new Error('SHARED_CUSTODY_FIXTURE_INVALID');
  }
  const value = JSON.parse(raw);
  if (value.run_id !== target.run_id || typeof value.organization !== 'string'
      || !uuid.test(value.organization) || !value.owner?.email) {
    throw new Error('SHARED_CUSTODY_FIXTURE_INVALID');
  }
  return value;
}

const fixture = inputs();

export const options = {
  scenarios: {
    'fixture-shared-custody': {
      executor: 'per-vu-iterations',
      vus: 1,
      iterations: 1,
      maxDuration: '30s',
      gracefulStop: '2s',
    },
  },
  maxRedirects: 0,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

export default async function () {
  const client = await browserSession(target.origin);
  const signedIn = await client.password(fixture.owner, 'fixture-custody-login');
  if (!identity(signedIn, fixture.owner, true) || !client.sessionCookie()) {
    throw new Error('SHARED_CUSTODY_FIXTURE_LOGIN');
  }
  const endpoint = `/hive/api/organizations/${fixture.organization}/protection`;
  const initial = await client.resource('GET', endpoint, undefined, 'fixture-custody-report');
  const state = json(initial);
  if (initial.status !== 200 || !tokenless(initial) || !noStore(initial)
      || state?.organization !== fixture.organization || state.mode !== 'shared'
      || !Number.isSafeInteger(state.generation) || state.generation < 1) {
    throw new Error('SHARED_CUSTODY_FIXTURE_REPORT');
  }
  if (state.phase !== 'ready') {
    const verified = await client.resource('POST', endpoint,
      { action: 'verify', generation: state.generation }, 'fixture-custody-verify');
    const ready = json(verified);
    if (verified.status !== 200 || !tokenless(verified) || !noStore(verified)
        || ready?.phase !== 'ready' || ready.last_outcome !== 'passed') {
      throw new Error('SHARED_CUSTODY_FIXTURE_VERIFY');
    }
  }
  const out = await client.logout('fixture-custody-logout');
  if (!logoutConfirmed(out)) {
    throw new Error('SHARED_CUSTODY_FIXTURE_LOGOUT');
  }
}
