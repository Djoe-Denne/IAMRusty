# ADR 0322 — Seal email capabilities for Telegraph and check invitation ownership in IAM

- Status: **Proposed**
- Scope: STORY-038.01 E1/E2; STORY-038 E1, email acceptance in E2, rejection
  in E3 and terminal transitions in E4.
- Related: [events](0300-crates-events-contrat-sans-transport.md),
  [outbox](0301-outbox-transactionnel-rustycog.md),
  [principal authority](0314-principal-authority-through-openfga.md),
  [Hive](0402-hive-organisations.md), [Telegraph](0403-telegraph-notifications-event-driven.md),
  [browser access](0417-browser-only-platform-user-access.md) and
  [outbound overrides](0104-outbound-overrides-composition-root.md).

## Context

The original invitation response, invitation row and creation event contained
the same bearer proof. General verification read a stored proof at registration
completion. Reset and profile verification already stored digests, but the
delivery event retained the usable proof or URL. Telegraph's existing notification
store targets a user UUID. An invited mailbox may have no account, and the
invitation's aggregate UUID identifies an organization.

## Proposal

Generate 32 random bytes for each new capability and store only its SHA-256
verifier in the service's authorization record. Preserve the existing link
lifetimes and URL formats. The invitation expires after seven days. The three
IAM links expire after 24 hours. Issuing a new general verification replaces
the current digest, including at the first successful username completion.
The writer binds confirmation to the saved address row, user and exact email,
then records consumption and the verification event in one transaction.
Profile confirmation remains independent of password sign-in eligibility.

Hive saves the invitation and its sealed `invitation_created` intent together.
The same writer handles explicit invitations and provider sync. A successful
creation response contains neither a proof nor a digest. The response means
the intent committed; SMTP acceptance is a separate observation. Without a
producer key, the explicit Telegraph route, an active publisher and a verifier,
Hive cannot issue an email invitation. Existing invitations can still be
accepted with a working verifier. `member_invited` carries no usable link.

### Wire contract and custody

`invitation_created`, `user_signed_up`, `password_reset_requested` and
`profile_email_verification_requested` use event version 2. A verified signup
has no proof. Every other delivery includes `expires_at` and `delivery`.
The existing tagged `data` shape and the flat profile event retain their
respective layouts. Routing identifiers and the destination address remain
visible to trusted processors. The proof, including the complete profile link
when applicable, appears only inside the ciphertext.

