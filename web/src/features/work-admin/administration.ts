import {
  actions, check, parseDetail, parseList, parseReceipt, positive, record, uuid,
  type Expected, type Result,
} from "./contract";

type Body = Record<string, string | number>;
type Write = { id: string; version: number; body: Body };
type Reply = { status: number; etag: string | null; value: unknown };
export type Actor = { id: string; bindingKeyId: string };
export type Transport = {
  directory: (key: string, organization: string, signal: AbortSignal, body?: unknown) => Promise<Reply>;
  request: (key: string, path: string, signal: AbortSignal, change?: Write) => Promise<Reply>;
  start: (key: string, test: string, signal: AbortSignal) => Promise<string>;
};
export type Scope = Actor & Transport & { organization: string };
export type PendingTest = Actor & {
  organization: string; connection: string; version: number; test: string; expires: number;
};
export const testKey = "oodhive.work-admin.test";
export const now = () => Math.floor(Date.now() / 1000);

export class Problem extends Error {
  constructor(message: string, readonly status = 0) { super(message); }
}

export function readTest(raw: string, actor: Actor, time: number): PendingTest {
  const value: unknown = JSON.parse(raw);
  check(record(value));
  const { id, bindingKeyId, organization, connection, test, version, expires } = value;
  if (actor.id !== id || actor.bindingKeyId !== bindingKeyId) {
    throw new Problem("Ce test appartient à une autre session. Revenez au compte et à l’onglet de départ.");
  }
  check(uuid(organization) && uuid(connection) && uuid(test) && positive(version) && positive(expires));
  if (expires <= time) throw new Problem("Ce test a expiré. Lancez un nouveau test depuis l’organisation.");
  return { id, bindingKeyId, organization, connection, test, version, expires };
}

const refusals = new Map([
  [400, "Informations refusées. Vérifiez les champs."],
  [401, "Session expirée. Reconnectez-vous."],
  [403, "Administration refusée pour cette organisation."],
  [404, "Ressource introuvable dans cette organisation."],
  [409, "Version ou état incompatible. Actualisez avant de réessayer."],
  [429, "Trop de demandes. Patientez avant de réessayer."],
]);
export function validate(response: Reply, status = 200) {
  if (response.status !== status) {
    throw new Problem(refusals.get(response.status) ?? "Service indisponible. Réessayez plus tard.", response.status);
  }
  return response.value;
}

function request(scope: Scope, suffix: string, signal: AbortSignal, change?: Write) {
  check(uuid(scope.organization));
  const base = `/hive/api/organizations/${scope.organization}/work-connections`;
  return scope.request(scope.bindingKeyId, base + suffix, signal, change);
}

export async function catalogue(scope: Scope, signal: AbortSignal) {
  return parseList(validate(await request(scope, "", signal)));
}

export async function detail(scope: Scope, id: string, signal: AbortSignal) {
  check(uuid(id));
  const response = await request(scope, `/${id}`, signal);
  return parseDetail(validate(response), response.etag, id);
}

type ReferenceAction = { fact: "issue" | "withdraw"; id: string; expires: number };
export type Pending = Expected | ReferenceAction;
export type Change =
  | { fact: "created"; registration: string; label: string }
  | { fact: "test_finished"; pending: PendingTest }
  | { fact: "drafted" | "test_started" | "enabled" | "suspended" | "revoked" | "rolled_back";
    connection: string; version: number; body: Body }
  | ReferenceAction;

const suffixes = {
  drafted: "revisions", test_started: "test", enabled: "enable",
  suspended: "suspend", revoked: "revoke", rolled_back: "rollback",
};

function prepare(change: Change): { expected: Pending; path: string; body: Body } {
  const id = crypto.randomUUID();
  switch (change.fact) {
    case "created": return {
      expected: { id, fact: change.fact, connection: "", version: 0 }, path: "",
      body: { registration_id: change.registration, label: change.label },
    };
    case "test_finished": {
      const { connection, version, test, expires } = change.pending;
      if (expires <= now()) throw new Problem("Test expiré. Lancez un nouveau test.");
      return { expected: { id, fact: change.fact, connection, version, test }, path: `/${connection}/tests/${test}/finish`, body: {} };
    }
    case "issue":
    case "withdraw":
      return {
        expected: change, path: change.fact === "issue" ? "/references" : `/references/${change.id}/revoke`,
        body: change.fact === "issue" ? { expires_at: change.expires } : {},
      };
    case "drafted":
    case "test_started":
    case "enabled":
    case "suspended":
    case "revoked":
    case "rolled_back": return {
      expected: { id, fact: change.fact, version: change.version, connection: change.connection },
      path: `/${change.connection}/${suffixes[change.fact]}`, body: change.body,
    };
  }
}

// Keep only redacted selectors in the initiating tab, never labels, entries or provider URLs.
function journal(scope: Scope) {
  return `oodhive.work-admin.operation:${scope.id}:${scope.bindingKeyId}:${scope.organization}`;
}

