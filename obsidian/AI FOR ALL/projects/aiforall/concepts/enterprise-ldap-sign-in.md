---
title: >-
  Enterprise LDAP sign-in: what each service can decide
category: concepts
tags: [iam, architecture, security]
sources:
  - projects/aiforall/references/session-workconnect-s01-20261218.md
  - docs/contracts/organization-connections.md
  - docs/contracts/work-connect.md
  - docs/adr/0417-browser-only-platform-user-access.md
  - https://github.com/Djoe-Denne/IAMRusty/pull/132
summary: >-
  How an organization entry, a verified LDAP connection and an explicit account link lead to an IAM session without creating a membership or granting access.
provenance:
  extracted: 1.0
  inferred: 0.0
  ambiguous: 0.0
created: 2026-12-18
updated: 2026-12-18
---

# Enterprise LDAP sign-in: what each service can decide

An LDAP bind proves control of a directory identity. **It does not select an IAM account or grant access to an organization.** S01 proved the path for an existing account in a newly created, explicitly unmanaged organization. The [[projects/aiforall/references/session-workconnect-s01-20261218|delivery record]] separates that result from the remaining enterprise stories.

## Who decides what?

- **Hive** checks the current administrator twice: an uncached OpenFGA check and a writer read for the exact `(issuer, subject)`. A matching UUID from another issuer is insufficient. New organizations record `directory_managed=false`; unknown and managed states fail closed. Administration uses a verified Hive client certificate, an exact SAN and a service credential, or the equivalent in-process capability.
- **IAM** owns the approved connection catalogue, revocable entry references, account links, local factors and sessions. An entry reveals only the eligible connection labels for its organization. It is not a membership credential. Only the original issue returns the entry secret; retries return a receipt. The reference ID is scoped to the issuing organization.
- **WorkConnect** authenticates against the directory over verified LDAPS. It derives a stable directory-scoped identity from `entryUUID`, then issues a single-use authorization code. It keeps the password out of IAM. **OAuthConnect** validates the provider exchange. Neither bridge assigns a role.
- **Hive and OpenFGA** decide what the authenticated principal can actually do. The deployed proof checked an allowed and a denied read using the **same** IAM session and fresh browser proofs.

## Three operations that must stay separate

1. **Test a candidate.** An administrator selects an operator-approved registration. The exact Test callback binds the initiating session, candidate, revision and expiry. A successful Test authorizes a later activation decision. It creates neither a link nor a new session. Suspension requires another successful Test and Finish before re-enabling.
2. **Link an identity.** A recent local session and fresh provider proof prepare an encrypted preview. Only explicit confirmation of that attempt writes the association. Matching email never selects an account. Cancellation discards the preparation; a stale cancellation cannot discard its replacement. LDAP links retain no delegated access or refresh token.
3. **Sign in.** A fresh browser selects the connection through a valid entry. The normal provider callback resolves an existing link. IAM requires the local factor when applicable, returns to the requested page and binds the session to the browser. The public gateway requires a cookie reference and a fresh proof for each protected operation.

## What immediate revocation means

The owner chose a writer check over a deployment-only switch. IAM binds the attempt to the entry, connection and generation at start. The writer locks the scoped reference before the connection, then rechecks admission when recording the callback, during finalization and after MFA. Missing work state cannot silently fall back to another provider. If revocation commits first, a pending MFA submission returns `409 flow_unavailable` without issuing a session. Re-enabling a connection does not revive attempts from an older generation.

This protects **new session issuance**. Blocking a previously authorized principal across existing sessions and other sign-in methods is a different guarantee: [[projects/aiforall/product-backlog/tasks/story-031.01 - Enforce-organization-deactivation-across-active-sessions|STORY-031.01]].

## Authority and scope

The [organization contract](https://github.com/Djoe-Denne/IAMRusty/blob/c4916e8a/docs/contracts/organization-connections.md) and [bridge contract](https://github.com/Djoe-Denne/IAMRusty/blob/c4916e8a/docs/contracts/work-connect.md) describe the boundaries. The owner decisions in S01 did not ratify ADRs 0419 or 0421. Direct enterprise OIDC stays on OAuthConnect. The SAML bridge pilot does not establish a SAML-authenticated IAM session.

Related: [[projects/aiforall/aiforall|oodhive]] · [[projects/aiforall/references/session-oauthconnect-iam-20261108|Earlier OAuthConnect and IAM work]] · [[projects/aiforall/skills/testing-k6-fixture-first|How to qualify a real browser journey]].
