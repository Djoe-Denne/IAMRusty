// Deployed instant-revocation proof with CACHE_TTL_SECONDS=15 active on both
// Hive and Manifesto: member removal on Org A and Manifesto project member
// removal deny immediately while unrelated Org B stays accessible and
// private authorization endpoints remain unreachable through Envoy.
import http from 'k6/http';
import { Gauge } from 'k6/metrics';
import { scenarioContract } from '../../lib/case-contract.js';
import { createFailureTracker } from '../../lib/summary.js';
import { campaignTarget } from '../../lib/campaign-target.js';
import {
  browserSession,
  identity,
  json,
  logoutConfirmed,
  record,
  tokenless,
} from '../../lib/browser-session.js';

const CASE = 'auth-instant-revocation';
const failedStatus = new Gauge('revocation_failed_status');
const contract = scenarioContract(CASE);
const failures = createFailureTracker(CASE, [
  'private-routes-blocked',
  'member-added-both-orgs',
  'cached-org-reads-allowed',
  'member-removed-org-a',
  'revoked-org-a-denied-immediately',
  'unrelated-org-b-stays-allowed',
  'project-member-added',
  'cached-project-read-allowed',
  'project-member-removed',
  'revoked-project-denied-immediately',
]);
const target = campaignTarget();
const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

function colleagues() {
  try {
    if (!__ENV.K6_CAMPAIGN_FILE || !__ENV.K6_BROWSER_FIXTURE_FILE || !__ENV.K6_SUMMARY_PATH
        || !target.secureCookie || __ENV.K6_ORIGIN !== target.origin
        || __ENV.K6_RUN_ID !== target.run_id) throw new Error();
    const raw = open(__ENV.K6_BROWSER_FIXTURE_FILE);
    if (!raw || raw.length > 4096) throw new Error();
    const value = JSON.parse(raw);
    if (Object.keys(value).sort().join(',') !== 'other,owner,run_id'
        || value.run_id !== target.run_id || value.owner.id === value.other.id) throw new Error();
    for (const [user, source] of [[value.owner, 'auth-browser-logout'], [value.other, 'owner-attested']]) {
      if (Object.keys(user).sort().join(',') !== 'email,id,password'
          || !uuid.test(user.id)
          || user.email !== `${target.run_id}-${source}@example.invalid`
          || typeof user.password !== 'string' || !user.password.length || user.password.length > 256) {
        throw new Error();
      }
    }
    return value;
  } catch { throw new Error('REVOCATION_FIXTURE_INVALID'); }
}

const { owner, other } = colleagues();
export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '40s', gracefulStop: '2s' } },
  maxRedirects: 0,
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

function probePrivate(path, name) {
  return http.post(`${target.origin}${path}`, '{}', {
    jar: new http.CookieJar(),
    redirects: 0,
    timeout: '5s',
    responseType: 'text',
    headers: { 'Content-Type': 'application/json' },
    tags: { name },
  });
}

async function close(session, name) {
  let confirmed = false;
  try {
    if (session.sessionCookie()) confirmed = logoutConfirmed(await session.logout(name));
  } catch { /* Disposable cluster teardown owns any incomplete cleanup. */ }
  record(contract, name, confirmed);
}

function observe(name, condition, response) {
  if (!condition && response && Number.isInteger(response.status)) {
    failedStatus.add(response.status);
  }
  return failures.observe(contract, name, condition, response);
}

