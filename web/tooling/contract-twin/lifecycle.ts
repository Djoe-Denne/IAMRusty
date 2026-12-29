import { randomBytes, randomUUID } from "node:crypto";
import { isRecord } from "./validator.ts";

export type AccountLifecycleStatus = "active" | "suspended" | "pending_deletion" | "erased";
export type OrgTransferRole = "owner" | "admin";
export type ProjectArchiveReason = "independent" | "organization_archive";
export type ContributionKind = "message" | "draft" | "proposal" | "incorporated";

export interface TwinAccountLifecycle {
  status: AccountLifecycleStatus;
  suspended_at?: string;
  deletion_requested_at?: string;
  erasure_due_at?: string;
  erased_at?: string;
  deletion_grace_days: number;
  passwordless?: boolean;
}

export interface TwinCandidate {
  user_id: string;
  issuer: string;
  display_label?: string;
  is_organization_admin: boolean;
}

export interface TwinOrgTransfer {
  transfer_id: string;
  organization_id: string;
  organization_name: string;
  initiator_user_id: string | null;
  nominee_user_id: string;
  nominee_issuer: string;
  target_role: OrgTransferRole;
  status: "pending" | "accepted" | "declined" | "cancelled" | "expired";
  expires_at: string;
}

export interface TwinProjectTransfer {
  transfer_id: string;
  project_id: string;
  project_name: string;
  organization_id?: string;
  initiator_user_id: string | null;
  nominee_user_id: string;
  nominee_issuer: string;
  status: "pending" | "accepted" | "declined" | "cancelled" | "expired";
  expires_at: string;
}

export interface TwinLifecycleOrg {
  id: string;
  name: string;
  owner_user_id: string;
  other_admin_ids: string[];
  archived: boolean;
  archived_at?: string;
  eligible_successors: TwinCandidate[];
}

export interface TwinLifecycleProject {
  id: string;
  name: string;
  owner_type: "personal" | "organization";
  organization_id?: string;
  owner_user_id: string;
  visibility: "public" | "internal" | "private";
  status: "draft" | "active" | "archived" | "suspended";
  archive_reason?: ProjectArchiveReason;
  archived_at?: string;
  covered_by_org_inheritance: boolean;
  eligible_successors: TwinCandidate[];
}

export interface TwinContributionAttachment {
  id: string;
  file_name: string;
  content_type: string;
  size_bytes: number;
}

export interface TwinContribution {
  id: string;
  project_id: string;
  kind: ContributionKind;
  parent_id?: string;
  author_user_id?: string;
  author_display_label?: string;
  co_author_user_ids: string[];
  title?: string;
  body: string;
  deleted_placeholder: boolean;
  anonymized: false;
  attachments: TwinContributionAttachment[];
  created_at: string;
  updated_at: string;
  incorporated_at?: string;
}

export interface TwinLifecycleReply {
  status: number;
  operationId?: string;
  body?: unknown;
}

export const PLATFORM_ISSUER = "http://127.0.0.1:8080/iam";
export const SYNTHETIC_CHALLENGE_CODE = "654321";

function isoPlusDays(days: number): string {
  return new Date(Date.now() + days * 24 * 60 * 60 * 1000).toISOString();
}

function parseCandidates(raw: unknown): TwinCandidate[] {
  if (!Array.isArray(raw)) return [];
  const out: TwinCandidate[] = [];
  for (const entry of raw) {
    if (!isRecord(entry) || typeof entry.user_id !== "string" || typeof entry.issuer !== "string"
      || typeof entry.is_organization_admin !== "boolean") continue;
    out.push({
      user_id: entry.user_id,
      issuer: entry.issuer,
      ...(typeof entry.display_label === "string" ? { display_label: entry.display_label } : {}),
      is_organization_admin: entry.is_organization_admin,
    });
  }
  return out;
}

function parseTransferStatus(raw: unknown): "pending" | "accepted" | "declined" | "cancelled" | "expired" {
  return raw === "accepted" || raw === "declined" || raw === "cancelled" || raw === "expired"
    ? raw : "pending";
}

