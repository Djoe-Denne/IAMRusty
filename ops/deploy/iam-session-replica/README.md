# Bootstrap the IAM session replica on PostgreSQL 15

This prepares the database boundary for [ADR 0317](../../../docs/adr/0317-bounded-replica-session-admission.md).
Keep replica admission disabled during bootstrap, restore or downgrade. The
subscriber must start with empty tables in a trusted database, with a new
subscription and slot. This procedure is for distinct publisher and subscriber
clusters; the integration fixture uses separate databases in one cluster.

1. Apply IAM migrations to the authoritative writer. Configure `wal_level=logical`
   and enough replication slots and WAL senders for initial table copy and
   ongoing apply. Size and monitor WAL retention so a stopped subscriber
   cannot exhaust the writer's disk.
2. Provision `iam_session_replication` on the writer as a dedicated
   `LOGIN REPLICATION` role without superuser, role creation, ownership, or
   application role membership. Restrict its network access to the subscriber
   and keep its credential in trusted replication infrastructure. Run
   `psql -X -v ON_ERROR_STOP=1 -1 -f publisher.sql` on the writer as the
   projection table owner. If migrations and IAM runtime use different
   principals, run `psql -X -v ON_ERROR_STOP=1 -v iam_writer=<role> -1 -f iam-writer.sql`
   as the projection owner. These are the additional privileges for the
   invoker-rights projection trigger and checkpoint writer.
3. Provision `iam_session_admission` on the isolated subscriber as a dedicated
   `LOGIN` without replication, privileged memberships, ownership, or object
   creation privileges. Permit it to connect only to the subscriber database,
   with no route or credentials to the IAM writer. Run
   `psql -X -v ON_ERROR_STOP=1 -1 -f subscriber.sql` there as the trusted schema
   owner. The schema owner and subscription owner are never gateway identities.
4. As the trusted PostgreSQL 15 subscription operator, outside a transaction,
   create a single subscription for account epochs, checkpoints and the
   dedicated browser admission projection. Provide the publisher
   endpoint and credentials in a server-side libpq service and password file
   readable only by the PostgreSQL server identity; use `sslmode=verify-full`
   with the deployment CA. For example:

   ```sql
   CREATE SUBSCRIPTION iam_projection
       CONNECTION 'service=iam_session_publisher'
       PUBLICATION iam_projection_publication
       WITH (copy_data = true);
   ```

5. Verify that the publication lists exactly those three relations and
   that all are `ready` in `pg_subscription_rel` for `iam_projection`. Install
   `readiness.sql` as the trusted subscription operator with a fresh operator
   UUID (`psql -X -v ON_ERROR_STOP=1 -v generation=<uuid> -1 -f readiness.sql`).
   This exposes readiness and generation without granting access to
   subscription connection information. Confirm
   that the gateway role can read the three relations but cannot mutate them,
   read unrelated application tables or connect to the writer. A completed
   copy only establishes bootstrap; admission also requires a fresh challenge
   observed through normal apply after readiness, as specified in the
   [admission contract](../../../docs/contracts/password-recovery-replica-admission.md).

