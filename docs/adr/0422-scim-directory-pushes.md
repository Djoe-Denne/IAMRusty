# ADR 0422: Conditional SCIM writes to the directory journal

Status: Proposed. Scope: STORY-029.03. Related:
[ADR 0420](0420-enterprise-provisioning-authority.md),
[ADR 0417](0417-browser-only-platform-user-access.md).

## Context

Enterprise provisioning clients can retry after a lost response and can
submit changes based on old state. A timestamp or delivery order cannot
establish that a person should regain access. The existing WorkConnect
writer already serializes ownership, withdrawals and revision publication.

## Decision

Use the [SCIM profile](../contracts/scim.md) on WorkConnect. Resolve one
provisioning population per independently authenticated workload. Every
mutation goes through the command registry. Serialize reads and conditional
edits against the current binding, and commit a retry receipt in the same
transaction as the existing directory publication. Generate resource IDs at
the provider. A changed external ID, email or username cannot establish
person continuity. A confirmed withdrawal survives a later positive edit.

## Consequences

The shared population version can cause unrelated edits to require refetch.
It also protects changes to group membership caused by a user deletion.
One lock and one ordered revision make the trade-off appropriate for the
bounded directory size. A source must reconcile after a conflict. An
unconditional push, a second directory store and an independent projection
of names into OpenFGA would all lose authority or ordering information.
This decision grants no authority to enroll an organization.