function parseContributionSeed(raw: unknown): TwinContribution | null {
  if (!isRecord(raw) || typeof raw.id !== "string" || typeof raw.project_id !== "string"
    || typeof raw.body !== "string" || typeof raw.created_at !== "string" || typeof raw.updated_at !== "string") {
    return null;
  }
  const kind: ContributionKind = raw.kind === "draft" || raw.kind === "proposal" || raw.kind === "incorporated"
    ? raw.kind : "message";
  const attachments: TwinContributionAttachment[] = [];
  if (Array.isArray(raw.attachments)) {
    for (const att of raw.attachments) {
      if (isRecord(att) && typeof att.id === "string" && typeof att.file_name === "string"
        && typeof att.content_type === "string" && typeof att.size_bytes === "number") {
        attachments.push({
          id: att.id,
          file_name: att.file_name,
          content_type: att.content_type,
          size_bytes: att.size_bytes,
        });
      }
    }
  }
  return {
    id: raw.id,
    project_id: raw.project_id,
    kind,
    ...(typeof raw.parent_id === "string" ? { parent_id: raw.parent_id } : {}),
    ...(typeof raw.author_user_id === "string" ? { author_user_id: raw.author_user_id } : {}),
    ...(typeof raw.author_display_label === "string" ? { author_display_label: raw.author_display_label } : {}),
    co_author_user_ids: Array.isArray(raw.co_author_user_ids)
      ? raw.co_author_user_ids.filter((x): x is string => typeof x === "string") : [],
    ...(typeof raw.title === "string" ? { title: raw.title } : {}),
    body: raw.body,
    deleted_placeholder: raw.deleted_placeholder === true,
    anonymized: false,
    attachments,
    created_at: raw.created_at,
    updated_at: raw.updated_at,
    ...(typeof raw.incorporated_at === "string" ? { incorporated_at: raw.incorporated_at } : {}),
  };
}

export class TwinLifecycle {
  hiveAvailable = true;
  manifestoAvailable = true;
  readonly accountStates = new Map<string, TwinAccountLifecycle>();
  readonly followupTokens = new Map<string, { accountId: string; expiresAt: string }>();
  readonly challengeCodes = new Map<string, { email: string; purpose: "reactivate" | "follow_up"; code: string }>();
  readonly orgs = new Map<string, TwinLifecycleOrg>();
  readonly projects = new Map<string, TwinLifecycleProject>();
  readonly orgTransfers = new Map<string, TwinOrgTransfer>();
  readonly projectTransfers = new Map<string, TwinProjectTransfer>();
  readonly contributions = new Map<string, TwinContribution[]>();

  getAccountState(accountId: string): TwinAccountLifecycle {
    let entry = this.accountStates.get(accountId);
    if (!entry) {
      entry = { status: "active", deletion_grace_days: 30 };
      this.accountStates.set(accountId, entry);
    }
    return entry;
  }

  summary(accountId: string) {
    const st = this.getAccountState(accountId);
    return {
      user_id: accountId,
      status: st.status,
      ...(st.suspended_at ? { suspended_at: st.suspended_at } : {}),
      ...(st.deletion_requested_at ? { deletion_requested_at: st.deletion_requested_at } : {}),
      ...(st.erasure_due_at ? { erasure_due_at: st.erasure_due_at } : {}),
      ...(st.erased_at ? { erased_at: st.erased_at } : {}),
      deletion_grace_days: st.deletion_grace_days,
    };
  }

