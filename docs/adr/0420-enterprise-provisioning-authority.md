# ADR-0420 — Give each enterprise population one provisioning authority

- Status: **Accepted** by the product owner on 2026-12-12.
- Implementation: **Partial** — a dormant provisioning core merged in PR #144; production activation, deployed qualification, effective enforcement, and story acceptance remain open.
- Date: 2026-12-12. Supersedes: none.
- Scope: STORY-029.01 E1/E2. [Provisioning contract](../contracts/enterprise-provisioning.md).

## Context

An organization can maintain a directory before anyone signs in. A read-only
LDAP/AD import and a SCIM push can describe the same people. Neither an email
match nor the last delivery establishes who owns a record, which account it
belongs to, or whether someone has left. A failed scan can look like an empty
directory.

[ADR-0305](0305-account-identity-trust-domain.md) assigns accounts and linking
to IAM and organization membership to Hive. The existing [IAM link port](../../services/IAMRusty/domain/src/port/browser_link.rs)
confirms a link; [Hive provider sync](../../services/Hive/domain/src/service/sync_service.rs)
handles invitations. Neither operation represents an unassociated directory entry.

## Decision

Give the planned WorkConnect service a separate provisioning module. It owns
source selection, directory people, groups, membership edges and reconciliation
history. Keep its credentials, jobs, data and commands independent of interactive
sign-in. Share one set of reconciliation rules across adapters. Never write back
to the enterprise directory.

Bind a stable organization population to one active source. Check ownership
again when publishing changes. Only ordered, confirmed facts can replace the
published view; only a complete, current snapshot can prove absence. Preserve
confirmed withdrawals across retries, source changes and later positive imports.

IAM alone confirms or revokes the association to an exact `(issuer, subject)`.
Hive alone combines it with directory facts and approved mappings to determine
access. A directory edge is neither a Hive membership nor an OpenFGA tuple.
Preserve the target authority through [authorization](0314-principal-authority-through-openfga.md)
and [projection](0303-sentinel-sync-worker-fga.md).

## Consequences and alternatives

This keeps importing independent of account creation and invitations. It costs
durable staging, receipts and withdrawal history. Consumers must reconcile
changes from both IAM and provisioning; queued delivery cannot prove access ended.
Putting the directory in IAM or Hive would mix observation with identity or
access decisions. A dedicated service would isolate jobs further but add a
deployment and recovery boundary before that need is established.

## Admission and recovery

- **Overlap:** concurrent sources in one organization require proof that
  their populations are disjoint. Reject a claim if that proof is missing.
- **Empty replacement:** an authorized administrator must confirm the exact
  complete snapshot before a nonempty population can become empty. This
  check never delays an explicit individual deactivation.
- **Recovery:** require both newer active evidence from the authoritative
  source and explicit approval by an authorized organization administrator.
  Recompute current access instead of restoring historical grants.
- **SCIM ordering:** refuse a change whose order cannot be established until
  reconciliation resolves it. STORY-029.03 defines the wire profile for
  conditional writes, retries and reconciliation.

STORY-024.02 must define trusted correlation and link proof. STORY-029.02,
STORY-029.03, STORY-030.01 and STORY-031.01 own adapter behavior, mappings and
enforcement. This proposal defines no wire format, sign-in exception or service
deployment, and does not amend [ADR-0100](0100-services-metier-hexagonaux-rustycog.md).