`delivery` version 1 uses [RFC 9180](https://www.rfc-editor.org/rfc/rfc9180.html)
base mode via [hpke 0.13](https://docs.rs/hpke/0.13.0/hpke/). The suite is
X25519/HKDF-SHA-256, HKDF-SHA-256 and ChaCha20-Poly1305. The info string is
`oodhive/telegraph/delivery/v1`. The envelope contains the SHA-256 public-key
fingerprint `key_id`, integer Unix seconds `issued_at` and `not_after`, the
encapsulation `enc` and `ciphertext`. Binary fields use unpadded base64url.
Authenticated data binds version, key ID, both times, purpose, event ID,
aggregate ID, invitation ID where applicable, exact mailbox and link expiry.
Changing any binding invalidates the message. Opening ends at the earlier of
15 minutes after issuance and the link expiry. Delivery retries never refresh
this window. The queue must authenticate and authorize publishers: possession
of a public encryption key does not identify a sender.

Only Telegraph receives a private key. It opens the envelope for email
rendering and checks that the actual SMTP recipient matches the bound address.
The invitation uses an operator-configured HTTPS page and a `#token=…`
fragment. The page must remove the fragment before navigation, avoid telemetry
of the proof and submit acceptance only through a bound browser operation.
Never use an organization UUID for an inbox notification. Existing reset
delivery claims still govern SMTP retries. Other email submissions can repeat
within the envelope lifetime on broker replay; consuming a link twice must
never grant access. Expired envelopes require explicit reissuance. Monitor
delivery lag separately from the link lifetime.

### Acceptance

For new links, submit `POST /hive/api/invitations/accept` after explicit
confirmation. The browser challenge targets this fixed path. Keep the fragment
value out of URLs, request labels and logging. Use `Content-Type: application/json`
and a single object `{"token":"<proof>"}`. Hive requires authentication before
reading the body. The body limit is 1,024 bytes including JSON whitespace and
escapes, with a two-second read deadline. A compact submission of a newly
issued 64-character proof is 76 bytes. The shared command accepts 1–128
printable, non-space ASCII bytes without trimming. A malformed object,
duplicate or unknown field, positional array, wrong media type, content
encoding, query string or invalid token syntax gets a generic 400. An
oversized JSON body gets 413. Neither response includes parser diagnostics.

The legacy `POST /hive/api/invitations/{token}/accept` path route is retired
pre-production so invitation proofs never travel in URL paths or access logs.
Only `POST /hive/api/invitations/accept` is mounted. Success returns HTTP 200
with JSON `null`. The handler sets `Cache-Control: no-store` on successes and
refusals.

Hive hashes the submitted proof, reads the writer and checks the pending,
unexpired invitation. Directory admission and IAM ownership are external
preflight operations. IAM answers only for its configured platform issuer
and exact subject on the writer. A verified `user_emails` row or a confirmed
profile proof for the same saved row, account and address qualifies. There is
no address case folding, alias expansion or bare UUID identity fallback.

The standalone check is `POST /iam/internal/verified-address/v1/check`.
It requires the dedicated Hive mTLS client, a single matching DNS SAN and
a valid leaf lifetime of at most one hour. The response contains only the
request challenge and a boolean. Neither cookie nor bearer authentication is
accepted here. The monolith injects the same typed authority and exposes no
standalone verification endpoint. An unavailable authority fails closed.
Both acceptance routes return HTTP 409 with
`error_type=email_mismatch_requires_linking` on ownership mismatch. The
response reveals no address, domain, account existence or verification state.
Missing, cancelled, expired and consumed invitations return a common 404.

After both checks, Hive locks the organization `FOR SHARE` then the invitation
`FOR UPDATE`. It compares the entire invitation with the preflight snapshot,
including the local PostgreSQL row versions of the invitation, organization,
directory enrollment and binding. These versions are compared for equality
within this operation only. The conditional update checks expiry against
the database clock. Hive checks expiry and the five-second monotonic
preflight budget again before commit. Acceptance, membership, grants, `member_joined` and
`invitation_accepted` commit together. The authenticated issuer travels with
the subject. A preflight is a point-in-time decision; there is no shared
transaction with IAM or a directory provider. Sentinel Sync still projects
permissions asynchronously. Immediate OpenFGA visibility needs deployed proof.

## Cutover and rollback

1. Provision an independent recipient key pair outside the application. Mount
   the unpadded base64url X25519 private key via `TELEGRAPH_DELIVERY_PRIVATE_KEY_FILE`.
   During rotation, retain the previous receiver only for outstanding delivery
   windows via `TELEGRAPH_DELIVERY_PREVIOUS_KEY_FILE`. Distribute the matching
   public value to IAM and Hive as `IAM_DELIVERY_PUBLIC_KEY` and
   `HIVE_DELIVERY_PUBLIC_KEY`. Keep all key material out of source control.
2. Verify the private peer CA, `IAM_VERIFIED_ADDRESS_HIVE_SAN` and
   `HIVE_VERIFIED_ADDRESS__ORIGIN`, `HIVE_VERIFIED_ADDRESS__IAM_CA_FILE`,
   `HIVE_VERIFIED_ADDRESS__IDENTITY_FILE`. Automate leaf rotation at half-life.
   Configure `TELEGRAPH_INVITATION_LANDING_URL` only after the Web continuation
   is available. Verify queue ACLs and mail delivery on an isolated target.
3. Coordinate a writer and dispatcher pause. Drain previously published v1
   messages and in-flight leases under the existing operational procedure.
   Both `20261221_000001` migrations hash the original values in place,
   preserve existing reset/profile verifiers, and seal historical outbox
   capabilities in batches. The migration processes need the producer public
   values. Published or superseded proofs get a closed delivery window.
   An unrecognized record, missing required public key or active lease blocks
   conversion. Investigate without printing payloads or deleting data.
4. Require the fixed JSON route for new Web submissions. Previously issued
   paths still contain the proof. Redact route values in the SDK, proxy and
   edge, and keep bodies out of telemetry. Verify both paths and their browser
   challenges on the deployed target before enabling delivery.
5. Deploy the v2 consumer before resuming producers. Keep the v2 writer and
   consumer together on rollback. Metadata-only downgrade leaves the digest
   schema and sealed payloads intact. Reapplying must not hash an existing
   verifier. Protect old snapshots, WAL, queue archives and SMTP copies under
   their existing retention policies; a SQL rewrite does not erase those copies.

Key custody in the modular monolith relies on composition boundaries inside
one process. Separate deployments are required for process-level isolation.
The adapters fail private publication on a disabled or degraded publisher.
If the existing dispatcher retry budget expires, inspect the failed event
and reissue through the owning service when necessary.

This proposal does not ratify ADR 0511, implement handle invitations or
account linking, or change browser draft credential storage. Release requires
owner review of the Web continuation, public contract synchronization,
coordinated key and queue configuration, migration rehearsal, and real
end-to-end evidence including SMTP correlation and post-acceptance access.
