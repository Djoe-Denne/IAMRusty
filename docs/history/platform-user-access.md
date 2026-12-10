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
