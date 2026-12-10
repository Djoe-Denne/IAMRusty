# ADR-0416 — Finalize browser signup and account linking in IAM

- Status: **Proposed**
- Source baseline: `86eecc4cc7e1817f621602d135a557a8ef2620b9`
- Scope: STORY-001 v2, STORY-005 v1, STORY-006 v1 (GitHub first), and
  STORY-012 v1.
- Contract: [Web signup and account settings](../contracts/web-signup-account.md).

## Context

The existing Web sign-in uses an IAM session bound to proof of browser key
possession. The existing provider signup API issues legacy access and refresh
credentials. Calling it from the Web and discarding the credentials would leave
the wrong session in storage. Linking also needs explicit confirmation and
proof that the session satisfies the account's current authentication policy.

## Decision

- Extend IAM's browser boundary from [ADR-0415](0415-iam-browser-session-proof-binding.md).
  Preserve the distinct provider intents in [ADR-0414](0414-oauth-provider-intents.md).
  OAuthConnect authenticates the provider; IAM selects the account, owns
  preparations and finalizes mutations. The Web presents IAM outcomes.
- Reuse the existing email registration, resend, and verification operations at
  the application boundary. Keep browser registration continuations server-side.
  Verification proves address control and never opens a session.
- Atomically consume provider signup preparation, create the account and
  provider link, and persist the first proof-bound browser session with its
  admission projection. Set the cookie after a confirmed commit.
- Link only after proof of the existing account, current required factors and
  explicit user confirmation. IAM records session-specific factor evidence and
  checks it against the current enrollment. Commit the link and secondary
  address together. An email match supplies guidance and no authority.
- Reuse the existing protected self-profile command and browser resource
  admission. Account settings owns a single surface for profile and links.

A separate identity service or browser-held bearer-token shim would add an
authority boundary and duplicate existing state. The browser adapters leave
other credential authorities and API contracts intact. Link admission uses
the approved [ten-minute maximum](../contracts/web-signup-account.md#profile-and-github-linking)
from successful authentication through an established method.
