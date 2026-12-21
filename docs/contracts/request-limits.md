# Request and database limits

## For people using oodhive

If a request is too large (HTTP 413), reduce the submitted data. For a
validation error (400 or 422), check the field names, value lengths and
number of items. An older client can also send a field the server no longer
recognizes. Refresh the client before trying again. When changing member
roles, submit the entire intended set. Splitting a replacement into several
updates can revoke roles omitted from the last update.

Do not include credentials, full requests or verification links in a
support report. Share the operation, time, status and request ID if shown.
After a timeout, check the operation's recorded result before resubmitting
a change.

## For API consumers

Use the [ingress contract](../../ops/deploy/mesh/public-routes.md) for wire
limits. A body within that size still has to satisfy the endpoint contract.
Application JSON and query records accept their declared fields. RustyCog
`ValidatedJson` maps a well-formed JSON object with an unknown field to
HTTP 422 `invalid_json_data`. Other extractors can use a route-specific 400
or 422. Optional fields retain their existing omission and null semantics.

- Hive accepts at most 64 role entries per assignment or invitation.
  Each resource is limited to 256 characters. An invitation message is
  limited to 4,096 characters. Member identity still includes the issuer;
  the authority parser enforces its 256-byte limit.
- Hive provider configuration, sync options and organization settings use
  provider-defined JSON inside declared fields. Each such value allows
  at most 512 nodes, nesting depth 12 (root depth zero), 64 items per
  collection, 256 bytes per key and 4,096 bytes per string.
- Manifesto accepts at most 64 resource permissions in one replacement.
  Resources allow 256 characters and permission names 32. Both grant routes
  validate the final resource name before dispatch. A `resource:UUID` name
  includes the separator and UUID in the 256-character total. Project name
  and description retain the domain limits of 255 and 1,000 bytes.
  Omit a patch field to leave it untouched. A null description clears it.
- Hive and Manifesto list cursors are bounded to 1,024 characters. Search
  text is bounded to 256 characters. The Telegraph notification query accepts
  only `page`, `per_page` and `unread_only`.
- Lazaret enrollment accepts at most 16 KiB of CSR text and 256 bytes for
  the release. Preserve the existing private-key rejection and the separate
  [workload identity boundary](../adr/0307-workload-identity-port.md).
- IAM recovery and verification inputs use closed schemas. A provider's
  **OAuth authorization response** is an external protocol message:
  [RFC 6749 §4.1.2](https://www.rfc-editor.org/rfc/rfc6749#section-4.1.2)
  requires the client to ignore unrecognized response parameters. IAM
  projects only the declared fields and rejects duplicate state. Browser
  proof, provider registration and callback checks remain mandatory.

## For operators

Runtime PostgreSQL sessions use `statement_timeout=3s` and
`idle_in_transaction_session_timeout=5s`. The RustyCog pool configures
both writer and reader startups; the separate WorkConnect, admission replica
and Sentinel Sync connections use the same options. The IAM reserved pool
clones writer connection options. Stricter transaction-local deadlines still
apply. A statement cancellation requires rollback inside a transaction;
an idle transaction timeout closes the connection. Pool checkout, ordinary
idle connections and separate schema migration jobs have their own policy.

`services/Manifesto/tests/transaction_readiness_tests/runtime_limits.rs`
checks two distinct PostgreSQL sessions for each pool, identifies the
reader with `application_name`, exercises SQLSTATE `57014` and verifies
that a subsequent statement succeeds on the same connection. It uses
one disposable PostgreSQL instance; this does not measure replication or
fault tolerance. The `iam-request-shape` k6 case exercises an accepted
request and a closed-schema refusal through the deployed gateway.
