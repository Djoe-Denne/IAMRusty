# Operate WorkConnect

See the [service](../../services/WorkConnect/README.md), [decision](../adr/0419-enterprise-sign-in-bridge.md)
and [protocol contract](../contracts/work-connect.md).

## Startup and dependencies

1. Provision a separate PostgreSQL database and a writer with schema
   initialization rights. Keep that writer private to the service. Put its
   connection URL in `database_url_file`, not in a browser-visible file.
   The [initial schema](../../services/WorkConnect/infra/src/repository/schema.sql)
   contains only short-lived transactions and replay reservations. The
   database clock controls redemption. Expired records are unusable; bounded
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
4. LDAP: use a verified `ldaps://` host, its PEM CA bundle, and the parent
   DN of `uid` entries. The user must be able to read their own `entryUUID`.
   No subtree discovery, group import, `objectGUID` conversion or plaintext
   fallback is attempted. A changed login name must keep the same UUID.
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
from telemetry. A correlation cookie lasts five minutes. It is not a platform
session. One outstanding browser attempt per slug is supported.

IAM's browser operations at the study revision are GitHub-specific.
Registering an OIDC instance does not authorize an enterprise callback.
Keep public enterprise entry disabled until an organization-bound operation
and callback have been admitted and verified. Do not alias a connection to
`github`. IAM alone may link identities and issue browser sessions; Hive and
OpenFGA determine effective access.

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
