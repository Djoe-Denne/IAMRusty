// Real organization owners and a separate, one-use operator channel. The
// browser-bound clients never receive provider credentials or a provider URL.
import http from 'k6/http';
import { Gauge } from 'k6/metrics';
import { scenarioContract } from '../../lib/case-contract.js';
import { observationGauges, observationSummary, recordObservation } from '../../lib/summary.js';
import { campaignTarget } from '../../lib/campaign-target.js';
import { browserSession, identity, json, logoutConfirmed, noStore, record, tokenless } from '../../lib/browser-session.js';

const CASE = 'auth-organization-custody';
const invalidStatus = new Gauge('custody_invalid_status');
const editorFlags = ['empty', 'no_store', 'tokenless', 'content_free'];
const editorGauges = observationGauges('custody_foreign_editor', ['status', ...editorFlags]);
const contract = scenarioContract(CASE);
const target = campaignTarget();
const projectRoot = '/manifesto/api/projects';
const modes = ['shared', 'dedicated', 'enterprise'];
const phases = ['project', 'rotate', 'pause-settlement', 'resume-settlement',
  'refuse', 'allow', 'refuse-job', 'allow-job',
  'dedicated-v2', 'dedicated-v3', 'dedicated-loss', 'editor-grant', 'refuse-summary', 'shared-project', 'allow-summary'];
const uuid = value => typeof value === 'string' && /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(value)
  && value !== '00000000-0000-0000-0000-000000000000';

function inputs() {
  try {
    const raw = open(__ENV.K6_BROWSER_FIXTURE_FILE);
    if (!raw || raw.length > 4096 || __ENV.K6_ORIGIN !== target.origin
        || __ENV.K6_RUN_ID !== target.run_id || !__ENV.K6_SUMMARY_PATH) throw new Error();
    const value = JSON.parse(raw);
    if (value.run_id !== target.run_id || Object.keys(value).sort().join(',') !== 'organizations,other,owner,phases,references,run_id'
        || !Array.isArray(value.organizations) || value.organizations.length !== 3
        || Object.keys(value.references).sort().join(',') !== 'dedicated,enterprise,shared') throw new Error();
    const ids = [...value.organizations, ...modes.map(mode => value.references[mode]), value.owner.id, value.other.id];
    if (!ids.every(uuid) || new Set(ids).size !== ids.length) throw new Error();
    for (const [user, source] of [[value.owner, 'auth-browser-logout'], [value.other, 'owner-attested']]) {
      if (Object.keys(user).sort().join(',') !== 'email,id,password'
          || user.email !== `${target.run_id}-${source}@example.invalid`
          || typeof user.password !== 'string' || user.password.length < 1 || user.password.length > 256) throw new Error();
    }
    const { port, tickets } = value.phases;
    if (!Number.isInteger(port) || port < 1024 || port > 65535
        || !Array.isArray(tickets) || tickets.length !== phases.length || new Set(tickets).size !== tickets.length
        || !tickets.every(item => typeof item === 'string' && /^[\w-]{43}$/.test(item))) throw new Error();
    return value;
  } catch { throw new Error('CUSTODY_FIXTURE_INVALID'); }
}

const fixture = inputs();
const [shared, dedicated, enterprise] = fixture.organizations;
const title = `private-sentinel-${target.run_id}`;
const revised = `updated-${title}`;
const endpoint = org => `/hive/api/organizations/${org}/protection`;
const expect = (name, value) => record(contract, name, value, true);

export const options = {
  scenarios: { [CASE]: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '225s', gracefulStop: '2s' } },
  maxRedirects: 0,
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

function advance(phase) {
  const { port, tickets } = fixture.phases;
  const result = http.post(`http://127.0.0.1:${port}/phase`, tickets[phases.indexOf(phase)], {
    jar: new http.CookieJar(), redirects: 0, timeout: '85s', responseType: 'none',
    headers: { 'Content-Type': 'application/octet-stream' }, tags: { name: 'custody-operator' },
  });
  expect(`operator-${phase}`, result.status === 204);
}

async function login(account, name) {
  const client = await browserSession(target.origin);
  expect(name, identity(await client.password(account, name), account, true) && client.sessionCookie());
  return client;
}

