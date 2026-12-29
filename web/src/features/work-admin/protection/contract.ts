import { check, positive, record, uuid } from "../contract";

export const choices = {
  shared: {
    name: "Clé partagée",
    detail: "oodhive gère une clé commune. Chaque organisation garde son propre contexte de chiffrement.",
  },
  dedicated: {
    name: "Clé dédiée",
    detail: "oodhive gère une clé réservée à cette organisation. Elle doit être provisionnée avant le premier usage.",
  },
  enterprise: {
    name: "Clé de mon entreprise",
    detail: "Votre entreprise contrôle la clé et sa disponibilité dans son service de gestion de clés (KMS).",
  },
};

export const phases = {
  setup_required: "Configuration à terminer", ready: "Protection active",
  unavailable: "Clé indisponible", withdrawn: "Accès retiré", lost: "Version de clé détruite",
};

export const operations = {
  created: "Création", verify: "Vérification de la clé", rotate: "Changement de version",
  advance: "Poursuite de la rotation", withdraw: "Retrait", restore: "Rétablissement",
  backup: "Sauvegarde", check_backup: "Test de restauration", rewrap_backup: "Rotation de sauvegarde",
  read: "Lecture", write: "Écriture",
};

export const outcomes = {
  setup_required: "Vérification initiale requise",
  passed: "Opération réussie",
  denied: "Accès refusé",
  conflict: "État ou version incompatible. Actualisez les informations.",
  binding_required: "Référence non approuvée pour cette organisation. Vérifiez le mode et la référence avec votre administrateur.",
  provider_refused: "Le service de clés a refusé l’accès. Vérifiez les autorisations accordées à oodhive.",
  provider_unavailable: "Service de clés indisponible. Vérifiez sa disponibilité avant de réessayer.",
  version_destroyed: "Version détruite. Les données qui en dépendent sont irrécupérables.",
  verification_failed: "Vérification impossible. Faites contrôler la clé et l’intégrité des données.",
  writer_unavailable: "Stockage indisponible. Actualisez avant de réessayer.",
  scope_limit: "Une sauvegarde doit contenir entre 1 et 64 enregistrements. Limite de 32 sauvegardes par organisation.",
};

export type Mode = keyof typeof choices;
export type Creation = { name: string; slug: string; protection: { mode: Mode; intent: string } };
export type Change =
  | { action: "verify"; reference?: string }
  | { action: "rotate"; version: number }
  | { action: "advance" | "withdraw" | "restore" }
  | { action: "backup" | "check_backup" | "rewrap_backup"; snapshot: string };
export type RequestProtection = (
  key: string, organization: string | null, signal: AbortSignal, body?: unknown,
) => Promise<{ status: number; value: unknown }>;

export function named<T extends object>(labels: T, key: unknown): key is keyof T {
  return typeof key === "string" && Object.hasOwn(labels, key);
}

function fields(value: unknown, keys: string): asserts value is Record<string, unknown> {
  const expected = keys.split(" ");
  check(record(value) && Object.keys(value).length === expected.length
    && expected.every(key => Object.hasOwn(value, key)));
}

function time(value: unknown): value is string {
  return typeof value === "string" && /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d{1,9})?Z$/.test(value)
    && Number.isFinite(Date.parse(value));
}

export function keyVersion(value: unknown): value is number {
  return positive(value) && value <= 2147483647;
}

function count(value: unknown): value is number {
  return value === 0 || positive(value);
}

export function publicName(value: string) {
  return value !== "" && value.trim() === value && new TextEncoder().encode(value).length <= 255
    && !/[\p{Cc}\p{Cs}\p{Bidi_Control}]/u.test(value);
}

export function publicSlug(value: string) {
  return value.length <= 100 && /^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(value);
}

export function createdOrganization(value: unknown, actor: string, request: Creation) {
  fields(value, "archived avatar_url created_at description id is_owner member_count name owner_user_id role_count settings slug updated_at user_role");
  fields(value.settings, "protection visibility");
  check(uuid(value.id) && value.owner_user_id === actor && value.is_owner === true && value.archived === false
    && value.settings.visibility === "Private" && value.settings.protection === request.protection.mode
    && value.name === request.name && value.slug === request.slug && value.description === null
    && value.avatar_url === null && value.user_role === null && count(value.member_count) && count(value.role_count)
    && time(value.created_at) && time(value.updated_at));
  return value.id;
}

