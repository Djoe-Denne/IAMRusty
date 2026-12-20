---
title: >-
  IAMRusty API and Auth Flows
category: references
tags: [reference, api, oauth, visibility/internal]
sources:
  - docs/contracts/platform-user-auth-retirement.md
  - docs/contracts/iam-browser-session.md
  - docs/contracts/password-verifier.md
  - docs/contracts/web-password-recovery.md
  - docs/contracts/web-signup-account.md
  - docs/functional/work-sign-in.md
  - services/IAMRusty/docs/API_REFERENCE.md
  - services/IAMRusty/docs/EMAIL_PASSWORD_AUTH_GUIDE.md
  - services/IAMRusty/docs/ERROR_HANDLING_GUIDE.md
  - services/IAMRusty/docs/INPUT_VALIDATION_GUIDE.md
  - services/IAMRusty/http/src/lib.rs
  - services/IAMRusty/http/src/handlers/auth.rs
  - services/IAMRusty/domain/src/service/oauth_service.rs
  - services/IAMRusty/domain/src/service/auth_service.rs
  - services/IAMRusty/application/src/usecase/password_reset.rs
summary: >-
  Which browser operations create sessions, how password changes differ from recovery, and where work sign-in and provider credentials belong.
provenance:
  extracted: 1.0
  inferred: 0.0
  ambiguous: 0.0
created: 2026-04-14T17:46:37.6929647Z
updated: 2026-12-20
---

# IAMRusty API and Auth Flows

[[projects/iamrusty/iamrusty|IAMRusty]] owns the account and browser transaction. The gateway adds the `/iam` prefix to the service paths below. The [HTTP reference](https://github.com/Djoe-Denne/IAMRusty/blob/master/services/IAMRusty/docs/API_REFERENCE.md) lists the supported operations.

## Key Ideas

- `/api/browser/signup` and `/api/browser/signup/complete` collect credentials and a username. Email verification precedes a separate sign-in.
- `/api/browser/password` checks the account-bound verifier. A required local factor leaves a pending attempt until `/api/browser/mfa` succeeds. See [[projects/iamrusty/concepts/password-verification-and-rotation]].
- Established account access at `/api/me`, renewal and logout require a bound browser session and a fresh operation proof. An opaque cookie alone cannot authorize a request.
- GitHub and [[projects/aiforall/concepts/enterprise-ldap-sign-in|work connections]] have distinct login, signup and account linking intents. A provider callback must match its browser transaction. Provider-token retrieval and revocation require independent workload authority.
- Resend verification and password-reset requests return generic feedback even when the email does not exist.

## Password recovery

An authenticated change verifies the current password and preserves the session. A forgotten-password reset uses a private email link, invalidates earlier sessions and requires a new sign-in. The [browser contract](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/contracts/platform-user-auth-retirement.md) explains the recovery deadline and retired bearer routes.

## Sources

- [[projects/iamrusty/iamrusty]] - Service exposing these routes.
- [[projects/iamrusty/concepts/oauth-provider-linking]] - Earlier provider linking flows.
- [[projects/iamrusty/concepts/oauth-state-and-csrf-protection]] - Callback validation and state handling.
- [[projects/iamrusty/references/iamrusty-service]] - Route-table and runtime composition context.