export function outstanding(scope: Scope): Pending | null {
  const saved = sessionStorage.getItem(journal(scope));
  if (saved === null) return null;
  const value: unknown = JSON.parse(saved);
  check(record(value));
  const { fact, id, connection, version, expires } = value;
  check(uuid(id));
  if (fact === "issue" || fact === "withdraw") {
    check(typeof expires === "number");
    check(fact === "issue" ? positive(expires) : expires === 0);
    return { fact, id, expires };
  }
  check(fact === "created" || fact === "test_finished" || fact === "drafted" || fact === "enabled"
    || fact === "test_started" || fact === "suspended" || fact === "revoked" || fact === "rolled_back");
  check(typeof connection === "string" && typeof version === "number");
  check(fact === "created" ? connection === "" && version === 0 : uuid(connection) && positive(version));
  if (fact === "test_finished") {
    check(uuid(value.test));
    return { id, fact, version, connection, test: value.test };
  }
  return { id, fact, version, connection };
}

// Recovery may finish long after another organization started a Test in this tab.
export function discardTest(scope: Scope, expected: { connection: string; version: number; test?: string }) {
  const raw = sessionStorage.getItem(testKey);
  if (!raw || !expected.test) return;
  let active: PendingTest;
  try {
    // Validate identity and binding, even when the completed Test has since expired.
    active = readTest(raw, scope, 0);
  } catch {
    return;
  }
  if (active.organization === scope.organization && active.test === expected.test
    && active.connection === expected.connection && active.version === expected.version) sessionStorage.removeItem(testKey);
}

export function clearPending(scope: Scope) {
  sessionStorage.removeItem(journal(scope));
}

export type Outcome = {
  message: string; failed?: boolean; connection?: string; test?: PendingTest;
  reference?: { id: string; expires: number; entry?: string };
};

function committed(scope: Scope, expected: Expected, result: Result): Outcome {
  const { connection, version, status, test, expires } = result;
  const outcome: Outcome = { connection, message: actions[expected.fact] };
  if (test && expires) {
    const { organization, bindingKeyId, id } = scope;
    outcome.test = { organization, bindingKeyId, id, test, expires, version, connection };
    sessionStorage.setItem(testKey, JSON.stringify(outcome.test));
  }
  if (status) {
    discardTest(scope, expected);
    outcome.failed = status === "failed";
    outcome.message = outcome.failed ? "Échec du test. La configuration active reste inchangée."
      : "Test réussi. L’activation reste une étape distincte.";
  }
  clearPending(scope);
  return outcome;
}

function reference(scope: Scope, expected: ReferenceAction, response: Reply): Outcome {
  const value = validate(response, expected.fact === "issue" && response.status === 201 ? 201 : 200);
  check(record(value) && value.reference_id === expected.id);
  const { id, expires } = expected;
  let outcome: Outcome;
  if (expected.fact === "withdraw") {
    check(value.status === "revoked");
    outcome = { message: "Référence révoquée." };
  } else if (response.status === 201) {
    check(value.status === "issued" && typeof value.entry === "string" && /^[\w-]{43}$/.test(value.entry));
    outcome = { message: "Référence créée.", reference: { id, expires, entry: value.entry } };
  } else {
    check(value.status === "already_issued");
    outcome = { message: "Référence déjà émise. Lien non récupérable : révoquez la référence puis recréez-la.",
      reference: { id, expires } };
  }
  clearPending(scope);
  return outcome;
}

function parseChange(response: Reply, expected: Expected): Result {
  const { fact, version, connection } = expected;
  if (fact === "test_finished") {
    const value = validate(response);
    check(record(value) && (value.status === "verified" || value.status === "failed"));
    check(response.etag === `"${String(version + 1)}"`);
    return { status: value.status, connection, version: version + 1 };
  }
  const created = fact === "created" || fact === "drafted" || fact === "rolled_back";
  let status = 200;
  if (created) status = 201;
  else if (fact === "test_started") status = 202;
  return parseReceipt(validate(response, status), response.etag, expected);
}

export async function mutate(scope: Scope, change: Change, signal: AbortSignal): Promise<Outcome> {
  if (change.fact === "test_finished") {
    const active = readTest(sessionStorage.getItem(testKey) ?? "", scope, now());
    if (active.organization !== scope.organization || active.test !== change.pending.test
      || active.connection !== change.pending.connection || active.version !== change.pending.version) {
      throw new Problem("Le test de cet onglet a changé. Revenez à l’organisation.");
    }
  }
  const { expected, path, body } = prepare(change);
  const version = "version" in expected ? expected.version : 0;
  sessionStorage.setItem(journal(scope), JSON.stringify(expected));
  const response = await request(scope, path, signal, { id: expected.id, version, body });
  signal.throwIfAborted();
  if (refusals.has(response.status)) clearPending(scope);
  if ("expires" in expected) return reference(scope, expected, response);
  return committed(scope, expected, parseChange(response, expected));
}

export async function recover(scope: Scope, pending: Pending, signal: AbortSignal) {
  // References have no connection receipt. Explicit replay uses the same scoped ID and expiry.
  if ("expires" in pending) return mutate(scope, pending, signal);
  const response = await request(scope, `/operations/${pending.id}`, signal);
  signal.throwIfAborted();
  const receipt = parseReceipt(validate(response), response.etag, pending);
  return committed(scope, pending, receipt);
}
