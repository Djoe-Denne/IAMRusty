# STORY-003: recovering access and changing a password

This is the delivery argument for [STORY-003](../../obsidian/AI%20FOR%20ALL/projects/aiforall/product-backlog/tasks/story-003%20-%20Recover-account-access-by-resetting-the-password.md).
The public entry point is the browser session on desktop and mobile
([ADR 0417](../adr/0417-browser-only-platform-user-access.md)). The source
baseline is `00c436858ff943d6531c905173ec5a8582d0a307`. No change to the
running IAM service or the gateway worker is required.

## E3: what the five seconds mean

Let **T** be the successful commit of a link-based reset on the IAM writer.
For every browser session issued before T:

1. No renewal of that session can commit at or after T.
2. No new protected request from it can be admitted at or after T + 5 s.
   Admission means **Envoy consumes the permission**, not when a worker
   sends a reply. Work admitted earlier may finish.

The bound is a maximum, not a latency percentile. A temporary refusal when
freshness cannot be established is an allowed outcome. Neither requesting
an email nor validating a link is T.

### Writer: both possible transaction orders

[`write_password`](../../services/IAMRusty/infra/src/repository/authentication_session.rs)
locks the account, revalidates the reset, advances `auth_epoch` by checked
addition, changes the password and removes reset proofs in one transaction.
The [projection trigger](../../services/IAMRusty/migration/src/m20261127_000001_session_liveness_projection.rs)
publishes the new account epoch in that same transaction. An overflow or
rollback cannot commit a password change with the old epoch.

