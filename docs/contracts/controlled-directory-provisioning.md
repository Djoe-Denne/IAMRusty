# Controlled directory snapshot provisioning

**Status: proposed integration contract.** [ADR 0420](../adr/0420-enterprise-provisioning-authority.md)
and the [enterprise provisioning contract](enterprise-provisioning.md) govern
authority, identity and publication. The product owner approved a dedicated
provisioning administration path for organizations that Hive knows are local,
with sign-in administration fenced at enrollment. The initial directory profile
requires an immutable or verifiably quiesced read view and established full
visibility. This document proposes how to meet those constraints and does not
attest deployed support.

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

The proposed browser API is scoped to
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

## Microsoft AD DS qualification

The candidate profile needs an independently sealed naming context, an
authenticated dedicated reader, verified visibility and export identity,
binary `objectGUID`, explicit `userAccountControl` and all `member` ranges
on the same DC connection. It also needs a defined and verified primary-group
rule: resolve `primaryGroupID` against a group SID in the approved scope or
reject an unsupported scope. A USN, a paging cookie or AD-shaped test data
does not substitute for this evidence. Microsoft AD DS qualification requires
a real isolated Microsoft environment. Existing AD DS sign-in code is
independent of this profile.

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
enforcement; enforcement itself belongs to STORY-031.01. No provisioning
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
against authorized, authoritative revision reads rather than infer an absence
from an event stream. STORY-029.03 may supply ordered SCIM inputs to the same
reducer and writer, without granting the credential used for one source
authority over another. STORY-030.01 uses confirmed stable IDs, association
evidence and explicit mapping provenance. STORY-031.01 decides enforcement
using the current authoritative block, including prior-epoch blocks.

Protocol references: [RFC 4511](https://www.rfc-editor.org/rfc/rfc4511.html),
[RFC 2696](https://www.rfc-editor.org/rfc/rfc2696.html),
[RFC 5020 `entryDN`](https://www.rfc-editor.org/rfc/rfc5020.html),
[OpenLDAP maintenance](https://www.openldap.org/doc/admin26/maintenance.html),
[AD member range retrieval](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-adts/e27b48db-6f82-44cd-9038-2e54f790cc1f),
[AD primary group](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-ada3/e12954a4-6865-4432-94e6-00c310ca87c0).
