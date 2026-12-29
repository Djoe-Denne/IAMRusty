// Deployed end-to-end backend qualification for STORY-015, STORY-017, STORY-018,
// STORY-019, and STORY-016 contribution creation/incorporation across Envoy,
// IAMRusty, Hive, Manifesto, OpenFGA, and sentinel-sync (ADR 0425).
// Definitive STORY-016 erasure and Telegraph email/notification purge are proved
// by the container-backed Rust integration suites (`account_lifecycle_tests`).
import { sleep } from 'k6';
import http from 'k6/http';
import { scenarioContract } from '../../lib/case-contract.js';
import { createFailureTracker } from '../../lib/summary.js';
import { campaignTarget } from '../../lib/campaign-target.js';
import {
  browserSession,
  edgeRefused,
  header,
  identity,
  json,
  logoutConfirmed,
  noStore,
  record,
  tokenless,
} from '../../lib/browser-session.js';

const CASE = 'auth-account-lifecycle';
const contract = scenarioContract(CASE);
const failures = createFailureTracker(CASE, [
  'internal-lifecycle-routes-blocked',
  'org-and-projects-created',
  'responsibilities-block-lifecycle',
  'cross-tenant-actions-refused',
  'org-transfer-and-cancel-race',
  'project-contributions-created',
  'org-archive-cascades-and-clears-blocker',
  'deletion-requires-explicit-ack',
  'suspend-and-session-cutoff',
  'reactivate-preserves-archives',
  'org-unarchive-and-eligible-bulk-reopen',
  'pending-deletion-followup-no-session-and-cancel',
]);
const target = campaignTarget();
const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

function fixturePair() {
  try {
    if (!__ENV.K6_CAMPAIGN_FILE || !__ENV.K6_BROWSER_FIXTURE_FILE || !__ENV.K6_SUMMARY_PATH
        || !target.secureCookie || __ENV.K6_ORIGIN !== target.origin
        || __ENV.K6_RUN_ID !== target.run_id) throw new Error();
    const raw = open(__ENV.K6_BROWSER_FIXTURE_FILE);
    if (!raw || raw.length > 4096) throw new Error();
    const value = JSON.parse(raw);
    if (Object.keys(value).sort().join(',') !== 'organization,other,owner,run_id'
        || value.run_id !== target.run_id || !uuid.test(value.organization)
        || value.owner.id === value.other.id) throw new Error();
    for (const [user, source] of [[value.owner, 'auth-browser-logout'], [value.other, 'owner-attested']]) {
      if (Object.keys(user).sort().join(',') !== 'email,id,password'
          || !uuid.test(user.id)
          || user.email !== `${target.run_id}-${source}@example.invalid`
          || typeof user.password !== 'string' || !user.password.length || user.password.length > 256) {
        throw new Error();
      }
    }
    return value;
  } catch { throw new Error('LIFECYCLE_FIXTURE_INVALID'); }
}

