# Platform user access history

1. [ADR-0304](../adr/0304-jwt-acces-plateforme-rs256-jwks.md) defined platform
   access JWTs. IAM JSON sign-in and renewal issued and rotated platform
   credentials; direct services and the mesh verified them.
2. [ADR-0316](../adr/0316-password-recovery-session-liveness.md) and
   [ADR-0317](../adr/0317-bounded-replica-session-admission.md) bounded access
   after a reset. The [November qualification](../missions/20261128-password-recovery-replica-qualification.md)
   measured the access JWT path, not cookie-session admission.
3. [ADR-0415](../adr/0415-iam-browser-session-proof-binding.md) delivered an
   additive path: an opaque browser session and signed per-request proof, while
   retaining platform JSON credentials.
4. On 2026-12-10, the public product boundary became browser-only for platform
   users on desktop and mobile. [ADR-0417](../adr/0417-browser-only-platform-user-access.md)
   records the decision. Historical fixtures and trust domains still use JWTs
   where applicable. Browser-only admission is not evidence that the five-second
   recovery requirement has already been qualified on the deployed browser path.
5. [ADR-0418](../adr/0418-retire-platform-user-bearer-authentication.md) records
   the follow-up retirement of compatibility paths. The old hosted campaign's
   `303` GitLab redirect and access-JWT cutoff were observations of the earlier
   design. They are retained as history while the active scenarios are
   replaced with evidence through the browser contract.

The earlier compatibility fixture code can be inspected at
[`c5f7773e`](https://github.com/Djoe-Denne/IAMRusty/tree/c5f7773e4d64fc5955b07c2c68b0a71ed1d8a332).
Its JSON refresh, registration-bearer and liveness-RPC assertions describe that
protocol. The current equivalents are browser renewal and replay refusal,
proof-bound registration without session issuance, and the browser writer
fallback. Key publication still has its own JWKS and organization controls.
