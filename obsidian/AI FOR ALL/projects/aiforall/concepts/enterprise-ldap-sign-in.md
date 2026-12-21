---
title: >-
  Enterprise sign-in, directory synchronization and access decisions
category: concepts
tags: [iam, architecture, security]
sources:
  - docs/adr/0424-samba-ad-qualification.md
  - docs/services/work-connect.md
  - services/WorkConnect/README.md
  - docs/functional/work-sign-in.md
  - docs/contracts/enterprise-delivery.md
  - docs/contracts/scim.md
  - docs/guides/enterprise-setup.md
  - projects/aiforall/references/session-workconnect-ldap-20261219.md
  - projects/aiforall/references/session-workconnect-provisioning-20261219.md
  - projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219.md
  - projects/aiforall/references/session-workconnect-s01-20261218.md
  - docs/contracts/controlled-directory-provisioning.md
  - docs/contracts/organization-connections.md
  - docs/contracts/work-connect.md
  - docs/adr/0417-browser-only-platform-user-access.md
  - https://github.com/Djoe-Denne/IAMRusty/pull/132
summary: >-
  Distinguish Samba AD and OpenLDAP sign-in from Kerberos SSO, account linking and sealed directory imports. Check when a group rule grants access or a departure blocks it.
provenance:
  extracted: 1.0
  inferred: 0.0
  ambiguous: 0.0
created: 2026-12-18
updated: 2026-12-21
---

# Enterprise sign-in, directory synchronization and access decisions

Start with [[projects/aiforall/concepts/organization-project-protection|organization creation]]. In **Paramètres du compte → Administrer les connexions professionnelles**, open the organization UUID. Test and activate the intended provider **before** enrolling a managed directory. Issue a ten-minute reference and share the appropriate login or linking URL privately. The full links appear only when issued.

An LDAP bind proves control of a directory identity. An IAM link identifies the account. Current permissions determine which resources the person can open. The [[projects/aiforall/references/session-workconnect-s01-20261218|first delivery]] covered an existing account in a new, locally administered organization.

## Who decides what?

- **Hive** checks the current administrator through uncached OpenFGA and a writer read for the exact `(issuer, subject)`. Local work connection changes require known local status. Managed directory administration uses a separate capability.
- **IAM** owns the approved connection catalogue, revocable entry references, account links, local factors and sessions. An entry reveals only the eligible connection labels for its organization. It is not a membership credential. Only the original issue returns the entry secret; retries return a receipt. The reference ID is scoped to the issuing organization.
- **WorkConnect** verifies directory identities over LDAPS or validates a signed SAML response with a persistent NameID. **OAuthConnect** validates the exchange. Native enterprise OIDC goes directly through OAuthConnect. IAM still owns linking, local factors and session admission.
- **Hive and OpenFGA** decide what the authenticated principal can actually do. The deployed proof checked an allowed and a denied read using the **same** IAM session and fresh browser proofs.

## Four operations that must stay separate

1. **Test a candidate.** An administrator selects an operator-approved registration. The exact Test callback binds the initiating session, candidate, revision and expiry. A successful Test authorizes a later activation decision. It creates neither a link nor a new session. Suspension requires another successful Test and Finish before re-enabling.
2. **Link an identity.** A recent local session and fresh provider proof prepare an encrypted preview. Only explicit confirmation of that attempt writes the association. Matching email never selects an account. Cancellation discards the preparation; a stale cancellation cannot discard its replacement. LDAP links retain no delegated access or refresh token.
3. **Sign in.** A fresh browser selects the connection through a valid entry. The normal provider callback resolves an existing link. IAM requires the local factor when applicable, returns to the requested page and binds the session to the browser. The public gateway requires a cookie reference and a fresh proof for each protected operation.
4. **Create an account.** Signup requires its own registered callback. Preview, confirm or cancel the association. An absent provider address is not proof of a manually supplied address. An existing account requires its own established sign-in and explicit Link.

## What survives a second attempt?

Each LDAP form has a separate cookie. Web Locks protect cold browser initialization, not the entire sign-in. The IAM writer arbitrates one Login generation across password, GitHub and enterprise attempts. The first valid completion wins; a late completion must leave the winning session usable. A retained cookie after logout is not itself proof of a live session.

OpenLDAP uses `entryUUID`. Active Directory uses `objectGUID` within the registered organization and issuer. Renaming or moving the same enabled object within the approved subtree preserves its link. Recreating the old login creates a different identity. Identical names in another directory require an independent link.

## What identifies the signed-in person?