const { owner, other, organization } = fixturePair();
export const options = {
  scenarios: {
    [CASE]: {
      executor: 'per-vu-iterations',
      vus: 1,
      iterations: 1,
      maxDuration: '120s',
      gracefulStop: '2s',
    },
  },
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

function anonRequest(method, path, body, name, extraHeaders = {}) {
  return http.request(
    method,
    `${target.origin}${path}`,
    body === undefined ? null : JSON.stringify(body),
    {
      jar: new http.CookieJar(),
      redirects: 0,
      timeout: '7s',
      responseType: 'text',
      tags: { name },
      headers: {
        Origin: target.origin,
        'Sec-Fetch-Site': 'same-origin',
        ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
        ...extraHeaders,
      },
    },
  );
}

async function close(session, name) {
  let confirmed = false;
  try {
    if (session && session.sessionCookie()) confirmed = logoutConfirmed(await session.logout(name));
  } catch { /* Disposable cluster teardown owns any incomplete cleanup. */ }
  record(contract, name, confirmed);
}

function observe(name, condition, response) {
  return failures.observe(contract, name, condition, response);
}

async function verifyProjectReady(session, projectId, name) {
  // Single deterministic probe so http_reqs matches catalog.json exactly.
  return session.resource('GET', `/manifesto/api/projects/${projectId}`, undefined, name);
}

function probeSessionRefused(session, name) {
  // Wait for replica visibility then issue one deterministic cutoff check.
  sleep(0.5);
  return session.accountChallenge(name);
}

export default async function () {
  contract.start();
  const first = await browserSession(target.origin);
  const second = await browserSession(target.origin);
  let activeOwner = null;
  try {
    record(contract, 'owner-authenticated',
      identity(await first.password(owner, 'owner-login'), owner, true) && Boolean(first.sessionCookie()), true);
    activeOwner = first;
    record(contract, 'other-authenticated',
      identity(await second.password(other, 'other-login'), other, true) && Boolean(second.sessionCookie()), true);

    const p1 = probePrivate('/iam/internal/account-lifecycle/v1/erasure/run-due', 'private-iam-erasure');
    const p2 = probePrivate('/hive/internal/account-lifecycle/v1/responsibilities', 'private-hive-lifecycle');
    const p3 = probePrivate('/manifesto/internal/account-lifecycle/v1/erasure', 'private-manifesto-erasure');
    observe('internal-lifecycle-routes-blocked',
      p1.status === 404 && p2.status === 404 && p3.status === 404,
      p1.status !== 404 ? p1 : (p2.status !== 404 ? p2 : p3));

    const orgId = organization;
    const addMember = await first.resource('POST', `/hive/api/organizations/${orgId}/members`, {
      user_id: other.id,
      roles: [{ organization_id: orgId, resource: 'organization', permissions: 'Read' }],
    }, 'add-org-member');
    const projCascadedRes = await first.resource('POST', '/manifesto/api/projects', {
      owner_type: 'organization', owner_id: orgId, name: `k6-casc-${target.run_id}`, visibility: 'private',
    }, 'create-cascaded-project');
    const projCascadedId = json(projCascadedRes)?.id;
    const projIndepRes = await first.resource('POST', '/manifesto/api/projects', {
      owner_type: 'organization', owner_id: orgId, name: `k6-indep-${target.run_id}`, visibility: 'private',
    }, 'create-indep-project');
    const projIndepId = json(projIndepRes)?.id;
    sleep(1.0);
    const cascReady = uuid.test(projCascadedId)
      ? await verifyProjectReady(first, projCascadedId, 'wait-cascaded-project') : projCascadedRes;
    const indepReady = uuid.test(projIndepId)
      ? await verifyProjectReady(first, projIndepId, 'wait-indep-project') : projIndepRes;
    const indepArchive = await first.resource('POST', `/manifesto/api/projects/${projIndepId}/archive`,
      {}, 'archive-indep-project');
    observe('org-and-projects-created',
      addMember.status === 200
      && projCascadedRes.status === 201 && uuid.test(projCascadedId) && cascReady.status === 200
      && projIndepRes.status === 201 && uuid.test(projIndepId) && indepReady.status === 200
      && indepArchive.status === 200,
      addMember.status !== 200 ? addMember : (
        projCascadedRes.status !== 201 ? projCascadedRes : (
          projIndepRes.status !== 201 ? projIndepRes : indepArchive)));

    const hiveResp = await first.resource('GET', '/hive/api/me/responsibilities', undefined, 'hive-responsibilities');
    const manResp = await first.resource('GET', '/manifesto/api/me/responsibilities', undefined, 'manifesto-responsibilities');
    const iamResp = await first.resource('GET', '/iam/api/me/lifecycle/responsibilities', undefined, 'iam-responsibilities');
    const blockedSuspend = await first.resource('POST', '/iam/api/me/lifecycle/suspend', {}, 'suspend-blocked');
    observe('responsibilities-block-lifecycle',
      hiveResp.status === 200 && json(hiveResp)?.blocking_count >= 1
      && manResp.status === 200 && json(manResp)?.blocking_count >= 1
      && iamResp.status === 200 && json(iamResp)?.all_clear === false
      && blockedSuspend.status === 409,
      blockedSuspend);

    const unauthArchive = await second.resource('POST', `/hive/api/organizations/${orgId}/archive`,
      {}, 'other-archive-refused');
    observe('cross-tenant-actions-refused', unauthArchive.status === 403, unauthArchive);

    const createdTr = await first.resource('POST', `/hive/api/organizations/${orgId}/succession-transfers`, {
      nominee_user_id: other.id, nominee_issuer: target.issuer, target_role: 'owner',
    }, 'create-org-transfer');
    const transferId = json(createdTr)?.transfer_id;
    const stillBlocked = await first.resource('POST', '/iam/api/me/lifecycle/suspend', {}, 'suspend-still-blocked-pending');
    const cancelledTr = await first.resource(
      'POST', `/hive/api/organizations/${orgId}/succession-transfers/${transferId}/cancel`, {}, 'cancel-org-transfer');
    const acceptCancelled = await second.resource(
      'POST', `/hive/api/succession-transfers/${transferId}/accept`, {}, 'accept-cancelled-transfer');
    observe('org-transfer-and-cancel-race',
      createdTr.status === 201 && uuid.test(transferId)
      && stillBlocked.status === 409
      && cancelledTr.status === 200
      && acceptCancelled.status === 409,
      acceptCancelled);

    const msgRes = await first.resource('POST', `/manifesto/api/projects/${projCascadedId}/contributions`, {
      kind: 'message', body: 'Lifecycle discussion message',
    }, 'create-message-contrib');
    const propRes = await first.resource('POST', `/manifesto/api/projects/${projCascadedId}/contributions`, {
      kind: 'proposal', title: 'Shared charter', body: 'Shared proposal text',
    }, 'create-proposal-contrib');
    const propId = json(propRes)?.id;
    const incRes = await first.resource(
      'POST', `/manifesto/api/projects/${projCascadedId}/contributions/${propId}/incorporate`, {}, 'incorporate-contrib');
    observe('project-contributions-created',
      msgRes.status === 201 && propRes.status === 201 && uuid.test(propId)
      && incRes.status === 200 && json(incRes)?.kind === 'incorporated',
      incRes);

    const archivedOrg = await first.resource('POST', `/hive/api/organizations/${orgId}/archive`, {}, 'archive-org');
    const disabledIds = json(archivedOrg)?.disabled_project_ids || [];
    const personalBlockers = (json(manResp)?.projects || [])
      .filter((p) => p.owner_type === 'personal' && p.blocking && uuid.test(p.project_id));
    let personalArchived = null;
    for (const blocker of personalBlockers) {
      const res = await first.resource('POST', `/manifesto/api/projects/${blocker.project_id}/archive`,
        {}, 'archive-personal-blocker');
      if (res.status !== 200 && personalArchived === null) personalArchived = res;
    }
    const clearedResp = await first.resource('GET', '/iam/api/me/lifecycle/responsibilities', undefined, 'iam-resp-cleared');
    observe('org-archive-cascades-and-clears-blocker',
      archivedOrg.status === 200 && personalArchived === null
      && disabledIds.includes(projCascadedId) && !disabledIds.includes(projIndepId)
      && clearedResp.status === 200 && json(clearedResp)?.all_clear === true,
      archivedOrg.status !== 200 ? archivedOrg : (personalArchived ?? clearedResp));

    const noAckDel = await first.resource('POST', '/iam/api/me/lifecycle/deletion',
      { acknowledge_irreversible_effects: false }, 'deletion-missing-ack');
    observe('deletion-requires-explicit-ack', noAckDel.status === 400, noAckDel);

    const suspended = await first.resource('POST', '/iam/api/me/lifecycle/suspend', {}, 'suspend-account');
    const cutoffProbe = probeSessionRefused(first, 'suspended-session-cutoff');
    const suspendedLogin = await browserSession(target.origin);
    const refusedLogin = await suspendedLogin.password(owner, 'suspended-login-refused');
    observe('suspend-and-session-cutoff',
      suspended.status === 200 && json(suspended)?.status === 'suspended'
      && edgeRefused(cutoffProbe)
      && refusedLogin.status === 401 && !suspendedLogin.sessionCookie(),
      refusedLogin);

    const reactivated = anonRequest('POST', '/iam/api/browser/account-lifecycle/reactivate',
      { email: owner.email, password: owner.password }, 'reactivate-suspended');
    const reauth = await browserSession(target.origin);
    const reauthRes = await reauth.password(owner, 'owner-reauth-after-reactivate');
    if (reauth.sessionCookie()) activeOwner = reauth;
    const ownerClient = reauth.sessionCookie() ? reauth : first;
    observe('reactivate-preserves-archives',
      reactivated.status === 200 && noStore(reactivated) && header(reactivated, 'Set-Cookie') === undefined
      && json(reactivated)?.status === 'active'
      && json(reactivated)?.organizations_unarchived === false
      && json(reactivated)?.projects_unarchived === false
      && identity(reauthRes, owner, true),
      reactivated.status !== 200 ? reactivated : reauthRes);

    const unarchivedOrg = await ownerClient.resource('POST', `/hive/api/organizations/${orgId}/unarchive`, {}, 'unarchive-org');
    const archivedList = await ownerClient.resource(
      'GET', `/manifesto/api/organizations/${orgId}/archived-projects`, undefined, 'list-archived-org-projects');
    const listedProjects = json(archivedList)?.projects || [];
    const bulkReopen = await ownerClient.resource(
      'POST', `/manifesto/api/organizations/${orgId}/projects/unarchive`, { mode: 'all_eligible' }, 'bulk-reopen-eligible');
    const bulkBody = json(bulkReopen);
    observe('org-unarchive-and-eligible-bulk-reopen',
      unarchivedOrg.status === 200 && json(unarchivedOrg)?.projects_reopened_automatically === false
      && archivedList.status === 200
      && listedProjects.some((p) => p.project_id === projCascadedId && p.eligible_for_bulk_reopen === true)
      && listedProjects.some((p) => p.project_id === projIndepId && p.eligible_for_bulk_reopen === false)
      && bulkReopen.status === 200
      && Array.isArray(bulkBody?.unarchived_project_ids) && bulkBody.unarchived_project_ids.includes(projCascadedId)
      && !bulkBody.unarchived_project_ids.includes(projIndepId)
      && Array.isArray(bulkBody?.skipped_independent_project_ids)
      && bulkBody.skipped_independent_project_ids.includes(projIndepId),
      unarchivedOrg.status !== 200 ? unarchivedOrg : (archivedList.status !== 200 ? archivedList : bulkReopen));

    const reArchiveOrg = await ownerClient.resource('POST', `/hive/api/organizations/${orgId}/archive`, {}, 'rearchive-before-del');
    const delRes = await ownerClient.resource('POST', '/iam/api/me/lifecycle/deletion',
      { acknowledge_irreversible_effects: true }, 'request-deletion');
    const delCutoff = probeSessionRefused(ownerClient, 'pending-deletion-session-cutoff');
    const fuAuth = anonRequest('POST', '/iam/api/browser/account-lifecycle/follow-up/authenticate',
      { email: owner.email, password: owner.password }, 'followup-authenticate');
    const fuToken = json(fuAuth)?.followup_token;
    const fuBlockedOrdinary = anonRequest('GET', '/iam/api/me/lifecycle', undefined, 'followup-token-blocked-ordinary',
      { 'X-Account-Followup-Token': fuToken || 'invalid' });
    const fuCookieStripped = anonRequest('GET', '/iam/api/browser/account-lifecycle/follow-up/status', undefined,
      'followup-status-cookie-stripped', {
        'X-Account-Followup-Token': fuToken || 'invalid',
        Cookie: '__Host-oodhive_session=spoofed',
      });
    const fuStatus = anonRequest('GET', '/iam/api/browser/account-lifecycle/follow-up/status', undefined,
      'followup-status', { 'X-Account-Followup-Token': fuToken || 'invalid' });
    const fuCancel = anonRequest('POST', '/iam/api/browser/account-lifecycle/follow-up/cancel-deletion', {},
      'followup-cancel-deletion', { 'X-Account-Followup-Token': fuToken || 'invalid' });
    const finalSession = await browserSession(target.origin);
    const finalLogin = await finalSession.password(owner, 'owner-login-after-cancel');
    if (finalSession.sessionCookie()) activeOwner = finalSession;
    observe('pending-deletion-followup-no-session-and-cancel',
      reArchiveOrg.status === 200
      && delRes.status === 200 && json(delRes)?.status === 'pending_deletion'
      && edgeRefused(delCutoff)
      && fuAuth.status === 200 && noStore(fuAuth) && header(fuAuth, 'Set-Cookie') === undefined
      && typeof fuToken === 'string' && fuToken.length >= 16
      && edgeRefused(fuBlockedOrdinary)
      && fuCookieStripped.status === 200 && tokenless(fuCookieStripped)
      && fuStatus.status === 200 && json(fuStatus)?.status === 'pending_deletion' && tokenless(fuStatus)
      && fuCancel.status === 200 && json(fuCancel)?.status === 'active'
      && identity(finalLogin, owner, true),
      reArchiveOrg.status !== 200 ? reArchiveOrg : (
        delRes.status !== 200 ? delRes : (
          fuAuth.status !== 200 ? fuAuth : (
            fuStatus.status !== 200 ? fuStatus : (
              fuCancel.status !== 200 ? fuCancel : finalLogin)))));
  } finally {
    await close(activeOwner, 'owner-logout');
    await close(second, 'other-logout');
  }
  contract.finish();
}

export function handleSummary(data) {
  return failures.attach(contract.summary(data), data);
}
