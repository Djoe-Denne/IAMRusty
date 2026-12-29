/** Strict runtime decoders for Account Lifecycle, Archival, Transfers, and STORY-016 Contributions (ADR 0425). */

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const NIL_UUID = "00000000-0000-0000-0000-000000000000";

export type AccountLifecycleStatus = "active" | "suspended" | "pending_deletion" | "erased";
export type TransferScope = "organization" | "project";
export type OrgTransferRole = "owner" | "admin";
export type ProjectArchiveReason = "independent" | "organization_archive";
export type ContributionKind = "message" | "draft" | "proposal" | "incorporated";

export type LifecycleTransport = (
  path: string,
  method: "GET" | "POST",
  signal: AbortSignal,
  body?: unknown,
) => Promise<{ status: number; value: unknown }>;

export interface AccountLifecycleSummary {
  readonly user_id: string;
  readonly status: AccountLifecycleStatus;
  readonly suspended_at?: string;
  readonly deletion_requested_at?: string;
  readonly erasure_due_at?: string;
  readonly erased_at?: string;
  readonly deletion_grace_days: number;
}

export interface SuccessionCandidate {
  readonly user_id: string;
  readonly issuer: string;
  readonly display_label?: string;
  readonly is_organization_admin: boolean;
}

export interface OrgPendingTransfer {
  readonly transfer_id: string;
  readonly organization_id: string;
  readonly organization_name: string;
  readonly nominee_user_id: string;
  readonly nominee_issuer: string;
  readonly target_role: OrgTransferRole;
  readonly status: string;
  readonly expires_at: string;
}

export interface ProjectPendingTransfer {
  readonly transfer_id: string;
  readonly project_id: string;
  readonly project_name: string;
  readonly organization_id?: string;
  readonly nominee_user_id: string;
  readonly nominee_issuer: string;
  readonly status: string;
  readonly expires_at: string;
}

export interface PendingTransferSummary {
  readonly transfer_id: string;
  readonly scope: TransferScope;
  readonly resource_id: string;
  readonly resource_name: string;
  readonly nominee_user_id: string;
  readonly nominee_issuer: string;
  readonly status: string;
  readonly expires_at: string;
}

export interface OrgResponsibilityItem {
  readonly organization_id: string;
  readonly organization_name: string;
  readonly archived: boolean;
  readonly blocking: boolean;
  readonly required_responsibility: string;
  readonly covered_by_other_admin: boolean;
  readonly allowed_actions: readonly string[];
  readonly eligible_successors: readonly SuccessionCandidate[];
  readonly pending_transfer?: OrgPendingTransfer;
}

export interface HiveResponsibilitiesReport {
  readonly blocking_count: number;
  readonly organizations: readonly OrgResponsibilityItem[];
}

export interface ProjectResponsibilityItem {
  readonly project_id: string;
  readonly project_name: string;
  readonly owner_type: "personal" | "organization";
  readonly organization_id?: string;
  readonly status: string;
  readonly archive_reason?: ProjectArchiveReason;
  readonly blocking: boolean;
  readonly required_responsibility: string;
  readonly covered_by_org_inheritance: boolean;
  readonly requires_direct_project_transfer: boolean;
  readonly allowed_actions: readonly string[];
  readonly eligible_successors: readonly SuccessionCandidate[];
  readonly pending_transfer?: ProjectPendingTransfer;
}

export interface ManifestoResponsibilitiesReport {
  readonly blocking_count: number;
  readonly projects: readonly ProjectResponsibilityItem[];
}

export interface ArchivedOrgProjectItem {
  readonly project_id: string;
  readonly project_name: string;
  readonly visibility: "public" | "internal" | "private";
  readonly archive_reason: ProjectArchiveReason;
  readonly archived_at?: string;
  readonly eligible_for_bulk_reopen: boolean;
}

export interface BulkUnarchiveOutcome {
  readonly organization_id: string;
  readonly unarchived_project_ids: readonly string[];
  readonly skipped_independent_project_ids: readonly string[];
}

export interface BulkProjectTransferOutcome {
  readonly created_transfers: readonly ProjectPendingTransfer[];
  readonly skipped_already_pending_project_ids: readonly string[];
}

