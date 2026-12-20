// The provisioner has its own HTTP jar. It never uses a browser session,
// follows a Location, or exposes its credentials or requests to a Web page.
import http from 'k6/http';
import { browser } from 'k6/browser';
import { directoryPhase } from './directory-phase.js';
import { browserSession, header, identity, json, logoutConfirmed, noStore, tokenless } from './browser-session.js';

const scimOrigin = 'https://127.0.0.1:18450/work-connect/scim/v2';
const userSchema = 'urn:ietf:params:scim:schemas:core:2.0:User';
const groupSchema = 'urn:ietf:params:scim:schemas:core:2.0:Group';
const patchSchema = 'urn:ietf:params:scim:api:messages:2.0:PatchOp';
const orgs = '/hive/api/organizations';
const projects = '/manifesto/api/projects';
const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
const body = (...operations) => ({ schemas: [patchSchema], Operations: operations });
const replace = (path, value) => ({ op: 'replace', path, value });

export function validManagedFixture(fixture) {
  const { sources, scim } = fixture.managed;
  const admin = fixture.archive_admin;
  return Array.isArray(sources) && sources.length === 3 && Array.isArray(scim) && scim.length === 2
    && new Set(scim).size === 2 && scim.every(token => /^[\w-]{43}$/.test(token))
    && sources.every(s => uuid.test(s.binding_id) && uuid.test(s.profile_id))
    && new Set(sources.flatMap(s => [s.binding_id, s.profile_id])).size === 6
    && uuid.test(admin.id) && admin.id !== fixture.owner.id
    && admin.email === `${fixture.run_id}-owner-attested@example.invalid`
    && typeof admin.password === 'string' && admin.password.length > 0 && admin.password.length <= 256
    && fixture.archive.issuer === 'https://work-orion.aiforall-local-full.svc.cluster.local:18448/work-connect/altair';
}

function provisioner(token) {
  return (method, path, value, etag, id = crypto.randomUUID()) => {
    if (!/^(Users|Groups)(\/[0-9a-f-]{36})?$/.test(path)) throw new Error('SCIM_TARGET');
    const response = http.request(method, `${scimOrigin}/${path}`, value ? JSON.stringify(value) : null, {
      jar: new http.CookieJar(), redirects: 0, timeout: '10s', responseType: 'text',
      tags: { name: `directory-${method.toLowerCase()}` },
      headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/scim+json',
        ...(method === 'GET' ? {} : { 'Idempotency-Key': id }), ...(etag ? { 'If-Match': etag } : {}) },
    });
    const status = response.status;
    if (status === 204) return { status };
    let data;
    try { data = response.json(); } catch { return { status: 0 }; }
    if (status >= 400) return { status: data.status === String(status) && !data.id ? status : 0 };
    const version = header(response, 'ETag');
    const canonical = `${scimOrigin}/${path.split('/')[0]}/${data.id}`;
    if (!uuid.test(data.id) || !version || version !== data.meta?.version
        || data.meta.location !== canonical || header(response, 'Location') !== canonical) return { status: 0 };
    return { status, version, data, id: data.id };
  };
}

function createPopulation(api, foreign, expect) {
  const identity = { schemas: [userSchema], userName: 'alex', displayName: 'Alex', active: true,
    externalId: 'identical-untrusted-label' };
  const op = crypto.randomUUID();
  const created = api('POST', 'Users', identity, null, op);
  expect('scim-person-created', created.status === 201 && created.data.active);
  const repeated = api('POST', 'Users', identity, null, op);
  expect('scim-exact-retry', repeated.status === 200 && repeated.id === created.id && repeated.version === created.version);
  expect('scim-conflicting-retry', api('POST', 'Users', { ...identity, active: false }, null, op).status === 409);
  const path = `Users/${created.id}`;
  expect('scim-foreign-read', foreign('GET', path).status === 404);
  const control = foreign('POST', 'Users', identity, null, op);
  expect('scim-isolated-identical-labels', control.status === 201 && control.id !== created.id);
  const renamed = api('PUT', path, { ...identity, userName: 'alex-renamed' }, created.version);
  expect('scim-rename', renamed.status === 200 && renamed.id === created.id && renamed.data.userName === 'alex-renamed');
  expect('scim-stale-replacement', api('PUT', path, identity, created.version).status === 412);
  const invalid = api('PATCH', path, body(replace('userName', ''), replace('userName', 'other')), renamed.version);
  const unchanged = api('GET', path);
  expect('scim-atomic-invalid-rename', invalid.status === 400 && unchanged.status === 200
    && unchanged.version === renamed.version && unchanged.data.userName === 'alex-renamed');
  const group = { schemas: [groupSchema], displayName: 'Administrators', members: [{ value: created.id }] };
  const first = api('POST', 'Groups', group);
  expect('scim-group-created', first.status === 201 && first.data.members.length === 1);
  const foreignMember = body(replace('displayName', 'Invisible'), { op: 'add', path: 'members', value: [{ value: control.id }] });
  const refused = api('PATCH', `Groups/${first.id}`, foreignMember, first.version);
  const original = api('GET', `Groups/${first.id}`);
  expect('scim-atomic-foreign-member', refused.status === 400 && original.status === 200
    && original.version === first.version && original.data.displayName === 'Administrators');
  const second = api('POST', 'Groups', { ...group, displayName: 'Research' });
  expect('scim-second-support', second.status === 201 && second.id !== first.id);
  return { path, id: created.id, control, first, second };
}

