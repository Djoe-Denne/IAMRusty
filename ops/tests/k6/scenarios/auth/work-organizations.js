// Admission and synthetic tenant setup for the LDAP journey. The preceding
// logout case already created one organization through the public gateway.
import { scenarioContract } from '../../lib/case-contract.js';
import { campaignTarget } from '../../lib/campaign-target.js';
import { browserSession, identity, json, logoutConfirmed, noStore, record, tokenless } from '../../lib/browser-session.js';

const CASE = 'auth-work-organizations';
const contract = scenarioContract(CASE);
const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
const target = campaignTarget();

function fixture() {
  try {
    const raw = open(__ENV.K6_BROWSER_FIXTURE_FILE);
    if (!raw || raw.length > 4096 || __ENV.K6_ORIGIN !== target.origin
        || __ENV.K6_RUN_ID !== target.run_id || !__ENV.K6_SUMMARY_PATH) throw new Error();
    const input = JSON.parse(raw);
    if (Object.keys(input).sort().join(',') !== 'organization,other,owner,run_id'
        || input.run_id !== target.run_id || !uuid.test(input.organization)
        || input.owner.id === input.other.id) throw new Error();
    for (const [user, source] of [[input.owner, 'auth-browser-logout'], [input.other, 'owner-attested']]) {
      if (Object.keys(user).sort().join(',') !== 'email,id,password' || !uuid.test(user.id)
          || user.email !== `${target.run_id}-${source}@example.invalid`
          || typeof user.password !== 'string' || !user.password.length || user.password.length > 256) throw new Error();
    }
    return input;
  } catch { throw new Error('WORK_ORGANIZATION_FIXTURE_INVALID'); }
}

const { owner, other, organization } = fixture();
const orgs = '/hive/api/organizations';
const admin = `${orgs}/${organization}/work-connections`;

export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '90s', gracefulStop: '2s' } },
  maxRedirects: 0,
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

async function checkReferences(client) {
  const key = crypto.randomUUID();
  const input = { expires_at: Math.floor(Date.now() / 1000) + 600 };
  const path = `${admin}/references`;
  const issued = await client.workReference(path, input, 'issue', key);
  const value = json(issued);
  record(contract, 'reference-issued-once', issued.status === 201 && noStore(issued)
    && value?.status === 'issued' && value.reference_id === key && /^[A-Za-z0-9_-]{43}$/.test(value.entry), true);
  const replay = await client.workReference(path, input, 'issue-replay', key);
  record(contract, 'reference-replay-withholds-secret', replay.status === 200 && noStore(replay)
    && json(replay)?.status === 'already_issued' && json(replay).reference_id === key
    && !Object.prototype.hasOwnProperty.call(json(replay), 'entry') && !replay.body.includes(value.entry));
  const revoked = await client.workReference(`${path}/${key}/revoke`, {}, 'revoke', key);
  record(contract, 'reference-revoked', revoked.status === 200 && noStore(revoked)
    && json(revoked)?.status === 'revoked' && json(revoked).reference_id === key
    && !Object.prototype.hasOwnProperty.call(json(revoked), 'entry'));
}

export default async function () {
  contract.start();
  const second = await browserSession(target.origin);
  record(contract, 'second-owner-authenticated',
    identity(await second.password(other, 'second-password'), other, true) && Boolean(second.sessionCookie()), true);
  const slug = `k6-work-${target.run_id}`;
  const intent = crypto.randomUUID();
  const choice = { name: slug, slug, protection: { mode: 'dedicated', intent } };
  const created = await second.resource('POST', orgs, choice, 'create-other');
  const org = json(created);
  record(contract, 'separate-organization-created', created.status === 200 && noStore(created) && tokenless(created)
    && org?.settings?.protection === 'dedicated'
    && uuid.test(org?.id) && org.id !== organization && org.owner_user_id === other.id && org.slug === slug, true);
  const same = await second.resource('POST', orgs, choice, 'repeat-creation');
  record(contract, 'same-protection-intent', same.status === 200 && json(same)?.id === org.id
    && json(same)?.settings?.protection === 'dedicated', true);
  const changed = await second.resource('POST', orgs, {
    ...choice, slug: `altered-${target.run_id}`, protection: { mode: 'shared', intent },
  }, 'altered-creation');
  record(contract, 'changed-protection-intent-refused', changed.status === 409, true);
  const archiveSlug = `k6-archive-${target.run_id}`;
  const archiveReply = await second.resource('POST', orgs, {
    name: archiveSlug, slug: archiveSlug, protection: { mode: 'enterprise', intent: crypto.randomUUID() },
  }, 'create-archive');
  const archive = json(archiveReply);
  record(contract, 'sealed-population-created', archiveReply.status === 200 && tokenless(archiveReply)
    && uuid.test(archive?.id) && ![organization, org.id].includes(archive.id)
    && archive.owner_user_id === other.id && archive.slug === archiveSlug
    && archive.settings?.protection === 'enterprise', true);
  record(contract, 'second-owner-logout', logoutConfirmed(await second.logout('second-end')), true);

  const first = await browserSession(target.origin);
  record(contract, 'first-owner-authenticated',
    identity(await first.password(owner, 'first-password'), owner, true) && Boolean(first.sessionCookie()), true);
  const allowed = await first.resource('GET', `${orgs}/${organization}`, undefined, 'owner-organization');
  record(contract, 'owner-read-authorized', allowed.status === 200, true);
  record(contract, 'first-owner-projected', json(allowed)?.id === organization
    && json(allowed)?.owner_user_id === owner.id && json(allowed)?.settings?.protection === 'shared'
    && tokenless(allowed), true);
  const list = await first.resource('GET', admin, undefined, 'owner-administration');
  record(contract, 'first-owner-admin-admitted', list.status === 200 && tokenless(list) && noStore(list)
    && Array.isArray(json(list)?.connections) && Array.isArray(json(list)?.registrations), true);
  const refused = await first.resource('GET', `${orgs}/${org.id}/work-connections`, undefined, 'foreign-administration');
  record(contract, 'other-organization-forbidden', refused.status === 403 && !refused.body.includes(org.slug));
  await checkReferences(first);
  record(contract, 'first-owner-logout', logoutConfirmed(await first.logout('first-end')));
  // Both organizations and accounts are run-owned; the entire disposable
  // cluster is the isolation boundary even if an intermediate check fails.
  contract.finish();
}

export function handleSummary(data) { return contract.summary(data); }
