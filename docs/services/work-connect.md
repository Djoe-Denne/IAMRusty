# Operate WorkConnect

See the [service](../../services/WorkConnect/README.md), [decision](../adr/0419-enterprise-sign-in-bridge.md)
and [protocol contract](../contracts/work-connect.md).

## Startup and dependencies

1. Provision a separate PostgreSQL database and a writer with schema
   initialization rights. Keep that writer private to the service. Put its
   connection URL in `database_url_file`, not in a browser-visible file.
   The [schema](../../services/WorkConnect/infra/src/repository/schema.sql)
   holds short-lived transactions and replay reservations as well as durable
   directory bindings, publications and approvals. The database clock
   controls redemption. Expired sign-in records are unusable; bounded
   reclamation runs on subsequent inserts. At rest an idle database may still
   contain expired rows. Monitor storage, connections and time synchronization.
2. Copy the [example](../../services/WorkConnect/config/example.toml) to an
   operator-controlled path. Set `origin` to the canonical HTTPS origin
   without a trailing slash. Supply a lowercase ASCII slug (1–50 letters),
   a non-nil organization UUID, a unique client ID and an exact HTTPS callback
   without query or fragment for each connection. Keep that authority
   immutable. Use a new slug for a replacement directory or identity domain.
3. Mount a different RSA private key (PKCS#8 PEM, at least 2048 bits) and
   random client secret (32–128 URL-safe alphanumeric, `-` or `_` characters)
   per connection. Give only OAuthConnect the matching client secret. Keep
   operator files outside Git, read-only and readable only by the service.
   Use separate listener TLS material. No provider data belongs in logs,
   access-log query strings or trace headers.
4. OpenLDAP: use a verified `ldaps://` host, its PEM CA bundle, and the parent
   DN of `uid` entries. The user must be able to read their own `entryUUID`.
   A changed login name must keep the same UUID. For Active Directory
   use the [separate AD profile](#directory-credentials-and-troubleshooting).
5. SAML: import signed metadata with the expected IdP entity ID and pinned
   metadata signer. Register the connection issuer as SP entity ID and its
   `/acs` as the POST endpoint. Accept SP-initiated Redirect requests and
   return a persistent NameID with a signed, correlated response. The
   signing policy accepts RSA SHA-256, SHA-384 or SHA-512. The issuer and
   the SAML entity ID are different from IAM's platform issuer.

Set `WORK_CONNECT_CONFIG` to the TOML path and run `work-connect-service`.
Set `server.tls_enabled = true` and `server.port = 0` to admit only the TLS
listener. An embedded deployment also requires a TLS-only monolith listener.
The modular monolith uses the same variable to opt in. If absent it has no
WorkConnect routes. A configured service fails startup on any invalid entry,
unusable key, untrusted metadata or database initialization failure. Provider
reachability is not implied by startup. The standalone probes are
`/work-connect/health` and `/work-connect/ready`. Readiness includes the
writer. The monolith aggregates this probe.

The Compose `enterprise` profile mounts `WORK_CONNECT_CONFIG_DIR` and
`WORK_CONNECT_RUNTIME_DIR` read-only, expects `development.toml`, and binds
the TLS listener to loopback port 8447. Use the existing Linux build-artifact
pipeline. Do not expose a plaintext listener or point a production provider
at a test callback.

## Client and gateway

For each authority configure one OAuthConnect `oidc` instance, `openid` only,
PKCE enabled, `client_secret_basic`, verified TLS, the same callback and
`issuer = <origin>/work-connect/<slug>`. Allow only that origin for discovery,
keys and token exchange. Route the exact prefix without rewriting it. Limit
`/token` to trusted workloads, enforce HTTPS and request budgets at ingress,
and keep the form POST on its own origin. Exclude credentials and assertions
from telemetry. Each LDAP form has a separate short-lived HttpOnly cookie.
Completing or cancelling one form clears only its binding. The cookie
does not authorize platform operations.

Register the same organization, slug, issuer and approved return URIs across
the gateway, IAM, OAuthConnect and WorkConnect. Check the actual deployment's
route allowlist; a successful hosted test does not configure another mesh.
On the IAM HTTPS origin use `/iam/api/auth/{slug}/callback` for Login and
Link, `/iam/api/auth/{slug}/test-callback` for Test and, only when enabled,
`/iam/api/auth/{slug}/signup-callback` for Signup. Signup requires Test.
Do not alias an enterprise registration to `github`. IAM owns links,
local MFA and browser sessions. Hive and OpenFGA determine effective access.

## Directory profiles and recovery

OpenLDAP and the [Samba AD profile](../adr/0424-samba-ad-qualification.md)
use independent authorities. Microsoft interoperability remains unverified.
Neither interactive profile imports groups or provisions accounts on login.
For SAML use `protocol = "saml"` in IAM and `type = "saml"` in WorkConnect.
The issuer shared by IAM and OAuthConnect is WorkConnect's exact issuer.
Configure the upstream IdP entity in WorkConnect. Register the SP's exact
`/acs` endpoint with the IdP, request a persistent NameID, and preserve
RelayState through HTTP Redirect and POST. For native OIDC use
`protocol = "oidc"` and the provider's exact issuer in IAM and OAuthConnect.
The native path requires no WorkConnect instance. Follow the
[coordinated registration contract](../contracts/enterprise-delivery.md)
on both paths. Restart both peers together when the registration changes.

### Managed browser sign-in

The organization's provider decides whether to reuse an existing session
or request interactive authentication. The reference profile uses a
managed Chromium browser on Ubuntu, a Samba AD Kerberos ticket, an HTTPS
provider with HTTP Negotiate, and a dedicated OIDC registration. Restrict
[integrated authentication](https://www.chromium.org/developers/design-documents/http-authentication/)
to the provider host. The service principal, its key, time synchronization,
browser policy, domain authentication and stable mapping to an
[OIDC subject](https://openid.net/specs/openid-connect-core-1_0.html#ClaimStability)
belong to the organization. The test provider maps a single synthetic
principal; an operator must maintain immutable identity across renames and
account replacement for a real deployment.

Keep the ordinary browser redirect. IAM and the gateway must never accept
a device username, proxy identity header or Kerberos ticket as proof. IAM
does not receive work passwords. If the provider cannot confirm identity,
start another attempt using an available method. A new identity requires explicit
signup or linking; IAM may require a local factor.

Qualification requires the managed browser and a separate interactive control.
Record OS, browser and policy versions, the prompt outcome, first use, local
factor and protected-resource decisions, without collecting tokens or device
identifiers. The [qualification procedure](../guides/enterprise-setup.md#qualify-samba-ad-and-integrated-sign-in)
separates directory authentication, federation and provisioning. Windows,
managed Edge and Entra combinations remain unverified.

### Provisioning status

Managed synchronization is opt-in. Complete the local connection setup
first: enrollment closes local connection changes. Configure the
[private peers and source](../guides/enterprise-setup.md#connect-a-company-directory)
before giving the administrator the profile and population UUIDs.

- Use `directory_exports` for [sealed OpenLDAP snapshots](../contracts/controlled-directory-provisioning.md#sealed-openldap-export-profile)
  or [Samba AD exports](../contracts/controlled-directory-provisioning.md#active-directory-qualification).
  A trusted producer supplies the immutable view and manifest. An incomplete
  read preserves the previous publication. A complete replacement to zero
  people requires explicit review.
- Use `scim` for [conditional pushes](../contracts/scim.md) on the private
  `/work-connect/scim/v2` listener. Persist an idempotency key per change and
  require the current ETag for updates and deletes. Configure independent
  identity correlations before relying on an imported user for a grant.
- WorkConnect owns publication and withdrawal facts. IAM owns account links;
  Hive evaluates current access. Use [Annuaire et accès](../functional/work-sign-in.md#check-a-departure-or-return)
  to verify withdrawal or review recovery. The [deployed tests](../contracts/enterprise-delivery.md#provisioning-and-access)
  cover these paths. They do not establish deployment-wide scheduling,
  production broker delivery or real Microsoft behavior.

### Directory credentials and troubleshooting

For AD DS use IAM `protocol = "ad"` and WorkConnect `type = "ad_ds"`.
Follow the [reader configuration](../../services/WorkConnect/README.md#active-directory-over-ldaps).
Set `samba_domain` only for the pinned Samba controller behavior.
Use verified LDAPS to one controller, a dedicated read-only account per
connection and a narrowly scoped people subtree. A UPN or `sAMAccountName`
must select exactly one enabled person. The GUID bind, authenticated SID
and second lookup must agree. A name-only `DOMAIN\name` response is
insufficient. Do not substitute an OpenLDAP bind or disable TLS verification.

To rotate the reader password, suspend admission and drain requests. Rotate
the directory credential, replace its private mounted file, then restart
every instance. For a locally administered connection, test, finish and
activate it again. Managed enrollment keeps local connection changes locked;
coordinate that rotation with the deployment operator. A changed file
without restart fails closed. Salted Argon2id verifies the file in memory;
the reader still needs the actual mounted secret for the LDAPS bind.
Keep the file out of TOML, logs and support bundles.

If Test succeeds but users cannot sign in, check Finish, activation, entry
validity and the user's explicit link separately. If a candidate fails,
keep the active version and review its exact callback, CA and directory
scope. See [user and administrator steps](../functional/work-sign-in.md)
and the [admission contract](../contracts/organization-connections.md).

### Diagnose a failed Samba connection

1. **Before a form opens:** verify the mounted reader password and active
   configuration revision. After rotation, every serving instance must have
   revalidated the same credential. Check the endpoint's certificate against
   the configured CA and DNS name.
2. **During directory authentication:** the people filter must return exactly
   one eligible normal user. Both binds use `<GUID=…>`. For the Samba profile
   the controller must echo the Who Am I OID, return the configured domain
   and selected `sAMAccountName`, and expose its authenticated user's SID at
   index zero of the RootDSE `tokenGroups` response. The reader repeats the
   original search on that TLS connection. Check the controller version and
   attribute visibility if the identities disagree. Never accept a matching
   group SID or retry a different bind format.
3. **During integrated sign-in:** check browser policy, the domain ticket,
   the provider's HTTP service principal and its clock. For an MIT Kerberos
   provider with a read-only root, give the service a private writable
   [replay cache](https://web.mit.edu/kerberos/krb5-1.20/doc/basic/rcache_def.html).
   A provider can receive Negotiate and still return 401 if that cache
   cannot be written. Keep replay protection enabled. A provider challenge
   without a confirmed identity must leave the browser signed out. A successful
   provider return can still require an explicit account link or local MFA.
4. **After sign-in:** use the directory writer's last complete revision and
   the [current authorization decision](../functional/work-sign-in.md#check-a-departure-or-return).
   The sign-in result alone says nothing about group membership.

For a support report, retain the stage, UTC interval, versions, closed
outcome and whether the identity checks agreed. Exclude usernames, SIDs,
GUIDs, callback URLs, ticket caches, passwords and directory responses.

## Metrics

`GET /work-connect/metrics` (standalone and embedded, same router) returns Prometheus text
exposition of in-process aggregates fed by the framework command-metrics collector. The
collector delegates to the framework logging collector unchanged, then aggregates only:

- `work_connect_commands_total{command_type, outcome}` — completed commands by type
  (`begin_authorization`, `complete_authentication`, `redeem_authorization_code`) and
  `outcome="success"|"failure"`.
- `work_connect_command_duration_milliseconds_sum{command_type}` and
  `work_connect_command_duration_milliseconds_count{command_type}`.

Cardinality is bounded by construction: at most six counter series and three duration
series. Labels carry no connection slug, user, session, client or request data, and error
detail is never rendered. Known framework limits: validation failures are not recorded
(the registry validates before recording), failure samples carry no error taxonomy
(`error_type` is a constant on the one-shot path), and there is no per-connection
dimension — per-connection isolation needs a framework extension and remains separate work.
The endpoint is unauthenticated like the health probe; expose it only on trusted operator
networks. The deployed gateway does not route it today.

No alert is configured: this repository ships no Prometheus or Alertmanager for services
and no SLO for WorkConnect is documented. The following are **unvalidated proposals** for
the operator who adopts scraping, not active alert rules: page on a sustained high failure
ratio of `redeem_authorization_code` (for example ratio above 5% over 5 minutes with a
minimum sample count), ticket on sustained `complete_authentication` failures, and ticket
when all command counts stop advancing while readiness passes. Any threshold must be
rebased on observed traffic before adoption.

## Rotation, outage and rollback

Only one current verification key is published per connection. Schedule a
drain before key or metadata replacement. Stop new starts, wait for the
five-minute pending window plus code and token lifetimes (one minute each)
and clock margins, replace the mounts across replicas, then verify the
discovery issuer, new `kid`, trusted metadata and a complete synthetic login.
Coordinate client secret changes with OAuthConnect. There is no live key
overlap or hot reload. Roll back to the last consistent catalogue and mounts
if verification fails, unless that material was compromised. Do not restore
consumed proof rows or reassign a slug to another identity authority.

Invalid upstream proof returns no code; an unavailable dependency fails
closed. Check writer readiness, CA and metadata validity, expected DNS name,
clock alignment and capacity by connection. Check direct enterprise OIDC
separately. Never turn off certificate, signature or audience validation.
