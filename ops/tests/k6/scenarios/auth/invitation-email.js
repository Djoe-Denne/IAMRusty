// Two ordered cases on an owned disposable target. The campaign correlates the
// first case's sealed intent with exactly one SMTP receipt before the second.
// The proof travels only in JSON. The challenge, URL and metric names stay fixed.
import { scenarioContract } from '../../lib/case-contract.js';
import { campaignTarget } from '../../lib/campaign-target.js';
import { browserSession, identity, json, logoutConfirmed, noStore, record, tokenless } from '../../lib/browser-session.js';

const CASE = __ENV.K6_CASE_ID;
const accept = CASE === 'auth-invitation-accept';
if (!accept && CASE !== 'auth-invitation-create') throw new Error('INVITATION_CASE_INVALID');
const target = campaignTarget();
const contract = scenarioContract(CASE);
const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

function fixture() {
  try {
    if (!__ENV.K6_CAMPAIGN_FILE || !__ENV.K6_BROWSER_FIXTURE_FILE || !__ENV.K6_SUMMARY_PATH
      || target.origin !== __ENV.K6_ORIGIN || target.run_id !== __ENV.K6_RUN_ID) throw new Error();
    const raw = open(__ENV.K6_BROWSER_FIXTURE_FILE);
    if (!raw || raw.length > 4096) throw new Error();
    const input = JSON.parse(raw);
    if (Object.keys(input).sort().join(',') !== 'organization,other,owner,run_id'
      || input.run_id !== target.run_id || !uuid.test(input.organization)
      || input.owner.id === input.other.id) throw new Error();
    for (const [user, source] of [[input.owner, 'auth-browser-logout'], [input.other, 'owner-attested']]) {
      if (Object.keys(user).sort().join(',') !== 'email,id,password' || !uuid.test(user.id)
        || user.email !== `${target.run_id}-${source}@example.invalid`
        || typeof user.password !== 'string' || user.password.length < 1
        || user.password.length > 256) throw new Error();
    }
    return input;
  } catch { throw new Error('INVITATION_FIXTURE_INVALID'); }
}

const { owner, other, organization } = fixture();
const base = `/hive/api/organizations/${organization}`;

function delivered() {
  try {
    const raw = open(__ENV.K6_INVITATION_DELIVERY_FILE);
    if (!raw || raw.length > 512) throw new Error();
    const value = JSON.parse(raw);
    if (Object.keys(value).sort().join(',') !== 'organization,recipient,run_id,token'
      || value.run_id !== target.run_id || value.organization !== organization
      || value.recipient !== other.email || typeof value.token !== 'string'
      || !/^[a-f0-9]{64}$/.test(value.token)) throw new Error();
    return value.token;
  } catch { throw new Error('INVITATION_RECEIPT_INVALID'); }
}

const proof = accept ? delivered() : undefined;

export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: accept ? '80s' : '30s', gracefulStop: '2s' } },
  maxRedirects: 0,
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

async function create(client) {
  const response = await client.resource('POST', `${base}/invitations`, {
    email: other.email,
    roles: [{ organization_id: organization, resource: 'organization', permissions: 'Read' }],
  }, 'invitation-create');
  const value = json(response);
  record(contract, 'created-for-exact-address', response.status === 200 && uuid.test(value?.id)
    && value.organization_id === organization && value.invited_by_user_id === owner.id
    && value.email === other.email && value.status === 'pending', true);
  record(contract, 'creation-withholds-proof', tokenless(response)
    && !/(?:token|digest|ciphertext|delivery|[0-9a-f]{64})/i.test(response.body));
}

async function consume(administrator) {
  const path = '/hive/api/invitations/accept';
  const submission = { token: proof };
  const wrong = await administrator.resource('POST', path, submission, 'invitation-wrong-account');
  record(contract, 'mismatch-needs-linking', wrong.status === 409 && noStore(wrong)
    && json(wrong)?.error_type === 'email_mismatch_requires_linking' && tokenless(wrong)
    && !wrong.body.includes(other.email) && !wrong.body.includes(proof), true);
  const invitee = await browserSession(target.origin);
  try {
    record(contract, 'invitee-authenticated',
      identity(await invitee.password(other, 'invitation-second-login'), other, true), true);
    const accepted = await invitee.resource('POST', path, submission, 'invitation-accept');
    record(contract, 'verified-address-accepted', accepted.status === 200 && noStore(accepted) && json(accepted) === null
      && accepted.body === 'null', true);
    const access = await invitee.resource('GET', base, undefined, 'invitation-grant');
    record(contract, 'granted-organization-readable', access.status === 200 && json(access)?.id === organization);
    const replay = await invitee.resource('POST', path, submission, 'invitation-already-used');
    record(contract, 'used-invitation-refused', replay.status === 404 && noStore(replay)
      && json(replay)?.error_type === 'not_found' && !replay.body.includes(proof));
    const member = await administrator.resource('GET', `${base}/members/${other.id}`, undefined, 'invitation-member');
    const row = json(member);
    record(contract, 'issuer-qualified-membership', member.status === 200 && row?.user_id === other.id
      && row.organization_id === organization && row.issuer === target.issuer && row.status === 'active');
  } finally {
    if (invitee.sessionCookie()) record(contract, 'invitee-logout',
      logoutConfirmed(await invitee.logout('invitation-second-end')));
  }
}

export default async function () {
  contract.start();
  const administrator = await browserSession(target.origin);
  try {
    record(contract, 'owner-authenticated',
      identity(await administrator.password(owner, 'invitation-owner-login'), owner, true), true);
    if (accept) await consume(administrator);
    else await create(administrator);
  } finally {
    if (administrator.sessionCookie()) record(contract, 'owner-logout',
      logoutConfirmed(await administrator.logout('invitation-owner-end')));
  }
  contract.finish();
}

export function handleSummary(data) { return contract.summary(data); }
