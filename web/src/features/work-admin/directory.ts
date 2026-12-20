import { validate, type Scope } from "./administration";
import { check, positive, record, uuid } from "./contract";

export type Enrollment = { enrollment_id: string; profile_id: string; binding_id: string };
export type Mapping = { group_id: string; project_id: string | null; access: "read" | "write" };
export type Rule = { id: string; confirmed: boolean; revision: number; mapping: Mapping };
export type Account = { issuer: string; subject: string };
export type Change =
  | ({ action: "enroll" } & Enrollment)
  | { action: "pull" }
  | { action: "preview"; mapping: Mapping }
  | { action: "confirm"; preview_id: string }
  | { action: "revoke"; rule_id: string }
  | ({ action: "check_withdrawal" | "review_recovery" } & Account)
  | { action: "review_empty" | "settle" }
  | { action: "approve"; review_id: string };

export const sourceNames = { Ldap: "LDAP", Ad: "Active Directory", Scim: "SCIM 2.0" };
export const stateLabels = {
  ready: "En attente de la première synchronisation", reading: "Synchronisation en cours",
  complete: "Synchronisation terminée", incomplete: "Synchronisation incomplète",
  review: "Import vide à examiner", stale: "Import dépassé",
};
type Group = { id: string; label: string };
type Report = { people: number; groups: number; edges: number; withdrawals: number; unresolved: number };
export type Publication = {
  result: "status"; kind: keyof typeof sourceNames; profile_id: string; binding_id: string;
  state: keyof typeof stateLabels; revision: number; cursor: number; report: Report | null;
  groups: Group[]; rules: Rule[]; pending_approval: boolean;
};
export type Directory = Publication | { result: "enrollment"; pending: Enrollment | null };
export type Withdrawal = { effective: boolean; associated: boolean; active: boolean };
export type Review = { id: string; revision: number; affected: number };
export type Response =
  | Directory
  | { result: "managed" }
  | { result: "rule"; rule: Rule }
  | { result: "review"; preview: Review }
  | ({ result: "withdrawal" } & Withdrawal)
  | { result: "resolution"; applied_revision: number | null };

function count(value: unknown): value is number {
  return value === 0 || positive(value);
}

function enrollment(value: unknown): Enrollment {
  check(record(value));
  const { enrollment_id, profile_id, binding_id } = value;
  check(uuid(enrollment_id) && uuid(profile_id) && uuid(binding_id));
  return { enrollment_id, profile_id, binding_id };
}

function rule(value: unknown): Rule {
  check(record(value));
  const { id, confirmed, revision, mapping } = value;
  check(uuid(id) && typeof confirmed === "boolean" && positive(revision) && record(mapping));
  const { group_id, project_id, access } = mapping;
  check(uuid(group_id) && (project_id === null || uuid(project_id)) && (access === "read" || access === "write"));
  return { id, confirmed, revision, mapping: { group_id, project_id, access } };
}

function group(value: unknown): Group {
  check(record(value));
  const { id, label } = value;
  check(uuid(id) && typeof label === "string" && label.trim() && label.length <= 1024 && !/\p{Cc}/u.test(label));
  return { id, label };
}

function report(value: unknown, revision: number): Report | null {
  if (revision === 0) {
    check(value === null);
    return null;
  }
  check(record(value) && value.revision === revision && record(value.counts) && count(value.unresolved));
  const { people, groups, edges, withdrawals } = value.counts;
  check(count(people) && count(groups) && count(edges) && count(withdrawals));
  return { people, groups, edges, withdrawals, unresolved: value.unresolved };
}

function known<T extends object>(labels: T, value: unknown): value is keyof T {
  return typeof value === "string" && Object.hasOwn(labels, value);
}

export function parseDirectory(value: unknown): Directory {
  check(record(value));
  if (value.result === "enrollment") {
    return { result: "enrollment", pending: value.pending === null ? null : enrollment(value.pending) };
  }
  const { kind, state, revision, cursor, pending_approval, profile_id, binding_id } = value;
  check(value.result === "status" && known(sourceNames, kind) && known(stateLabels, state));
  check(count(revision) && count(cursor) && typeof pending_approval === "boolean");
  check(uuid(profile_id) && uuid(binding_id) && Array.isArray(value.groups) && value.groups.length <= 4096);
  check(Array.isArray(value.rules) && value.rules.length <= 1024);
  const groups = value.groups.map(group);
  const rules = value.rules.map(rule);
  check(new Set(groups.map(g => g.id)).size === groups.length);
  check(new Set(rules.map(r => r.id)).size === rules.length && rules.every(r => r.confirmed && r.revision <= revision));
  return { result: "status", kind, state, revision, cursor, pending_approval, profile_id, binding_id,
    report: report(value.report, revision), groups, rules };
}

function ruleReceipt(value: Record<string, unknown>, change: Extract<Change, { action: "preview" | "confirm" | "revoke" }>,
  current: Publication): Rule {
  check(value.result === "rule");
  const result = rule(value.rule);
  if (change.action === "preview") {
    check(!result.confirmed && result.revision === current.revision
      && result.mapping.group_id === change.mapping.group_id && result.mapping.access === change.mapping.access
      && result.mapping.project_id === change.mapping.project_id);
  } else if (change.action === "confirm") {
    check(result.confirmed && result.id === change.preview_id && result.revision === current.revision);
  } else {
    check(!result.confirmed && result.id === change.rule_id);
  }
  return result;
}

export function parseChange(value: unknown, change: Change, current: Directory): Response {
  check(record(value));
  if (change.action === "enroll") {
    const result = enrollment(value);
    check(current.result === "enrollment" && value.result === "managed" && result.profile_id === change.profile_id
      && result.binding_id === change.binding_id && result.enrollment_id === change.enrollment_id);
    return { result: "managed" };
  }
  check(current.result === "status");
  switch (change.action) {
    case "pull": {
      const next = parseDirectory(value);
      check(next.result === "status" && next.profile_id === current.profile_id && next.binding_id === current.binding_id
        && next.kind === current.kind && next.revision >= current.revision && next.cursor >= current.cursor);
      return next;
    }
    case "preview":
    case "confirm":
    case "revoke":
      return { result: "rule", rule: ruleReceipt(value, change, current) };
    case "check_withdrawal": {
      const { effective, active, associated } = value;
      check(value.result === "withdrawal" && typeof effective === "boolean" && typeof active === "boolean"
        && typeof associated === "boolean");
      return { result: "withdrawal", effective, active, associated };
    }
    case "review_empty":
    case "review_recovery": {
      check(value.result === "review" && record(value.preview));
      const { id, affected, revision } = value.preview;
      check(uuid(id) && positive(affected) && revision === current.revision
        && (change.action === "review_empty" || affected === 1));
      return { result: "review", preview: { id, affected, revision } };
    }
    case "approve":
    case "settle": {
      const { applied_revision } = value;
      check(value.result === "resolution" && (positive(applied_revision)
        || (change.action === "settle" && applied_revision === null)));
      return { result: "resolution", applied_revision };
    }
  }
}

export async function loadDirectory(scope: Scope, signal: AbortSignal): Promise<Directory> {
  check(uuid(scope.organization));
  const reply = await scope.directory(scope.bindingKeyId, scope.organization, signal);
  signal.throwIfAborted();
  return parseDirectory(validate(reply));
}

export async function changeDirectory(scope: Scope, signal: AbortSignal, current: Directory, change: Change) {
  check(uuid(scope.organization));
  const reply = await scope.directory(scope.bindingKeyId, scope.organization, signal, change);
  signal.throwIfAborted();
  return parseChange(validate(reply), change, current);
}
