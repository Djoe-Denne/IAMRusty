# IAM public ingress contract

## Request limits

Use `localhost`, `127.0.0.1` or `envoy-mesh` in these local and disposable
profiles. The forwarded port may vary. Other hosts have no virtual host
and return 404. Use hyphens in header names: the HTTP/1 listener returns
400 for a name containing an underscore. Requests have 15 seconds to arrive
and a 30-second stream idle limit.

The first HTTP filter buffers at most **16,384 bytes** of request body,
including whitespace and UTF-8 encoding, before any Check call. This applies
to every route, including public routes. A larger request returns 413.
Reduce the body before retrying. An endpoint can impose a smaller limit.
Adding a larger route requires a documented contract and a bounded
`BufferPerRoute` with coverage in every relevant profile.

References for the pinned Envoy 1.31.2:
[HTTP connection manager](https://www.envoyproxy.io/docs/envoy/v1.31.2/api-v3/extensions/filters/network/http_connection_manager/v3/http_connection_manager.proto.html),
[virtual host matching](https://www.envoyproxy.io/docs/envoy/v1.31.2/api-v3/config/route/v3/route.proto.html),
[buffer limit](https://www.envoyproxy.io/docs/envoy/v1.31.2/api-v3/extensions/filters/http/buffer/v3/buffer.proto.html).

## Route admission

The [Compose routes](envoy.yaml) and [Kind routes](../apps/overlays/kind-mesh/envoy-mesh.yaml) explicitly match the methods and paths that do not use ordinary resource admission:

- GET `/iam/.well-known/jwks.json`
- GET `/iam/api/auth/verify`, `/iam/api/auth/username/check`
- POST `/iam/api/auth/resend-verification`
- POST `/iam/api/auth/password/reset-request`, `reset-validate`, `reset-confirm`
- GET/HEAD `/iam/api/auth/github/callback`, `/iam/api/auth/github/signup-callback`
- Explicit browser signup, sign-in, challenge, link and lifecycle routes.
- POST `/iam/api/browser/enterprise/` with exactly `connections`, `start`,
  `test/start`, or `link/` and `signup/` followed by one of `start`,
  `complete`, `confirm`, `cancel`. IAM applies its browser boundary and
  enables these routes only with a configured LDAP or AD DS registration.

The base meshes register no enterprise issuer. For an LDAP deployment, add
**GET only** routes for each approved IAM callback URI before the protected
IAM fallback, using its literal path and the same principal-header stripping
as the GitHub return. Register `callback` and `test-callback`, plus
`signup-callback` only when explicitly configured, beneath the exact
`/iam/api/auth/{slug}/` path. Unknown slugs, suffixes, HEAD and other methods
must not enter that exemption. Mirror the approved list in OAuthConnect and
WorkConnect; see [organization connections](../../../docs/contracts/organization-connections.md).
The isolated [qualification gateway](../../tests/k6/ci/config/envoy.yaml)
registers Orion and Nova only for the lifetime of that campaign.

IAM verifies the pending browser proof or consumes a bound OAuth transaction
before exchange. Established-session operations use the browser key and session
reference. Requests to other protected resources use Check; guest reads retain
their explicit credential-absence rule. Principal-header stripping applies
before forwarding, including on callback routes.

See [ADR-0418](../../../docs/adr/0418-retire-platform-user-bearer-authentication.md)
for the retired non-browser platform-user routes. They have no public
exemption. There is no `/iam/` prefix bypass.
