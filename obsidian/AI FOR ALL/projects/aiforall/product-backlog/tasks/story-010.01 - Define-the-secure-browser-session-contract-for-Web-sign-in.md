---
id: STORY-010.01
title: Define the secure browser-session contract for Web sign-in
status: Done
assignee: []
created_date: '2026-12-05T13:55:49Z'
updated_date: '2026-12-09T12:23:57Z'
labels:
  - web iam security
dependencies: []
documentation:
  - docs/guides/repository-security.md
  - docs/contracts/iam-password-totp.md
  - docs/contracts/password-recovery-session-liveness.md
  - docs/adr/0415-iam-browser-session-proof-binding.md
  - docs/contracts/iam-browser-session.md
  - docs/contracts/browser-session-edge-admission.md
parent_task_id: STORY-010
priority: high
type: task
ordinal: 34000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Define the shared browser-session contract required by the Web sign-in page (STORY-002 E1–E3 and STORY-007 E1–E6), with the lifecycle and browser-binding constraints in STORY-010 E1–E4. High priority: one contract unblocks both sign-in methods. Deliver a proposed ADR and an implementation contract before coding the authenticated path.

Reuse IAM as the session and authentication authority. Compare an additive IAM browser adapter with a same-origin Rust facade that delegates authentication and revocation to IAM. Evaluate protected API admission through Envoy, cookie and CSRF controls, session storage and expiry, operational footprint, and compatibility with current JSON API consumers. Do not copy the JSON-token flow into React. STORY-004's TOTP implementation and the ADR 0412 OAuth transaction cookie are inputs; neither defines the authenticated browser session.

Use the [repository security guide](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/guides/repository-security.md#web-and-agent-tooling-boundaries), [OWASP ASVS 5.0.0 V3](https://github.com/OWASP/ASVS/blob/v5.0.0/5.0/en/0x12-V3-Web-Frontend-Security.md) and [V7](https://github.com/OWASP/ASVS/blob/v5.0.0/5.0/en/0x16-V7-Session-Management.md), and [NIST SP 800-63B-4 §5](https://pages.nist.gov/800-63-4/sp800-63b/session/) as design references. Define the shared boundary; implementation of the sign-in page, the anonymous recovery UI, and persistent-session UX are separate delivery work.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 C1 - Specify how password and linked-provider sign-in use a shared IAM-owned browser-session mechanism only after all required factors; invalid credentials, cancellations, unlinked identities and pending MFA do not establish an authenticated session.
- [x] #2 C2 - Specify a fresh opaque session reference with at least 128 bits of cryptographic entropy, carried only by a first-party Secure, HttpOnly cookie with explicit SameSite and host scope. Use the __Host- prefix unless a documented constraint requires otherwise. Define server-side validation, cache controls, CSRF defenses, trusted return navigation and exact edge admission. No bearer credentials in browser JavaScript, Web storage, URLs or browser caches.
- [x] #3 C3 - Define expiry, renewal and termination, including refusal to renew or regain protected access after revocation under the applicable IAM policy. Preserve the STORY-010 E4 guarantee: even with a session cookie or token but without the original browser binding, another browser is denied protected access and renewal. Document supported browsers and safe behavior when the binding cannot be verified.
- [x] #4 C4 - The contract names test cases for a real protected API round trip through HTTPS/Envoy, direct login, required MFA, logout and recovery revocation, expired sessions, missing browser binding, and cross-origin mutation refusal. Preserve existing non-browser JSON API behavior; a frontend fixture alone does not qualify the boundary.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
The owner authorized implementing the Web UI and its existing Rust service integration in one pull request. The browser-session design is in progress; dependent sign-in tasks remain gated on its observable contract.

The requested proposed ADR and observable contracts are complete. They specify factor-gated finalization, opaque cookie and bound proofs, lifecycle and resource limits, and the required qualification cases. The current browser path is additive; any platform credential retirement requires a separate decision. This closes the contract task, not the parent user journey or all deployed test cases.
<!-- SECTION:NOTES:END -->