  seed(payload: Record<string, unknown>) {
    if (typeof payload.hiveAvailable === "boolean") this.hiveAvailable = payload.hiveAvailable;
    if (typeof payload.manifestoAvailable === "boolean") this.manifestoAvailable = payload.manifestoAvailable;
    if (isRecord(payload.accountLifecycle) && typeof payload.accountLifecycle.accountId === "string") {
      const accId = payload.accountLifecycle.accountId;
      const a = payload.accountLifecycle;
      const status = (a.status === "suspended" || a.status === "pending_deletion" || a.status === "erased")
        ? a.status : "active";
      const now = new Date().toISOString();
      const entry: TwinAccountLifecycle = {
        status,
        deletion_grace_days: typeof a.deletion_grace_days === "number" ? a.deletion_grace_days : 30,
        ...(a.passwordless === true ? { passwordless: true } : {}),
      };
      if (status === "suspended") entry.suspended_at = now;
      if (status === "pending_deletion") {
        entry.deletion_requested_at = now;
        entry.erasure_due_at = isoPlusDays(entry.deletion_grace_days);
      }
      if (status === "erased") entry.erased_at = now;
      this.accountStates.set(accId, entry);
    }
    if (Array.isArray(payload.orgs)) {
      for (const raw of payload.orgs) {
        if (!isRecord(raw) || typeof raw.id !== "string" || typeof raw.name !== "string"
          || typeof raw.owner_user_id !== "string") continue;
        const org: TwinLifecycleOrg = {
          id: raw.id,
          name: raw.name,
          owner_user_id: raw.owner_user_id,
          other_admin_ids: Array.isArray(raw.other_admin_ids) ? raw.other_admin_ids.filter((x): x is string => typeof x === "string") : [],
          archived: raw.archived === true,
          ...(typeof raw.archived_at === "string" ? { archived_at: raw.archived_at } : {}),
          eligible_successors: parseCandidates(raw.eligible_successors),
        };
        this.orgs.set(org.id, org);
      }
    }
    if (Array.isArray(payload.projects)) {
      for (const raw of payload.projects) {
        if (!isRecord(raw) || typeof raw.id !== "string" || typeof raw.name !== "string"
          || typeof raw.owner_user_id !== "string") continue;
        const proj: TwinLifecycleProject = {
          id: raw.id,
          name: raw.name,
          owner_type: raw.owner_type === "personal" ? "personal" : "organization",
          ...(typeof raw.organization_id === "string" ? { organization_id: raw.organization_id } : {}),
          owner_user_id: raw.owner_user_id,
          visibility: raw.visibility === "public" ? "public" : "private",
          status: (raw.status === "archived" || raw.status === "draft" || raw.status === "suspended") ? raw.status : "active",
          ...(raw.archive_reason === "independent" || raw.archive_reason === "organization_archive"
            ? { archive_reason: raw.archive_reason } : {}),
          ...(typeof raw.archived_at === "string" ? { archived_at: raw.archived_at } : {}),
          covered_by_org_inheritance: raw.covered_by_org_inheritance === true,
          eligible_successors: parseCandidates(raw.eligible_successors),
        };
        this.projects.set(proj.id, proj);
      }
    }
    if (Array.isArray(payload.orgTransfers)) {
      for (const raw of payload.orgTransfers) {
        if (!isRecord(raw) || typeof raw.transfer_id !== "string" || typeof raw.organization_id !== "string"
          || typeof raw.organization_name !== "string" || typeof raw.nominee_user_id !== "string"
          || typeof raw.nominee_issuer !== "string" || typeof raw.expires_at !== "string") continue;
        this.orgTransfers.set(raw.transfer_id, {
          transfer_id: raw.transfer_id,
          organization_id: raw.organization_id,
          organization_name: raw.organization_name,
          initiator_user_id: typeof raw.initiator_user_id === "string" ? raw.initiator_user_id : null,
          nominee_user_id: raw.nominee_user_id,
          nominee_issuer: raw.nominee_issuer,
          target_role: raw.target_role === "admin" ? "admin" : "owner",
          status: parseTransferStatus(raw.status),
          expires_at: raw.expires_at,
        });
      }
    }
    if (Array.isArray(payload.projectTransfers)) {
      for (const raw of payload.projectTransfers) {
        if (!isRecord(raw) || typeof raw.transfer_id !== "string" || typeof raw.project_id !== "string"
          || typeof raw.project_name !== "string" || typeof raw.nominee_user_id !== "string"
          || typeof raw.nominee_issuer !== "string" || typeof raw.expires_at !== "string") continue;
        this.projectTransfers.set(raw.transfer_id, {
          transfer_id: raw.transfer_id,
          project_id: raw.project_id,
          project_name: raw.project_name,
          ...(typeof raw.organization_id === "string" ? { organization_id: raw.organization_id } : {}),
          initiator_user_id: typeof raw.initiator_user_id === "string" ? raw.initiator_user_id : null,
          nominee_user_id: raw.nominee_user_id,
          nominee_issuer: raw.nominee_issuer,
          status: parseTransferStatus(raw.status),
          expires_at: raw.expires_at,
        });
      }
    }
    if (isRecord(payload.contributions)) {
      for (const [projectId, items] of Object.entries(payload.contributions)) {
        if (!Array.isArray(items)) continue;
        const parsed = items.map(parseContributionSeed).filter((c): c is TwinContribution => c !== null);
        this.contributions.set(projectId, parsed);
      }
    }
  }

  hiveResponsibilities(actorId: string) {
    const items = [...this.orgs.values()]
      .filter((org) => org.owner_user_id === actorId || org.other_admin_ids.includes(actorId))
      .map((org) => {
        const isOwner = org.owner_user_id === actorId;
        const covered = !isOwner && (org.owner_user_id !== actorId || org.other_admin_ids.length > 1);
        const blocking = !org.archived && (isOwner || !covered);
        const pending = [...this.orgTransfers.values()].find(
          (t) => t.organization_id === org.id && t.status === "pending",
        );
        const pendingSummary = pending ? {
          transfer_id: pending.transfer_id,
          organization_id: pending.organization_id,
          organization_name: pending.organization_name,
          nominee_user_id: pending.nominee_user_id,
          nominee_issuer: pending.nominee_issuer,
          target_role: pending.target_role,
          status: pending.status,
          expires_at: pending.expires_at,
        } : undefined;
        return {
          organization_id: org.id,
          organization_name: org.name,
          archived: org.archived,
          blocking,
          required_responsibility: isOwner ? "owner" : "admin",
          covered_by_other_admin: covered,
          allowed_actions: org.archived ? [] : (isOwner ? ["transfer_owner", "archive_organization"] : ["transfer_admin", "archive_organization"]),
          eligible_successors: [...org.eligible_successors].sort(
            (a, b) => Number(b.is_organization_admin) - Number(a.is_organization_admin),
          ),
          ...(pendingSummary ? { pending_transfer: pendingSummary } : {}),
        };
      });
    return {
      service: "hive" as const,
      status: "ready" as const,
      blocking_count: items.filter((i) => i.blocking).length,
      organizations: items,
    };
  }

