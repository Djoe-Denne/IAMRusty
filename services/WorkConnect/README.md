# WorkConnect

WorkConnect is the oodhive RustyCog bridge for an LDAP directory or a
SAML 2.0 identity provider. OAuthConnect is its OIDC client. Connect a native
enterprise OIDC issuer directly to OAuthConnect instead.

Read [ADR 0419](../../docs/adr/0419-enterprise-sign-in-bridge.md), the
[protocol contract](../../docs/contracts/work-connect.md) and the
[operator guide](../../docs/services/work-connect.md) before configuring a
connection. The [example](config/example.toml) uses reserved domains and file
references, not usable credentials. It illustrates the callback the browser
integration will need; deploying the bridge does not add that callback to IAM.

For enterprise LDAP, register the exact Login/Link `redirect_uri` at
`/iam/api/auth/{slug}/callback` and a separate `test_redirect_uri` at
`/iam/api/auth/{slug}/test-callback`. To enable Signup, also set
`signup_redirect_uri` to `/iam/api/auth/{slug}/signup-callback`. Use absolute
HTTPS URIs on the same IAM origin. Signup requires Test; omitting Signup keeps
it disabled. SAML continues to use only its original callback. Codes are
bound to the selected callback and the S256 proof.

## Code and ownership

- `domain`: validated authorization inputs, issuer-scoped subjects, protocol
  and atomic storage ports. No HTTP, LDAP, SAML or database dependencies.
- `application`: the [command factory](application/src/command/factory.rs)
  registers `begin_authorization`, `complete_authentication` and
  `redeem_authorization_code`. Only their handlers can call the private
  bridge operations. Neither authentication nor cancellation writes a link
  or a permission.
- `infra`: OpenLDAP over TLS, SP-initiated Redirect/POST, RS256 signing and
  PostgreSQL transactions. The writer is shared by all replicas.
- `configuration` and `setup`: strict catalogue, private material, shared
  health/readiness and owned server lifecycle.
- `http`: static per-instance routes and the pre-session directory form.
  Discovery and JWKS serve public startup data. All interactive operations
  go through `GenericCommandService::execute_once` with a fresh context.
  Neither retry configuration nor a timeout authorizes a second use of a
  browser transaction, assertion or code. A timeout does not roll back a
  transaction the handler already committed.
  The service has no platform bearer routes, queue, outbox, projection or
  cross-service domain commands. The browser and OIDC client use different
  proofs. No private signing key is shared with IAM.

## Local verification

Run from the root, one native Cargo command at a time:

```powershell
cargo test --locked -p work-connect-domain -p work-connect-application -p work-connect-configuration -p work-connect-infra --lib
cargo check --locked -p work-connect-service -p oodhive-monolith --all-targets
cargo run --quiet --locked --manifest-path ops/architecture-check/Cargo.toml
.\ops\tests\it-native.ps1 -Suite work-connect -TestBinary protocols
```

The last command needs the approved local Docker Desktop engine for the
disposable peers only. The runner owns their ledgers; never match old
containers by name. Test keys, accounts and directory data are synthetic.
The protocol suite uses the real RustyCog TLS listener and OAuthConnect
client, signed provider responses and the same writer for both instances.
Dex is the direct discovery and authorization control. See the [isolated
Chromium pilot](../../ops/tests/k6/scenarios/README.md#workconnect-protocol-pilot)
for the separate browser boundary. A run does not qualify Microsoft AD DS,
Windows SSO, group synchronization, browser session issuance or access.
