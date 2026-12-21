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

## Current qualification and provisioning status

[Hosted campaigns](../../docs/contracts/enterprise-delivery.md) exercised
OpenLDAP, SAML and native OIDC sign-in as well as sealed OpenLDAP imports,
conditional SCIM changes, group rules, effective withdrawal and recovery.
The [AD and integrated sign-in procedure](../../docs/guides/enterprise-setup.md#qualify-samba-ad-and-integrated-sign-in)
uses Samba AD. Microsoft AD DS and managed Windows sign-in remain unverified.

Provisioning is optional and separate from interactive sign-in. Configure
the [private service peers](../../docs/guides/enterprise-setup.md#connect-a-company-directory),
then follow the [administrator steps](../../docs/functional/work-sign-in.md).
Enrolling a managed source locks local work connection administration.
See the [controlled provisioning contract](../../docs/contracts/controlled-directory-provisioning.md)
and [SCIM contract](../../docs/contracts/scim.md) for identity and publication rules.

For enterprise LDAP, register the exact Login/Link `redirect_uri` at
`/iam/api/auth/{slug}/callback` and a separate `test_redirect_uri` at
`/iam/api/auth/{slug}/test-callback`. To enable Signup, also set
`signup_redirect_uri` to `/iam/api/auth/{slug}/signup-callback`. Use absolute
HTTPS URIs on the same IAM origin. Signup requires Test; omitting Signup keeps
it disabled. SAML continues to use only its original callback. Codes are
bound to the selected callback and the S256 proof.

## Active Directory over LDAPS

Choose a single controller profile. The Samba profile requires a GUID DN
bind, the pinned NetBIOS domain, the selected account name and Samba's
authenticated user SID from the same LDAPS connection. See the
[ordering and deployment constraints](../../docs/adr/0424-samba-ad-qualification.md).
The OIDC provider handles integrated sign-in separately.

Register `protocol = "ad"` in the IAM catalogue, with a new authority,
issuer, slug and directory namespace. Use the exact IAM callbacks above.
Replace only the connection's provider
section with operator-supplied values, for example:

```toml
[connections.provider]
type = "ad_ds"
endpoint = "ldaps://dc01.example.org:636"
people_dn = "OU=People,DC=example,DC=org"
ca_file = "/run/work-connect/example-ad-ca.pem"
search_account_guid = "10000000-0000-0000-0000-000000000001"
search_password_file = "/run/work-connect/example-ad-reader"
samba_domain = "EXAMPLE"
```

For Samba, specify the exact uppercase NetBIOS domain (1–15 ASCII letters,
digits or internal hyphens, including at least one letter). WorkConnect
binds by `<GUID=…>` and checks `u:EXAMPLE\account` and the first raw
`tokenGroups` SID on the RootDSE. Use a direct controller that preserves this
ordering. A later SID cannot identify the user.

Omitting `samba_domain` selects the original
[braced GUID bind](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-adts/6a5891b8-928e-4b75-a4a5-0e3b77eaca52).
This profile requires a SID-valued RFC 4532 Who Am I. Microsoft
[also permits a mutable name](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-adts/faf0b8c6-8c59-439f-ac62-dc4c078ed715);
the braced GUID profile rejects it. A failure never switches profiles.

Pin one domain controller and its CA. Delegate only read access to a
dedicated search account outside the human-only OU. It must see all
eligible entries and search attributes in that subtree, including
`objectGUID`, `objectSid` and `sAMAccountName`. Keep service accounts out of this scope:
an ordinary AD user object by itself cannot prove a person operates it.
Use a unique, randomly generated search password per connection, mounted
as a private UTF-8 file (32–4096 bytes, optionally one LF or CRLF). Never
put it in TOML. Suspend admission and drain outstanding requests before
rotating the reader password. Replace the file before resuming traffic
to prevent repeated stale binds. Restart each instance to revalidate
the catalogue, then run a new Test before enabling the connection.
A changed file fails closed until restart. Each reader uses an independently
salted, in-memory Argon2id verifier with the IAM password parameters. The
separate startup-only reuse check derives Argon2id tags with a fresh salt
per catalogue. Neither the verifier nor the tags are persisted or logged.
LDAP still needs the operator-mounted password for its protected bind.

One escaped equality search matches UPN or `sAMAccountName`. The bridge
requires one enabled normal user, rejects referrals and incomplete results,
and binds by GUID using the configured form.
It compares the authenticated SID with the selected object's SID, then
repeats the scoped search with the same reader on the same connection.
Both identifiers must match. Only `ad_ds:` plus the canonical lowercase
[objectGUID](https://learn.microsoft.com/en-us/windows/win32/ad/naming-properties)
enters the existing organization- and issuer-scoped subject derivation.
There is no LDAP fallback or group import. Follow the
[isolated qualification plan](../../docs/contracts/work-connect.md#active-directory).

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
  The interactive service has no platform bearer routes or authorization
  projection. Provisioning records transactional outbox intent. The browser
  administers the source through Hive; WorkConnect control and SCIM endpoints
  remain private. The browser and
  OIDC client use different proofs. No private signing key is shared with IAM.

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
for the separate browser boundary. These local checks do not qualify Microsoft
AD DS, Windows SSO, deployed group synchronization, effective access withdrawal,
or organization access. Interactive browser session evidence has its own
exact-head qualification envelope.
