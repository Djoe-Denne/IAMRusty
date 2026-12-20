# Organization data protection, version 1

Scope: STORY-032 through STORY-035. Start with the [administrator steps](../functional/organisation.md)
or [operator configuration](../guides/enterprise-setup.md#register-a-hive-key).
The inventory includes requirements beyond the [implemented paths](#operating-the-implemented-paths).
The integration protects non-public project text, history, authorized search,
[private project materials](private-project-materials.md), local summaries and
application snapshots. See the separate
[signing decision](../adr/0306-hive-iam-configuration-signature.md),
[workload identity](../adr/0307-workload-identity-port.md) and
[IAM password authority](password-verifier.md) for the other key purposes.

## Coverage matrix

Each entry identifies the owner, the copies it must protect, the recovery
rule and the deployment limit. Treat a derivative as private whenever its
source is private. Combining records from different organizations into one
protected object is unsupported.

1. **Organization administration — Hive.** `organizations` stores the
   directory name, public slug, owner identity, description, avatar reference
   and settings. The public directory identity and access policy are
   administrative metadata. The [current use case](../../services/Hive/application/src/usecase/organization.rs)
   rejects descriptions and avatar URLs on creation or update and rejects
   generic settings updates. Include the
   [creation transaction](../../services/Hive/infra/src/transaction.rs),
   responses, audit data and [events](../../crates/hive-events/src/organization.rs).
   Recovery must retain an independent path to administer a broken binding.
2. **Private project content — Manifesto.** Cover `projects.name` and
   `projects.description` for organization projects, including drafts,
   archived projects and suspended projects. The
   [mapper and list filters](../../services/Manifesto/infra/src/repository/project_repository.rs)
   and [transactional writer](../../services/Manifesto/infra/src/transaction.rs)
   now retain the placeholder `Protected project`, an opaque record ID
   and its revision. Resolve the real owner from the project writer.
   Bind the payload to that organization, project and version.
   Refuse unsupported ownership transfers or publications before moving
   content across boundaries. Keep personal projects independent.
3. **Events, history and asynchronous copies — producing service.** The
   [project event contract](../../crates/manifesto-events/src/project.rs)
   carries names. A private name must not enter an event, outbox, broker,
   replay, retry, dead-letter record, trace or log. Use a safe display
   reference and keep the authorization identifiers. Store private revisions
   as separately authenticated immutable versions. A queued job carries
   only references; resolve authority and custody again when it starts.
4. **Messages, attachments and drafts — content owner.** Store message text,
   filenames, object bytes, descriptions, previews, drafts and edits under
   distinct record purposes. An attachment requires protection for every
   chunk and an authenticated manifest. Manifesto stores a bounded message,
   its index and embedding, and any attachment chunks and manifest atomically.
   Drafts are restricted to the exact author. A company mailbox, large-file
   service and separate collaboration editor remain outside this integration.
   [Telegraph notifications](../../services/Telegraph/infra/src/repository/entity/notifications.rs)
   are account-addressed. They may carry an administrative notice or a
   reference, never a private excerpt, attachment or title. A provider
   receiving an email can retain it.
5. **Indexes, embeddings, AI inputs and generated results — processing
   service.** Protect terms, vectors, summaries, prompts, model output and
   any retained intermediate as separate records with the same organization
   and source authorization. A bounded search may decrypt authorized
   candidates in memory. SQL `LIKE` over private fields, clear full-text or
   vector indexes, cross-tenant caches and external inference are unsupported
   until independently qualified. The local project processor uses encrypted
   sparse sentence vectors and a message-local index. It reopens the encrypted
   question and source on each invocation, with current access and key checks.
   It never forwards plaintext to an external model or a shared vector store.
6. **Backups and restore — storage owner.** Include database replicas, WAL,
   dumps, snapshots, object versions and exported archives. An encrypted
   backup retains its original key/version dependency until replaced and
   verified or expired under the retention policy. Record its durable
   identity, scope and required versions. Restore into an isolated location,
   check current policy and every required unwrap before admitting data,
   and keep the current authority, revocation and key history. An old dump
   cannot restore an old authorization decision. Unregistered physical
   snapshots preclude a positive retirement decision.
7. **Separate domains.** IAM password verifiers, browser credentials, factor
   seeds, signing keys, directory evidence and OpenFGA projections retain
   their own contracts. No personal account or unrelated organization uses
   a withdrawn organization's key. Public information already disclosed
   cannot be recalled.

## Selection and recovery boundary

Before confirming creation, identify shared platform custody, dedicated
platform custody or enterprise custody. A shared key still requires a
different authenticated organization context and fresh data key per write.
A dedicated key has one registered organization. Enterprise custody uses an
operator-approved external key reference with a restricted workload identity.
No browser supplies key bytes, provider credentials or a network destination.
Associate each creation intent with the exact actor, organization and choice.
Retrying an identical intent returns the same organization. Reject changed
intent, ambiguous ownership, missing configuration or failed verification.
Until a successful scoped encrypt/decrypt test, hold protected writes closed.

During an outage expose only the organization identifier and public label,
authorized recovery administrators, selected mode, non-secret binding
reference, relevant versions, state, last verification time and outcome,
remaining dependency counts, and dated administrative action results.
Limit diagnostics to closed reasons. Do not expose record contents,
plaintext-derived labels, provider response bodies, endpoint details,
tokens or key material. Refusal or loss of provider access blocks each new
protected operation, including jobs and restores, immediately. Require a
positive test after a withdrawal before reopening. A provider failure is
insufficient evidence that a version is permanently destroyed.

## Architecture and eligibility

Disk encryption alone protects lost media while leaving independent tenant
withdrawal and portable backups unresolved. Direct remote encryption sends
each private payload to the provider, incurs transfer and size limits and
expands residency requirements. Client-only encryption prevents the required
server-side search and authorized processing. Select envelope encryption:
generate a fresh 256-bit data key per immutable write, use AES-256-GCM
through a maintained library, and send only the data key and opaque context
to the approved wrapping service. Bind format, organization, object,
purpose and content version as authenticated data. Authenticate the wrapping
context too. Store only ciphertext, nonce, tag, wrapped key and versioned
references. Keep data keys operation-local and erase transient buffers.

Use the [OpenBao 2.6 Transit API](https://openbao.org/docs/2.6.x/api/secret/transit/)
with a key generated in Transit. Require TLS with an approved trust root,
separate limited identities for key administration and data access,
`aes256-gcm96`, `derived = true`, controlled key versions, no convergent mode,
no deletion, no export and no plaintext backup. Validate metadata, scope and
an actual round trip.
An organization administrator cannot expand the service's key allowlist.
Software Transit does not establish hardware custody. Provider-backed
qualification requires an isolated real provider, exact release, ACLs,
availability boundary and live refusal/restoration evidence. The
[envelope encryption guide](https://docs.cloud.google.com/kms/docs/envelope-encryption)
also describes independent data keys and provider-held wrapping keys.

Select provider location and replication regions before activation. Even
opaque references, activity timing and wrapped keys are subject to residency
rules. Budget at least one remote operation per object read or write, plus
metadata and readiness checks. A search over N protected objects can require
N unwraps. Each provider call depends on network and provider availability.
Hive sets a two-second connect timeout and a four-second request timeout
and disables automatic retries. These are client settings. End-to-end
latency and metered costs remain unqualified. Never cache an authorization
or a reusable data key to avoid the provider call. Current authorization
applies when work is admitted; completed disclosure and already admitted
in-memory processing cannot be undone by a subsequent refusal.

Verify a new wrapping version before atomically switching new writes.
Rewrap existing data keys in bounded, restartable steps. Recheck the
version and ownership at commit, preserve old dependencies on interruption,
and report remaining live, historical and backup references separately.
Retirement needs an empty verified inventory. A confirmed lost version makes
its remaining dependent records unrecoverable.

**Backend k6 E2E: required** for creation, scope, isolation, failed selection,
storage, search, job start, rotation, interruption, restoration and denial.
Keep simulated, native provider and deployed evidence separate. This
inventory is the design deliverable for STORY-032.01.

## Operating the implemented paths

The browser entry point is **Paramètres du compte → Organisations et chiffrement**.
Choose `shared`, `dedicated` or `enterprise` explicitly. A retry of the
confirmed form reuses the same intent. A successful creation returns the
effective mode; it does not authorize storage. Open the organization and
verify the selected key. Platform modes select the corresponding operator
profile. For enterprise mode, supply the approved reference UUID. An
incorrect alternative cannot displace an existing binding. Reopen an
organization using its administration UUID. Each read and action requires
a fresh browser proof; the action also carries the generation reviewed.

Hive loads `[[custody]]` entries from its service configuration. Each entry
contains a distinct `reference`, `mode`, HTTPS `origin`, Transit `key`,
`ca_file`, restricted `token_file` and explicit `tls_group = "X25519MLKEM768"`.
The shared Transit transport accepts TLS 1.3 and `TLS_AES_256_GCM_SHA384`
with that group only. A deployment requiring the separate MAX transport
must keep this integration disabled pending provider and client support.
Supply `organization` for dedicated
and enterprise profiles only. Provision the key before verification. Limit
the application identity to reading its own key metadata and using
`encrypt`, `decrypt` and `rewrap` on that exact key. Keep provisioning,
policy changes, rotation and retirement outside this identity. The
Manifesto adapter requires the approved Hive CA and client certificate
plus distinct files for `token_file` and `custody_token_file`. Hive pins
the corresponding client leaf and separate credential digests. Network
destinations, tokens and key bytes are never browser inputs.

Access is checked on each use. A ready-state read makes two provider
requests (metadata and unwrap). A new write makes four (metadata, continuity
check, wrapping and round-trip verification). The isolated OpenBao 2.6.2
fixture used no metered KMS. Reads, writes and scheduled work
must stop when denied; removing the denial alone does not reopen a blocked
organization. Restore explicitly and verify the resulting state.

### Project publication and reconciliation

Manifesto reserves a random record ID on its writer before sending a private
`prepare` command to Hive. The reservation contains the organization, project,
revision and issuer-qualified actor. Hive stores the encrypted candidate
outside the readable inventory. A project update commits its revision check,
opaque reference, authorization events and confirmation decision in one
Manifesto transaction. Creation also commits the initial owner permissions.

After commit, Manifesto delivers `settle` to the same authenticated peer.
Hive moves only that candidate into the inventory. It accepts a replay of
the exact outcome and rejects a different actor, scope, revision or decision.
An earlier cancellation prevents a delayed preparation. Settlement records
a past writer decision; it cannot unwrap content, grant access or restore a
withdrawn key. Only confirmed records participate in reads, backups and rotation.

A conflict cancels a reservation only if the writer still reports it as
uncommitted. After an uncertain response a replica retries the durable
decision without replaying the project mutation. The dispatcher claims up
to four due receipts using `SKIP LOCKED` and contacts Hive after releasing
the writer lock. After five minutes an uncommitted reservation can only be
discarded. A committed receipt never expires into a discard. If confirmation
is unavailable, the response exposes no protected text. Recheck the project
before submitting a new mutation.

For lists, current access and successful recovery precede counts, offsets and
continuation. A search opens at most 256 admitted candidates and retains
decrypted fields only for the requested page. A scoped provider refusal
returns an unavailable outcome. An unscoped search omits unavailable projects.

### Rotation and restoration

Create a new key version with the operator identity, then verify and select
it in Hive. Repeat `advance` for live and historical records and
`rewrap_backup` per snapshot, in batches of at most four. The dependency
counts include each snapshot's encrypted manifest. Test restoration again
after a rewrap. Snapshot limits are 64 records and 32 snapshots per
organization. The test verifies a copy in isolated memory and never
replaces the live database. Review infrastructure backups separately before
retiring any version. When the provider confirms destruction, the affected
copies cannot be recovered. The writer excludes destroyed versions before
selecting the next batch. Each chosen envelope is authenticated before
rewrapping. A successful batch clears the snapshot verification stamp.
The per-snapshot `remaining` and `lost` counts include the manifest.
An administrator can still protect surviving records and copies. A complete
restore requires the authenticated manifest, every expected record and a
successful unwrap and integrity check for each. A partial rotation cannot
certify a restore.

The [private project API](private-project-materials.md) extends the project
integration with a distinct read and write purpose for each material.
Each append uses one generation fence after all wrapping calls and checks
the current published parent revision. It refuses incomplete batches or
a group that would exceed the 64-record snapshot limit. Pending project
versions reserve space alongside committed records. Confirmation consumes
the reservation, and cancellation releases it. Superseding a project revision
does not supersede the messages or derivatives created under it. The record primitive,
project API, isolated PostgreSQL restore and provider tests have different
evidence boundaries. The physical test compares the recovered ciphertext
inventory with the original on a private socket. It does not import historical
authorization, export keys, authorize production retirement, or demonstrate
an external AI service, mailbox or scheduler.

### Qualification record

The [hosted run on `922677ca`](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50596629738)
completed all 52 organization checks with the real TLS provider. The
writer observed three policies, two versions, two independent data keys
and nonces, two rewrapped records, two snapshots, three verified restorations
and one refused restoration check. Manifesto stored only the reference
and revision alongside the public placeholder. Both cleanup receipts and
certificate restoration passed. The final GitHub revision check failed
because `master` advanced during the campaign. These observations describe
the tested tree, not the freshness of a later pull request.

The [next run on `f09c7501`](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50600215599)
passed the hosted campaign and final revision check. The producer
`50599394373`, attempt 1, supplied the binaries for merge `ad0a25c9`.
All 52 custody controls and the same writer counts passed, along with
the complete 17-case catalogue, SAN restoration and both cleanups.

In the separate native run `it-7982c202b1cf4173b0e3b8127741e6f1`, deliberate
destruction of an old version made the dependent snapshot unrecoverable;
loss of connectivity alone left the dependency status undetermined.

The [review campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50629433370)
tested merge `3c863265` with the five artifacts from producer `50628612360`,
attempt 1. Its 71 custody checks passed. The two writers agreed on the
pending revision while Hive could not confirm it. The public response
withheld project text and the inventory retained the original version.
After the dispatcher recovered that exact record, a separate edit succeeded.
The enterprise inventory contained three confirmed revisions and one
discard decision, with no pending preparation or delivery.

The dedicated organization retained a lost record and a lost backup copy.
One surviving record and two backup envelopes moved to version three.
The surviving project remained readable and complete restoration was
refused. Withdrawal separately blocked a deferred verification until an
explicit positive check. All three sandboxed browser receipts, SAN
restoration, independent cleanup and the final revision check passed.