function admin(client, organization, mode) {
  let generation = 0;
  return async (action, fields = {}) => {
    const response = await client.resource(action ? 'POST' : 'GET', endpoint(organization),
      action ? { action, generation, ...fields } : undefined, `custody-${action || 'report'}`);
    const body = json(response);
    if (response.status !== 200 || !tokenless(response) || !noStore(response)
        || body?.organization !== organization || body.mode !== mode
        || !Number.isSafeInteger(body.generation) || body.generation < 1 || body.generation < generation
        || (action && body.generation !== generation + 1)
        || /private-sentinel|vault:v|bao:v|https?:|wrapped|ciphertext|token_file|ca_file|probe/.test(response.body)) {
      invalidStatus.add(response.status);
      throw new Error('CUSTODY_RECEIPT_INVALID');
    }
    generation = body.generation;
    return body;
  };
}

function create(client, org, name) {
  return client.resource('POST', projectRoot, org ? {
    owner_type: 'organization', owner_id: org, name, description: `${name}-description`, visibility: 'private',
  } : { owner_type: 'personal', name, visibility: 'private' }, 'custody-project-create');
}

async function setup(first, second, external) {
  const clients = [admin(first, shared, 'shared'), admin(second, dedicated, 'dedicated'), external];
  for (const [index, call] of clients.entries()) {
    const state = await call();
    expect(`${modes[index]}-setup-required`, state.phase === 'setup_required' && state.reference === null
      && state.generation === 1 && state.verified_at === null && state.dependencies.length === 0);
  }
  const foreign = await first.resource('GET', endpoint(enterprise), undefined, 'foreign-report');
  const change = await first.resource('POST', endpoint(enterprise),
    { action: 'verify', generation: 1, reference: fixture.references.enterprise }, 'foreign-change');
  expect('foreign-admin-denied', foreign.status === 403 && change.status === 403
    && !foreign.body.includes(fixture.references.enterprise));
  const early = await create(second, enterprise, title);
  expect('setup-blocks-project', early.status === 503 && !early.body.includes(title));
  for (const [index, call] of clients.slice(0, 2).entries()) {
    const state = await call('verify');
    expect(`${modes[index]}-ready`, state.phase === 'ready' && state.reference === fixture.references[modes[index]]
      && state.version === 1 && state.last_outcome === 'passed');
  }
  const wrong = await external('verify', { reference: fixture.references.dedicated });
  expect('wrong-scope-stays-closed', wrong.phase === 'setup_required' && wrong.last_outcome === 'binding_required');
  const active = await external('verify', { reference: fixture.references.enterprise });
  expect('enterprise-verified', active.phase === 'ready' && active.reference === fixture.references.enterprise
    && active.verified_at && active.version === 1 && active.last_outcome === 'passed');
  const retained = await external('verify', { reference: fixture.references.shared });
  expect('failed-selection-preserves-key', retained.last_outcome === 'binding_required'
    && retained.phase === 'ready' && retained.reference === active.reference && retained.version === 1);
}

function reads(client, id) {
  const path = `${projectRoot}/${id}`;
  return {
    read: () => client.resource('GET', path, undefined, 'custody-read'),
    find: () => client.resource('GET', `${projectRoot}?owner_id=${enterprise}&search=private-sentinel`,
      undefined, 'custody-search'),
    edit: (name = revised) => client.resource('PUT', path, { name }, 'custody-edit'),
  };
}

async function project(first, second) {
  const created = await create(second, enterprise, title);
  const id = json(created)?.id;
  expect('protected-project-created', created.status === 201 && uuid(id) && json(created).name === title
    && noStore(created) && json(created).owner_id === enterprise);
  advance('project');
  const access = reads(second, id);
  const result = await access.read();
  expect('owner-protected-read', result.status === 200 && noStore(result) && json(result)?.name === title);
  const denied = await reads(first, id).read();
  expect('foreign-content-denied', denied.status === 403 && !denied.body.includes(title));
  const list = await access.find();
  expect('authorized-search', list.status === 200 && noStore(list) && json(list)?.data?.length === 1
    && json(list).data[0].id === id && json(list).data[0].name === title);
  return { ...access, id };
}

