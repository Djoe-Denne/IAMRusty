# Using RustyCog HTTP

Use this guide when wiring `rustycog-http` (Axum-based HTTP layer with `RouteBuilder`).

## Workflow

- Follow [ADR 0417](../../../../docs/adr/0417-browser-only-platform-user-access.md) for public platform users: use the gateway with a bound browser session and preserve the authenticated principal's authority downstream. Do not expose a bypass through a JWT-capable service listener.
- Wire the authentication path and the shared OpenFGA-backed `Arc<dyn PermissionChecker>` in the service's composition root. For a profile that explicitly requires IAM JWT verification, see the scoped [JWT verification guide](../../../../docs/guides/jwt-consommateur.md).
- Compose routes through `RouteBuilder` and pick the auth mode per route chain (`.authenticated()` or `.might_be_authenticated()`).
- For every protected route call `.with_permission_on(Permission::X, "<openfga_type>")` immediately after the auth-mode call. There is no `permissions_dir`, no `resource(...)`, and no `with_permission_fetcher(...)`.
- Keep `health_check` and the standard tracing/correlation middleware in the builder path.
- Call `build(server_config)` once after all routes are registered.

## Common Pitfalls

- Putting `with_permission_on` before the route's auth mode — the optional/required mode must be set first so the middleware knows whether to reject anonymous callers.
- Using a non-UUID path parameter for the resource id — the middleware only binds the deepest UUID-shaped segment into `ResourceRef`.
- Naming an `object_type` that is not defined in `openfga/model.fga` — every check returns 403 with an upstream error logged.
- Trying to wire a per-route checker. The single composition-root checker on `AppState` is shared across every request.
- Treating a successful isolated bearer fixture as proof of browser admission. Verify browser admission and platform bearer rejection through the deployed browser-serving profile.
- Hardcoding an issuer or reducing a verified principal to its bare UUID. Preserve authority as required by [ADR 0314](../../../../docs/adr/0314-principal-authority-through-openfga.md).

## Source files

- `rustycog/rustycog-http/src/builder.rs`
- `rustycog/rustycog-http/src/lib.rs`
- `rustycog/rustycog-http/src/jwt_handler.rs`
- `rustycog/rustycog-http/src/middleware_permission.rs`

## Key types

- `RouteBuilder` — fluent route composition with auth/permission/middleware
- `AppState` — shared state holding command service, user-id extractor, and permission checker
- `UserIdExtractor` — JWT verification for profiles using that credential; see the scoped guide above
- `authenticated()` / `might_be_authenticated()` — explicit auth-mode selectors
- `with_permission_on(Permission, object_type)` — route permission guard backed by the `AppState` checker
