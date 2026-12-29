import { randomUUID } from "node:crypto";
import { isRecord, loadWebBackendContract, validateSchemaValue } from "./validator.ts";

const approved = "177cd54d-f7ac-41dd-90cc-bfd0bba24254";
const conflict = { status: 409 };
type Binding = { reference: string | null; version: number | null };
type Event = Binding & { at: string; operation: string; outcome: string };
type Copy = { id: string; created_at: string; verified_at: string | null; records: number; version: number };

function admissible(id: string, value: unknown): value is Record<string, unknown> {
  const schema = loadWebBackendContract().operations.get(id)?.backendRequestSchema;
  return !!schema && isRecord(value) && !validateSchemaValue(value, schema, "request");
}

function creation(actor: string, name: string, slug: string, mode: string) {
  const now = new Date().toISOString();
  return {
    id: randomUUID(), name, slug, owner_user_id: actor, settings: { visibility: "Private", protection: mode },
    is_owner: true, archived: false, role_count: 0, member_count: 0, user_role: null, description: null, avatar_url: null,
    created_at: now, updated_at: now,
  };
}

class Organization {
  readonly created: ReturnType<typeof creation>;
  readonly history: Event[];
  readonly snapshots: Copy[] = [];
  readonly approvedKey: string;
  generation = 1;
  phase = "setup_required";
  reference: string | null = null;
  version: number | null = null;
  verified: string | null = null;
  recordVersion: number | null = null;

  constructor(created: ReturnType<typeof creation>) {
    this.created = created;
    this.approvedKey = created.settings.protection === "enterprise" ? approved : randomUUID();
    this.history = [{ at: created.created_at, operation: "created", outcome: "setup_required", reference: null, version: null }];
  }

  report() {
    const versions = new Set(this.snapshots.map(row => row.version));
    if (this.recordVersion !== null) versions.add(this.recordVersion);
    const dependencies = Array.from(versions).sort((a, b) => a - b).map(version => ({
      version, live: this.recordVersion === version ? 1 : 0, historical: 0, destroyed: false,
      backups: this.snapshots.filter(row => row.version === version).length * 2,
    }));
    return { status: 200, body: {
      organization: this.created.id, mode: this.created.settings.protection, phase: this.phase, generation: this.generation,
      reference: this.reference, version: this.version, verified_at: this.verified, last_outcome: this.history[0]?.outcome,
      history: this.history.slice(0, 32), dependencies,
      snapshots: this.snapshots.map(({ id, records, created_at, verified_at, version }) => ({
        id, records, created_at, verified_at, remaining: version === this.version ? 0 : records + 1, lost: 0,
      })),
    } };
  }

  observe(operation: string, outcome = "passed") {
    const at = new Date().toISOString();
    if (outcome === "passed" && ["verify", "restore", "rotate"].includes(operation)) this.verified = at;
    this.generation++;
    this.history.unshift({ at, operation, outcome, reference: this.reference, version: this.version });
    return this.report();
  }

  change(value: unknown) {
    if (!admissible("hive.protection.change", value)) return { status: 400 };
    const { action, reference, version, snapshot } = value;
    if (value.generation !== this.generation || typeof action !== "string") return conflict;
    if (action === "verify" && ["setup_required", "ready"].includes(this.phase)) {
      const required = this.created.settings.protection === "enterprise";
      if ((required || reference !== undefined) && reference !== this.approvedKey) return this.observe(action, "binding_required");
      this.reference = this.approvedKey;
      this.version ??= 1;
      this.phase = "ready";
      // One synthetic protected record exercises rotation and backup presentation.
      this.recordVersion ??= this.version;
      return this.observe(action);
    }
    if (action === "restore" && ["withdrawn", "unavailable"].includes(this.phase)) {
      this.phase = "ready";
      return this.observe(action);
    }
    if (this.phase !== "ready" || !this.version) return conflict;
    if (action === "withdraw") this.phase = "withdrawn";
    else if (action === "rotate" && typeof version === "number") {
      if (version !== this.version + 1) return this.observe(action, "conflict");
      this.version = version;
    } else if (action === "advance") this.recordVersion = this.version;
    else if (typeof snapshot === "string") return this.backup(action, snapshot);
    else return conflict;
    return this.observe(action);
  }

  backup(action: string, id: string) {
    const existing = this.snapshots.find(row => row.id === id);
    if (action === "backup" && this.recordVersion && this.recordVersion === this.version) {
      if (existing || this.snapshots.length >= 32) return conflict;
      this.snapshots.unshift({ id, records: 1, created_at: new Date().toISOString(), verified_at: null, version: this.version });
    } else if (action === "check_backup" && existing) existing.verified_at = new Date().toISOString();
    else if (action === "rewrap_backup" && existing && this.version) {
      existing.verified_at = null;
      existing.version = this.version;
    } else return conflict;
    return this.observe(action);
  }
}

export class TwinProtection {
  readonly intents = new Map<string, Organization>();
  readonly organizations = new Map<string, Organization>();

  create(actor: string, body: unknown) {
    if (!admissible("hive.organizations.create", body) || !isRecord(body.protection)
      || typeof body.name !== "string" || typeof body.slug !== "string" || !/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(body.slug)
      || typeof body.protection.mode !== "string" || typeof body.protection.intent !== "string") return { status: 400 };
    const { mode, intent } = body.protection;
    const previous = this.intents.get(intent)?.created;
    if (previous) {
      return previous.owner_user_id === actor && previous.name === body.name && previous.slug === body.slug
        && previous.settings.protection === mode ? { status: 200, body: previous } : conflict;
    }
    if (Array.from(this.organizations.values()).some(org => org.created.slug === body.slug)) return conflict;
    const organization = new Organization(creation(actor, body.name, body.slug, mode));
    this.intents.set(intent, organization);
    this.organizations.set(organization.created.id, organization);
    return { status: 200, body: organization.created };
  }

  dispatch(actor: string, id: string, method: string, body: unknown) {
    const organization = this.organizations.get(id);
    if (organization?.created.owner_user_id !== actor) return { status: 403 };
    return method === "GET" ? organization.report() : organization.change(body);
  }
}