  manifestoResponsibilities(actorId: string) {
    const items = [...this.projects.values()]
      .filter((p) => p.owner_user_id === actorId)
      .map((p) => {
        const archived = p.status === "archived";
        const requiresDirect = !archived && !p.covered_by_org_inheritance;
        const blocking = requiresDirect;
        const pending = [...this.projectTransfers.values()].find(
          (t) => t.project_id === p.id && t.status === "pending",
        );
        const pendingSummary = pending ? {
          transfer_id: pending.transfer_id,
          project_id: pending.project_id,
          project_name: pending.project_name,
          ...(pending.organization_id ? { organization_id: pending.organization_id } : {}),
          nominee_user_id: pending.nominee_user_id,
          nominee_issuer: pending.nominee_issuer,
          status: pending.status,
          expires_at: pending.expires_at,
        } : undefined;
        return {
          project_id: p.id,
          project_name: p.name,
          owner_type: p.owner_type,
          ...(p.organization_id ? { organization_id: p.organization_id } : {}),
          status: p.status,
          ...(p.archive_reason ? { archive_reason: p.archive_reason } : {}),
          blocking,
          required_responsibility: p.covered_by_org_inheritance ? "admin" : "owner",
          covered_by_org_inheritance: p.covered_by_org_inheritance,
          requires_direct_project_transfer: requiresDirect,
          allowed_actions: archived ? [] : ["transfer_owner", "archive_project"],
          eligible_successors: [...p.eligible_successors]
            .filter((c) => c.issuer === PLATFORM_ISSUER)
            .sort((a, b) => Number(b.is_organization_admin) - Number(a.is_organization_admin)),
          ...(pendingSummary ? { pending_transfer: pendingSummary } : {}),
        };
      });
    return {
      service: "manifesto" as const,
      status: "ready" as const,
      blocking_count: items.filter((i) => i.blocking).length,
      projects: items,
    };
  }

  combinedResponsibilities(actorId: string) {
    const hiveRaw = this.hiveAvailable ? this.hiveResponsibilities(actorId) : null;
    const manifestoRaw = this.manifestoAvailable ? this.manifestoResponsibilities(actorId) : null;
    const hive = hiveRaw
      ? {
        status: "ready" as const,
        blocking_count: hiveRaw.blocking_count,
        items: hiveRaw.organizations.map((o) => ({
          scope: "organization" as const,
          resource_id: o.organization_id,
          resource_name: o.organization_name,
          archived: o.archived,
          blocking: o.blocking,
          required_responsibility: o.required_responsibility,
          covered_by_other_admin: o.covered_by_other_admin,
          covered_by_org_inheritance: false,
          requires_direct_project_transfer: false,
          allowed_actions: o.allowed_actions,
          eligible_successors: o.eligible_successors,
          ...(o.pending_transfer ? { pending_transfer: o.pending_transfer } : {}),
        })),
      }
      : { status: "unavailable" as const };
    const manifesto = manifestoRaw
      ? {
        status: "ready" as const,
        blocking_count: manifestoRaw.blocking_count,
        items: manifestoRaw.projects.map((p) => ({
          scope: "project" as const,
          resource_id: p.project_id,
          resource_name: p.project_name,
          ...(p.organization_id ? { organization_id: p.organization_id } : {}),
          archived: p.status === "archived",
          blocking: p.blocking,
          required_responsibility: p.required_responsibility,
          covered_by_other_admin: false,
          covered_by_org_inheritance: p.covered_by_org_inheritance,
          requires_direct_project_transfer: p.requires_direct_project_transfer,
          allowed_actions: p.allowed_actions,
          eligible_successors: p.eligible_successors,
          ...(p.pending_transfer ? { pending_transfer: p.pending_transfer } : {}),
        })),
      }
      : { status: "unavailable" as const };
    const allClear = hive.status === "ready" && manifesto.status === "ready"
      && hive.blocking_count === 0 && manifesto.blocking_count === 0;
    return { hive, manifesto, all_clear: allClear };
  }

  pendingTransfersForInitiator(actorId: string) {
    const orgItems = [...this.orgTransfers.values()]
      .filter((t) => t.initiator_user_id === actorId && t.status === "pending")
      .map((t) => ({
        transfer_id: t.transfer_id,
        scope: "organization" as const,
        resource_id: t.organization_id,
        resource_name: t.organization_name,
        nominee_user_id: t.nominee_user_id,
        nominee_issuer: t.nominee_issuer,
        status: t.status,
        expires_at: t.expires_at,
      }));
    const projItems = [...this.projectTransfers.values()]
      .filter((t) => t.initiator_user_id === actorId && t.status === "pending")
      .map((t) => ({
        transfer_id: t.transfer_id,
        scope: "project" as const,
        resource_id: t.project_id,
        resource_name: t.project_name,
        nominee_user_id: t.nominee_user_id,
        nominee_issuer: t.nominee_issuer,
        status: t.status,
        expires_at: t.expires_at,
      }));
    return {
      pending_transfers: [
        ...(this.hiveAvailable ? orgItems : []),
        ...(this.manifestoAvailable ? projItems : []),
      ],
      transfers_complete: this.hiveAvailable && this.manifestoAvailable,
    };
  }