function checked(report, snapshot) {
  return report.last_outcome === 'passed' && report.snapshots.some(s => s.id === snapshot && s.verified_at);
}

async function rotation(external, access) {
  const before = crypto.randomUUID();
  const after = crypto.randomUUID();
  const saved = await external('backup', { snapshot: before });
  expect('backup-before-switch', saved.snapshots.some(s => s.id === before && s.records === 1));
  advance('rotate');
  const switched = await external('rotate', { version: 2 });
  expect('new-version-with-old-dependencies', switched.version === 2 && switched.phase === 'ready'
    && switched.dependencies.some(d => d.version === 1 && d.live === 1 && d.backups === 2));
  advance('pause-settlement');
  const interrupted = await access.edit(`pending-${title}`);
  expect('interrupted-confirmation-withholds-text', interrupted.status === 503 && noStore(interrupted)
    && !interrupted.body.includes(title));
  const pending = await access.read();
  expect('unconfirmed-reference-unreadable', pending.status === 503 && noStore(pending)
    && !pending.body.includes(title));
  const inventory = await external();
  expect('preparation-outside-inventory', inventory.phase === 'ready' && inventory.version === 2
    && inventory.dependencies.length === 1 && inventory.dependencies[0].version === 1
    && inventory.dependencies[0].live === 1 && inventory.dependencies[0].historical === 0);
  advance('resume-settlement');
  const recovered = await access.read();
  expect('confirmed-without-resubmission', recovered.status === 200 && noStore(recovered)
    && json(recovered)?.name === `pending-${title}` && json(recovered).description === `${title}-description`);
  const update = await access.edit();
  expect('new-write-preserves-description', update.status === 200 && noStore(update) && json(update)?.name === revised
    && json(update).description === `${title}-description`);
  const current = await external('backup', { snapshot: after });
  expect('distinct-current-and-history', current.dependencies.some(d => d.version === 2 && d.live === 1 && d.historical === 1)
    && current.dependencies.some(d => d.version === 1 && d.historical === 1)
    && current.snapshots.some(s => s.id === after && s.records === 3));
  expect('restore-before-switch', checked(await external('check_backup', { snapshot: before }), before));
  expect('restore-after-switch', checked(await external('check_backup', { snapshot: after }), after));
  return { before, after };
}

async function withdrawal(second, external, access, before) {
  const withdrawn = await external('withdraw');
  expect('explicit-withdrawal', withdrawn.phase === 'withdrawn' && withdrawn.last_outcome === 'passed');
  for (const name of ['read', 'edit', 'find']) {
    const result = await access[name]();
    expect(`withdrawal-${name}`, result.status === 503 && !result.body.includes(title));
  }
  const global = await second.resource('GET', `${projectRoot}?search=private-sentinel&limit=1`,
    undefined, 'custody-withdrawn-search');
  const result = json(global);
  expect('withdrawal-suppresses-unscoped-metadata', global.status === 200 && noStore(global)
    && result?.data?.length === 0 && result.pagination?.total_count === 0
    && result.pagination.has_more === false && result.pagination.next_cursor === null);
  const restore = await second.resource('POST', endpoint(enterprise), {
    action: 'check_backup', generation: withdrawn.generation, snapshot: before,
  }, 'custody-refuse-backup');
  expect('withdrawal-refuses-backup', restore.status === 409);
  const restored = await external('restore');
  expect('verified-restoration', restored.phase === 'ready' && restored.last_outcome === 'passed');
  const advanced = await external('advance');
  expect('resumed-rewrap-retains-backups', advanced.dependencies.some(d =>
    d.version === 1 && !d.live && !d.historical && d.backups === 3));
  expect('recovered-live-version', json(await access.read())?.name === revised);
}

async function externalCutoff(second, external, access) {
  advance('refuse');
  const blocked = await access.read();
  expect('provider-denial-immediate', blocked.status === 503 && !blocked.body.includes(title));
  const status = await external();
  expect('recovery-only', status.phase === 'unavailable' && status.last_outcome === 'provider_refused');
  const refused = await external('restore');
  expect('revalidation-required', refused.phase === 'unavailable' && refused.last_outcome === 'provider_refused');
  const independent = await create(second, dedicated, 'Independent scope');
  const personal = await create(second, null, 'Independent personal project');
  expect('dedicated-still-usable', independent.status === 201 && json(independent)?.owner_id === dedicated);
  expect('personal-still-usable', personal.status === 201 && json(personal)?.owner_id === fixture.other.id);
  advance('allow');
  expect('no-automatic-reopen', (await access.read()).status === 503);
  const resumed = await external('restore');
  expect('positive-test-reopens', resumed.phase === 'ready' && resumed.last_outcome === 'passed');
  expect('original-access-restored', json(await access.read())?.name === revised);
}

