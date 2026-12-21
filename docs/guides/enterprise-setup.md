# Configure an organization, its KMS and work access

Use this guide on the service side of the [organization setup](../functional/organisation.md).
The example follows **Atelier Nord** from creation to recovery. Its addresses,
UUIDs and paths are illustrative. Supply deployment-specific values and keep
credentials outside the checkout.

## Plan the handoff

1. **Organization owner:** agree on key ownership and recovery contacts with
   the operator. [Create the organization](../functional/organisation.md#create-the-organization)
   and send the resulting organization UUID and immutable mode. A company can
   use work sign-in with any of the three modes.
2. **Key operator:** provision a wrapping key and a restricted application
   identity. For `enterprise`, the company controls availability and retention.
   For `shared` and `dedicated`, the platform operator does.
3. **Platform operator:** configure Hive and the Manifesto peer. Return only
   the approved reference UUID to the enterprise administrator. Keep the
   provider address, trust configuration, token and key on the service side.
4. **Organization administrator:** verify the binding and check the first
   project and snapshot. Set up [work sign-in](#connect-a-company-directory)
   separately, before enabling managed synchronization.

Use an independent authority for [IAM passwords](#operate-the-iam-password-authority).
Rotating a Transit credential, rotating a wrapping key version, rotating the
IAM verification key and changing a user's password are four separate operations.

## Register a Hive key

The supported software integration uses **OpenBao 2.6.2 Transit** at the
`transit` mount. Confirm where keys, replicas and backups reside. For IAM
and Hive, provide a private CA bundle and a certificate matching the exact
HTTPS host. Both clients require TLS 1.3, `TLS_AES_256_GCM_SHA384` and
`X25519MLKEM768`. There is no weaker fallback. A deployment requiring the
unavailable MAX transport must leave the integration disabled.

1. As key operator, generate `atelier-nord` inside Transit with type
   `aes256-gcm96` and `derived = true`. Disable convergent encryption,
   export, plaintext backup and deletion. Imported keys are ineligible.
   Check the key name, latest version and permitted version range.
2. Issue Hive a separate credential restricted to this key. For the example,
   the application policy is:

   ```hcl
   path "transit/keys/atelier-nord"    { capabilities = ["read"] }
   path "transit/encrypt/atelier-nord" { capabilities = ["update"] }
   path "transit/decrypt/atelier-nord" { capabilities = ["update"] }
   path "transit/rewrap/atelier-nord"  { capabilities = ["update"] }
   ```

   Keep creation, rotation, policy changes and retirement with the operator.
   Mount the CA and token as separate read-only files for Hive. Publish token
   replacements atomically; Hive rereads the file on each provider call.
3. Add a top-level entry to **Hive's** service configuration and deploy it
   consistently to all instances:

   ```toml
   [[custody]]
   mode = "enterprise"
   organization = "58bb65f0-e24f-47b4-a59d-4c1f62c9a771"
   reference = "e340ed91-2c40-47ef-a6ce-d39592dec616"
   origin = "https://kms.example.invalid:8200"
   tls_group = "X25519MLKEM768"
   key = "atelier-nord"
   ca_file = "/run/hive/atelier-nord/ca.crt"
   token_file = "/run/hive/atelier-nord/token"
   ```

   `organization` is the UUID from the creation response. `reference` is a
   new operator-assigned UUID. Use lowercase, hyphenated, non-nil UUIDs.
   `origin` is a canonical HTTPS origin without a trailing slash, credentials,
   path, query or fragment. Hive constructs `/v1/transit/…` itself. Key names
   accept 1–96 lowercase ASCII letters, digits or hyphens.
4. For `dedicated`, retain `organization` and provision a key exclusive to
   that UUID. For `shared`, omit `organization` entirely. Both modes select
   the matching profile automatically. Use a distinct reference, origin/key
   pair and token file per entry. A missing or ambiguous match fails. Keep
   an established reference bound to the same provider and key across rotations.

See the [profile schema](../../services/Hive/configuration/src/custody.rs),
[selection and provider checks](../../services/Hive/infra/src/custody/transit.rs)
and [isolated provider fixture](../../ops/tests/custody/openbao.py).

## Connect Manifesto to Hive

For standalone services, configure each **Manifesto** replica with the
private Hive origin, trusted CA and client certificate identity. The two
workload credentials grant independent access decisions and content operations:

```toml
local_organizations_only = false

[directory_access]
origin = "https://hive.example.invalid:8443"
ca_file = "/run/manifesto/hive/ca.crt"
identity_file = "/run/manifesto/hive/client.pem"
token_file = "/run/manifesto/hive/decision-token"
custody_token_file = "/run/manifesto/hive/content-token"
```

In Hive's `[directory_enrollment.project_peer]`, set `client_leaf_sha256`
to the client certificate's DER digest and `token_sha256` and
`custody_token_sha256` to the respective credential digests. These are
32-byte SHA-256 arrays. Use the [peer schema](../../services/Hive/configuration/src/directory_enrollment.rs)
and [paired configuration example](../../ops/tests/k6/ci/directory_material.py).
Keep these endpoints private. Neither file contains a Transit credential.

`local_organizations_only = true` conflicts with `directory_access`. The
writer binds replicas to the selected mode. A missing custody capability
prevents protected project operations. The monolith supplies in-process
capabilities at composition time; preserve the same issuer, subject,
organization and project checks on both transports.

## Integrate the browser operations

Use the gateway, the [bound browser session](../adr/0417-browser-only-platform-user-access.md)
and a fresh proof for each request. Preserve the [issuer and subject](../adr/0314-principal-authority-through-openfga.md).
The examples are request bodies. The browser handles the session and proof.

1. `POST /hive/api/organizations` creates a private organization and an
   owner grant. Generate one `intent` UUID when the user confirms the form:

   ```json
   {
     "name": "Atelier Nord",
     "slug": "atelier-nord",
     "protection": { "mode": "enterprise", "intent": "c0d7283e-01ba-40f8-84cf-665642dc13c1" }
   }
   ```

   Omit `description` and `avatar_url`; Hive refuses them on creation.
   Generic updates cannot set those fields or replace `settings`. After
   an uncertain response, reuse the exact intent, principal and
   choices. A conflicting retry cannot change the organization or mode.
   Check `id`, `is_owner` and `settings.protection` on the response.
2. As an administrator, `GET /hive/api/organizations/{organization_id}/protection`.
   Expect `phase: setup_required` before first use. Read `generation` from
   the report. Send each action by `POST` to the same path with the generation
   actually reviewed. For example, if it is `1`:

   ```json
   { "action": "verify", "generation": 1, "reference": "e340ed91-2c40-47ef-a6ce-d39592dec616" }
   ```

   Omit `reference` for platform modes. Require the expected organization,
   mode, reference and version, `last_outcome: passed`, `phase: ready` and a
   verification time. An HTTP success can carry a refused operation. A
   previously valid binding can remain active after a wrong reference.
   On `409` or an uncertain result, reread the report and recent actions.
3. `POST /manifesto/api/projects` with an authorized account. Replace the
   illustrative owner ID with the `id` from step 1:

   ```json
   {
     "owner_type": "organization",
     "owner_id": "58bb65f0-e24f-47b4-a59d-4c1f62c9a771",
     "name": "Design review",
     "description": "First protected project",
     "visibility": "private"
   }
   ```

   Read the result with `GET /manifesto/api/projects/{id}`. Check
   `GET /manifesto/api/projects?owner_id={organization_id}&search=Design`
   with the same authorized principal and a new proof. Before verification
   a protected write must fail closed. Keep private fields out of logs,
   events, diagnostics and permanent search indexes.

### What a successful write means

Manifesto reserves a record ID and asks Hive to `prepare` an encrypted
candidate outside the readable inventory. Hive uses a fresh 256-bit data
key and AES-256-GCM for each revision. Transit wraps the data key with the
organization context. The project text stays out of Transit. No decrypted
key is cached. Each new use depends on current authorization.

Manifesto atomically commits the project revision, opaque reference,
authorization events and confirmation decision. Its row holds `Protected
project` and a null description. Only `settle` publishes the candidate in
Hive. On a lost reply, reconcile the durable decision before retrying a
project mutation. Uncommitted reservations expire after five minutes;
committed confirmations remain due. A settlement cannot reopen a withdrawn
key. See [publication and reconciliation](../contracts/organization-custody.md#project-publication-and-reconciliation).

## Rotate, suspend and recover project keys

- **Rotate:** the operator publishes a new version of the same key. Keep
  the old version usable. Submit `rotate` with `version` equal to the latest
  published number, greater than the active version. A successful scoped
  round trip switches new writes. `verify` on an existing binding checks
  its pinned version. Repeated `advance` calls rewrap up to four recoverable
  current or historical data keys at a time.
- **Back up:** send `backup` with a fresh `snapshot` UUID. Each snapshot
  contains 1–64 records and an encrypted manifest; at most 32 snapshots per
  organization. Use `rewrap_backup` with each snapshot ID in batches of up
  to four. A successful batch clears prior verification. Repeat `check_backup`
  with that ID to verify the manifest and every copy in isolated memory.
  The live database is unchanged.
- **Retire:** check each version's `live`, `historical` and `backups` counts
  and every snapshot's `remaining`, `lost` and `verified_at`. Include all
  organizations sharing the key and separate replicas, WAL, dumps, physical
  snapshots and archives. Keep the version if any dependency is outstanding
  or unknown. A successful application check covers only that snapshot.
- **Suspend:** `withdraw` closes new protected use. A provider refusal or
  outage can produce `unavailable`. Preserve access to redacted administration
  metadata. Repair the original trust, key and permissions, then use `restore`
  and require a passing result. Restoring provider permissions alone cannot
  reopen a blocked organization. An outage cannot prove destruction.
- **Loss:** a confirmed destroyed version makes its dependent records
  unrecoverable. A lost active version blocks use. With a surviving active
  key, continue moving recoverable history and backup entries. Report every
  loss; never certify a complete restore with a missing copy or manifest.

The [administrator procedure](../functional/organisation.md#rotate-a-key)
maps these actions to the screen. The [deployed scenario](../../ops/tests/k6/scenarios/auth/organization-custody.js)
covers refused access, interrupted confirmation and partial loss.

## Connect a company directory

1. Configure the [approved sign-in registration](../services/work-connect.md#client-and-gateway).
   LDAP and SAML go through WorkConnect; native OIDC goes directly through
   OAuthConnect. Coordinate the exact issuer, organization, slug, client and
   callback registrations. Have the administrator test and activate sign-in
   **before** enrolling a managed source. A test grants no membership.
2. If provisioning is required, configure the [private peers](../contracts/controlled-directory-provisioning.md#managed-directory-setup)
   for IAM, Hive, WorkConnect and Manifesto. On standalone IAM enable
   `directory_enrollment.enabled` and its HTTP peer. In Hive enable both
   `directory_enrollment.enabled` and `directory_enrollment.provisioning`.
   Use separate credentials for closing local administration and reading
   IAM links. Keep WorkConnect control and SCIM off the public gateway.
3. Select one approved source for the population: a [sealed OpenLDAP export](../contracts/controlled-directory-provisioning.md#sealed-openldap-export-profile)
   or a [private SCIM registration](../contracts/scim.md). Give the administrator
   `profile_id` and `binding_id` for **Profil de la source** and **Population**.
   The browser operates on `/hive/api/organizations/{organization_id}/directory-provisioning`.
   An uncertain enrollment must reuse its `enrollment_id`. Local connection
   administration stays locked while ownership is pending.
4. Confirm the published revision and the IAM link for a known account.
   SCIM requires an independently verified correlation between a server-issued
   resource UUID and a subject digest. An email, login or `externalId` cannot
   prove ownership. [Preview and confirm a scoped rule](../functional/work-sign-in.md#grant-access-from-groups).
   Check both direct and mapped access on the next request. Apply current
   decisions before computing counts and pagination.
5. For a departure, verify `check_withdrawal` for the exact account issuer
   and UUID. Require `effective` from the authority. Queue delivery and an
   unavailable decision cannot establish withdrawal. Recovery requires newer
   positive facts for that person, a live IAM link and explicit approval.

## Qualify Microsoft profiles

These are separate acceptance runs for an approved, isolated test environment.
Use synthetic accounts and a private copy of the exact candidate deployment.
Record the commit, UTC interval, product versions, policy revision, expected
result and observed outcome for each example. Keep raw directory attributes,
device and account identifiers, browser storage, callback URLs and credentials
out of the results. Stop if authorization, isolation or a prerequisite is
missing. Keep that example **unverified**.

### Directory sign-in and synchronization

1. For STORY-025.01, use the [AD DS reader profile](../services/work-connect.md#directory-credentials-and-troubleshooting)
   and a second independent LDAP authority. Verify the configured domain
   controller's certificate and the read-only reader's scope. Microsoft
   [permits two Windows identity formats](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-adts/faf0b8c6-8c59-439f-ac62-dc4c078ed715)
   in the LDAP Who Am I response. Record only the format. A controller
   returning only `u:DOMAIN\name` cannot pass the current SID check.
   Preserve the refusal and the existing active configuration.
2. With the eligible test identity, exercise Test, Finish, activation and
   first use. Check that the existing account is linked only after confirmation.
   Verify UPN and short-name sign-in, local MFA and the requested destination.
   Have the directory operator supply successive test states for a rename
   and move within scope, an out-of-scope move, a disabled identity and a
   replacement with the same login. Require continuity only for the same
   enabled object within scope. Confirm that a matching login in the second
   authority needs its own link. Exercise reader rotation and an outage.
3. For STORY-029.02 use the [separate sealed AD export](../contracts/controlled-directory-provisioning.md#microsoft-ad-ds-qualification).
   Verify a complete first revision, direct and primary memberships and
   a group rule that grants access only after confirmation. Interrupt the
   next read. Require the previous revision, unchanged access and zero
   withdrawals until a complete read. Resume from the same seal and confirm
   the rename, membership removal and explicit inactivity without creating
   a duplicate person. Verify the resulting access decision on the existing
   session and verify read-only operation from the directory audit.

### Managed Windows sign-in

1. For STORY-028.01 use Windows 11 with the approved managed Edge work
   profile, the corresponding test tenant and a separate interactive control.
   In the signed-in test user's context, inspect
   [`dsregcmd /status`](https://learn.microsoft.com/en-us/entra/identity/devices/troubleshoot-device-dsregcmd#sso-state)
   locally. Confirm Entra join or hybrid join and a current
   [primary refresh token](https://learn.microsoft.com/en-us/entra/identity/devices/concept-primary-refresh-token).
   Retain only the join category and whether the prerequisite was met.
2. Use the tenant-specific [OIDC authority](https://learn.microsoft.com/en-us/entra/identity-platform/v2-protocols-oidc#fetch-the-openid-configuration-document)
   and the [registered gateway callbacks](../services/work-connect.md#client-and-gateway).
   Keep the same issuer, application registration and access policy on both
   runs. Start with no oodhive session. Require the operator to distinguish
   device SSO from an existing provider web session using the tenant's
   sign-in evidence. An automatic return alone cannot establish device SSO.
3. Select the connection. Require no second work password when the provider
   confirms device SSO. A new identity still needs explicit signup or linking.
   For an already linked user, verify local MFA before session admission,
   the exact destination and refusal of unrelated organization access.
4. On the interactive control, verify the provider prompt and successful
   continuation. Cancel a separate attempt, confirm no session and exercise
   an independently allowed sign-in method. Verify unchanged organization
   permissions. End both test sessions and have the operator confirm cleanup.

The hosted `enterprise-ad` and `enterprise-ldap` jobs exercise independent
protocol controls. Their disposable issuers and synthetic users cannot
establish the Microsoft outcomes above.

## Operate the IAM password authority

Select `[password_verifier]` with `profile = "standard"` in
[IAM configuration](../../services/IAMRusty/config/example.toml). Follow the
[operator inputs](../contracts/password-verifier.md#operator-inputs) for
Compose, Kind, native hosts and the monolith. Provision a separate,
non-exportable **`iam-password`** HMAC key (64 bytes, generated in Transit,
`derived = false`). Use a distinct, stable `key_id`, role and token file.
Grant only the [metadata, HMAC and verification permissions](../contracts/password-verifier.md#installed-boundary).

IAM uses Argon2id v19, 524,288 KiB (512 MiB) per operation, three passes,
four lanes and a fresh 16-byte salt. The 32-byte result is transient.
The authority computes or verifies HMAC-SHA-512 over the versioned header,
separator, writer's account UUID and derivation. The database holds the
versioned verifier. The two-worker configuration admits two operations per
instance with no waiting queue. Treat `503 authentication_unavailable` as
unavailable verification; it cannot count as a wrong password.

For [planned rotation](../contracts/password-verifier.md#rotation-and-retirement),
keep `key_id`, rotate at the provider and coordinate the new `version` and
restart across IAM instances. Issuance requires an exact match to the latest
version. A mismatch can interrupt sign-in. Only the immediate predecessor
may be approved explicitly via `previous_until` (absolute UTC Unix seconds,
in the future and at most 86,400 seconds from startup). Omit the overlap
for a compromised key.

A successful old-version check refreshes the salt and verifier conditionally
against the original record and account epoch. This cannot overwrite a
concurrent reset or disablement, advance the epoch, satisfy MFA or create
a session by itself. End the overlap and enforce provider minimum versions.
Accounts that missed the window need [verified recovery](../functional/identite.md#your-oodhive-password).

An [authenticated password change](../../services/IAMRusty/qa/scenarii/17_password_reset_authenticated_success.md)
with the current password preserves the session and epoch. A recovery reset
is sessionless. Earlier sessions cannot renew after commit and must lose
protected access within [five seconds](../contracts/platform-user-auth-retirement.md).

Hardware-backed profiles, managed Windows sign-in, real Microsoft AD DS
and independent content services remain outside the [verified scope](../contracts/enterprise-delivery.md).
