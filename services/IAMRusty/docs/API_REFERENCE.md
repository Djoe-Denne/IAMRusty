# IAM HTTP reference

The [OpenAPI document](../openspecs.yaml) defines request and response shapes.
The [mesh route inventory](../../../ops/deploy/mesh/public-routes.md) defines
which paths the gateway exposes. Prefix the service paths with `/iam` at the
gateway.

## Browser account access

- Email signup uses `/api/browser/signup` and `/api/browser/signup/complete`.
  The pending flow is bound to the browser. Account completion requests email
  verification without creating an authenticated session.
- Password sign-in uses `/api/browser/password`; when a local authenticator
  is enrolled, `/api/browser/mfa` completes the bound flow. See
  [password verification and recovery](EMAIL_PASSWORD_AUTH_GUIDE.md).
- [Work sign-in](../../../docs/functional/work-sign-in.md) separates login,
  signup and account linking. Organization administrators use Hive for
  [connection management](../../../docs/contracts/organization-connections.md).
  A successful connection test does not grant account or project access.
- GitHub uses separate sign-in, signup, and LINK browser flows. A callback
  consumes the matching provider transaction and returns to a browser
  continuation. Account creation and linking require explicit confirmation.
- Protected access, renewal, and logout require the browser session cookie
  and a fresh key proof for the operation. Read and update the admitted
  account profile through `GET /api/me` and `PATCH /api/me`.
- Email verification and password recovery use `/api/auth/verify` and the
  `/api/auth/password/reset-*` routes. Recovery confirmation establishes no
  session; the account holder signs in again with the replacement password.

See [ADR-0415](../../../docs/adr/0415-iam-browser-session-proof-binding.md)
for the proof binding and [ADR-0418](../../../docs/adr/0418-retire-platform-user-bearer-authentication.md)
for the public boundary and historical protocol.

## Workload operations

Internal provider credential reads and revocation require the corresponding
workload capability. The checkpoint writer and the reserved browser lookup
each have their own private trust boundary. `/.well-known/jwks.json` publishes
the public key set; key publication does not grant account access.