async function partialLoss(second) {
  const current = admin(second, dedicated, 'dedicated');
  const original = await current();
  expect('dedicated-first-version-live', original.version === 1 && original.dependencies.some(d => d.live === 1));
  advance('dedicated-v2');
  expect('dedicated-second-version', (await current('rotate', { version: 2 })).version === 2);
  const next = await create(second, dedicated, 'Surviving dedicated content');
  const id = json(next)?.id;
  expect('dedicated-survivor-written', next.status === 201 && uuid(id) && json(next)?.owner_id === dedicated);
  const snapshot = crypto.randomUUID();
  const saved = await current('backup', { snapshot });
  expect('mixed-version-snapshot', saved.snapshots.some(s => s.id === snapshot
    && s.records === 2 && s.remaining === 1 && s.lost === 0));
  advance('dedicated-v3');
  expect('dedicated-third-version', (await current('rotate', { version: 3 })).version === 3);
  advance('dedicated-loss');
  const live = await current('advance');
  expect('rotation-skips-lost-version', live.phase === 'ready' && live.last_outcome === 'passed'
    && live.dependencies.some(d => d.version === 1 && d.destroyed && d.live === 1)
    && live.dependencies.some(d => d.version === 3 && !d.destroyed && d.live === 1));
  const moved = await current('rewrap_backup', { snapshot });
  expect('rotation-preserves-partial-loss', moved.last_outcome === 'passed'
    && moved.snapshots.some(s => s.id === snapshot && s.remaining === 0 && s.lost === 1 && !s.verified_at)
    && moved.dependencies.some(d => d.version === 1 && d.destroyed && d.backups === 1)
    && moved.dependencies.some(d => d.version === 3 && d.backups === 2));
  const incomplete = await current('check_backup', { snapshot });
  expect('lost-dependency-prevents-restore', incomplete.phase === 'ready'
    && incomplete.last_outcome === 'version_destroyed'
    && incomplete.snapshots.some(s => s.id === snapshot && s.lost === 1 && !s.verified_at));
  const survivor = await reads(second, id).read();
  expect('unaffected-project-still-readable', survivor.status === 200 && noStore(survivor)
    && json(survivor)?.name === 'Surviving dedicated content');
  return id;
}

function editor(client, projectId) {
  const path = `${projectRoot}/${projectId}/private-content`;
  return async (name, body, status, verify = () => true) => {
    const response = await client.resource('POST', path, body, name);
    const data = json(response);
    // RustyCog permission middleware returns an empty 403 before the handler.
    // A project-author denial reaches the handler and must have its JSON error.
    const empty = response.body === '';
    const emptyDenial = name === 'foreign-editor-denied' && response.status === 403 && empty;
    const safe = tokenless(response);
    const privateResponse = noStore(response);
    const contentFree = status !== 200 && !/private-sentinel|flowers|YWJj|wrapped|ciphertext/.test(response.body);
    const passed = response.status === status && privateResponse && (emptyDenial || safe)
      && (status === 200 ? verify(data) : contentFree);
    if (name === 'foreign-editor-denied' || !passed) {
      recordObservation(editorGauges, {
        status: response.status, empty, no_store: privateResponse, tokenless: safe, content_free: contentFree,
      });
    }
    expect(name, passed);
    return data;
  };
}

