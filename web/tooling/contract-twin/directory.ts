import { randomUUID } from "node:crypto";
import { isRecord, NIL_UUID } from "./validator.ts";

type Registration = { enrollment_id: string; profile_id: string; binding_id: string };
type Mapping = { group_id: string; project_id: string | null; access: "read" | "write" };
type Rule = { id: string; mapping: Mapping; revision: number; confirmed: boolean };
type Reply = { status: number; body?: unknown };
const groups = [
  { id: "46f4783b-7334-48b3-aabb-6f9cd7ef01f9", label: "Recherche" },
  { id: "89c03aeb-3cb6-4668-82ab-efab231710c9", label: "Administrateurs" },
];
const sources = [
  { kind: "Ldap", profile: "8dfe9c39-c05a-4f4f-8221-411c6845fc35", population: "379091c7-f765-416a-bee6-dd05b37fd17b" },
  { kind: "Ad", profile: "405505b7-dc9b-49fb-9cb6-afc9730045a8", population: "aa24e329-5a6b-47bd-8ce7-76a8c94fb986" },
  { kind: "Scim", profile: "f142f438-d0d1-432b-84d4-0dd2265fd229", population: "ab9db609-f004-49b2-9282-331647fc3e97" },
] as const;
const conflict = { status: 409 };
const denied = { status: 403 };
function validId(id: unknown): id is string {
  return typeof id === "string" && id !== NIL_UUID && /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(id);
}

/** Synthetic directory for browser behavior only. Live authority is qualified by the deployment tests. */
export class TwinDirectory {
  private registration: Registration | null = null;
  private kind?: (typeof sources)[number]["kind"];
  interruptNext: "enroll" | "check_withdrawal" | null = null;
  private revision = 7;
  private state = "incomplete";
  private blocked = true;
  private empty = false;
  private review: { id: string; revision: number; empty: boolean } | null = null;
  private rules = new Map<string, Rule>();

  report(): Reply {
    if (!this.kind || !this.registration) return { status: 200, body: { result: "enrollment", pending: this.registration } };
    const revision = this.revision;
    const { profile_id, binding_id } = this.registration;
    return { status: 200, body: {
      result: "status", kind: this.kind, profile_id, binding_id, state: this.state,
      cursor: revision, revision, pending_approval: false,
      groups: this.empty ? [] : groups,
      report: { revision, counts: { people: this.empty ? 24 : 3, groups: 2, edges: 6, withdrawals: this.empty ? 24 : 1 },
        unresolved: this.empty ? 0 : 2 },
      rules: [...this.rules.values()].filter(rule => rule.confirmed),
    } };
  }

  private enroll(body: Record<string, unknown>): Reply {
    const { enrollment_id, profile_id, binding_id } = body;
    const source = sources.find(item => item.profile === profile_id && item.population === binding_id);
    if (!source || !validId(enrollment_id)) return denied;
    const existing = this.registration;
    if (existing && (existing.enrollment_id !== enrollment_id || existing.profile_id !== profile_id
      || existing.binding_id !== binding_id)) return conflict;
    this.registration = { enrollment_id, profile_id: source.profile, binding_id: source.population };
    if (this.interruptNext === "enroll") {
      this.interruptNext = null;
      return { status: 503 };
    }
    this.kind = source.kind;
    // SCIM represents an already published push. No browser-initiated pull is allowed.
    if (this.kind === "Scim") this.state = "complete";
    return { status: 200, body: { result: "managed", ...this.registration } };
  }

  change(body: unknown): Reply {
    if (!isRecord(body)) return { status: 400 };
    if (body.action === "enroll") return this.enroll(body);
    if (!this.kind) return conflict;
    switch (body.action) {
      case "pull":
        if (this.kind === "Scim") return conflict;
        if (this.state === "incomplete") {
          this.state = "complete";
          this.revision += 1;
        } else if (!this.empty) this.state = "review";
        return this.report();
      case "preview": {
        if (!isRecord(body.mapping) || this.empty) return conflict;
        const { group_id, project_id, access } = body.mapping;
        if (!validId(group_id) || !groups.some(g => g.id === group_id) || (project_id !== null && !validId(project_id))
          || (access !== "read" && access !== "write")) return conflict;
        const rule: Rule = {
          id: randomUUID(), confirmed: false, revision: this.revision, mapping: { group_id, project_id, access },
        };
        this.rules.set(rule.id, rule);
        return { status: 200, body: { result: "rule", rule } };
      }
      case "confirm":
      case "revoke": {
        const confirm = body.action === "confirm";
        const id = confirm ? body.preview_id : body.rule_id;
        const original = validId(id) && this.rules.get(id);
        if (!original || (confirm && original.revision !== this.revision)) return conflict;
        const rule = { ...original, confirmed: confirm };
        if (confirm) this.rules.set(rule.id, rule);
        else this.rules.delete(rule.id);
        return { status: 200, body: { result: "rule", rule } };
      }
      case "check_withdrawal": {
        if (this.interruptNext === "check_withdrawal") {
          this.interruptNext = null;
          return { status: 503 };
        }
        const associated = matchesAccount(body) && !this.empty;
        return { status: 200, body: {
          result: "withdrawal", associated, active: associated, effective: matchesAccount(body) && this.blocked,
        } };
      }
      case "review_empty":
      case "review_recovery": {
        const empty = body.action === "review_empty";
        if (empty ? this.state !== "review" : !this.blocked || !matchesAccount(body) || this.empty) return conflict;
        this.review = { id: randomUUID(), revision: this.revision, empty };
        return { status: 200, body: {
          result: "review", preview: { id: this.review.id, revision: this.revision, affected: empty ? 24 : 1 },
        } };
      }
      case "approve":
        if (!this.review || this.review.id !== body.review_id || this.review.revision !== this.revision) return conflict;
        this.empty = this.review.empty;
        this.blocked = this.empty;
        this.state = "complete";
        this.revision += 1;
        this.review = null;
        return { status: 200, body: { result: "resolution", applied_revision: this.revision } };
      default: return conflict;
    }
  }
}

function matchesAccount(body: Record<string, unknown>) {
  return body.issuer === "https://platform.example/iam" && body.subject === "8c374f9b-cd77-4fdf-a020-113684b31ab8";
}