  issueFollowUpToken(accountId: string): { token: string; expiresAt: string } {
    const token = randomBytes(24).toString("base64url");
    const expiresAt = new Date(Date.now() + 10 * 60 * 1000).toISOString();
    this.followupTokens.set(token, { accountId, expiresAt });
    return { token, expiresAt };
  }

  verifyFollowUpToken(token: string | undefined): string | null {
    if (!token) return null;
    const rec = this.followupTokens.get(token);
    if (!rec) return null;
    if (Date.parse(rec.expiresAt) <= Date.now()) {
      this.followupTokens.delete(token);
      return null;
    }
    const st = this.getAccountState(rec.accountId);
    return st.status === "pending_deletion" ? rec.accountId : null;
  }

  archiveOrganization(orgId: string, actorId: string): TwinLifecycleReply {
    if (!this.manifestoAvailable) {
      return { status: 503, body: { error: { code: "cascade_unavailable", message: "Manifesto unavailable" } } };
    }
    const org = this.orgs.get(orgId);
    if (!org || (org.owner_user_id !== actorId && !org.other_admin_ids.includes(actorId))) {
      return { status: 403 };
    }
    const now = new Date().toISOString();
    org.archived = true;
    org.archived_at = now;
    const disabled: string[] = [];
    for (const proj of this.projects.values()) {
      if (proj.organization_id === orgId && proj.status !== "archived") {
        proj.status = "archived";
        proj.archive_reason = "organization_archive";
        proj.archived_at = now;
        disabled.push(proj.id);
      }
      if (proj.organization_id === orgId) {
        // STORY-017 E5: clear pending project plan relay selections on org archive.
        for (const tr of this.projectTransfers.values()) {
          if (tr.project_id === proj.id && tr.status === "pending") {
            tr.status = "cancelled";
          }
        }
      }
    }
    return {
      status: 200,
      operationId: "hive.organizations.archive",
      body: { organization_id: orgId, archived_at: now, disabled_project_ids: disabled },
    };
  }

  unarchiveOrganization(orgId: string, actorId: string): TwinLifecycleReply {
    const org = this.orgs.get(orgId);
    if (!org || (org.owner_user_id !== actorId && !org.other_admin_ids.includes(actorId))) {
      return { status: 403 };
    }
    org.archived = false;
    delete org.archived_at;
    return {
      status: 200,
      operationId: "hive.organizations.unarchive",
      body: { organization_id: orgId, archived: false, projects_reopened_automatically: false },
    };
  }

  createOrgTransfer(orgId: string, actorId: string, body: unknown): TwinLifecycleReply {
    const org = this.orgs.get(orgId);
    if (!org || (org.owner_user_id !== actorId && !org.other_admin_ids.includes(actorId))) {
      return { status: 403 };
    }
    if (!isRecord(body) || typeof body.nominee_user_id !== "string" || typeof body.nominee_issuer !== "string"
      || (body.target_role !== "owner" && body.target_role !== "admin")) {
      return { status: 400 };
    }
    if (body.target_role === "owner" && org.owner_user_id !== actorId) {
      return { status: 403 };
    }
    for (const tr of this.orgTransfers.values()) {
      if (tr.organization_id === orgId && tr.target_role === body.target_role && tr.status === "pending") {
        return { status: 409, body: { error: { code: "conflict", message: "Pending transfer already exists" } } };
      }
    }
    const transfer: TwinOrgTransfer = {
      transfer_id: randomUUID(),
      organization_id: orgId,
      organization_name: org.name,
      initiator_user_id: actorId,
      nominee_user_id: body.nominee_user_id,
      nominee_issuer: body.nominee_issuer,
      target_role: body.target_role,
      status: "pending",
      expires_at: isoPlusDays(14),
    };
    this.orgTransfers.set(transfer.transfer_id, transfer);
    return {
      status: 201,
      operationId: "hive.organizations.succession_transfer_create",
      body: this.toOrgTransferDto(transfer),
    };
  }

  cancelOrgTransfer(orgId: string, transferId: string, actorId: string): TwinLifecycleReply {
    const tr = this.orgTransfers.get(transferId);
    if (!tr || tr.organization_id !== orgId) return { status: 404 };
    const org = this.orgs.get(orgId);
    const authorized = tr.initiator_user_id === actorId
      || org?.owner_user_id === actorId
      || Boolean(org?.other_admin_ids.includes(actorId));
    if (!authorized) return { status: 403 };
    if (tr.status === "accepted") {
      return { status: 409, body: { error: { code: "transfer_already_effective", message: "Already accepted" } } };
    }
    if (tr.status !== "pending") return { status: 409 };
    tr.status = "cancelled";
    return { status: 200, body: { transfer_id: transferId, status: "cancelled" } };
  }

