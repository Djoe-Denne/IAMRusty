# ADR-0418 — Retire platform-user bearer authentication

- Status: **Proposed** for the implementation; browser-only access without a
  compatibility profile is approved product scope.
- Supersedes the fixture compatibility allowance in [ADR-0417](0417-browser-only-platform-user-access.md).
- Observable behavior: [platform-user authentication retirement](../contracts/platform-user-auth-retirement.md).

## Context

The current product grants platform users access through browser sessions.
There is no production deployment that requires the old JSON sign-in,
registration, linking or renewal API. The hosted test campaign still executes
parts of that older protocol by changing IAM profiles. This makes coverage of
the current product depend on a second authentication path.

## Decision

Retire the old platform-user credential producers and admission path. Use
the IAM browser session, its per-request key proof, and the existing subscriber,
replay ledger and bounded fallback for every supported platform-user entry
point. Use real browser signup and session flows for test fixtures.

Preserve the independent issuer and workload trust paths that have current
consumers. A browser proof JWT is not a bearer access credential. Do not
perform a data migration merely to upgrade prior dev/test versions or reset an
existing environment. Keep the schema initialization needed by the current
product.

Record the old verification results in the history. Retain the TLS/SAN and
other security assertions through the current interfaces; use a browser session
for the STORY-003 E3 proof. A successful old access-JWT campaign is not
evidence for the browser cutoff.
