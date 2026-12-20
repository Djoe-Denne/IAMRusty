# ADR 0423: Read current directory evidence before using a grant

Status: Proposed. Scope: STORY-024.02 E3, STORY-025 E3, STORY-029–031.
Related: [ADR 0420](0420-enterprise-provisioning-authority.md),
[ADR 0314](0314-principal-authority-through-openfga.md) and
[controlled directory provisioning](../contracts/controlled-directory-provisioning.md).

## Context

The existing Hive writer reserves a transition from a local organization to
one managed population. IAM can close the local administration path. Neither
step proves that the approved population has an owner. The WorkConnect
publication outbox describes observed changes, while an OpenFGA allow can
still be cached after a withdrawal.

## Decision

Hive verifies a fresh organization admin decision and a current writer grant
for the exact issuer and subject. Before reserving it resolves the approved
profile and population with WorkConnect. Reserve one immutable intent, close
IAM admission, recheck authority and ask WorkConnect to commit that exact
claim. Only acknowledge the resulting binding in Hive when all identities
match. Retry a lost reply using the same operation. Keep pending enrollment
closed to changes in the local sign-in administration path. A workload can
retry an already authorized close; it cannot select a new source.

WorkConnect receives only operator-approved source configurations. LDAP
readers verify the marker before and after the read and check a projection
digest from an independent sealed export. AD DS uses binary objectGUID,
normal-account status, direct membership ranges and primary group SIDs on
the same connection. Read-only pulls and SCIM share the organization lock.
The source writer returns its current revision, stable resource IDs, explicit
status and withdrawal facts through a private capability. No browser supplies
records, source credentials or a directory cursor.

IAM owns explicit work links. Require a confirmed link in the enrolled
organization for the exact principal and connection before using correlated
directory facts. A label, email or unverified external identifier cannot
establish that relationship. Keep a durable reference to prior associations
so removing a link cannot undo a block. Only a positive, current and
unambiguous association can support a mapped grant.

Hive owns explicit mappings. Preview the stable group, resource, action and
current population version; require explicit confirmation of that preview.
Grant only the approved action in the exact organization or project. Check
the current block before combining direct and mapped reasons. A stale
projection, old browser session or alternate sign-in cannot override a
confirmed withdrawal. Preserve permissions in other organizations. Failure
to read mandatory facts denies the affected operation. Do not call a queued
event an effective withdrawal.

## Consequences

Reading current evidence adds latency to managed organizations. It avoids an
authorization grace period and an additional role projection whose loss of
provenance could revoke unrelated grants. WorkConnect owns its own storage,
IAM owns account evidence, and Hive can change rules independently of both.
Remote operations finish outside writer transactions. The private HTTPS
and in-process adapters have the same closed request and result types.

**Backend k6 E2E: required** for registration, publication and status,
mapping preview and confirmation, overlapping support, removal and withdrawal
on the deployed services. Include an independent account and organization.
Native writer and protocol checks do not qualify browser or managed Windows
behavior.
