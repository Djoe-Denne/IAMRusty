# Enterprise provisioning — authority and reconciliation

**Accepted, partially implemented.** [ADR-0420](../adr/0420-enterprise-provisioning-authority.md)
defines this boundary for [STORY-029.01](<../../obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks/story-029.01 - Define-the-source-of-truth-for-enterprise-identities-and-memberships.md>)
E1/E2, covering [STORY-029](<../../obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks/story-029 - Synchronize-users-groups-and-memberships-from-my-enterprise.md>)
E1–E4. The [controlled integration](controlled-directory-provisioning.md#managed-directory-setup)
supports opt-in sealed directory imports and conditional SCIM writes.
[Hosted tests](enterprise-delivery.md#provisioning-and-access) exercised
OpenLDAP, SCIM, group grants, effective withdrawal and recovery. The
[AD export](controlled-directory-provisioning.md#active-directory-qualification)
uses Samba AD as its qualification target. The examples below specify expected
outcomes; use the [administrator guide](../functional/work-sign-in.md#synchronization-and-provider-limits)
for the available controls.

## E1 — Who owns each fact?

**Population.** `(organization_id, population_id)` identifies a managed set
independently of its source. Its active binding records an immutable `source_id`,
kind (read-only LDAP/AD or SCIM), approved scope fingerprint, binding epoch and
configuration revision. Serialize selection across the organization, compare the
expected revision and enforce one active binding per population at the writer.
Failed validation or a losing concurrent claim leaves the winner intact.

**Overlap.** Reject overlapping scopes even under
different names. Until disjointness can be proved, allow one population per
organization. A new filter, base DN or credential cannot transfer ownership.
A reviewed cutover starts a new epoch, rejects old writers and requires explicit
reconciliation. It transfers neither associations nor grants automatically.
Disabling sign-in is not a directory withdrawal.

**Admission.** Source selection and reports require an authorized organization
administrator through the [bound browser session](../adr/0417-browser-only-platform-user-access.md).
Use separate [workload identities](../adr/0307-workload-identity-port.md) for
read-only pulls and authenticated pushes. Resolve organization, source, scope
and epoch from the authorized binding, never a caller override. Refuse foreign,
disabled or unauthorized requests before mutation or receipt disclosure. No
write-back, browser credential reuse by jobs or direct cross-service database access.

**Stable keys.** Within `(organization_id, population_id, source_id)`:

- Map each `(kind, stable_source_key)` uniquely to a non-reused `PersonId` or
  `GroupId`. Configuration revision is not identity. Rename in place; a different
  immutable key creates a different entry. DN, email, login and labels are attributes.
- Require one canonical representation of LDAP [entryUUID](https://www.rfc-editor.org/rfc/rfc4530.html#section-2.4)
  or AD [objectGUID](https://learn.microsoft.com/en-us/windows/win32/ad/using-objectguid-to-bind-to-an-object).
  For SCIM use the provider-issued, stable, non-reassignable [resource `id`](https://www.rfc-editor.org/rfc/rfc7643.html#section-3.1),
  unique across the provider. Client `externalId` is domain-scoped correlation,
  not a guaranteed unique key or an IAM subject.
- A direct edge is the pair `(GroupId, PersonId)` in that same scope. Resolve
  [SCIM `members[].value`](https://www.rfc-editor.org/rfc/rfc7643.html#section-4.2)
  by resource `id`. Reject contradictory keys or foreign endpoints. Report
  missing, ambiguous or unsupported nested references; never infer or flatten an
  edge. An invalid reference prevents publication of the affected delta or snapshot.

**Association.** Import starts `Unassociated`, even for an active person.
Only IAM can confirm a link between the scoped `PersonId`, verified provider
authority and subject, and the [exact target principal](authz-trust-domain-boundary.md)
`(issuer, UUID subject)` at an association revision. Require proven immutable
correlation across namespaces and explicit user confirmation under STORY-024.02
(recent account proof, provider proof, applicable verification and any required
second factor).
Neither equal strings across namespaces nor a verified email prove correlation.
Without proof report `Unresolved`. IAM checks uniqueness and revision atomically:
competing claims yield at most one link; a conflict neither transfers it nor
discloses the other account. Revocation ends eligibility; re-import cannot relink.
Provisioning never creates or deletes a personal account, changes credentials,
issues a session or sends an invitation.

**Access.** Hive reads the scoped person status and group IDs at a confirmed
directory revision and re-evaluates when either directory or IAM evidence changes.
A mapped grant requires a current active, unblocked person, confirmed association,
confirmed edge and explicitly approved mapping. Missing or inconsistent evidence
cannot add rights. Group names confer none. Loss of an edge, group or mapping
removes only its contribution; preserve independent direct and mapped reasons.

## E2 — Which changes count?

**Order and retries.** Scope operations and receipts to the binding epoch.
Record operation ID, expected configuration, source position, predecessor or
snapshot base, and a digest of the canonical change. Check receipts before
classifying an authorized retry as stale. The same change at the same position
returns the original receipt and current outcome without repeating effects.
Reusing an operation ID for a different change or a position for different
content is `Conflict`. Older unseen input is `Stale`. Neither changes the
published view or cursor.

Apply a delta only after its predecessor. Bound pending work, report `PendingGap`
and request replay. Drain in source order, or require an authoritative rebase
that accounts for missing withdrawals. Never skip a gap on timeout. Arrival
time, queue order and timestamps do not prove source order.

**SCIM ordering.** Prefer source-sequenced deltas.
[Resource ETags](https://www.rfc-editor.org/rfc/rfc7644.html#section-3.14)
can check equality, not order a population. For unsequenced clients, STORY-029.03
must agree expected-version checks plus refetch and reconciliation, and a stable
retry key for ambiguous creates. Without sufficient evidence return `Conflict`,
never guess by attributes or accept a blind overwrite. Apply all operations in
one [PATCH](https://www.rfc-editor.org/rfc/rfc7644.html#section-3.5.2) atomically.

**Snapshots.** Stage pages under one run, fixed binding and revision, base cursor
and consistent source cut. Resume only with the same evidence; otherwise restart.
Require all people, groups and edges, successful completion of every read,
unchanged visibility, consistent pages, resolved endpoints and a valid final
position. A last page alone proves none of this. Interruption, truncation or
missing proof means `Incomplete`: no published diff, cursor advance or removal.
An unassociated person is a valid entry, not an incomplete read. Only a complete
current cut can establish absence within its exact scope. Silence, list results
and fields outside a delta's semantics cannot establish removal.

**Empty replacement.** Report `PendingReview` if
a complete snapshot would take a population from one or more people to zero.
Keep the prior view and cursor until an authorized organization administrator
confirms the exact cut. Recheck permission, scope, epoch, revision, base and
cut at commit. Approval cannot make an incomplete run complete. An explicit
person deactivation takes effect without waiting for snapshot review.

**Withdrawal and recovery.** Confirmed person deletion, deactivation
(including [SCIM `active: false`](https://www.rfc-editor.org/rfc/rfc7643.html#section-4.1.1))
or proven absence records an organization block with cause, revision and prior
target evidence. Preserve it across restarts, cutovers, later positive imports
and relinking. Lift it only when the current authority proves the same person
active at a strictly newer position **and** an authorized organization
administrator explicitly approves that evidence. Recheck the latest withdrawal,
binding, person, evidence and permission at commit. A superseding withdrawal
invalidates the approval. Recompute eligibility from current links, mappings
and grants; never restore a saved privilege set. Group loss is not person
deactivation.

**Commit and report.** Compare the active binding, epoch, scope, configuration
revision and base cursor in the writer transaction. A concurrent winner makes
an obsolete base `Stale`; re-evaluate duplicates against its receipt. Publish
the generation or delta, new directory revision, withdrawal tombstones, cursor,
receipt, report and [outbox intent](../adr/0301-outbox-transactionnel-rustycog.md)
together. No remote call inside the transaction. Replay delivery after commit;
consumers deduplicate, reject older revisions and reconcile gaps from authoritative
state. Report `Complete` with change counts and unresolved entries, or the
specific non-success outcome, including `Unavailable` when confirmation is
unknown. Expose bounded counts, opaque references and reasons, not raw records,
credentials or conflicting account details.

Distinguish receipt, directory confirmation, pending enforcement and effective
withdrawal. A queued notification is not enforcement. STORY-031.01 requires an
authoritative, fail-closed check on the next protected organization action,
including old sessions, alternate sign-in and delayed projections. A block
overrides direct privileges there; the personal account and other organizations
remain usable.

## Examples and expected outcomes

- **E1 · competing owners.** LDAP and SCIM claim the same population at revision
  7 concurrently. One wins; the other conflicts. A late write from a superseded
  epoch is stale. No directory write-back occurs.
- **E1 · equal email.** Two keys and a personal account share one verified email.
  Import yields two unassociated people, zero links, sessions or grants. Rename
  one person and their group: both IDs and their single edge survive. Even after
  an explicit link, a replacement with a new key inherits neither link nor edge.
- **E1 · competing links.** Two principals with the same UUID but different
  issuers claim one person. Only a proven, confirmed claim can win. The other
  cannot overwrite it or obtain its rights.
- **E2 · interrupted read.** A scan sees 2 of 20 people and stops. All 20 stay
  published at the old cursor. An unchanged, resumed complete cut with 19
  confirms one withdrawal. A subsequent complete empty cut awaits administrator
  confirmation; a partial empty cut is `Incomplete`.
- **E2 · concurrent publication.** A scan starts at cursor 40. A delta commits
  deactivation at 41 before the scan publishes. The old base is `Stale` even
  with all pages present. Cursor 41 and the withdrawal stand.
- **E2 · reordered changes.** From cursor 40, positive observation 42 arrives
  before deactivation 41. Hold 42 at cursor 40. Process 41, then 42: cursor 42,
  person still blocked, as in ordered delivery. Replay 41: same receipt, one
  logical withdrawal. Change its payload: `Conflict`. An older unseen positive
  is `Stale`. Removing only a group edge instead would preserve a direct grant.
- **E2 · recovery.** After withdrawal at 41, neither approval without new
  evidence nor active evidence at 42 alone unblocks the person. Approval
  of 42 while current permits reevaluation. A mapping removed since 41
  stays removed. A new withdrawal at 43 makes approval of 42 ineffective.
- **E2 · interrupted commit.** Crash before commit: old view and cursor, no
  published effect. Lose the reply after commit: retry finds the receipt. With
  delivery unavailable, show pending enforcement, never effective withdrawal
  solely because the outbox contains the change.
