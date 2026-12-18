export function check(condition: unknown): asserts condition {
  if (!condition) throw new Error("Invalid administration response");
}

export function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function uuid(value: unknown): value is string {
  return typeof value === "string" && /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(value)
    && value !== "00000000-0000-0000-0000-000000000000";
}

export function positive(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0;
}

export function validLabel(value: unknown): value is string {
  return typeof value === "string" && value !== "" && value.trim() === value
    && new TextEncoder().encode(value).length <= 128 && !/\p{Cc}/u.test(value);
}

export const stateNames = {
  inactive: "Inactive", enabled: "Active", suspended: "Suspendue", revoked: "Révoquée",
};
export const testNames = {
  untested: "à effectuer", pending: "en attente", verified: "réussi", failed: "échoué", expired: "expiré",
};

function policy(value: Record<string, unknown>) {
  const { state, version, generation, revision, configuration_version, active_revision, test_status } = value;
  check(state === "inactive" || state === "enabled" || state === "suspended" || state === "revoked");
  check(test_status === "untested" || test_status === "verified" || test_status === "pending"
    || test_status === "failed" || test_status === "expired");
  check(positive(version) && positive(revision) && positive(configuration_version));
  check(generation === 0 || positive(generation));
  check(active_revision === null || (positive(active_revision) && active_revision <= revision));
  check((state === "enabled") === (active_revision !== null));
  return { state, version, generation, revision, configuration_version, active_revision, test_status } as const;
}

function connection(value: unknown) {
  check(record(value));
  const { connection_id, registration_id, label } = value;
  check(uuid(connection_id) && uuid(registration_id) && validLabel(label));
  return { ...policy(value), connection_id, registration_id, label };
}

function versions(value: unknown): number[] {
  check(Array.isArray(value) && value.every(positive) && new Set(value).size === value.length);
  return value;
}

function registration(value: unknown) {
  check(record(value));
  const { registration_id, protocol, default_version } = value;
  check(uuid(registration_id) && (protocol === "ldap" || protocol === "ad" || protocol === "saml" || protocol === "oidc"));
  check(positive(default_version) && versions(value.configuration_versions).includes(default_version));
  return { registration_id, protocol, default_version };
}

export function parseList(value: unknown) {
  check(record(value) && Array.isArray(value.registrations) && Array.isArray(value.connections));
  return { registrations: value.registrations.map(registration), connections: value.connections.map(connection) };
}

function historyEntry(value: unknown) {
  check(record(value) && positive(value.at));
  return { ...policy(value), at: value.at };
}

export function parseDetail(value: unknown, etag: string | null, id: string) {
  const current = connection(value);
  check(current.connection_id === id && etag === `"${String(current.version)}"`);
  check(record(value) && Array.isArray(value.history));
  return { ...current, configuration_versions: versions(value.configuration_versions), history: value.history.map(historyEntry) };
}

export type Catalogue = ReturnType<typeof parseList>;
export type Detail = ReturnType<typeof parseDetail>;

export function restorable(detail: Detail) {
  return [...new Set(detail.history.filter(row => row.revision === row.active_revision
    && row.revision < detail.revision && detail.configuration_versions.includes(row.configuration_version))
    .map(row => row.revision))];
}

export const actions = {
  created: "Brouillon créé.", drafted: "Nouveau brouillon enregistré.",
  test_started: "Test préparé.", test_finished: "Test terminé.",
  enabled: "Connexion activée.", suspended: "Connexion suspendue.",
  revoked: "Connexion révoquée définitivement.", rolled_back: "Révision restaurée comme nouveau brouillon.",
};
export type Expected = { fact: keyof typeof actions; id: string; connection: string; version: number; test?: string };
export type Result = { connection: string; version: number; status?: "verified" | "failed"; test?: string; expires?: number };

export function parseReceipt(value: unknown, etag: string | null, expected: Expected): Result {
  check(record(value) && value.operation_id === expected.id && value.fact === expected.fact);
  const { connection_id, version, test_id, expires_at, outcome } = value;
  check(uuid(connection_id) && (expected.fact === "created" || connection_id === expected.connection));
  check(positive(version) && version === expected.version + 1 && etag === `"${String(version)}"`);
  const result = { connection: connection_id, version };
  if (expected.fact === "test_started") {
    check(uuid(test_id) && positive(expires_at));
    return { ...result, test: test_id, expires: expires_at };
  }
  if (expected.fact === "test_finished") {
    check(outcome === "Passed" || outcome === "Failed");
    return { ...result, status: outcome === "Passed" ? "verified" : "failed" };
  }
  return result;
}