PostgreSQL 15 [logical replication privileges](https://www.postgresql.org/docs/15/logical-replication-security.html)
require `SELECT` for initial copy and superuser to create a subscription.
Publication membership is not an access-control boundary for the replication
credential. Protect subscriber table ownership and DDL from untrusted roles.
For the [same-cluster fixture](https://www.postgresql.org/docs/15/sql-createsubscription.html#SQL-CREATESUBSCRIPTION-NOTES),
create a `pgoutput` slot first, then specify `create_slot = false`.

Retire the subscription and its slot before dropping the publisher projection.
Reseed after an unverifiable restore; do not skip transactions, reuse a stale
slot or keep pre-restore proof state.

For the [browser admission path](../../../docs/contracts/browser-session-edge-admission.md),
provision `iam_session_replay` as a separate login without ownership or
privileged memberships. Its connections must terminate on the subscriber
cluster over verified TLS. Install `replay.sql` in the subscriber database
as the trusted ledger owner using `psql -X -v ON_ERROR_STOP=1 -1 -f replay.sql`.
This ledger is not in the replication publication. Both IAM lifecycle
handlers and admission workers must use that same ledger, with no access
to its table under the runtime login. A trusted maintenance scheduler can
apply `replay-expire.sql` in bounded batches. It leaves live deadlines and a
one-minute guard band intact, even during overlapping maintenance. Qualify
the schedule and invalidate the challenge generation before serving after an
unverified ledger restore or clock discontinuity.

The browser account path is opt-in for deployment and is the public platform
user entry point under [ADR-0417](../../../docs/adr/0417-browser-only-platform-user-access.md).
Enable it on both Check and IAM for a browser-serving deployment. The Check listener requires
`EXT_AUTHZ_BROWSER_ORIGIN` to be the exact public HTTPS origin,
`EXT_AUTHZ_BROWSER_CHALLENGE_KEY` to hold 32 random bytes encoded as unpadded
base64url, and `EXT_AUTHZ_BROWSER_CHALLENGE_GENERATION` to be the shared
non-nil UUID for the deployed ledger history. Supply the separate
`EXT_AUTHZ_BROWSER_REPLAY_DSN` with `sslmode=verify-full` and
`EXT_AUTHZ_BROWSER_GATEWAY_CERT_SHA256` as the hex SHA-256 digest of the
gateway client certificate's DER encoding. The listener checks the normal
client certificate chain as well as that digest. Align both when rotating
the gateway certificate. Mount the gateway private key only in Envoy. Give
Check and each destination its own leaf key and the public CA certificate.
Keep the CA signing key outside all serving workloads. The default development
Compose mesh shares its certificate directory. The explicit browser-session
overlay replaces these mounts with per-workload certificate inputs and removes
the host port for Check.

`IAM_BROWSER__REPLICATED_ACCOUNT=true` selects the IAM account handler that
accepts the principal from the configured mesh gateway, leaves legacy
credential issuance and refresh routes unregistered, and exposes the private
`POST /iam/internal/auth/browser-session/fallback` handler on IAM. Browser
Check does not accept a platform access JWT on protected routes. The
non-browser development profiles are not public platform user entry points.
Check uses the existing reserved fallback client identity and dedicated
capability (`EXT_AUTHZ_RESERVED_FALLBACK=true`). The two fallback handlers
share the reserved writer pool and dispatch limits. Do not route the
private fallback through the public gateway.
Configure `IAM_BROWSER__CHALLENGE_KEY`, `IAM_BROWSER__CHALLENGE_GENERATION`
and `IAM_BROWSER__REPLAY_DSN` to identify the same challenge key, generation
and ledger as the worker. IAM consumes renewal and logout proofs itself.

The gateway must strip incoming `x-principal-*` headers and forward
`x-principal-browser-session` only from a successful browser Check on the
exact account route. Keep these options off in a serving environment until
the lifecycle and deployed mesh checks are ready.

## Configure a qualification environment

For an isolated Compose deployment, apply
[`compose.browser-session.yaml`](../mesh/compose.browser-session.yaml) after
the normal mesh overlay. Set `OODHIVE_BROWSER_TLS_DIR` to a private directory
outside the checkout, with a subdirectory for each workload: `iam-service`,
`hive-service`, `telegraph-service`, `manifesto-service`, `oauth-connect-service`,
`ext-authz` and `envoy-mesh`.
Each contains the public CA and only the certificates and private keys for
that workload. Put the IAM and Check inputs below in separate private files
referenced by `OODHIVE_BROWSER_IAM_ENV_FILE` and
`OODHIVE_BROWSER_CHECK_ENV_FILE`; use container paths for the mounted CA
and workload identity. Boot at an exact, common public HTTPS origin and
platform issuer. The overlay's public endpoint is loopback-only by default
on port 15444; use `OODHIVE_BROWSER_PORT` for a different free port and
match it in the configured origin. Have both database boundaries ready
before admitting browser sign-in.

Start the qualification stack under its own Compose project:

```shell
docker compose --project-name oodhive-browser-qualification \
  -f docker-compose.yml -f ops/deploy/mesh/compose.yaml \
  -f ops/deploy/mesh/compose.browser-session.yaml --profile mesh up
```

This is the input wiring for a qualification deployment, not a result of
qualification. Verify the served path before using it for an account.

- Configure IAM's `session_checkpoint_token_env` to the name of a secret
  environment variable containing a dedicated checkpoint capability. It must
  differ from the IAM internal RPC token. Give only the admission worker this
  capability, pass it as `EXT_AUTHZ_CHECKPOINT_TOKEN`, and use the private,
  TLS-verified IAM writer URL in `EXT_AUTHZ_CHECKPOINT_URL` (path
  `/iam/internal/auth/session-liveness/checkpoint`). The marker route writes
  to the IAM primary used by recovery and returns `204` only after commit.
  For deployments with a private CA or client authentication, mount the
  corresponding PEM files and set `EXT_AUTHZ_CHECKPOINT_CA_FILE` and
  `EXT_AUTHZ_CHECKPOINT_IDENTITY_FILE` as applicable.
- Set `EXT_AUTHZ_REPLICA_DSN` to the subscriber-only SQL connection with
  `sslmode=verify-full`, using its CA and the `iam_session_admission` login.
  `EXT_AUTHZ_REPLICA_GENERATION` must match the UUID installed by the
  subscriber operator. Use a single trusted subscriber endpoint; never leave
  the generation unchanged while retargeting an endpoint to a restored copy.
- Configure the existing IAM liveness fallback and exact platform issuer.
  Use the private HTTPS URL for `/iam/internal/auth/session-liveness`, directly
  on the same fenced IAM authority. The fallback client accepts
  `EXT_AUTHZ_LIVENESS_CA_FILE` and `EXT_AUTHZ_LIVENESS_IDENTITY_FILE` for its
  private CA and client identity. Reserve up to
  40 fallback starts per second and eight outstanding calls per running
  gateway, plus one checkpoint per second per gateway. The worker rejects
  excess rather than queueing it. Checkpoint creation is separately bounded
  by IAM and retires markers beyond the last 128 in writer order. Validate
  that the configured gateway count and marker traffic preserve at least
  the proof window and the aggregate IAM capacity reservation.
  `EXT_AUTHZ_LIVENESS_TIMEOUT_MS` can further limit each fallback request
  below the 600 ms internal ceiling.
- Use the gateway's periodic `session admission totals` log to measure
  replica, authority and unavailable decision count deltas. It includes
  current proof age when known and no token or account labels.

Replica mode requires the Linux suspend-inclusive clock and a verified
bootstrap. Before enabling it, qualify the Envoy timeout and error mapping,
delayed-positive disposal, and the five-second cutoff using the deployed
admission paths.