async function exerciseEditor(client, id, revision, prefix) {
  const request = editor(client, id);
  const call = (name, ...args) => request(prefix + name, ...args);
  const saved = value => value?.result === 'saved' && uuid(value.reference?.record) && value.reference.revision === revision;
  const save = async (name, action) => (await call(name, action, 200, saved)).reference;
  const draftAction = { action: 'save_draft', text: `draft-${prefix}${title}` };
  const draft = await save('draft-saved', draftAction);
  const draftRead = { action: 'read_draft', reference: draft };
  await call('draft-read', draftRead, 200, value => value?.result === 'draft' && value.text === draftAction.text);
  const post = { action: 'post_message', text: `${prefix}${title} arrived. Blue flowers opened. Birds left.`,
    attachment: { name: `${prefix}${title}.txt`, data: 'YWJj'.repeat(300) } };
  const reference = await save('message-saved', post);
  const read = { action: 'read_message', reference };
  await call('attachment-restored', read, 200, v => v?.result === 'message' && v.text === post.text
    && v.attachment?.name === post.attachment.name && v.attachment.data === post.attachment.data);
  const query = { action: 'search', reference, query: 'BLUE flowers' };
  await call('encrypted-index-match', query, 200, v => v?.result === 'search' && v.matched === true);
  const prepare = { action: 'prepare_summary', reference, question: 'flowers' };
  const prompt = await save('summary-prepared', prepare);
  const answer = await save('summary-generated', { action: 'run_summary', reference: prompt });
  const output = { action: 'read_summary', reference: answer };
  const correct = v => v?.result === 'summary' && v.text === 'Blue flowers opened.';
  await call('summary-authorized', output, 200, correct);
  return { call, save, draftAction, draftRead, post, read, query, prepare, prompt, output };
}

async function platformControls(first, second, dedicatedProject) {
  // The enterprise provider remains unavailable throughout these operations.
  const sharedProject = await create(first, shared, `shared-${title}`);
  const id = json(sharedProject)?.id;
  expect('shared-project-created', sharedProject.status === 201 && noStore(sharedProject) && uuid(id)
    && json(sharedProject).owner_id === shared && json(sharedProject).name === `shared-${title}`);
  advance('shared-project');
  await exerciseEditor(first, id, 0, 'shared-');
  await exerciseEditor(second, dedicatedProject, 0, 'dedicated-');
  const report = admin(first, shared, 'shared');
  const state = await report();
  const snapshot = crypto.randomUUID();
  const captured = await report('backup', { snapshot });
  expect('shared-materials-snapshot', state.reference === fixture.references.shared && state.phase === 'ready'
    && state.dependencies.some(d => d.version === 1 && d.live === 10 && d.historical === 0)
    && captured.snapshots.some(s => s.id === snapshot && s.records === 10));
  expect('shared-materials-snapshot-verified', checked(await report('check_backup', { snapshot }), snapshot));
}

async function materials(first, second, external, id, unrelated) {
  const { call, save, draftAction, draftRead, post, read, query, prepare, prompt, output } =
    await exerciseEditor(second, id, 2, '');
  await editor(first, id)('foreign-editor-denied', read, 403);
  await editor(second, unrelated)('cross-organization-record-denied',
    { action: 'read_message', reference: { record: read.reference.record, revision: 0 } }, 503);
  await call('purpose-substitution-denied', { action: 'read_message', reference: draftRead.reference }, 503);
  await call('encrypted-index-miss', { ...query, query: 'blue absent' }, 200, v => v?.result === 'search' && v.matched === false);
  const member = await second.resource('POST', `${projectRoot}/${id}/members`,
    { user_id: fixture.owner.id, permission: 'write', resource: 'project' }, 'second-editor');
  expect('second-editor-added', member.status === 201 && json(member)?.user_id === fixture.owner.id);
  advance('editor-grant');
  const collaborator = editor(first, id);
  await collaborator('second-editor-can-read-message', read, 200,
    v => v?.result === 'message' && v.text === post.text && v.attachment?.data === post.attachment.data);
  for (const [name, action] of [['draft', draftRead], ['job', { action: 'run_summary', reference: prompt }], ['answer', output]]) {
    const receipt = await collaborator(`second-editor-denied-${name}`, action, 403);
    if (!receipt?.error?.includes('Author required')) throw new Error('EXPECTED_AUTHOR_DENIAL');
  }
  const pending = await save('distinct-pending-summary', { ...prepare, question: 'birds' });
  const job = { action: 'run_summary', reference: pending };
  const snapshot = crypto.randomUUID();
  const captured = await external('backup', { snapshot });
  expect('materials-snapshot', captured.snapshots.some(s => s.id === snapshot && s.records === 13));
  expect('materials-snapshot-verified', checked(await external('check_backup', { snapshot }), snapshot));

  // Only the encrypted job reference crosses the operator's withdrawal.
  advance('refuse-summary');
  await call('deferred-summary-denied', job, 503);
  const state = await external();
  expect('processing-provider-refused', state.phase === 'unavailable' && state.last_outcome === 'provider_refused');
  for (const action of [draftRead, read, draftAction, post, query, prepare, output]) {
    await call(`refused-${action.action.replace(/_/g, '-')}`, action, 503);
  }
  await platformControls(first, second, unrelated);
  advance('allow-summary');
  await call('summary-stays-closed', job, 503);
  const restored = await external('restore');
  expect('summary-positive-restoration', restored.phase === 'ready' && restored.last_outcome === 'passed');
  const fresh = await save('resumed-summary-generated', job);
  await call('resumed-summary-authorized', { ...output, reference: fresh }, 200,
    v => v?.result === 'summary' && v.text === 'Birds left.' && fresh.record !== output.reference.record);
  expect('materials-restore-rechecked', checked(await external('check_backup', { snapshot }), snapshot));
}