async function setupArchive(owner, fixture, helpers) {
  const { bound, change, expect, retest, passwordPage, origin } = helpers;
  const org = `${orgs}/${fixture.archive_org}`;
  const account = fixture.archive_admin;
  expect('archive-admin-login', await passwordPage(owner, false, account)
    && (await bound(owner, 'GET', '/iam/api/browser/account', null, 'account')).value?.id === account.id);
  const root = `${org}/work-connections`;
  const profile = { ...fixture.archive, directory_password: fixture.second.directory_password };
  const draft = await change(owner, root, { registration_id: profile.registration, label: 'Annuaire Altair' });
  expect('archive-registration', draft.status === 201 && draft.value?.connection_id === profile.connection);
  const test = await retest(owner, 1, draft.etag, 'login', profile, root, account);
  const enabled = await change(owner, `${root}/${profile.connection}/enable`, { revision: 1 }, test.etag);
  expect('archive-test-verified', test.status === 200 && test.value?.status === 'verified'
    && enabled.status === 200 && enabled.value?.fact === 'enabled');
  const entry = await change(owner, `${root}/references`, { expires_at: Math.floor(Date.now() / 1000) + 600 });
  expect('archive-entry', entry.status === 201 && entry.private && /^[\w-]{43}$/.test(entry.value?.entry));
  return { entry: entry.value.entry, profile, issuer: `${origin}/iam` };
}

async function login(page, entry, label, profile, userId, helpers) {
  const { bound, directory, origin, press, ready } = helpers;
  await page.goto(`${origin}/login?entry=${entry}&return_to=%2Faccount%2Fsettings`);
  await press(page, label);
  await directory(page, 'login', 'alex', profile);
  if (!await ready(page, `${origin}/account/settings`, 'main h1')) return false;
  const account = await bound(page, 'GET', '/iam/api/browser/account', null, 'account');
  return account.status === 200 && account.private && account.value?.id === userId;
}

async function linkArchive(page, archive, userId, helpers) {
  const { bound, directory, expect, origin, press, until } = helpers;
  const settings = `${origin}/account/settings`;
  await page.goto(`${settings}#work=${archive.entry}`);
  await press(page, 'Lier Annuaire Altair');
  await directory(page, 'login', 'alex', archive.profile);
  expect('archive-confirmation', await until(page, url => location.href === `${url}?link=work`
    && document.querySelector('main')?.textContent.includes('Confirmer la liaison'), settings));
  await press(page, 'Confirmer la liaison');
  expect('archive-linked-same-account', await until(page, text => document.querySelector('main')?.textContent.includes(text),
    'Compte professionnel lié.') && (await bound(page, 'GET', '/iam/api/browser/account', null, 'account')).value?.id === userId);
}

export function access(client, org) {
  const endpoint = `${orgs}/${org}/directory-provisioning`;
  return async (action, data = {}) => {
    const result = await client.resource(action ? 'POST' : 'GET', endpoint, action ? { action, ...data } : undefined,
      `managed-${action || 'status'}`);
    if (result.status !== 200 || !noStore(result) || !tokenless(result)) return { status: result.status };
    return json(result);
  };
}

