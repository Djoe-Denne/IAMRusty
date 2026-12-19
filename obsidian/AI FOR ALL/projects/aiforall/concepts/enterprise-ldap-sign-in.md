---
title: >-
  Enterprise LDAP sign-in: what each service can decide
category: concepts
tags: [iam, architecture, security]
sources:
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
  Distinguish Test, Signup, Link, Login, and dormant provisioning. Learn why MFA completion, connection revocation, directory withdrawal, and effective organization withdrawal are different guarantees.
provenance:
  extracted: 1.0
  inferred: 0.0
  ambiguous: 0.0
created: 2026-12-18
updated: 2026-12-19
---

# Enterprise LDAP sign-in: what each service can decide

An LDAP bind proves control of a directory identity. **It does not select an IAM account or grant access to an organization.** S01 proved the path for an existing account in a newly created, explicitly unmanaged organization. The [[projects/aiforall/references/session-workconnect-s01-20261218|delivery record]] separates that result from the remaining enterprise stories.

## Who decides what?

- **Hive** checks the current administrator twice: an uncached OpenFGA check and a writer read for the exact `(issuer, subject)`. A matching UUID from another issuer is insufficient. New organizations record `directory_managed=false`; unknown and managed states fail closed. Administration uses a verified Hive client certificate, an exact SAN and a service credential, or the equivalent in-process capability.
- **IAM** owns the approved connection catalogue, revocable entry references, account links, local factors and sessions. An entry reveals only the eligible connection labels for its organization. It is not a membership credential. Only the original issue returns the entry secret; retries return a receipt. The reference ID is scoped to the issuing organization.
- **WorkConnect** authenticates against the directory over verified LDAPS. It derives a stable directory-scoped identity from `entryUUID`, then issues a single-use authorization code. It keeps the password out of IAM. **OAuthConnect** validates the provider exchange. Neither bridge assigns a role.
- **Hive and OpenFGA** decide what the authenticated principal can actually do. The deployed proof checked an allowed and a denied read using the **same** IAM session and fresh browser proofs.

## Four operations that must stay separate

1. **Test a candidate.** An administrator selects an operator-approved registration. The exact Test callback binds the initiating session, candidate, revision and expiry. A successful Test authorizes a later activation decision. It creates neither a link nor a new session. Suspension requires another successful Test and Finish before re-enabling.
2. **Link an identity.** A recent local session and fresh provider proof prepare an encrypted preview. Only explicit confirmation of that attempt writes the association. Matching email never selects an account. Cancellation discards the preparation; a stale cancellation cannot discard its replacement. LDAP links retain no delegated access or refresh token.
3. **Sign in.** A fresh browser selects the connection through a valid entry. The normal provider callback resolves an existing link. IAM requires the local factor when applicable, returns to the requested page and binds the session to the browser. The public gateway requires a cookie reference and a fresh proof for each protected operation.

4. **Create an account.** Signup requires its own registered callback. Preview, confirm or cancel the association. An absent provider address is not proof of a manually supplied address. An existing account requires its own established sign-in and explicit Link.

## What survives a second attempt?

Each LDAP form has a separate cookie. Web Locks protect cold browser initialization, not the entire sign-in. The IAM writer arbitrates one Login generation across password, GitHub and enterprise attempts. The first valid completion wins; a late completion must leave the winning session usable. A retained cookie after logout is not itself proof of a live session.

OpenLDAP uses `entryUUID`. The separate AD DS profile authenticates by GUID and requires the authenticated SID and repeated lookup to agree. Do not infer Microsoft compatibility from the [[projects/aiforall/references/session-workconnect-ldap-20261219|PR #142 OpenLDAP qualification]].

## Provisioning is a separate authority

[[projects/aiforall/references/session-workconnect-provisioning-20261219|PR #144]] merged a **dormant** STORY-029.02 core: scoped directory identities, sealed OpenLDAP reads, ordered reconciliation, withdrawal facts, transactional outbox intent, enrollment writer fences, and an internal run processor. WorkConnect owns those directory observations; IAM still owns accounts, links, and sessions; Hive still owns organizations and rights. Import creates no implicit association, session, role, or OpenFGA tuple and never writes back to LDAP/AD.

Only a complete, authoritative cut can prove absence. Incomplete reads preserve the prior publication and cursor. A complete nonempty-to-empty cut requires exact `PendingReview` confirmation, while explicit deactivation takes priority. Recorded withdrawal and outbox delivery do not prove effective access removal. The hosted green campaign qualifies interactive OpenLDAP sign-in on `ef1aa49e`/`63045f1c`, not deployed provisioning or Microsoft AD DS. See the [[projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219|nine contribution records]] for review and implementation limits.

## What immediate revocation means

The owner chose a writer check over a deployment-only switch. IAM binds the attempt to the entry, connection and generation at start. The writer locks the scoped reference before the connection, then rechecks admission when recording the callback, during finalization and after MFA. Missing work state cannot silently fall back to another provider. If revocation commits first, a pending MFA submission returns `409 flow_unavailable` without issuing a session. Re-enabling a connection does not revive attempts from an older generation.

This protects **new session issuance**. Blocking a previously authorized principal across existing sessions and other sign-in methods is a different guarantee: [[projects/aiforall/product-backlog/tasks/story-031.01 - Enforce-organization-deactivation-across-active-sessions|STORY-031.01]].

## Authority and scope

The [organization contract](https://github.com/Djoe-Denne/IAMRusty/blob/c4916e8a/docs/contracts/organization-connections.md) and [bridge contract](https://github.com/Djoe-Denne/IAMRusty/blob/c4916e8a/docs/contracts/work-connect.md) describe the boundaries. The owner decisions in S01 did not ratify ADRs 0419 or 0421. Direct enterprise OIDC stays on OAuthConnect. The SAML bridge pilot does not establish a SAML-authenticated IAM session.

Related: [[projects/aiforall/aiforall|oodhive]] · [[projects/aiforall/references/session-oauthconnect-iam-20261108|Earlier OAuthConnect and IAM work]] · [[projects/aiforall/skills/testing-k6-fixture-first|How to qualify a real browser journey]].