  acceptOrgTransfer(transferId: string, actorId: string): TwinLifecycleReply {
    const tr = this.orgTransfers.get(transferId);
    if (!tr || tr.nominee_user_id !== actorId) return { status: 404 };
    if (tr.status !== "pending") return { status: 409 };
    tr.status = "accepted";
    const org = this.orgs.get(tr.organization_id);
    if (org) {
      if (tr.target_role === "owner") {
        org.owner_user_id = actorId;
      } else if (!org.other_admin_ids.includes(actorId)) {
        org.other_admin_ids.push(actorId);
      }
    }
    return { status: 200, operationId: "hive.succession_transfers.accept", body: this.toOrgTransferDto(tr) };
  }

  declineOrgTransfer(transferId: string, actorId: string): TwinLifecycleReply {
    const tr = this.orgTransfers.get(transferId);
    if (!tr || tr.nominee_user_id !== actorId) return { status: 404 };
    if (tr.status !== "pending") return { status: 409 };
    tr.status = "declined";
    return {
      status: 200,
      operationId: "hive.succession_transfers.decline",
      body: { transfer_id: transferId, status: "declined" },
    };
  }

  createProjectTransfer(projectId: string, actorId: string, body: unknown): TwinLifecycleReply {
    const proj = this.projects.get(projectId);
    if (!proj || proj.owner_user_id !== actorId) return { status: 403 };
    if (!isRecord(body) || typeof body.nominee_user_id !== "string" || typeof body.nominee_issuer !== "string") {
      return { status: 400 };
    }
    if (body.nominee_issuer !== PLATFORM_ISSUER) return { status: 400 };
    for (const tr of this.projectTransfers.values()) {
      if (tr.project_id === projectId && tr.status === "pending") {
        return { status: 409, body: { error: { code: "conflict", message: "Pending transfer already exists" } } };
      }
    }
    const transfer: TwinProjectTransfer = {
      transfer_id: randomUUID(),
      project_id: projectId,
      project_name: proj.name,
      ...(proj.organization_id ? { organization_id: proj.organization_id } : {}),
      initiator_user_id: actorId,
      nominee_user_id: body.nominee_user_id,
      nominee_issuer: body.nominee_issuer,
      status: "pending",
      expires_at: isoPlusDays(14),
    };
    this.projectTransfers.set(transfer.transfer_id, transfer);
    return {
      status: 201,
      operationId: "manifesto.projects.succession_transfer_create",
      body: this.toProjectTransferDto(transfer),
    };
  }

  archiveProject(projectId: string, actorId: string): TwinLifecycleReply {
    const proj = this.projects.get(projectId);
    if (!proj || proj.owner_user_id !== actorId) return { status: 403 };
    if (proj.status === "archived") {
      return { status: 409, body: { error: { code: "conflict", message: "Already archived" } } };
    }
    const now = new Date().toISOString();
    proj.status = "archived";
    proj.archive_reason = "independent";
    proj.archived_at = now;
    for (const tr of this.projectTransfers.values()) {
      if (tr.project_id === projectId && tr.status === "pending") {
        tr.status = "cancelled";
      }
    }
    return { status: 200, body: { project_id: projectId, status: "archived" } };
  }

  bulkProjectTransfers(actorId: string, body: unknown): TwinLifecycleReply {
    if (!isRecord(body) || !Array.isArray(body.project_ids) || body.project_ids.length === 0
      || typeof body.nominee_user_id !== "string" || typeof body.nominee_issuer !== "string") {
      return { status: 400 };
    }
    const created: ReturnType<TwinLifecycle["toProjectTransferDto"]>[] = [];
    const skipped: string[] = [];
    for (const rawId of body.project_ids) {
      if (typeof rawId !== "string") continue;
      const proj = this.projects.get(rawId);
      if (!proj || proj.owner_user_id !== actorId || proj.status === "archived" || proj.covered_by_org_inheritance) {
        continue;
      }
      const alreadyPending = [...this.projectTransfers.values()].some(
        (t) => t.project_id === rawId && t.status === "pending",
      );
      if (alreadyPending) {
        skipped.push(rawId);
        continue;
      }
      const transfer: TwinProjectTransfer = {
        transfer_id: randomUUID(),
        project_id: rawId,
        project_name: proj.name,
        ...(proj.organization_id ? { organization_id: proj.organization_id } : {}),
        initiator_user_id: actorId,
        nominee_user_id: body.nominee_user_id,
        nominee_issuer: body.nominee_issuer,
        status: "pending",
        expires_at: isoPlusDays(14),
      };
      this.projectTransfers.set(transfer.transfer_id, transfer);
      created.push(this.toProjectTransferDto(transfer));
    }
    return {
      status: 200,
      operationId: "manifesto.projects.succession_transfer_bulk",
      body: { created_transfers: created, skipped_already_pending_project_ids: skipped },
    };
  }

  cancelProjectTransfer(projectId: string, transferId: string, actorId: string): TwinLifecycleReply {
    const tr = this.projectTransfers.get(transferId);
    if (!tr || tr.project_id !== projectId) return { status: 404 };
    const proj = this.projects.get(projectId);
    if (tr.initiator_user_id !== actorId && proj?.owner_user_id !== actorId) return { status: 403 };
    if (tr.status === "accepted") {
      return { status: 409, body: { error: { code: "transfer_already_effective", message: "Already accepted" } } };
    }
    if (tr.status !== "pending") return { status: 409 };
    tr.status = "cancelled";
    return { status: 200, body: { transfer_id: transferId, status: "cancelled" } };
  }

