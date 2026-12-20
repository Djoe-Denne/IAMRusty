# Organization data protection, version 1

Scope: STORY-032 through STORY-035. This inventory describes the required
boundary and the gaps at `17a686b8`. A mode needs implementation evidence
for every enabled path before it can be offered as ready. See the separate
[signing decision](../adr/0306-hive-iam-configuration-signature.md),
[workload identity](../adr/0307-workload-identity-port.md) and
[cryptographic qualification plan](../plans/story-022-security-max-qualification.md).

## Coverage matrix

Each entry identifies the owner, the copies it must protect, the recovery
rule and the deployment limit. Treat a derivative as private whenever its
source is private. Combining records from different organizations into one
protected object is unsupported.

1. **Organization administration — Hive.** `organizations` stores the
   directory name, public slug, owner identity, description, avatar reference
   and settings. The public directory identity and access policy are
   administrative metadata. Restrict settings to documented administrative
   fields. Private descriptions and custom payloads require a protected
   record or a refusal before persistence. Include the
   [creation transaction](../../services/Hive/infra/src/transaction.rs),
   responses, audit data and [events](../../crates/hive-events/src/organization.rs).
   Recovery must retain an independent path to administer a broken binding.
2. **Private project content — Manifesto.** Cover `projects.name` and
   `projects.description` for organization projects, including drafts,
   archived projects and suspended projects. The
   [mapper and list filters](../../services/Manifesto/infra/src/repository/project_repository.rs)
   and [transactional writer](../../services/Manifesto/infra/src/transaction.rs)
   currently use clear fields. Resolve the real owner from the project
   writer. Bind the payload to that organization, project and version.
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
   chunk and an authenticated manifest. The baseline has no admitted
   organization mailbox, multipart store or collaboration editor.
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
   until independently qualified. No general AI or vector backend is present
   in this inventory. A successful record round trip alone does not qualify one.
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
as the first provider candidate. Require TLS with an approved trust root,
separate limited identities for key administration and data access,
`aes256-gcm96`, controlled key versions, no convergent mode, no export
and no plaintext backup. Validate metadata, scope and an actual round trip.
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
N unwraps. Measure latency, throughput, retries, rate limits and actual
provider or self-hosting cost separately. Never reduce these costs by
caching an authorization or a reusable data key. Current authorization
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
