# IAM public ingress contract

The [Compose routes](envoy.yaml) and [Kind routes](../apps/overlays/kind-mesh/envoy-mesh.yaml) explicitly match the methods and paths that do not use ordinary resource admission:

- GET `/iam/.well-known/jwks.json`
- GET `/iam/api/auth/verify`, `/iam/api/auth/username/check`
- POST `/iam/api/auth/resend-verification`
- POST `/iam/api/auth/password/reset-request`, `reset-validate`, `reset-confirm`
- GET/HEAD `/iam/api/auth/github/callback`, `/iam/api/auth/github/signup-callback`
- Explicit browser signup, sign-in, challenge, link and lifecycle routes.

IAM verifies the pending browser proof or consumes a bound OAuth transaction
before exchange. Established-session operations use the browser key and session
reference. Requests to other protected resources use Check; guest reads retain
their explicit credential-absence rule. Principal-header stripping applies
before forwarding, including on callback routes.

See [ADR-0418](../../../docs/adr/0418-retire-platform-user-bearer-authentication.md)
for the retired non-browser platform-user routes. They have no public
exemption. There is no `/iam/` prefix bypass.