async function queuedVerification(external, snapshot) {
  const ready = await external();
  const verified = ready.snapshots.find(item => item.id === snapshot)?.verified_at;
  // Hold only the snapshot reference until the operator's independent
  // withdrawal has committed. Obtain the operation proof when the job runs.
  let release;
  const pending = new Promise(resolve => { release = resolve; })
    .then(() => external('check_backup', { snapshot }));
  advance('refuse-job');
  release();
  const blocked = await pending;
  expect('queued-backup-refused', ready.phase === 'ready' && verified
    && blocked.phase === 'unavailable' && blocked.last_outcome === 'provider_refused'
    && blocked.history[0]?.operation === 'check_backup'
    && blocked.snapshots.some(item => item.id === snapshot && item.verified_at === verified));
  advance('allow-job');
  const restored = await external('restore');
  expect('queued-recovery-verified', restored.phase === 'ready' && restored.last_outcome === 'passed'
    && restored.history[0]?.operation === 'restore' && restored.reference === ready.reference);
}

export default async function () {
  contract.start();
  const first = await login(fixture.owner, 'first-administrator');
  const second = await login(fixture.other, 'second-administrator');
  const external = admin(second, enterprise, 'enterprise');
  await setup(first, second, external);
  const access = await project(first, second);
  const { before, after } = await rotation(external, access);
  await withdrawal(second, external, access, before);
  await externalCutoff(second, external, access);
  await queuedVerification(external, after);
  const moved = await external('rewrap_backup', { snapshot: after });
  expect('one-archive-still-depends-on-old-key', moved.dependencies.some(d => d.version === 1 && d.backups === 2));
  expect('rewrapped-snapshot-verified', checked(await external('check_backup', { snapshot: after }), after));
  expect('retained-snapshot-verified', checked(await external('check_backup', { snapshot: before }), before));
  const final = await external();
  expect('dated-audit', ['verify', 'rotate', 'withdraw', 'restore', 'advance', 'read'].every(action =>
    final.history.some(row => row.operation === action && row.at && row.outcome)));
  const survivor = await partialLoss(second);
  await materials(first, second, external, access.id, survivor);
  expect('first-session-ended', logoutConfirmed(await first.logout('first-custody-end')));
  expect('second-session-ended', logoutConfirmed(await second.logout('second-custody-end')));
  contract.finish();
}

export function handleSummary(data) {
  const summary = contract.summary(data);
  const editorResult = observationSummary(data, editorGauges, {}, editorFlags);
  if (editorResult) {
    summary[`${__ENV.K6_SUMMARY_PATH}.editor.json`] = JSON.stringify({
      case: CASE, run_id: __ENV.K6_RUN_ID, ...editorResult,
    });
  }
  const status = data.metrics.custody_invalid_status?.values?.value;
  if (Number.isInteger(status)) {
    summary[`${__ENV.K6_SUMMARY_PATH}.custody.json`] = JSON.stringify({ case: CASE, run_id: __ENV.K6_RUN_ID, status });
  }
  return summary;
}
