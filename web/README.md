# oodhive web foundation

The client uses React, TypeScript, Material UI, React Router and Vite. Features
own their screens and API clients. `src/app` wires navigation and the shared
theme. The status route is a technical probe: it checks the existing IAM JWKS
endpoint without creating a session or showing key contents.

## Windows development

Use Node.js 26 LTS and run these commands from `web/`:

```powershell
npm ci --ignore-scripts
npm run dev
```

Open `http://127.0.0.1:5173/status`. Start the existing host backend with
`just up-infra` and `just monolith` when the status screen needs a live IAM API.
Vite forwards service-relative paths to `http://127.0.0.1:8080`. Set
`AIFORALL_DEV_API` to select a different local backend; it is a dev-server
setting, not a value embedded in the bundle.

Use `npm run lint`, `npm run typecheck`, and `npm run build` for local checks.
`typecheck` invokes the native TypeScript 7 compiler explicitly because the
TypeScript 6 compatibility package also installs a `tsc` binary.
ESLint uses the TypeScript 6 compiler API through the `typescript` alias.
The deployment image compiles the browser assets and the independent Rust
static server in separate Docker stages. It runs only the server and `dist/`.

## UI component reference

With the Vite development server running, open
[`/ui-reference`](http://127.0.0.1:5173/ui-reference) to compare the four
appearances on the same interactive controls. The reference uses local
examples and needs no backend. See the [design decision](../docs/design/ui-reference.md)
for the catalog and its extension rules.

## Import boundaries

- `src/app/` wires up routes and the global theme. It can import features
  and shared code.
- `src/features/<name>/` owns the screens, data access, and validation for
  one feature. It can import code in the same feature or in `src/shared/`.
  Compose features in `app/` rather than importing one feature from another.
- `src/shared/` contains generic code and only imports other shared code
  within `src/`. Keep endpoint-specific contracts in their feature.

Vite rejects forbidden imports, including type imports, re-exports, and
literal dynamic imports. The dev server checks modules as it serves or
refreshes them. `npm run build` checks all source files, including those
that are not mounted on a route yet. The CI image build runs the same check.

## Compose and Kind delivery

The Compose `mesh` profile serves `web` through the existing HTTPS Envoy
listener. The asset server is not published directly. API paths retain their
existing routes and authorization. `/` and `/status` serve the application
shell; `/assets/` serves only files that exist.

The `kind-local-images` Bake group builds and imports the web image with the
other local delivery images. In the full-profile lab, enable the web workload
by setting `applications.web.enabled: true` in the public Helm values passed
through `KIND_LOCAL_PUBLIC_VALUES`. Copy the `web_static` route and `web` cluster from
[`ops/deploy/mesh/envoy.yaml`](../ops/deploy/mesh/envoy.yaml) into the operator's
complete Kind Envoy configuration. Keep existing API routes in place and use
the same `web:8085` upstream on the internal network. If the copied route uses
the Compose YAML alias, expand it into the `ext_authz` `ExtAuthzPerRoute`
configuration with `disabled: true` for that exact public static route. The
Helm workload has no user credentials or application configuration to mount.
The full-profile launcher also requires its existing authorization and inputs.

## CI

The existing conservative CI scope runs the required Web job for frontend and
delivery changes. It lints and type-checks the client, builds the release image,
and runs Playwright through an isolated Envoy listener using the checked-in
route matches and a simulated IAM endpoint. The smoke verifies delivery routing,
not the real IAM service, HTTPS, mesh authorization or a Kind rollout.