export default async function () {
  contract.start();
  const first = await browserSession(target.origin);
  const second = await browserSession(target.origin);
  try {
    record(contract, 'owner-authenticated',
      identity(await first.password(owner, 'owner-login'), owner, true) && Boolean(first.sessionCookie()), true);
    record(contract, 'other-authenticated',
      identity(await second.password(other, 'other-login'), other, true) && Boolean(second.sessionCookie()), true);

    const p1 = probePrivate('/hive/internal/authorization/v1/projection', 'private-hive-projection');
    const p2 = probePrivate('/hive/internal/authorization/v1/read', 'private-hive-read');
    const p3 = probePrivate('/manifesto/internal/authorization/v1/projection', 'private-manifesto-projection');
    observe('private-routes-blocked',
      p1.status === 404 && p2.status === 404 && p3.status === 404,
      p1.status !== 404 ? p1 : (p2.status !== 404 ? p2 : p3));

    const slugA = `k6-rev-a-${target.run_id}`;
    const slugB = `k6-rev-b-${target.run_id}`;
    const orgARes = await first.resource('POST', '/hive/api/organizations', {
      name: slugA, slug: slugA, protection: { mode: 'shared', intent: crypto.randomUUID() },
    }, 'create-org-a');
    const orgBRes = await first.resource('POST', '/hive/api/organizations', {
      name: slugB, slug: slugB, protection: { mode: 'shared', intent: crypto.randomUUID() },
    }, 'create-org-b');
    const orgA = json(orgARes)?.id;
    const orgB = json(orgBRes)?.id;
    record(contract, 'two-organizations-created',
      orgARes.status === 200 && orgBRes.status === 200 && uuid.test(orgA) && uuid.test(orgB) && orgA !== orgB, true);

    const addA = await first.resource('POST', `/hive/api/organizations/${orgA}/members`, {
      user_id: other.id,
      roles: [{ organization_id: orgA, resource: 'organization', permissions: 'Read' }],
    }, 'add-member-a');
    const addB = await first.resource('POST', `/hive/api/organizations/${orgB}/members`, {
      user_id: other.id,
      roles: [{ organization_id: orgB, resource: 'organization', permissions: 'Read' }],
    }, 'add-member-b');
    observe('member-added-both-orgs', addA.status === 200 && addB.status === 200,
      addA.status !== 200 ? addA : addB);

    const warmA1 = await second.resource('GET', `/hive/api/organizations/${orgA}`, undefined, 'read-org-a-warm1');
    const warmA2 = await second.resource('GET', `/hive/api/organizations/${orgA}`, undefined, 'read-org-a-warm2');
    const warmB = await second.resource('GET', `/hive/api/organizations/${orgB}`, undefined, 'read-org-b-warm');
    observe('cached-org-reads-allowed',
      warmA1.status === 200 && warmA2.status === 200 && warmB.status === 200
      && json(warmA2)?.id === orgA && json(warmB)?.id === orgB && tokenless(warmA2),
      warmA1.status !== 200 ? warmA1 : (warmA2.status !== 200 ? warmA2 : warmB));

    const removed = await first.resource('DELETE', `/hive/api/organizations/${orgA}/members/${other.id}`,
      undefined, 'remove-member-a');
    observe('member-removed-org-a', removed.status === 200, removed);

    const deniedA = await second.resource('GET', `/hive/api/organizations/${orgA}`, undefined, 'read-org-a-revoked');
    observe('revoked-org-a-denied-immediately',
      deniedA.status === 403 && !deniedA.body.includes(slugA), deniedA);

    const stillB = await second.resource('GET', `/hive/api/organizations/${orgB}`, undefined, 'read-org-b-isolated');
    observe('unrelated-org-b-stays-allowed',
      stillB.status === 200 && json(stillB)?.id === orgB, stillB);

    const createdProj = await first.resource('POST', '/manifesto/api/projects', {
      owner_type: 'personal', name: `k6-rev-${target.run_id}`, visibility: 'private',
    }, 'create-private-project');
    const projectId = json(createdProj)?.id;
    const projMember = await first.resource('POST', `/manifesto/api/projects/${projectId}/members`, {
      user_id: other.id, permission: 'read', resource: 'project',
    }, 'add-project-member');
    observe('project-member-added',
      createdProj.status === 201 && uuid.test(projectId)
      && projMember.status === 201 && json(projMember)?.user_id === other.id,
      createdProj.status !== 201 ? createdProj : projMember);

    const pWarm1 = await second.resource('GET', `/manifesto/api/projects/${projectId}`, undefined, 'read-project-warm1');
    const pWarm2 = await second.resource('GET', `/manifesto/api/projects/${projectId}`, undefined, 'read-project-warm2');
    observe('cached-project-read-allowed',
      pWarm1.status === 200 && pWarm2.status === 200 && json(pWarm2)?.id === projectId,
      pWarm1.status !== 200 ? pWarm1 : pWarm2);

    const removedProj = await first.resource('DELETE', `/manifesto/api/projects/${projectId}/members/${other.id}`,
      undefined, 'remove-project-member');
    observe('project-member-removed', removedProj.status === 204, removedProj);

    const deniedProj = await second.resource('GET', `/manifesto/api/projects/${projectId}`,
      undefined, 'read-project-revoked');
    observe('revoked-project-denied-immediately', deniedProj.status === 403, deniedProj);
  } finally {
    await close(first, 'owner-logout');
    await close(second, 'other-logout');
  }
  contract.finish();
}

export function handleSummary(data) {
  const summary = failures.attach(contract.summary(data), data);
  const status = data.metrics.revocation_failed_status?.values?.value;
  if (Number.isInteger(status)) {
    summary[`${__ENV.K6_SUMMARY_PATH}.revocation.json`] = JSON.stringify({
      case: CASE, run_id: __ENV.K6_RUN_ID, status,
    });
  }
  return summary;
}
