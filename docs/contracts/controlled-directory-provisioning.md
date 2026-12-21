# Controlled directory snapshot provisioning

**Status: opt-in implementation; deployment and provider qualification are separate.**
[ADR 0420](../adr/0420-enterprise-provisioning-authority.md) and the
[enterprise provisioning contract](enterprise-provisioning.md) govern authority,
identity and publication. The product owner approved a dedicated provisioning
administration path for organizations that Hive knows are local, with sign-in
administration fenced at enrollment. The initial directory profile requires an
immutable or verifiably quiesced read view and established full visibility.
For current [operator setup](../guides/enterprise-setup.md#connect-a-company-directory)
and [administrator steps](../functional/work-sign-in.md#synchronization-and-provider-limits),
use the opt-in path below. The [later hosted campaigns](enterprise-delivery.md#provisioning-and-access)
cover OpenLDAP imports, conditional SCIM changes, effective withdrawal and
recovery. The next section records the earlier PR #144 baseline only.

## Merged evidence boundary

PR #144 merged the dormant core at `e0f92b26dfe2c601475074cc25c633baa5d708e9`.
At that checkpoint, the acceptance criteria were still unchecked. Evidence
for that revision was limited to the following:

- Native reader/processor evidence comprises 73 unit cases, six initial protocol
  cases, an eight-case processor run, a nine-case review-hardening run, and a
  final ten-case protocol run. The two-generation witness `b56b434c` carries real
  server-assigned `entryUUID` values across offline OpenLDAP generations and
  proves rename/membership continuity, explicit deactivation, genuine absence,
  stable registry IDs, and restricted-read `Incomplete`. The nine-case run proves
  real complete-empty review with exact confirmation/supersession, stale-attempt
  refusal, durable withdrawal, expiry during finalization, and atomic report and
  outbox effects. These are writer/protocol proofs, not deployed enrollment.
- IAM passed 20 PostgreSQL writer cases and 197 application/infra unit cases at
  its recorded checkpoint; the corrected timeout/retry oracle later passed in CI.
  Hive passed 25 native cases. The private bridge passed four IAM boundary cases
  and four Hive loopback TLS cases, with standalone and monolith compilation.
  PostgreSQL outbox checks do not prove broker delivery.
- Independent static reviews passed the dormant reader and processor security and
  correctness boundaries. Later primary evidence addressed test findings T-1–T-4
  and performance findings RP-1/RP-2. RP-3 remains partial pending global runtime
  admission, retry pacing and retention; RP-4 finalization-cost measurement is open.
- Hosted campaign `50476954224`/1 and independent revision verification passed on
  test merge `63045f1c39c06fa1c50645a98c134a6fa21fcc81`, using producer
  `50476495341`/1 on head `ef1aa49e04353bc11f12a9848b84a1e165fe466e`. All 16 cases
  completed; `auth-work-ldap` passed 108/108 checks in one iteration and 21
  requests. SAN restoration, sandbox/renderer observation and cleanup passed.
  This qualifies interactive OpenLDAP sign-in only.
- Backlog commit `bc18c9dc5375799783505bc122d396ad4b4ecce2` contains only the
  Backlog note. After normal merge refusal, the user explicitly authorized an
  admin merge without waiting for the new head's checks. Neither that commit nor
  final merge `e0f92b26` inherits the hosted qualification envelope.

## Managed directory setup

The opt-in path extends the earlier core. WorkConnect selects a single
approved profile per organization. The private control listener uses a pinned
client certificate and a dedicated action credential. A separate [SCIM
profile](scim.md) shares the publication writer. An explicit pull reads a
sealed generation. A process admits two concurrent reads and paces starts
per source; a database lease serializes the publication. Deployment-wide
scheduling, egress restrictions, operator custody of the manifest, broker
delivery, finalization cost and Microsoft interoperability still need
independent evidence.

The browser sends a fresh bound request to Hive for each operation. GET
returns the current report. POST accepts one closed `action`:

- `enroll`: `enrollment_id`, `profile_id`, `binding_id`. The last two select
  an approved source and its population. Retain the same enrollment ID after
  an uncertain reply. A conflicting retry leaves the original intent intact.
- `report` and `pull`: return the last committed revision, counts, source
  cursor, current attempt state, groups, confirmed rules and any outstanding
  approval. `incomplete` preserves the previous publication. A successful
  pull may still require an empty-population review.
- `preview`: `mapping` holds an immutable `group_id`, an optional `project_id`
  and one `access` value (`read` or `write`). `confirm` accepts the
  `preview_id` only for the same administrator, organization and publication
  within five minutes. `revoke` takes a `rule_id`. Evaluate all independent
  reasons on the next action. A project rule applies only if Manifesto's
  writer resolves the requested project to the same organization.
- `check_withdrawal`: `issuer` and `subject` identify an exact account.
  `effective` requires a durable person block read from the authority. An
  unavailable peer returns an error. Neither an unprocessed queue item nor
  a successful delivery to a broker is an enforcement result.
- `review_recovery` uses the same account fields. Require a live IAM link,
  a current block and a strictly newer positive observation for that same
  identity in the same lineage. `review_empty` selects the exact complete
  generation under review from the operator mount. Either returns a
  five-minute preview with the affected count and publication revision.
- `approve` takes the opaque `review_id`. For recovery, Hive binds the preview
  to the reviewer, the target's issuer-qualified account, the exact directory
  person and the IAM link revision. It reads the live link and current block
  again before issuing the permit. Removing or replacing the link requires a
  new preview. The permit records the decision at issuance; it does not lock
  IAM across the subsequent WorkConnect transaction.
  Hive pins one active membership,
  its assignment and the exact administrative role through foreign keys.
  WorkConnect rechecks current blocks and consumes that permit atomically
  with the reviewed publication. A stale revision, competing reviewer or
  changed export cannot approve the action. On uncertain delivery, `settle`
  retrieves the recorded publication revision or permanently retires the
  permit unused. Release the grant only after observing that outcome. An
  outstanding permit therefore prevents a conflicting role revocation until
  settlement. Re-evaluate current rules after recovery.

For standalone operation set IAM `directory_enrollment.enabled` and configure
its `http` section. Allocate different credentials for closure and link
lookup, plus a dedicated Hive client identity separate from the gateway and
ordinary sign-in administration. Enable both `enabled` and `provisioning`
under Hive `directory_enrollment`. Configure the IAM `http` peer, private
`work_connect` peer and `project_peer` for the pinned Manifesto caller.
Configure Manifesto `directory_access` with `origin`, `ca_file`,
`identity_file` and `token_file`. Every standalone replica serving managed
projects needs that transport. The monolith injects the corresponding
capability. A standalone deployment dedicated to local organizations may
explicitly set `local_organizations_only = true` without a directory client.
The first successful mode registration on the Manifesto writer binds all
replicas to that mode. Missing configuration, conflicting settings and a
different mode on the same writer prevent startup.

Manifesto reads distinct organization owners from its writer in batches of
64. For each owner, Hive's private `POST /hive/internal/directory/v1/project-reads`
evaluates the same principal, block, active association and confirmed rules
as `project-access`. A denial or unavailable decision excludes that owner.
An empty set preserves independent support. Each mapped ID must match the
actual owner, and a mapping cannot grant access to a suspended project.
Manifesto applies this request's decisions to both the list and the count
before pagination. Keep these private routes and SCIM outside the browser gateway.

Hive organization search and membership lists use zero-based pages. Search
accepts a `page_size` from 1 to 100. Only distinct, admitted organizations
occupy a page. Continuation requires another admitted row; while a continuation
exists, totals are unknown. The final page reports the admitted total.

WorkConnect `directory_exports` and `scim` entries bind a complete scope.
An optional `login` specifies a confirmed connection and exact issuer.
LDAP/AD derive the opaque subject from the stable directory key. SCIM
requires an independently maintained `correlations` list of server-assigned
resource UUIDs and verified subject digests. Never copy a username or
`externalId` into this list. Without this independent evidence a SCIM record
stays unresolved. The publication count of unresolved entries describes
the associations known at publication time. It cannot confer current access.

## Enrollment and administration

Hive accepts a bound browser operation on the exact organization, checks a
fresh OpenFGA decision and verifies the issuer-qualified grant on its writer.
Only organizations explicitly recorded as local are eligible. Hive reserves a
durable enrollment operation and closes further S01 administration admission.
IAM closes the corresponding writer gate before WorkConnect accepts ownership,
including operations already admitted by Hive. Interactive sign-in, signup and
link are separate operations. WorkConnect records the exact ownership receipt
atomically. Hive reports `Managed` only after observing that receipt. An
unconfirmed step is retried by operation ID; timeout never reopens S01.
The first reservation expects WorkConnect authority revision zero. An
internal reconciliation capability can recover the same close intent after
the initiating administrator loses access; it does not grant authorization
to claim the source. While either enrollment phase is pending, an authorized
organization deletion returns a redacted `409 Conflict` and preserves the
organization, enrollment evidence, and related records. A managed-organization
decommissioning lifecycle is a separate decision.

Provisioning administration remains a separate capability on the organization
settings surface. It requires fresh Hive authority, issuer-qualified IAM
association evidence when applicable and authoritative WorkConnect block
evaluation. One durable, request-bound permit at a time serializes consumption
and invalidation. An authority writer must retire an outstanding permit at
WorkConnect before making the relevant revocation effective; its non-admitting
state survives uncertain outcomes. WorkConnect commits permit consumption with
the operation, with no network calls inside that transaction.

The browser API is scoped to
`/hive/api/organizations/{organization_id}/directory-provisioning`. An
administrator can request enrollment or a pull, inspect a bounded report, and
explicitly confirm a reviewed empty cut or eligible recovery by opaque
reference. No browser payload supplies directory records, source positions or
coverage. A separately authenticated workload resolves the approved binding and
performs the pull. Standalone uses private peer-authenticated transport;
monolith uses the equivalent in-process capability.

The standalone close RPC uses a separate action credential and pins the
verified Hive client leaf by its DER SHA-256 fingerprint, supplied as
unpadded base64url. Its certificate has exactly one SAN: the configured
dedicated DNS name. The public edge rejects the private route namespace.
Before enabling the first close, verify that every serving IAM writer honors
the latch, drain older writers, and prevent them from reconnecting or
returning during rollback.

## Sealed OpenLDAP export profile

One approved suffix is served over LDAPS with a dedicated read-only bind and a
dedicated trust store. The independent export producer must stop relevant
writers and replication before sealing the view. A changing live OpenLDAP
backend, or `olcReadonly` alone on a replication consumer, does not establish
this. A trusted operator channel supplies the manifest; the read credential and
browser cannot produce or approve it.

- The suffix base entry has one `description` value containing the immutable
  export UUID. The reader checks it before and after the searches, on the same
  TLS connection. The producer pins the endpoint, source lineage, approved
  binding and scope, and assigns a strictly ordered position to the sealed
  export. A restored or replaced producer may not relabel old data as newer.
- `inetOrgPerson`: one `entryUUID`, one `cn` and one `employeeType`. This
  restricted profile uses the literal `active` or `inactive` status. Lockout
  and bind errors are not deactivation. `groupOfNames`: one `entryUUID`, one
  `cn` and one or more `member` values. Place the bind identity outside the
  imported classes.
- The reader exhausts critical paged searches, checks each response and final
  control, and refuses referrals. A member is resolved by `entryDN` matching
  inside the approved suffix on the same connection, and must resolve to one
  imported person. A member-supplied DN is never used as a search base.
  Empty `groupOfNames` entries, nested groups, duplicate or
  unresolved endpoints and unsupported membership schemes are outside the
  profile. A failing reference makes the cut incomplete; no inferred edges.
- The manifest contains the versioned projection fingerprint for the exact
  binding and position. The trusted producer derives it from the frozen
  backend or another independently proven full export. People, group and edge
  sets are ordered by scoped immutable keys; labels are the exact UTF-8 bytes
  of `cn`; the explicit activity value and each direct edge are included. An
  omitted row, omitted member value or different value cannot match the
  expected complete projection. A digest derived from the reader's own
  visibility would not provide this evidence.
- The reader uses a bounded session, requests and record count. Completing an
  LDAP page is only transport evidence. A failed search, changed marker, or
  projection mismatch produces an incomplete read, without publication. A lost
  connection discards its page cookie. Restart from the first page under the
  same immutable manifest and binding; a changed manifest or base is a new
  run. Publication retries use the original operation and exact receipt.

The sealed reader uses a distinct pull-driven LDAPS transport. It admits the
entire LDAP frame, including its header, against a 9 MiB per-frame and 32 MiB
per-read budget before reading or decoding the body. Responses use a bounded,
borrowed grammar; one request is outstanding and decoded frames are not
queued. These budgets do not describe TLS record buffering or process memory.
Production activation additionally requires bounded concurrent admission and
operator-approved endpoint and egress policy.

## Active Directory qualification

The candidate profile reads an independently sealed naming context over
verified LDAPS. It requires the same base marker and independent projection
as the LDAP profile. Use a scoped export containing normal users and domain
groups, without computers, trust accounts, nested groups or built-in SIDs.
Decode binary `objectGUID` using Microsoft byte order. Require
`userAccountControl` with `NORMAL_ACCOUNT`; the `ACCOUNTDISABLE` bit records
explicit inactivity. Read consecutive `member` ranges on one connection and
recheck the group GUID and DN on every continuation. Resolve `primaryGroupID`
against the group SID in the user's own SID domain. Missing primary groups,
duplicate SIDs, hidden entries, unsupported references or incomplete ranges
prevent publication. Direct member DNs must match the canonical names in the
same sealed export. A USN, a paging cookie or AD-shaped test data
does not substitute for this evidence. The owner selected Samba AD for
qualification on 2026-12-21. The hosted operator seals a quiescent OU,
checks its object revisions before replacement and after the second read,
and examines the controller's audit for remote writes. Login and export
use different read-only accounts. Only the operator can move, rename,
disable or recreate the test user. Microsoft AD DS remains unverified.

The [scripted LDAPS exporter](../../services/WorkConnect/infra/src/directory/openldap_export/ad/tests/ldaps.rs)
checks each operation tag: one bind, then searches. The first generation
contains a ranged membership and a primary group. The next one changes the
user's DN and label, removes a direct membership and sets `ACCOUNTDISABLE`
without changing the GUID. A disconnect after the users page yields no
publishable result. A new connection restarts from the same seal, then the
reconciler attributes the withdrawal to the prior target. A separate case
rejects a group GUID change during range continuation. These tests exercise
TLS, the export reader and the reconciliation decision with a scripted peer.

## Publication and reporting

Show incomplete progress separately from the last published revision and
cursor. A complete replacement to zero people requires exact administrator
confirmation. A confirmed explicit deactivation is a separate withdrawal
cause. A snapshot cannot bridge a known ordered gap without replay or proof
that accounts for every missing withdrawal. A changed scope cannot prove that
an entry in the prior scope disappeared. Recovery needs strictly newer
authority evidence for the same person and explicit approval.

An unresolvable held delta must become an actionable failure at its original
receipt without dropping the pending interval. An authoritative rebase must
account for withdrawals in that interval before accepting a successor. Leave
the interval fenced if that evidence is unavailable. Across an epoch change,
evidence must also establish that the current immutable person continues the
same identity and that the observation follows the withdrawal in a proven
lineage. Raw sequence values in different epochs do not establish this.

Retain receipts and a stable event intent with every publication in the same
writer transaction. Delivery retries use the same event identity. Reports
distinguish an observed directory fact, a registered withdrawal, and pending
enforcement. Use `check_withdrawal` for the current enforcement decision. No provisioning
observation confers an IAM link, session, organizational role or OpenFGA tuple.

The proposed outbound contract is a versioned revision notification, carrying
an immutable event ID, organization and population IDs, authority epoch,
directory revision, and bounded change counts. It points to the immutable
publication and withdrawal facts for that revision. The private journal
retains reason, observation revision and prior issuer-qualified target
reference when it exists. Directory names, raw DNs, credentials and provider
profiles do not travel in the notification. A SQLx recorder must stage the
notification in the same writer transaction as the journal. Delivery
acknowledgement never marks a withdrawal effective.

Consumers deduplicate by event ID, reject older revisions, and reconcile gaps
against authorized, authoritative revision reads. The [SCIM profile](scim.md)
supplies ordered changes to the same writer. Each credential is scoped to
one source. STORY-030.01 uses confirmed stable IDs, association
evidence and explicit mapping provenance. STORY-031.01 decides enforcement
using the current authoritative block, including prior-epoch blocks.

Protocol references: [RFC 4511](https://www.rfc-editor.org/rfc/rfc4511.html),
[RFC 2696](https://www.rfc-editor.org/rfc/rfc2696.html),
[RFC 5020 `entryDN`](https://www.rfc-editor.org/rfc/rfc5020.html),
[OpenLDAP maintenance](https://www.openldap.org/doc/admin26/maintenance.html),
[AD member range retrieval](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-adts/e27b48db-6f82-44cd-9038-2e54f790cc1f),
[AD primary group](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-ada3/e12954a4-6865-4432-94e6-00c310ca87c0).