[`renew` → `touch_session` → `lock_session`](../../services/IAMRusty/infra/src/repository/browser_session.rs)
takes the same account lock and compares the stored session epoch with the
account epoch before extending the idle deadline. The lock lasts through
commit. By [PostgreSQL row locking](https://www.postgresql.org/docs/15/explicit-locking.html#LOCKING-ROWS),
the critical sections cannot overlap:

- If renewal wins, it commits before T. It only extends the deadline; it
  does not move the session to the new epoch. Its response may arrive later.
- If reset wins, the old session no longer matches when renewal obtains
  the lock, or the transaction aborts. Neither result commits a renewal.

This argument applies separately to every device, regardless of how many
requests were in flight. It assumes the same authoritative account history
throughout; a restore must fence the preceding generation.

### Gateway: why a stalled replica cannot extend the window

For each positive decision consider the source used by
[`BrowserEdge::admit`](../../workers/ext-authz/src/browser.rs). A challenge
by itself is not permission. The [Check handler](../../workers/ext-authz/src/check.rs)
requires a decision for this request, and the worker checks the session
again after the asynchronous proof-consumption step.

**Replica.** Let A be the instant just before the worker requests a new
[checkpoint](../../workers/ext-authz/src/postgres_replica.rs). The timer
starts there, not when the checkpoint arrives. The [publication](../../ops/deploy/iam-session-replica/publisher.sql)
contains the epoch, session and checkpoint relations. They must be ready on
[one subscription](../../ops/deploy/iam-session-replica/readiness.sql) with
[ordered application](https://www.postgresql.org/docs/15/logical-replication.html).
The worker reads the applied marker, generation and both epochs in
[one snapshot](../../workers/ext-authz/src/browser_snapshot.sql).

Suppose the snapshot admits the old epoch. If T preceded the marker's
commit, applying the marker would already include the new epoch. The
[epoch comparison](../../workers/ext-authz/src/replica_proof.rs) would then
refuse the old session. Therefore any such positive result has **A ≤ T**.
Delaying replication can only age that marker; it cannot renew its timer.

Let `m` be the measured age at the final freshness check, `d` the remaining
time to consumption and `u` an upper bound on elapsed-time undercount.
The worker requires `m < 3 s` (strictly), including after awaits. Under
[ADR 0317](../adr/0317-bounded-replica-session-admission.md)'s delivery
envelope `d ≤ 1 s` and `u ≤ 1 s`, the actual admission time D satisfies:

```text
D ≤ A + m + d + u < A + 3 s + 1 s + 1 s ≤ T + 5 s.
```

In particular equality at T + 5 s is excluded. No assumption bounds how
long the subscriber takes to catch up.

**Authoritative fallback.** The [writer lookup](../../services/IAMRusty/infra/src/repository/session_liveness.rs)
requires a matching epoch for protected access. A positive read for an old
session must have taken its snapshot before T. Its request therefore also
started before T. The [600 ms lookup](../../workers/ext-authz/src/iam_fallback.rs)
is **inside** the one-second Check deadline, not another window after it.
Even allowing a whole second for the worker, one for delivery and one for
clock uncertainty gives less than T + 3 s. A missing, late or indeterminate
result supplies no permission. Confirmation of logout is not an admission
to a protected resource.

### Scope of the argument

The [browser target definitions](../../workers/ext-authz/src/browser/target.rs)
cover the account read and protected IAM, Hive, Manifesto and Telegraph
requests. The [mesh](../../ops/deploy/mesh/envoy.yaml) and
[Kind overlay](../../ops/deploy/apps/overlays/kind-mesh/envoy-mesh.yaml)
use the shared Check filter with a one-second timeout and failure closed.
IAM handles renewal at the writer. Public reads without a platform identity
do not confer protected access. The proof requires the supported gateway
boundary, no cached positive answer across requests, a fenced writer and
subscriber generation, a [suspend-inclusive clock](../../workers/ext-authz/src/clock.rs)
and the delivery envelope above.

These are explicit deployment obligations. In particular a timeout setting
alone does not establish timely consumption under arbitrary process pauses.
Requalify delayed positive disposal when changing the filter or deployment
path. Multi-worker capacity and availability under saturation remain
[separate rollout checks](../guides/current-test-scope.md). Neither a
throughput benchmark nor the proof above certifies those properties.

## Evidence and how to reproduce it

- **E1, E2, E4, E6:** retain the [email delivery contract](../contracts/iam-password-reset-email-cooldown.md),
  [Web recovery qualification](https://github.com/Djoe-Denne/IAMRusty/pull/104)
  and [verified recovery after disablement](https://github.com/Djoe-Denne/IAMRusty/pull/68).
  An ambiguous relay outcome keeps its documented exception. Successful
  confirmation creates no session; signing in is a separate action.
- **E3 — Backend k6 E2E: covered.** The [hosted job](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48860049469/job/150264206943)
  at `80900b31`, attempt 2, passed 174 named checks, including all 12
  [recovery checks](../../ops/tests/k6/scenarios/auth/browser-recovery-cutoff.js).
  The overall CI run failed in other jobs. The public evidence archive
  [16565009133](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48860049469/artifacts/16565009133)
  recorded stalled apply, temporary writer unavailability, catch-up, 11 IAM
  requests and successful cleanup. The relevant application and scenario
  sources were identical at the source baseline.
- **E5 — Backend k6 E2E: required.** Run the [PR campaign](../../ops/tests/k6/ci/README.md#run-the-complete-campaign-on-a-pr)
  on the candidate. The extended [password binding case](../../ops/tests/k6/scenarios/auth/browser-password-binding.js)
  checks the signed-in POST through the HTTPS browser filter, retry using
  the unchanged original password, confirmation in the same session and
  separate sign-in with the replacement. Require all named checks and
  [catalogue](../../ops/tests/k6/scenarios/catalog.json) counts, restoration
  and cleanup on that revision. The earlier 174 checks predate this change.

### Deployed result for PR #125

The [first PR campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48965170885)
ran against merge preview `44d04afcce4f82ae3eb871e4214fdf8f55db6604`
from base `00c43685` and head `553252db`. Its four binary bundles came from
[CI attempt 1](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48964700108).
That CI attempt failed a route inventory assertion and the Clippy baseline
checkout check; the four builds succeeded. Both the deployed campaign and
its final revision check passed. The [public receipt](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48965170885/artifacts/16613467002)
has SHA-256 `f200a5e42f3614a91750545d22253f311c27ae0f32cf5d63eb3b1b2124d8dc23`.

All **179 checks in 11 scenarios** passed once each. Recovery passed 12
checks over 21 requests. Password binding passed 19 over 34, including the
new E5 checks. The parent confirmed stalled apply, refusal on writer outage,
catch-up and forwarding counts. SAN restoration and cleanup passed with zero
owned resources running. This receipt identifies the first candidate; the
PR records the final revision's checks separately.

### Interpretation

The E3 experiment brackets T between sending the confirmation and receiving
success. A refusal by send + 5 s witnesses an early cutoff. A different
session starts a protected request at or after response + 5 s, necessarily
after the bound. The [parent](../../ops/tests/k6/ci/campaign.py) independently
observes the writer, blocked subscriber and forwarding counters. This tests
the account route. The [four-service logout case](../../ops/tests/k6/scenarios/auth/browser-logout.js)
exercises the shared admission wiring; it is not four reset experiments.
The proof, not sampling those two instants, covers intervening times.

The [native IAM job](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48860049469/job/150264388819)
passed both [writer tests](../../services/IAMRusty/tests/browser_recovery_race.rs).
They check the renewal race and the signed-in change, including the original
session, unchanged epoch, no additional session and no reset email intent.
For E5, `change_password` supplies no recovery token to `write_password`;
an incorrect current password returns before writing, and the writer
rechecks the expected hash under lock. A successful direct change does
not take the epoch-advancing recovery branch.

On 2026-12-12 all 12 Chromium cases passed with
`npm run test:login -- --grep "STORY-003"` in `web/`, covering the
[rendered settings journey](../../web/e2e-login/browser-binding.spec.ts)
and [recovery pages](../../web/e2e-login/password-recovery.spec.ts).
Chromium uses an intercepted API there. The hosted HTTP case uses real IAM.
These are complementary observations, not a single live Chromium-to-IAM run.