export interface ContributionAttachmentView {
  readonly id: string;
  readonly file_name: string;
  readonly content_type: string;
  readonly size_bytes: number;
}

export interface ProjectContributionView {
  readonly id: string;
  readonly project_id: string;
  readonly kind: ContributionKind;
  readonly parent_id?: string;
  readonly author_user_id?: string;
  readonly author_display_label?: string;
  readonly co_author_user_ids: readonly string[];
  readonly title?: string;
  readonly body: string;
  readonly deleted_placeholder: boolean;
  readonly anonymized: false;
  readonly attachments: readonly ContributionAttachmentView[];
  readonly created_at: string;
  readonly updated_at: string;
  readonly incorporated_at?: string;
}

export interface FollowUpSession {
  readonly followup_token: string;
  readonly expires_at: string;
  readonly status: "pending_deletion";
  readonly deletion_requested_at: string;
  readonly erasure_due_at: string;
  readonly pending_transfers: readonly PendingTransferSummary[];
  readonly transfers_complete: boolean;
}

export interface FollowUpStatus {
  readonly status: "pending_deletion";
  readonly deletion_requested_at: string;
  readonly erasure_due_at: string;
  readonly pending_transfers: readonly PendingTransferSummary[];
  readonly transfers_complete: boolean;
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function nonNilUuid(value: unknown): value is string {
  return typeof value === "string" && UUID_RE.test(value) && value.toLowerCase() !== NIL_UUID;
}

function nonEmptyString(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}

function optionalString(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

function stringList(value: unknown): string[] | null {
  if (!Array.isArray(value) || !value.every((entry): entry is string => typeof entry === "string")) {
    return null;
  }
  return value;
}

function uuidList(value: unknown): string[] | null {
  if (!Array.isArray(value) || !value.every(nonNilUuid)) return null;
  return value;
}

function parseCandidate(value: unknown): SuccessionCandidate | null {
  if (!isObject(value) || !nonNilUuid(value.user_id) || !nonEmptyString(value.issuer)
    || typeof value.is_organization_admin !== "boolean") {
    return null;
  }
  const label = optionalString(value.display_label);
  return {
    user_id: value.user_id,
    issuer: value.issuer,
    ...(label ? { display_label: label } : {}),
    is_organization_admin: value.is_organization_admin,
  };
}

export function parseOrgTransfer(value: unknown): OrgPendingTransfer | null {
  if (!isObject(value) || !nonNilUuid(value.transfer_id) || !nonNilUuid(value.organization_id)
    || !nonEmptyString(value.organization_name) || !nonNilUuid(value.nominee_user_id)
    || !nonEmptyString(value.nominee_issuer)
    || (value.target_role !== "owner" && value.target_role !== "admin")
    || !nonEmptyString(value.status) || !nonEmptyString(value.expires_at)) {
    return null;
  }
  return {
    transfer_id: value.transfer_id,
    organization_id: value.organization_id,
    organization_name: value.organization_name,
    nominee_user_id: value.nominee_user_id,
    nominee_issuer: value.nominee_issuer,
    target_role: value.target_role,
    status: value.status,
    expires_at: value.expires_at,
  };
}

export function parseProjectTransfer(value: unknown): ProjectPendingTransfer | null {
  if (!isObject(value) || !nonNilUuid(value.transfer_id) || !nonNilUuid(value.project_id)
    || !nonEmptyString(value.project_name) || !nonNilUuid(value.nominee_user_id)
    || !nonEmptyString(value.nominee_issuer) || !nonEmptyString(value.status)
    || !nonEmptyString(value.expires_at)) {
    return null;
  }
  const orgId = nonNilUuid(value.organization_id) ? value.organization_id : undefined;
  return {
    transfer_id: value.transfer_id,
    project_id: value.project_id,
    project_name: value.project_name,
    ...(orgId ? { organization_id: orgId } : {}),
    nominee_user_id: value.nominee_user_id,
    nominee_issuer: value.nominee_issuer,
    status: value.status,
    expires_at: value.expires_at,
  };
}

export function parsePendingTransferSummary(value: unknown): PendingTransferSummary | null {
  if (!isObject(value) || !nonNilUuid(value.transfer_id)
    || (value.scope !== "organization" && value.scope !== "project")
    || !nonNilUuid(value.resource_id) || !nonEmptyString(value.resource_name)
    || !nonNilUuid(value.nominee_user_id) || !nonEmptyString(value.nominee_issuer)
    || !nonEmptyString(value.status) || !nonEmptyString(value.expires_at)) {
    return null;
  }
  return {
    transfer_id: value.transfer_id,
    scope: value.scope,
    resource_id: value.resource_id,
    resource_name: value.resource_name,
    nominee_user_id: value.nominee_user_id,
    nominee_issuer: value.nominee_issuer,
    status: value.status,
    expires_at: value.expires_at,
  };
}

export function parseLifecycleSummary(value: unknown): AccountLifecycleSummary | null {
  if (!isObject(value) || !nonNilUuid(value.user_id)
    || (value.status !== "active" && value.status !== "suspended"
      && value.status !== "pending_deletion" && value.status !== "erased")
    || typeof value.deletion_grace_days !== "number"
    || !Number.isInteger(value.deletion_grace_days)
    || value.deletion_grace_days < 1 || value.deletion_grace_days > 365) {
    return null;
  }
  const suspendedAt = optionalString(value.suspended_at);
  const deletionAt = optionalString(value.deletion_requested_at);
  const erasureDueAt = optionalString(value.erasure_due_at);
  const erasedAt = optionalString(value.erased_at);
  return {
    user_id: value.user_id,
    status: value.status,
    ...(suspendedAt ? { suspended_at: suspendedAt } : {}),
    ...(deletionAt ? { deletion_requested_at: deletionAt } : {}),
    ...(erasureDueAt ? { erasure_due_at: erasureDueAt } : {}),
    ...(erasedAt ? { erased_at: erasedAt } : {}),
    deletion_grace_days: value.deletion_grace_days,
  };
}

function parseCandidateList(value: unknown): SuccessionCandidate[] | null {
  if (!Array.isArray(value)) return null;
  const candidates: SuccessionCandidate[] = [];
  for (const rawCandidate of value) {
    const parsed = parseCandidate(rawCandidate);
    if (!parsed) return null;
    candidates.push(parsed);
  }
  return candidates;
}

function parseOptionalTransfer<T>(raw: unknown, parser: (v: unknown) => T | null): { ok: true; value?: T } | { ok: false } {
  if (raw === undefined) return { ok: true };
  const parsed = parser(raw);
  return parsed ? { ok: true, value: parsed } : { ok: false };
}

function parseOrgResponsibilityRow(row: unknown): OrgResponsibilityItem | null {
  if (!isObject(row) || !nonNilUuid(row.organization_id) || !nonEmptyString(row.organization_name)
    || typeof row.archived !== "boolean" || typeof row.blocking !== "boolean"
    || !nonEmptyString(row.required_responsibility) || typeof row.covered_by_other_admin !== "boolean") {
    return null;
  }
  const actions = stringList(row.allowed_actions);
  const candidates = parseCandidateList(row.eligible_successors);
  const pending = parseOptionalTransfer(row.pending_transfer, parseOrgTransfer);
  if (!actions || !candidates || !pending.ok) return null;
  return {
    organization_id: row.organization_id,
    organization_name: row.organization_name,
    archived: row.archived,
    blocking: row.blocking,
    required_responsibility: row.required_responsibility,
    covered_by_other_admin: row.covered_by_other_admin,
    allowed_actions: actions,
    eligible_successors: candidates,
    ...(pending.value ? { pending_transfer: pending.value } : {}),
  };
}

export function parseHiveResponsibilities(value: unknown): HiveResponsibilitiesReport | null {
  if (!isObject(value) || value.service !== "hive" || value.status !== "ready"
    || typeof value.blocking_count !== "number" || !Array.isArray(value.organizations)) {
    return null;
  }
  const organizations: OrgResponsibilityItem[] = [];
  for (const row of value.organizations) {
    const parsed = parseOrgResponsibilityRow(row);
    if (!parsed) return null;
    organizations.push(parsed);
  }
  return { blocking_count: value.blocking_count, organizations };
}

function parseProjectArchiveReason(value: unknown): ProjectArchiveReason | undefined {
  if (value === "independent" || value === "organization_archive") return value;
  return undefined;
}

function parseProjectResponsibilityRow(row: unknown): ProjectResponsibilityItem | null {
  if (!isObject(row) || !nonNilUuid(row.project_id) || !nonEmptyString(row.project_name)
    || (row.owner_type !== "personal" && row.owner_type !== "organization")
    || !nonEmptyString(row.status) || typeof row.blocking !== "boolean") {
    return null;
  }
  if (!nonEmptyString(row.required_responsibility)
    || typeof row.covered_by_org_inheritance !== "boolean"
    || typeof row.requires_direct_project_transfer !== "boolean") {
    return null;
  }
  const actions = stringList(row.allowed_actions);
  const candidates = parseCandidateList(row.eligible_successors);
  const pending = parseOptionalTransfer(row.pending_transfer, parseProjectTransfer);
  if (!actions || !candidates || !pending.ok) return null;
  const orgId = nonNilUuid(row.organization_id) ? row.organization_id : undefined;
  const reason = parseProjectArchiveReason(row.archive_reason);
  return {
    project_id: row.project_id,
    project_name: row.project_name,
    owner_type: row.owner_type,
    ...(orgId ? { organization_id: orgId } : {}),
    status: row.status,
    ...(reason ? { archive_reason: reason } : {}),
    blocking: row.blocking,
    required_responsibility: row.required_responsibility,
    covered_by_org_inheritance: row.covered_by_org_inheritance,
    requires_direct_project_transfer: row.requires_direct_project_transfer,
    allowed_actions: actions,
    eligible_successors: candidates,
    ...(pending.value ? { pending_transfer: pending.value } : {}),
  };
}

export function parseManifestoResponsibilities(value: unknown): ManifestoResponsibilitiesReport | null {
  if (!isObject(value) || value.service !== "manifesto" || value.status !== "ready"
    || typeof value.blocking_count !== "number" || !Array.isArray(value.projects)) {
    return null;
  }
  const projects: ProjectResponsibilityItem[] = [];
  for (const row of value.projects) {
    const parsed = parseProjectResponsibilityRow(row);
    if (!parsed) return null;
    projects.push(parsed);
  }
  return { blocking_count: value.blocking_count, projects };
}

export function parseArchivedOrgProjects(value: unknown, organizationId: string): ArchivedOrgProjectItem[] | null {
  if (!isObject(value) || value.organization_id !== organizationId || !Array.isArray(value.projects)) {
    return null;
  }
  const items: ArchivedOrgProjectItem[] = [];
  for (const row of value.projects) {
    if (!isObject(row) || !nonNilUuid(row.project_id) || !nonEmptyString(row.project_name)
      || (row.visibility !== "public" && row.visibility !== "internal" && row.visibility !== "private")
      || (row.archive_reason !== "independent" && row.archive_reason !== "organization_archive")
      || typeof row.eligible_for_bulk_reopen !== "boolean") {
      return null;
    }
    // Enforce STORY-018 invariant client-side as well: independent archives are never bulk-eligible.
    if (row.eligible_for_bulk_reopen !== (row.archive_reason === "organization_archive")) {
      return null;
    }
    const archivedAt = optionalString(row.archived_at);
    items.push({
      project_id: row.project_id,
      project_name: row.project_name,
      visibility: row.visibility,
      archive_reason: row.archive_reason,
      ...(archivedAt ? { archived_at: archivedAt } : {}),
      eligible_for_bulk_reopen: row.eligible_for_bulk_reopen,
    });
  }
  return items;
}

export function parseBulkUnarchiveOutcome(value: unknown, organizationId: string): BulkUnarchiveOutcome | null {
  if (!isObject(value) || value.organization_id !== organizationId) return null;
  const unarchived = uuidList(value.unarchived_project_ids);
  const skipped = uuidList(value.skipped_independent_project_ids);
  if (!unarchived || !skipped) return null;
  return {
    organization_id: organizationId,
    unarchived_project_ids: unarchived,
    skipped_independent_project_ids: skipped,
  };
}

export function parseBulkProjectTransferOutcome(value: unknown): BulkProjectTransferOutcome | null {
  if (!isObject(value) || !Array.isArray(value.created_transfers)) return null;
  const created: ProjectPendingTransfer[] = [];
  for (const item of value.created_transfers) {
    const parsed = parseProjectTransfer(item);
    if (!parsed) return null;
    created.push(parsed);
  }
  const skipped = uuidList(value.skipped_already_pending_project_ids);
  if (!skipped) return null;
  return { created_transfers: created, skipped_already_pending_project_ids: skipped };
}

export function parseContribution(value: unknown): ProjectContributionView | null {
  if (!isObject(value) || !nonNilUuid(value.id) || !nonNilUuid(value.project_id)
    || (value.kind !== "message" && value.kind !== "draft" && value.kind !== "proposal" && value.kind !== "incorporated")
    || typeof value.body !== "string" || typeof value.deleted_placeholder !== "boolean"
    || value.anonymized !== false || !Array.isArray(value.attachments)
    || !nonEmptyString(value.created_at) || !nonEmptyString(value.updated_at)) {
    return null;
  }
  const coAuthors = uuidList(value.co_author_user_ids);
  if (!coAuthors) return null;
  const attachments: ContributionAttachmentView[] = [];
  for (const att of value.attachments) {
    if (!isObject(att) || !nonNilUuid(att.id) || !nonEmptyString(att.file_name)
      || !nonEmptyString(att.content_type) || typeof att.size_bytes !== "number") {
      return null;
    }
    attachments.push({
      id: att.id,
      file_name: att.file_name,
      content_type: att.content_type,
      size_bytes: att.size_bytes,
    });
  }
  const parentId = nonNilUuid(value.parent_id) ? value.parent_id : undefined;
  const authorUserId = nonNilUuid(value.author_user_id) ? value.author_user_id : undefined;
  const authorLabel = optionalString(value.author_display_label);
  const title = optionalString(value.title);
  const incorporatedAt = optionalString(value.incorporated_at);
  return {
    id: value.id,
    project_id: value.project_id,
    kind: value.kind,
    ...(parentId ? { parent_id: parentId } : {}),
    ...(authorUserId ? { author_user_id: authorUserId } : {}),
    ...(authorLabel ? { author_display_label: authorLabel } : {}),
    co_author_user_ids: coAuthors,
    ...(title ? { title } : {}),
    body: value.body,
    deleted_placeholder: value.deleted_placeholder,
    anonymized: false,
    attachments,
    created_at: value.created_at,
    updated_at: value.updated_at,
    ...(incorporatedAt ? { incorporated_at: incorporatedAt } : {}),
  };
}

export function parseProjectContributions(value: unknown, projectId: string): ProjectContributionView[] | null {
  if (!isObject(value) || value.project_id !== projectId || !Array.isArray(value.contributions)) return null;
  const items: ProjectContributionView[] = [];
  for (const row of value.contributions) {
    const parsed = parseContribution(row);
    if (!parsed) return null;
    items.push(parsed);
  }
  return items;
}

export function parseFollowUpStatus(value: unknown): FollowUpStatus | null {
  if (!isObject(value) || value.status !== "pending_deletion"
    || !nonEmptyString(value.deletion_requested_at) || !nonEmptyString(value.erasure_due_at)
    || !Array.isArray(value.pending_transfers) || typeof value.transfers_complete !== "boolean") {
    return null;
  }
  const pending: PendingTransferSummary[] = [];
  for (const item of value.pending_transfers) {
    const parsed = parsePendingTransferSummary(item);
    if (!parsed) return null;
    pending.push(parsed);
  }
  return {
    status: "pending_deletion",
    deletion_requested_at: value.deletion_requested_at,
    erasure_due_at: value.erasure_due_at,
    pending_transfers: pending,
    transfers_complete: value.transfers_complete,
  };
}

export function parseFollowUpSession(value: unknown): FollowUpSession | null {
  if (!isObject(value) || !nonEmptyString(value.followup_token) || !nonEmptyString(value.expires_at)) {
    return null;
  }
  const base = parseFollowUpStatus(value);
  if (!base) return null;
  return {
    followup_token: value.followup_token,
    expires_at: value.expires_at,
    ...base,
  };
}

export function readErrorCode(value: unknown): string | undefined {
  if (!isObject(value) || !isObject(value.error)) return undefined;
  if (typeof value.error.code === "string") return value.error.code;
  if (typeof value.error.error_code === "string") return value.error.error_code;
  return undefined;
}