async function enrollment(fixture, helpers, admin, archiveAdmin) {
  const { expect } = helpers;
  const ids = [fixture.organization, fixture.other, fixture.archive_org];
  const operations = ids.map((org, i) => access(i === 0 ? admin : archiveAdmin, org));
  const intents = fixture.managed.sources.map(scope => ({ ...scope, enrollment_id: crypto.randomUUID() }));
  expect('directory-foreign-admin', (await access(archiveAdmin, ids[0])('enroll', intents[0])).status === 403);
  for (const [index, label] of ['primary', 'control', 'sealed'].entries()) {
    const before = await operations[index]();
    const receipt = await operations[index]('enroll', intents[index]);
    expect(`directory-${label}-enrolled`, before.result === 'enrollment' && before.pending === null
      && receipt.result === 'managed' && receipt.profile_id === intents[index].profile_id
      && receipt.binding_id === intents[index].binding_id && receipt.enrollment_id === intents[index].enrollment_id);
  }
  const retry = await operations[0]('enroll', intents[0]);
  expect('directory-idempotent-enrollment', retry.result === 'managed' && retry.enrollment_id === intents[0].enrollment_id);
  expect('directory-overlap-refused', (await operations[0]('enroll', intents[1])).status === 409);
  return operations;
}

export async function grant(call, group, project, name, expect) {
  const mapping = { group_id: group, project_id: project, access: 'read' };
  const pending = await call('preview', { mapping });
  expect(`${name}-preview`, pending.result === 'rule' && pending.rule?.confirmed === false
    && pending.rule.mapping.group_id === group && pending.rule.mapping.project_id === project
    && pending.rule.mapping.access === 'read');
  const result = await call('confirm', { preview_id: pending.rule.id });
  expect(`${name}-confirmed`, result.result === 'rule' && result.rule?.confirmed && result.rule.id === pending.rule.id);
  return result.rule.id;
}

async function assertSupport(api, population, primary, projectRead, directRead, groups, helpers) {
  const { expect } = helpers;
  const project = projectRead.id;
  const { first, second, id } = population;
  const research = groups.find(g => g.label === 'Research');
  const administrators = groups.find(g => g.label === 'Administrators');
  expect('unmapped-names-inert', research && administrators && await projectRead.denied());
  const mapping = { group_id: research.id, project_id: project, access: 'read' };
  const unknown = await primary('preview', { mapping: { ...mapping, group_id: crypto.randomUUID() } });
  expect('unknown-group-refused', unknown.status === 409);
  const preview = await primary('preview', { mapping });
  expect('project-preview-inert', preview.result === 'rule' && !preview.rule.confirmed && await projectRead.denied());
  expect('preview-missing-from-project-list', await projectRead.listed(false));
  const rename = api('PATCH', `Groups/${second.id}`, body(replace('displayName', 'R&D')), second.version);
  expect('scim-group-rename', rename.status === 200 && rename.id === second.id && rename.data.displayName === 'R&D');
  expect('stale-preview-refused', (await primary('confirm', { preview_id: preview.rule.id })).status === 409);
  const latest = await primary();
  expect('group-id-survives-rename', latest.groups.some(g => g.id === research.id && g.label === 'R&D'));
  const rule = await grant(primary, research.id, project, 'project-rule', expect);
  expect('project-rule-allows', await projectRead.allowed());
  expect('project-rule-discoverable', await projectRead.listed(true));
  expect('project-rule-terminal-page', await projectRead.listed(true, 1));
  await grant(primary, administrators.id, project, 'overlap-rule', expect);
  expect('overlap-does-not-duplicate-project', await projectRead.listed(true));
  const withdrawn = await primary('revoke', { rule_id: rule });
  expect('one-support-retained', withdrawn.rule?.confirmed === false && await projectRead.allowed());
  const remove = body({ op: 'remove', path: `members[value eq "${id}"]` });
  const original = api('GET', `Groups/${first.id}`);
  const lost = api('PATCH', `Groups/${first.id}`, remove, original.version);
  expect('last-membership-withdrawn', lost.status === 200 && !lost.data.members.length && await projectRead.denied());
  expect('unsupported-project-hidden', await projectRead.listed(false));
  expect('manual-grant-retained', await directRead());
  await grant(primary, research.id, project, 'restored-rule', expect);
  const current = api('GET', `Groups/${second.id}`);
  const empty = api('PATCH', `Groups/${second.id}`, remove, current.version);
  expect('group-removal-is-not-deactivation', empty.status === 200 && await projectRead.denied() && await directRead());
  const add = body({ op: 'add', path: 'members', value: [{ value: id }] });
  const restored = api('PATCH', `Groups/${second.id}`, add, empty.version);
  expect('membership-restored', restored.status === 200 && await projectRead.allowed());
}