  acceptProjectTransfer(transferId: string, actorId: string): TwinLifecycleReply {
    const tr = this.projectTransfers.get(transferId);
    if (!tr || tr.nominee_user_id !== actorId) return { status: 404 };
    if (tr.status !== "pending") return { status: 409 };
    tr.status = "accepted";
    const proj = this.projects.get(tr.project_id);
    if (proj) proj.owner_user_id = actorId;
    return { status: 200, operationId: "manifesto.succession_transfers.accept", body: this.toProjectTransferDto(tr) };
  }

  declineProjectTransfer(transferId: string, actorId: string): TwinLifecycleReply {
    const tr = this.projectTransfers.get(transferId);
    if (!tr || tr.nominee_user_id !== actorId) return { status: 404 };
    if (tr.status !== "pending") return { status: 409 };
    tr.status = "declined";
    return {
      status: 200,
      operationId: "manifesto.succession_transfers.decline",
      body: { transfer_id: transferId, status: "declined" },
    };
  }

  listArchivedOrgProjects(orgId: string): TwinLifecycleReply {
    const projects = [...this.projects.values()]
      .filter((p) => p.organization_id === orgId && p.status === "archived")
      .map((p) => {
        const reason: ProjectArchiveReason = p.archive_reason ?? "independent";
        return {
          project_id: p.id,
          project_name: p.name,
          visibility: p.visibility,
          archive_reason: reason,
          ...(p.archived_at ? { archived_at: p.archived_at } : {}),
          eligible_for_bulk_reopen: reason === "organization_archive",
        };
      });
    return {
      status: 200,
      operationId: "manifesto.organizations.archived_projects",
      body: { organization_id: orgId, projects },
    };
  }

  unarchiveProject(projectId: string, stepUpVerified: boolean, requireStepUp: boolean): TwinLifecycleReply {
    const proj = this.projects.get(projectId);
    if (!proj || proj.status !== "archived") return { status: 404 };
    if (proj.organization_id) {
      const parent = this.orgs.get(proj.organization_id);
      if (parent?.archived) {
        return { status: 409, body: { error: { code: "parent_organization_archived", message: "Parent org archived" } } };
      }
    }
    if (proj.visibility === "public" && requireStepUp && !stepUpVerified) {
      return {
        status: 403,
        body: { error_code: "step_up_required", action: "make_project_public", max_age_secs: 300 },
      };
    }
    proj.status = "active";
    delete proj.archive_reason;
    delete proj.archived_at;
    return {
      status: 200,
      operationId: "manifesto.projects.unarchive",
      body: { project_id: proj.id, status: "active", visibility: proj.visibility },
    };
  }

  bulkUnarchiveOrgProjects(
    orgId: string,
    body: unknown,
    stepUpVerified: boolean,
    requireStepUp: boolean,
  ): TwinLifecycleReply {
    const org = this.orgs.get(orgId);
    if (org?.archived) {
      return { status: 409, body: { error: { code: "parent_organization_archived", message: "Org archived" } } };
    }
    if (!isRecord(body) || (body.mode !== "selected" && body.mode !== "all_eligible")) {
      return { status: 400 };
    }
    const requestedIds = new Set(Array.isArray(body.project_ids) ? body.project_ids.filter((x): x is string => typeof x === "string") : []);
    const archivedInOrg = [...this.projects.values()].filter(
      (p) => p.organization_id === orgId && p.status === "archived",
    );
    const toUnarchive: TwinLifecycleProject[] = [];
    const skippedIndependent: string[] = [];
    for (const proj of archivedInOrg) {
      const reason = proj.archive_reason ?? "independent";
      if (body.mode === "all_eligible") {
        if (reason === "organization_archive") toUnarchive.push(proj);
        else skippedIndependent.push(proj.id);
      } else if (requestedIds.has(proj.id)) {
        toUnarchive.push(proj);
      }
    }
    if (requireStepUp && !stepUpVerified && toUnarchive.some((p) => p.visibility === "public")) {
      return {
        status: 403,
        body: { error_code: "step_up_required", action: "make_project_public", max_age_secs: 300 },
      };
    }
    for (const proj of toUnarchive) {
      proj.status = "active";
      delete proj.archive_reason;
      delete proj.archived_at;
    }
    return {
      status: 200,
      operationId: "manifesto.organizations.projects_unarchive",
      body: {
        organization_id: orgId,
        unarchived_project_ids: toUnarchive.map((p) => p.id),
        skipped_independent_project_ids: skippedIndependent,
      },
    };
  }