**Direct Samba AD:** IAM declares `protocol = "ad"`; WorkConnect pins `type = "ad_ds"` and `samba_domain`. A dedicated reader looks up a single enabled person by short login or UPN. The user binds by GUID DN. On that same verified LDAPS connection, Samba echoes the Who Am I OID, domain and account. The first SID in the raw RootDSE session token must identify the selected person. A later group or historical SID is insufficient. The reader repeats the original lookup and compares GUID, SID and account.

The ordering guarantee is specific to the [Samba profile](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/adr/0424-samba-ad-qualification.md). Omit `samba_domain` only for a controller using the separate braced GUID bind and SID-valued Who Am I with no response name. Neither profile switches to the other on failure.

**Managed browser SSO:** an existing domain ticket lets the browser answer the provider's HTTP Negotiate challenge. The provider sends oodhive a normal OIDC response. A first-time user must still confirm signup or linking. If the provider cannot confirm the session, reopen oodhive and select an existing alternative method. Required local MFA and current permissions still apply.

**A repeated 401 can be a provider storage problem.** When the provider receives Negotiate but rejects a valid ticket, verify that it can write its replay cache. On the isolated Ubuntu provider the root filesystem is read-only. `KRB5RCACHEDIR` selects the private memory volume. Keep replay protection enabled. See the [provider diagnostic guide](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/services/work-connect.md#diagnose-a-failed-samba-connection).

## Provisioning is a separate authority

The [[projects/aiforall/references/session-workconnect-provisioning-20261219|PR #144 core]] and [[projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219|its reviews]] preceded the deployed integration. The current opt-in workflow is **Annuaire et accès**:

1. **Enroll:** IT supplies the approved source profile and population UUIDs. Starting enrollment closes local connection changes. On an uncertain result, resume the same operation. WorkConnect owns the published directory facts; IAM owns links and sessions.
2. **Publish:** use **Synchroniser** for a sealed OpenLDAP or Samba AD export. A separate read-only account reads the approved scope. An independent producer seals the expected population. The AD projection includes direct and primary memberships and explicit inactivity. An incomplete read preserves the previous revision, grants and cursor. Replacing a populated directory with an empty one requires review. For SCIM, a private provisioner sends conditional writes with an idempotency key and the current ETag for edits or deletes. Independent evidence must correlate the assigned resource UUID with the verified identity.
3. **Map:** preview and confirm one read or write grant for a group ID at organization or project scope. Only active, unblocked people with a live IAM association qualify. A missing membership or revoked rule removes its own contribution; overlapping rules and direct grants can still authorize access.
4. **Check:** Hive and Manifesto evaluate current access before returning results, totals or continuation. Import alone cannot create a personal account, session or permission.

## What immediate revocation means

The owner chose a writer check over a deployment-only switch. IAM binds the attempt to the entry, connection and generation at start. The writer locks the scoped reference before the connection, then rechecks admission when recording the callback, during finalization and after MFA. Missing work state cannot silently fall back to another provider. If revocation commits first, a pending MFA submission returns `409 flow_unavailable` without issuing a session. Re-enabling a connection does not revive attempts from an older generation.

For a departure, verify **Retrait effectif** with the exact account issuer and UUID. A durable withdrawal blocks both mapped and manual access in that organization, including across existing sessions and alternate sign-in methods. Queue delivery alone cannot prove enforcement. The personal account and other organizations remain independent.

For a return, require a newer positive observation for the same person, a current IAM link and an explicit recovery review and confirmation. Setting `active: true` alone leaves the block in force. Recheck access against today's rules. See [[projects/aiforall/product-backlog/tasks/story-031.01 - Enforce-organization-deactivation-across-active-sessions|STORY-031.01]].

## Authority and scope

The [administrator guide](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/functional/work-sign-in.md) covers the screens. The [[projects/aiforall/product-evidence/enterprise-access-and-protection|STORY-023 delivery record]] separates deployed evidence from the [[projects/aiforall/references/session-workconnect-ldap-20261219|earlier OpenLDAP qualification]]. Samba AD is the agreed AD target. Microsoft AD DS, Windows, Edge and Entra remain unverified. Local factors and [[projects/iamrusty/concepts/password-verification-and-rotation|password recovery]] remain IAM decisions.

Related: [[projects/aiforall/aiforall|oodhive]] · [[projects/aiforall/references/session-oauthconnect-iam-20261108|Earlier OAuthConnect and IAM work]] · [[projects/aiforall/skills/testing-k6-fixture-first|How to qualify a real browser journey]].