function cleanup(api, foreign, population, expect) {
  const { path, control, first, second } = population;
  const current = api('GET', path);
  const op = crypto.randomUUID();
  const removed = api('DELETE', path, null, current.version, op);
  const replay = api('DELETE', path, null, current.version, op);
  const missing = api('GET', path);
  expect('scim-removed-once', removed.status === 204 && replay.status === 204 && missing.status === 404);
  const other = foreign('GET', `Users/${control.id}`);
  expect('scim-unrelated-person-intact', other.status === 200 && other.data.active && other.version === control.version);
  for (const [index, group] of [first, second].entries()) {
    const currentGroup = api('GET', `Groups/${group.id}`);
    const result = api('DELETE', `Groups/${group.id}`, null, currentGroup.version);
    expect(`scim-group-${index + 1}-removed`, currentGroup.data.members.length === 0 && result.status === 204);
  }
  expect('scim-control-removed', foreign('DELETE', `Users/${control.id}`, null, other.version).status === 204);
}

async function lifecycle(owner, archiveOwner, user, fixture, archive, userId, helpers) {
  const { bound, expect } = helpers;
  const read = async org => {
    const result = await bound(user, 'GET', `${orgs}/${org}`, null);
    return result.status === 200 && result.value?.id === org;
  };
  const denied = async org => (await bound(user, 'GET', `${orgs}/${org}`, null)).status === 403;
  const account = { issuer: archive.issuer, subject: userId };
  const unrelated = await archiveOwner.resource('POST', `${orgs}/${fixture.other}/members`, {
    user_id: userId, issuer: archive.issuer,
    roles: [{ organization_id: fixture.other, resource: 'organization', permissions: 'Read' }],
  }, 'independent-member');
  expect('independent-organization-grant', unrelated.status === 200 && json(unrelated)?.user_id === userId);
  const [api, foreign] = fixture.managed.scim.map(provisioner);
  expect('scim-before-ownership-refused', api('GET', `Users/${crypto.randomUUID()}`).status === 401);
  const [primary, , sealed] = await enrollment(fixture, helpers, owner, archiveOwner);
  const before = await sealed('pull');
  expect('sealed-complete-import', before.state === 'complete' && before.revision === 1
    && before.groups?.length === 1 && before.groups[0].label === 'Research' && before.report.counts.edges === 1);
  expect('sealed-unmapped-denial', await denied(fixture.archive_org));
  await grant(sealed, before.groups[0].id, null, 'sealed-rule', expect);
  expect('sealed-grant', await read(fixture.archive_org));
  const population = createPopulation(api, foreign, expect);
  const observed = await primary();
  expect('scim-import-unresolved', observed.kind === 'Scim' && observed.report?.unresolved === 1
    && observed.groups.length === 2 && !(await primary('check_withdrawal', account)).associated);
  const project = await owner.resource('POST', projects, {
    name: 'Directory scope', owner_type: 'organization', owner_id: fixture.organization, visibility: 'private',
  }, 'managed-project');
  const id = json(project)?.id;
  expect('project-owned-by-organization', project.status === 201 && json(project)?.owner_id === fixture.organization
    && uuid.test(id));
  const get = () => bound(user, 'GET', `${projects}/${id}`, null);
  const listed = async (granted, page = 0) => {
    const path = `${projects}?owner_id=${fixture.organization}&limit=1&cursor=${page}`;
    const { status, value } = await bound(user, 'GET', path, null);
    const visible = granted && page === 0;
    return status === 200 && Array.isArray(value?.data) && value.data.length === Number(visible)
      && (!visible || value.data[0]?.id === id)
      && value.pagination?.total_count === Number(granted)
      && value.pagination.has_more === false && value.pagination.next_cursor === null;
  };
  const projectRead = { id, listed, allowed: async () => (await get()).value?.id === id,
    denied: async () => (await get()).status === 403 };
  const direct = () => read(fixture.organization);
  expect('directory-next-generation', directoryPhase(fixture, 'managed'));
  const interrupted = await sealed('pull');
  const retryAfter = Date.now() + 2050;
  expect('sealed-incomplete', interrupted.state === 'incomplete' && interrupted.revision === before.revision
    && interrupted.groups?.[0]?.id === before.groups[0].id && interrupted.report?.counts?.withdrawals === 0);
  const retained = await sealed();
  const effective = await sealed('check_withdrawal', account);
  expect('sealed-prior-access-retained', retained.state === 'incomplete' && retained.revision === before.revision
    && effective.associated && effective.active && !effective.effective && await read(fixture.archive_org));
  expect('sealed-endpoint-restored', directoryPhase(fixture, 'resume'));
  // The controller spaces starts by two seconds, even after a failed read.
  const remaining = retryAfter - Date.now();
  if (remaining > 0) await new Promise(resolve => setTimeout(resolve, remaining));
  const ldap = await sealed('pull');
  expect('sealed-deactivation', ldap.state === 'complete' && ldap.revision === 2
    && ldap.groups[0].id === before.groups[0].id && ldap.report.counts.withdrawals === 1);
  expect('sealed-live-session-denied', await denied(fixture.archive_org)
    && (await sealed('check_withdrawal', account)).effective);
  const matched = await primary('check_withdrawal', account);
  expect('scim-trusted-correlation', matched.associated && matched.active && !matched.effective && await direct());
  await assertSupport(api, population, primary, projectRead, direct, observed.groups, helpers);
  const current = api('GET', population.path);
  const inactive = api('PATCH', population.path, body(replace('active', false)), current.version);
  expect('scim-deactivated', inactive.status === 200 && inactive.data.active === false);
  expect('blocked-session-loses-direct-and-mapped', await denied(fixture.organization) && await projectRead.denied()
    && (await primary('check_withdrawal', account)).effective);
  expect('withdrawal-hides-project-total-and-cursor', await projectRead.listed(false));
  expect('other-organization-usable', await read(fixture.other));
  const active = api('PATCH', population.path, body(replace('active', true)), inactive.version);
  const stale = api('PATCH', population.path, body(replace('active', false)), inactive.version);
  expect('positive-import-cannot-restore', active.status === 200 && active.data.active && stale.status === 412
    && await denied(fixture.organization));
  const review = await primary('review_recovery', account);
  expect('fresh-recovery-review', review.preview?.affected === 1 && await projectRead.denied());
  const approved = await primary('approve', { review_id: review.preview.id });
  expect('access-recomputed-after-approval', approved.applied_revision === review.preview.revision + 1
    && await projectRead.allowed() && await direct());
  expect('approved-project-discoverable', await projectRead.listed(true));
  cleanup(api, foreign, population, expect);
  expect('removal-blocks-manual-grant', await denied(fixture.organization) && await projectRead.denied());
}