  listContributions(projectId: string): TwinLifecycleReply {
    const items = this.contributions.get(projectId) ?? [];
    return {
      status: 200,
      operationId: "manifesto.projects.contributions_list",
      body: { project_id: projectId, contributions: items },
    };
  }

  createContribution(projectId: string, actorId: string, actorUsername: string, body: unknown): TwinLifecycleReply {
    if (!isRecord(body) || typeof body.body !== "string" || body.body.trim().length === 0) return { status: 400 };
    const kind = body.kind;
    if (kind !== "message" && kind !== "draft" && kind !== "proposal" && kind !== "incorporated") {
      return { status: 400 };
    }
    const now = new Date().toISOString();
    const record: TwinContribution = {
      id: randomUUID(),
      project_id: projectId,
      kind,
      ...(typeof body.parent_id === "string" ? { parent_id: body.parent_id } : {}),
      author_user_id: actorId,
      author_display_label: typeof body.author_display_label === "string" ? body.author_display_label : actorUsername,
      co_author_user_ids: Array.isArray(body.co_author_user_ids)
        ? body.co_author_user_ids.filter((x): x is string => typeof x === "string") : [],
      ...(typeof body.title === "string" ? { title: body.title } : {}),
      body: body.body,
      deleted_placeholder: false,
      anonymized: false,
      attachments: [],
      created_at: now,
      updated_at: now,
      ...(kind === "incorporated" ? { incorporated_at: now } : {}),
    };
    const list = this.contributions.get(projectId) ?? [];
    list.push(record);
    this.contributions.set(projectId, list);
    return { status: 201, operationId: "manifesto.projects.contributions_create", body: record };
  }

  incorporateContribution(projectId: string, contributionId: string): TwinLifecycleReply {
    const list = this.contributions.get(projectId) ?? [];
    const target = list.find((item) => item.id === contributionId);
    if (!target || target.deleted_placeholder) return { status: 404 };
    const now = new Date().toISOString();
    target.kind = "incorporated";
    target.incorporated_at = now;
    target.updated_at = now;
    return { status: 200, operationId: "manifesto.projects.contributions_incorporate", body: target };
  }

  applyDefinitiveErasure(accountId: string) {
    const now = new Date().toISOString();
    const st = this.getAccountState(accountId);
    st.status = "erased";
    st.erased_at = now;
    for (const [tok, rec] of this.followupTokens.entries()) {
      if (rec.accountId === accountId) this.followupTokens.delete(tok);
    }
    for (const tr of this.orgTransfers.values()) {
      if (tr.initiator_user_id === accountId) tr.initiator_user_id = null;
    }
    for (const tr of this.projectTransfers.values()) {
      if (tr.initiator_user_id === accountId) tr.initiator_user_id = null;
    }
    for (const [projectId, items] of this.contributions.entries()) {
      const hasOtherReplies = (id: string) => items.some(
        (other) => other.parent_id === id && other.author_user_id !== accountId,
      );
      const next: TwinContribution[] = [];
      for (const item of items) {
        if (item.kind === "message" && item.author_user_id === accountId) {
          const erased: TwinContribution = {
            id: item.id,
            project_id: item.project_id,
            kind: item.kind,
            ...(item.parent_id ? { parent_id: item.parent_id } : {}),
            co_author_user_ids: [],
            body: "Deleted message",
            deleted_placeholder: true,
            anonymized: false,
            attachments: [],
            created_at: item.created_at,
            updated_at: now,
          };
          next.push(erased);
          continue;
        }
        if ((item.kind === "draft" || item.kind === "proposal")
          && item.author_user_id === accountId
          && item.co_author_user_ids.length === 0
          && !hasOtherReplies(item.id)) {
          continue; // Hard-delete solo unincorporated draft/proposal
        }
        if (item.author_user_id === accountId || item.co_author_user_ids.includes(accountId)) {
          const retained: TwinContribution = {
            ...item,
            co_author_user_ids: item.co_author_user_ids.filter((id) => id !== accountId),
            updated_at: now,
          };
          if (item.author_user_id === accountId) {
            delete retained.author_user_id;
            retained.author_display_label = "Deleted account";
          }
          next.push(retained);
          continue;
        }
        next.push(item);
      }
      this.contributions.set(projectId, next);
    }
  }

  toOrgTransferDto(t: TwinOrgTransfer) {
    return {
      transfer_id: t.transfer_id,
      organization_id: t.organization_id,
      organization_name: t.organization_name,
      nominee_user_id: t.nominee_user_id,
      nominee_issuer: t.nominee_issuer,
      target_role: t.target_role,
      status: t.status,
      expires_at: t.expires_at,
    };
  }

  toProjectTransferDto(t: TwinProjectTransfer) {
    return {
      transfer_id: t.transfer_id,
      project_id: t.project_id,
      project_name: t.project_name,
      ...(t.organization_id ? { organization_id: t.organization_id } : {}),
      nominee_user_id: t.nominee_user_id,
      nominee_issuer: t.nominee_issuer,
      status: t.status,
      expires_at: t.expires_at,
    };
  }
}