function dependency(value: unknown) {
  fields(value, "backups destroyed historical live version");
  const { version, live, historical, backups, destroyed } = value;
  check(keyVersion(version) && count(live) && count(historical) && count(backups) && typeof destroyed === "boolean");
  return { version, live, historical, backups, destroyed };
}

function snapshot(value: unknown) {
  fields(value, "created_at id lost records remaining verified_at");
  const { id, lost, records, remaining, created_at, verified_at } = value;
  check(uuid(id) && positive(records) && records <= 64 && time(created_at) && (verified_at === null || time(verified_at)));
  check(count(remaining) && count(lost) && remaining + lost <= records + 1 && (lost === 0 || verified_at === null));
  return { id, lost, records, remaining, created_at, verified_at };
}

function observation(value: unknown) {
  fields(value, "at operation outcome reference version");
  const { at, operation, outcome, reference, version } = value;
  check(time(at) && named(operations, operation) && named(outcomes, outcome)
    && ((reference === null && version === null) || (uuid(reference) && keyVersion(version))));
  return { at, operation, outcome, reference, version };
}

function rows<T>(value: unknown, parse: (row: unknown) => T, limit: number) {
  check(Array.isArray(value) && value.length <= limit);
  return value.map(parse);
}

export function protectionReport(value: unknown, organization: string) {
  fields(value, "dependencies generation history last_outcome mode organization phase reference snapshots verified_at version");
  const { generation, mode, phase, reference, version, verified_at, last_outcome } = value;
  check(uuid(organization) && value.organization === organization && positive(generation)
    && named(choices, mode) && named(phases, phase) && named(outcomes, last_outcome));
  check((phase === "setup_required" && reference === null && version === null && verified_at === null)
    || (phase !== "setup_required" && uuid(reference) && keyVersion(version) && time(verified_at)));
  const dependencies = rows(value.dependencies, dependency, 1024);
  const snapshots = rows(value.snapshots, snapshot, 32);
  const history = rows(value.history, observation, 32);
  check(history[0]?.outcome === last_outcome && history[0].reference === reference && history[0].version === version);
  check(new Set(snapshots.map(row => row.id)).size === snapshots.length
    && new Set(dependencies.map(row => row.version)).size === dependencies.length);
  check(dependencies.every(row => version !== null && row.version <= version)
    && dependencies.reduce((n, row) => n + row.backups, 0) === snapshots.reduce((n, row) => n + row.records + 1, 0));
  const lost = dependencies.filter(row => row.destroyed).reduce((n, row) => n + row.backups, 0);
  const remaining = dependencies.filter(row => !row.destroyed && row.version !== version)
    .reduce((n, row) => n + row.backups, 0);
  check(lost === snapshots.reduce((n, row) => n + row.lost, 0)
    && remaining === snapshots.reduce((n, row) => n + row.remaining, 0));
  return { organization, generation, mode, phase, reference, version, verified_at, last_outcome, dependencies, snapshots, history };
}

export type Report = ReturnType<typeof protectionReport>;

/** Bind a successful mutation to the exact state and action the administrator reviewed. */
export function receipt(value: unknown, previous: Report, change: Change) {
  const next = protectionReport(value, previous.organization);
  check(next.mode === previous.mode && next.generation === previous.generation + 1
    && next.history[0]?.operation === change.action);
  if (previous.reference !== null) check(next.reference === previous.reference);
  if (next.last_outcome !== "passed") {
    check(next.version === previous.version && next.reference === previous.reference);
    return next;
  }
  check(next.phase === (change.action === "withdraw" ? "withdrawn" : "ready"));
  if (change.action === "verify" && change.reference) check(next.reference === change.reference);
  if (change.action === "rotate") check(next.version === change.version);
  else if (previous.version !== null) check(next.version === previous.version);
  if ("snapshot" in change) {
    const saved = next.snapshots.find(item => item.id === change.snapshot);
    check(saved && (change.action !== "check_backup" || saved.verified_at !== null));
  }
  return next;
}