export async function managedDirectory(owner, fixture, entry, userId, helpers) {
  const { bound, expect } = helpers;
  // k6 owns one Chromium context at a time. Both administrators authenticate
  // independently; the user's browser never receives an administrator cookie.
  const adminContext = await browser.newContext();
  const admin = await adminContext.newPage();
  const logout = async page => (await bound(page, 'POST', '/iam/api/browser/logout', {}, 'logout')).status === 204;
  let archive;
  try {
    archive = await setupArchive(admin, fixture, helpers);
    expect('managed-admin-logout', await logout(admin));
  } finally { try { await admin.close(); } finally { await adminContext.close(); } }
  const second = await browserSession(helpers.origin);
  expect('independent-directory-admin', identity(await second.password(fixture.archive_admin, 'archive-operator'),
    fixture.archive_admin, true) && Boolean(second.sessionCookie()));
  const original = await browser.newContext();
  const user = await original.newPage();
  try {
    expect('managed-sign-in', await login(user, entry, 'Annuaire Nova', fixture.second, userId, helpers));
    await linkArchive(user, archive, userId, helpers);
    await lifecycle(owner, second, user, fixture, archive, userId, helpers);
    expect('managed-original-logout', await logout(user));
  } finally { try { await user.close(); } finally { await original.close(); } }
  expect('independent-directory-logout', logoutConfirmed(await second.logout('archive-operator-end')));
  const fresh = await browser.newContext();
  const alternate = await fresh.newPage();
  try {
    expect('alternate-account-sign-in', await login(alternate, archive.entry, 'Annuaire Altair', archive.profile, userId, helpers));
    const read = org => bound(alternate, 'GET', `${orgs}/${org}`, null);
    expect('withdrawals-survive-alternate-login', (await read(fixture.organization)).status === 403
      && (await read(fixture.archive_org)).status === 403 && (await read(fixture.other)).value?.id === fixture.other);
    expect('managed-alternate-logout', await logout(alternate));
  } finally { try { await alternate.close(); } finally { await fresh.close(); } }
}
