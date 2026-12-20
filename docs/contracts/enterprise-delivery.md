# Enterprise access and custody delivery

Baseline: `17a686b8f0bf778bbad2ea08c54c3ed41d2e8b33`. This comparison uses
the published stories at that revision. The intended behavior is unchanged.
An observation about code or a previous run is separate from acceptance on
the candidate revision.

## Sign-in

- **024 E1 differs, E2–3 match the existing directory slice.** IAM's
  `WorkConnectionCatalogue` only offers directory slots. Reuse its writer,
  exact callbacks, reference, separate test intent, activation and suspension.
  Preserve the previous working revision until activation.
- **025 E1–2 match the OpenLDAP slice, E3 unverified** across alternate
  login after withdrawal. The deployed `auth-work-ldap` case on the baseline
  does not qualify Microsoft AD DS. Keep the two independent controls in
  [WorkConnect](work-connect.md).
- **026 and 027 E1–3 differ.** Both registrations exist. The SAML bridge
  already validates correlated signed responses and persistent NameID;
  OAuthConnect validates OIDC discovery, PKCE, nonce, issuer, audience and
  subject. Neither protocol can complete an IAM organization test. Reuse
  these clients and a single purpose-bound flow. Keep ADR 0413's exact v2
  DTOs and request authentication. Both peers bind the connector key
  to the canonical slug, exact issuer and client ID before dispatch
  (HKDF-SHA-512, salt `oodhive/idp-connect/work-oidc/v1`, each field prefixed
  by its eight-byte big-endian byte length, 32 output bytes). The dedicated
  `test-callback` identifies the work profile in OAuthConnect. IAM selects
  it from the validated work registration. Mismatched configurations fail
  request authentication with no second key. An OAuth-only completion cannot satisfy a
  work registration. Do not copy upstream tokens, attributes, authority
  evidence or assertions to the browser. Provider and subject remain the
  lookup key under the immutable authority registration. A different slug,
  protocol, namespace, issuer or client requires separate authority history.
- **028 E1–3 unverified.** Use provider-managed integrated sign-in in the
  ordinary authorization-code flow. No workstation identity header or local
  device claim is an authenticator. Require a managed browser and provider
  for acceptance, plus an interactive control.

**Backend k6 E2E: required** for 024–028 E1–3. Exercise the registered gateway,
real Web application, IAM, OAuthConnect, bridge where applicable, independent
providers, organization selection, first use, cancellation, local factors,
and protected actions. Keep the standalone bridge pilot separate.

## Provisioning and access

- **029 E1–3 partial, E4 unverified.** Reuse the ordered WorkConnect
  publisher and its receipts, [snapshot evidence](controlled-directory-provisioning.md)
  and [ADR 0420](../adr/0420-enterprise-provisioning-authority.md). Add
  conditional SCIM writes to the same authority and withdrawal rules.
- **030 E1–3 and 031 E1–4 unverified.** Require IAM's issuer-qualified
  association, exact organization administration, explicit preview and
  confirmation, independent support for grants and a current deny decision
  before using any projection. A receipt is not a completed withdrawal.

**Backend k6 E2E: required** for all examples of 029–031. Observe actual
authorization after directory and SCIM changes, including pre-existing
sessions, delayed delivery and unrelated organization controls.

### Delivery evidence since the baseline

[PR #153](https://github.com/Djoe-Denne/IAMRusty/pull/153) merged with the
same tree as `683df573`. Its [hosted sign-in run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50594649028)
accepted 16 cases and 392 checks. Cancellation and unavailable navigation
left no authenticated session. The writer observed two unapproved SAML
attempts before expiry, then no retained payloads. Microsoft AD DS and
managed Windows SSO remain unqualified by these protocol fixtures.

The [directory campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50595470325)
on `4efd136c` accepted 470 checks, including an interrupted sealed import,
unchanged access during that interruption and an effective withdrawal
after a complete subsequent read. The writer confirmed 15 SCIM changes,
two sealed publications, three withdrawals and one recovery. Both cleanup
checks and certificate restoration passed. The separate final revision
check failed when the base advanced to `4188f1ff`. Requalification on the
updated merge is required.

The [next hosted campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50599380728)
on `c8708cc0` passed both the functional campaign and the final revision
check (16 cases, 470 checks, 457 requests). Both provider campaigns used
the exact same LDAP and SCIM effects. An additional native Hive test
observed an effective withdrawal, required HTTP 503 with no reported
outcome when the authority was unavailable, then observed a fresh effective
withdrawal when service returned. The [master push](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50597131122)
also independently verified the merged federation tree.

## Organization keys

The [custody campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50603934317)
on `29a152f0` passed 17 scenarios and 524 checks, including 52 organization
checks. The [custody contract](organization-custody.md) gives the provider,
writer and recovery boundaries. These results belong to that revision.

- **032:** Hive records and Manifesto project text exercised the protected
  paths. Messaging, attachments, vector and AI payloads used synthetic
  records. Their independent services and infrastructure backups remain
  unverified.
- **033:** the isolated creation flow exercised explicit selection and
  retries. Visual acceptance of the administration screens remains open.
- **034:** the provider and writer checks covered version selection,
  interruption and rewrapping. Concurrent project conflicts and mixed
  recoverable and lost versions require separate evidence.
- **035:** protected reads, search, deferred operations and isolated restores
  exercised current authorization. No inference service was qualified.

**Backend k6 E2E: required** on the updated candidate with an isolated provider.

## Final cryptography work

**022: partial.** The [conformance record](cryptography-results.md) covers
the selected 524288 KiB Argon2id profile, independent software authority,
published controls and tested transport boundaries. No production backfill
or legacy acceptance window is required. **Backend k6 E2E: required** for
deployed sign-in, renewal, retirement, revocation and provider failures.
Performance work is deferred to STORY-036 and excluded from GitHub CI.
