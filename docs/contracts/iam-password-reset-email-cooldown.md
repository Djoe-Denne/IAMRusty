# IAM password-reset email cooldown — authoritative one-minute limit per normalized address

- Decision state: **Proposed** implementation contract. The product intent is accepted
  ([STORY-003.01](<../../obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks/story-003.01 - Enforce-the-one-minute-reset-email-limit-across-sources.md>),
  example E1 of [STORY-003](<../../obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks/story-003 - Recover-account-access-by-resetting-the-password.md>));
  this contract fixes the local technical decisions the story asks to settle before tests.
  It ratifies no ADR and changes no `Accepted` ADR.
- Date: 2026-11-23. Base examined: `acadec83bd8961b4632f6edc1ada9b71be25ee89` (`origin/master`).
- Native red worktree HEAD: `f2d803ce89587b869efe93cf339155a7590c52d8` (Cargo target
  cutover only; the reset and Telegraph production paths are unchanged from the examined base).
- The owner approved the atomic IAM issuance direction and, on November 28, a
  bounded recovery exception for an unknown SMTP result. Issuance and SMTP
  acceptance are independently verified.
- Canon: [0301](../adr/0301-outbox-transactionnel-rustycog.md) (durable publication through the
  transactional outbox), [0300](../adr/0300-crates-events-contrat-sans-transport.md),
  [0200](../adr/0200-it-infra-reelle-rustycog-testing.md),
  [0201](../adr/0201-mocks-http-sortant-seulement.md),
  [0202](../adr/0202-transport-opt-in-queues-desactivees.md),
  [product delivery workflow](../guides/product-delivery-workflow.md).
- Precedent applied: the [Telegraph notification outbox contract](telegraph-notification-outbox.md)
  strengthens the existing business port with one writer transaction that also records the outbox
  event, and rejects a generic `record_event` that opens its own transaction as a model.

## 1. Baseline defect (verified on the base)

`PasswordResetUseCaseImpl::request_password_reset` creates one reset token and records one
`password_reset_requested` event for **every** eligible request. Nothing remembers that an
intent was just committed. The only limit is the router limiter (`http/src/rate_limit.rs`): in-process,
per instance, reset on restart, keyed by source address and by an HMAC of the address. It bounds
*admission* (it answers `429`), not *issuance*. N admitted requests — concurrent, spread over
several replicas, or simply sent after a restart — produce N delivery intents. The number of
SMTP acceptances is not inferred from those rows.

The token insert and the outbox record also run in two separate transactions, so a failure of the
second leaves a token without a durable delivery intent (the IAM gap documented in ADR 0301, point 3).

## 2. Decision and boundaries

**The IAM writer admits at most one distinct reset intent per normalized eligible address per
rolling 60 seconds.** An intent is a committed token and matching outbox event. A send is a
separate side effect: the configured SMTP endpoint accepts a message from Telegraph. Neither a
committed outbox row nor a broker publish acknowledgement is evidence of an SMTP acceptance.

In scope: issuance triggered by the anonymous `POST /api/auth/password/reset-request` for an
eligible address (an exact, verified address stored on an account with a password).

Out of scope and unchanged: successful reset (`reset-confirm`), session revocation, the
signed-in password change, the router admission limiter and its `429`, the event schema and
routing (`password_reset_requested` → Telegraph), the mail provider, account lockout or password
disablement, alerting, retention jobs.

## 3. Observable contract

### 3.1 Response

Every syntactically valid request admitted by the existing router policy answers `200` with
the same acknowledgement body regardless of the issuance outcome:

| Request                                   | Durable effect                                   | Response            |
|-------------------------------------------|--------------------------------------------------|---------------------|
| Eligible, no intent committed in the window | one token, one outbox event, window anchored   | generic `200`       |
| Eligible, an intent committed in the window | **nothing written**, window anchor unchanged   | generic `200`       |
| Unknown or unverified address, or account without password | nothing written                 | generic `200`       |
| Issuance transaction fails before commit  | nothing written                                  | generic `200`       |

The cooldown never produces `429`, never redirects, and never adds a header or body field. A
suppressed, ineligible or failed request is indistinguishable from an admitted one by the
response. Preserve the existing `{"message":"If an account with that email exists, a password
reset link has been sent."}` body for all admitted requests, including command execution
failures. Logs in this request path must not carry the submitted address or token.

### 3.2 Normalized address

The cooldown key is derived from the resolved, stored eligible address after `trim()` then
Unicode lowercase — the same normalization
the router already applies to its account bucket (`AuthRateLimiter::digest_identifier`), exposed
once as a domain function. Addresses that differ only by case or surrounding whitespace share one
window. Two stored addresses that differ only by case are distinct accounts today
(`user_emails.email` has a case-sensitive unique index); they are **one** normalized address and
share one window.

The writer matches the exact stored recipient and the account that owns it, then checks that
the address is verified. This includes addresses imported by GitHub Link. Normalization is
for the cooldown key; it does not widen account lookup, redirect delivery or change
authentication identity.

### 3.3 Durable state

New table on the IAM writer:

```text
password_reset_email_cooldowns
  normalized_email  TEXT        PRIMARY KEY
  last_issued_at    TIMESTAMPTZ NOT NULL
```

One row per normalized address with a successful issuance; unknown and ineligible addresses
create no rows. This is not a bound by the number of current accounts: a historical key can
outlive its account or address binding. The key is address data and requires the same storage
access controls as `user_emails`; never include it in logs. No cleanup job is introduced here.

## 4. Atomic issuance algorithm

The existing IAM outbox unit of work (`IamOutboxUnitOfWork`, implemented by
`IamOutboxUnitOfWorkImpl` on `DbConnectionPool::begin_write_transaction()` and `OutboxRecorder`)
gains one required method. It is the only place that claims a window.

```text
issue_password_reset_email(normalized_email, reset_token, event)
  -> Issued | Suppressed | Err(DomainError)
```

One writer transaction:

1. **Verify eligibility** — lock the account and exact recipient address on the writer, in
   that order. Suppress the request if the account no longer has a password, the recipient
   is unverified, or the recipient is not owned by the account named in the token and event.
2. **Claim** — a single conditional upsert:

   ```sql
   INSERT INTO password_reset_email_cooldowns (normalized_email, last_issued_at)
   VALUES ($1, clock_timestamp())
   ON CONFLICT (normalized_email) DO UPDATE
   SET last_issued_at = clock_timestamp()
   WHERE password_reset_email_cooldowns.last_issued_at
         <= clock_timestamp() - interval '60 seconds'
   ```

   One affected row claims the window provisionally (fresh insert or expired row). Zero means
   `Suppressed`: the statement wrote nothing and the anchor did not move.
3. `Suppressed` → roll back and return. No token, no event.
4. After a claim, insert the reset token **in this transaction**, and call
   `OutboxRecorder::record(&txn, event)` **once** with the existing IAM event envelope.
   Refresh `last_issued_at` from `clock_timestamp()` under the same row lock after those
   writes, then commit once and return `Issued`. This makes the first anchor fresh even
   if its insert waited for a competing transaction that rolled back.
5. Begin, eligibility, claim, token-insert, outbox-record and anchor errors return a sanitized diagnostic
   internally and leave no partial write. Roll back any open transaction. A commit error is
   separate: its outcome can be ambiguous (W-2). Never fall back to direct publication.

The transaction retains the account and address locks through the issuance decision and
does not touch `refresh_tokens`. Foreign-key checks retain their ordinary PostgreSQL behavior.

### Why these choices

- **Database clock** (`clock_timestamp()`, not `now()`): all replicas share one authority, and the
  comparison is evaluated after a conflicting row lock wait. The final anchor is sampled
  immediately before commit; it is not a transport or SMTP timestamp.
- **Conditional upsert, no read-then-write**: two concurrent first requests both insert; the loser
  blocks on the primary key, then re-evaluates the condition on the committed row and is
  suppressed. Two concurrent requests on an expired row serialize the same way. No application
  lock, no in-process state.
- **Fixed window anchored on the last issuance**: a suppressed request never re-anchors. A sliding
  window would let a person who retries every 50 seconds wait forever, and would contradict
  "an eligible request after the interval can produce a new reset email".
- **Strengthen the existing port** rather than add a second recording port or a new composition
  root dependency: one transaction owner, no wiring change, one implementation.

## 5. Time authority and boundary

A new intent may be issued when `last_issued_at <= clock_timestamp() - 60 seconds`, once a
full minute has elapsed since the previous issuance. Inside the window (strictly less than 60
seconds) the request is suppressed.

The time seam for tests is the durable row: a test may backdate `last_issued_at` against
`clock_timestamp()` to stand on either side of the boundary. No sleep, no test-only interval
setting, no injectable clock is introduced.

## 6. Retry semantics

| Id  | Situation                                   | Guaranteed outcome                                                                                                         |
|-----|---------------------------------------------|----------------------------------------------------------------------------------------------------------------------------|
| W-1 | Transaction fails before commit              | Nothing is durable: no anchor, no token, no event. The window is **not** consumed; an immediate retry is a fresh attempt. |
| W-2 | Commit outcome unknown (connection lost)     | The durable state decides. If the server committed, the next request inside the window is suppressed; no second event.    |
| S-1 | Request inside the window                   | Nothing written; the anchor and the first token stay as they are. No additional valid link is minted.                      |
| O-1 | Outbox publish fails                        | The event is already durable. The existing dispatcher retries it (capped backoff, `OutboxConfig.max_attempts`). A publish failure never releases or shortens the window and never creates a second event. |
| O-2 | Dispatcher retries                          | Every publication attempt uses the **same** durable `event_id` and payload. This is broker-side retry identity, not an SMTP idempotency key. |
| O-3 | Attempts exhausted                          | The outbox row stays `failed` (existing behaviour). No alert, no operator replay and no cooldown release are introduced. |

The window is consumed only by a **committed** issuance. Because anchor, token and event commit
together, an issuance cannot commit a new cooldown without its durable email intent or commit
its intent without the cooldown.

Preserve the existing broker dispatch policy. Only a definite retryable SMTP
rejection may reopen a previously claimed event within the reset-only attempt
limit in section 10. Broker redelivery alone does not authorize another send.

## 7. Sessions and account state

A reset request — admitted, suppressed or failed — does not end or alter a session, change
the password hash or change the account's status. The writer locks the account row while
checking eligibility and recording the reset intent. No successful-reset or session-writer
behavior is part of this contract.

## 8. Port change (consumed contract)

```rust
pub enum PasswordResetRequestOutcome { Issued, Suppressed }

#[async_trait::async_trait]
pub trait IamOutboxUnitOfWork: Send + Sync {
    async fn record_event(&self, event: Box<dyn DomainEvent + 'static>) -> Result<(), DomainError>;

    async fn issue_password_reset_email(
        &self,
        normalized_email: &str,
        token: &PasswordResetToken,
        event: PasswordResetRequestedEvent,
    ) -> Result<PasswordResetRequestOutcome, DomainError>;
}
```

- `record_event` is unchanged; signup, registration and the other IAM flows keep their behaviour.
- Reference impact verified on the base: one implementor (`IamOutboxUnitOfWorkImpl`); the trait is
  otherwise only stored and passed by `AuthService`, `RegistrationServiceImpl` and
  `PasswordResetUseCaseImpl`. No test fake implements it.
- `PasswordResetUseCaseImpl::new` (no outbox unit of work) has no durable issuance boundary and no
  caller in the repository. It becomes fail-closed: the request is acknowledged, nothing is issued.
  It never falls back to direct publishing, which could not enforce the limit.
- No SeaORM type, pool or dispatcher enters the domain.

## 9. IAM issuance evidence (real HTTP + PostgreSQL)

Target: `services/IAMRusty/tests/password_reset_cooldown.rs`. Every oracle goes through the real
route and reads durable state; none sleeps for a minute. "Event" means a `password_reset_requested`
row in `rustycog_outbox_events`. Observations at the injected publisher establish only publication
attempts, not a real broker acceptance or an SMTP send.

| #  | Oracle                                                                                   | AC      | Expected at base (`acadec83`)  |
|----|------------------------------------------------------------------------------------------|---------|---------------------------------|
| 1  | Eight concurrent eligible requests plus one unknown and one OAuth-only address: all `200`, byte-identical bodies; one event and token, one attempt at the healthy injected publisher | 1, 2 (issuance) | **RED** — eight events          |
| 2  | Four concurrent requests split over two app instances on shared storage: one event, one token | 2       | **RED** — four events           |
| 3  | Router limiter explicitly enabled with a generous budget; six concurrent admitted requests: one event | 2    | **RED** — six events            |
| 4  | Immediate repeat: still one event, one token; after backdating 55 s: suppressed, anchor unchanged; after 65 s: second event and token; next repeat suppressed | 3 | **RED** — two events on the repeat |
| 5  | Outbox insert forced to fail (fixture-owned trigger): generic acknowledgement, no token, no event; retry after removal: one event, one token | 1, 3 | **RED** — one token left behind |
| 6  | Arranged failed outbox row: a new request adds no event or token; once due, the dispatcher attempts the same `event_id` and payload | 3 (issuance) | **RED** — a second event |
| 7  | A signed-in session survives two reset requests: still valid and renewable, sign-in with the same password still succeeds | 1 | guard — passes at base          |
| 8  | Two eligible stored addresses differing only by case share a window; a distinct address for the same user gets its own window | 2    | **RED** — both variants issue   |

The fixture uses loopback and does not prove distinct transport source IPs. It tests issuance
without router admission (oracles 1, 2, 4–8), with generous enabled admission (oracle 3), and
through two independently composed IAM instances sharing the writer (oracle 2). The property
under test is that the writer, not the source or router instance, bounds issuance.

## 10. Delivery boundary and evidence gate

The configured reset route uses the standard `telegraph-events` queue. The pinned RustyCog
SQS publisher adds an `event_id` deduplication ID only for FIFO queue names, and the consumer
deletes a message only **after** the handler succeeds. `TelegraphEventHandler` preserves the
domain event ID in `ProcessEventCommand`; `EmailEventProcessor::process` builds the message
and calls the email service on each invocation. The composition root wires `EmailAdapter`,
whose SMTP call has no durable event-ID claim or provider idempotency key. Telegraph's
notification writer/outbox does not guard this email-only route. These findings are from
[`sqs.rs`](../../rustycog/rustycog-events/src/sqs.rs),
[`consumer.rs`](../../services/Telegraph/infra/src/event/consumer.rs),
[`processors/email.rs`](../../services/Telegraph/infra/src/event/processors/email.rs),
[`communication/email.rs`](../../services/Telegraph/infra/src/communication/email.rs),
and [the default event mapping](../../services/Telegraph/config/default.toml).

**Baseline duplicate-send window:** the same intent can reach Telegraph more than once
after an ambiguous broker publish or a consumer crash before acknowledgement. Delayed
dispatch can also bring two distinct intents close together. FIFO alone cannot control this
boundary.

Under [proposed ADR 0318](../adr/0318-password-reset-delivery-coordination.md),
the reset-specific Telegraph processor requests a durable claim for the original
event ID from IAM before submission. IAM looks up the normalized address and
orders the claim with issuance on the same writer row. No database transaction
stays open during the SMTP call.

- Confirmed acceptance closes the event permanently and starts a 60-second address
  window from the writer's observation after the response. Distinct events that
  arrive while the address is busy or within its window are consumed; they do not
  reschedule or extend the window. Events already issued before the recorded
  window ended do not become fresh simply by arriving late. The writer compares
  the persisted issuance generation with its own delivery boundary.
- A definite temporary rejection can reopen the event for the existing retry path,
  with at most three submission attempts persisted per event. A definite permanent
  rejection is terminal. An explicit SMTP negative response is distinct from a
  missing or unparseable response, disconnect, or timeout.
- Unknown outcomes close the event permanently and start a 120-second address
  pause from the recorded outcome. A fresh user request after the pause may send.
  A request during the pause must leave both the send pause and the IAM
  issuance cooldown unchanged. For example, with an unknown outcome at t=0,
  a request at t=119 s must not prevent an otherwise eligible fresh request
  at t=121 s from issuing. Independent IAM and Telegraph windows alone do
  not satisfy this example.
  If a process dies or cannot record the result, the durable claim reserves the
  address for the 30-second local submission budget plus the 120-second pause.
  Expiry permits a different event; it never retries or takes over the original
  submission. Late finalization cannot clear a newer attempt's claim.
- A relay can still accept the original ambiguous submission very late.
  Consequently, the bounded pause can exceptionally allow two relay acceptances
  less than 60 seconds apart. The application neither resends the ambiguous event
  nor promises exactly-once relay delivery. This exception affects reset emails
  only and never disables an account or a session.

The event table contains identifiers and retry metadata, not recovery links or
content. The recipient table contains normalized addresses and must receive the
same protections as email address data. Retain event IDs through the replay
horizon; no deletion policy is introduced in this slice.

Keep separate verdicts:

1. **IAM issuance red/green:** run §9 against the actual stack down to the writer and at the
   injected publisher seam. A failure to compile, boot or reach the expected assertion is not
   behavioral red.
2. **Healthy SMTP seam:** `password_reset_requested_event_test` drives standard LocalStack
   SQS, Telegraph and real SMTP to MailHog. Exercise nominal acceptance, replay from
   a distinct broker envelope, a delayed intent for the normalized address, and a
   correlated fresh intent after backdating eligibility. Run the tests with the
   coordinator-owned disposable fixture lease.
3. **Affected journey, coordinator gate after IAM green:** use an isolated IAM → real broker →
   Telegraph → SMTP sink with a run-scoped synthetic recipient. Send concurrent eligible
   requests from distinct transport sources verified at ingress (not caller-supplied headers).
   Verify all requests are admitted with the same acknowledgement; `429` does not count as
   cooldown suppression. Require one matching SMTP acceptance, observe the full rolling
   60-second window from that receipt, and fail on a second matching receipt within it.
   After both the IAM and SMTP windows have elapsed, require a second SMTP acceptance from
   a fresh eligible request. Allow bounded drain of in-flight work and distinguish a late
   acceptance of old work from the fresh one. Correlate using the synthetic recipient and
   fixture-only payload identity without recording token values. Record IAM intent IDs,
   broker receipts and SMTP acceptance receipts/timestamps as separate fields. Count distinct
   SMTP acceptances, including multiple receipts for the same event ID. Do not substitute
   polling timestamps for accept timestamps, infer absence from an unavailable sink, or
   print reset tokens, credentials or mail bodies. Missing positive controls or an incomplete
   observation are inconclusive. The native standalone journey exercised this
   gate over HTTPS using its ordinary authority configuration and two real
   loopback peers. It recorded two distinct SMTP confirmations 62.403 seconds
   apart with no additional submission in the first minute. This qualifies
   the exercised healthy path; deployed gateways and relay behavior remain separate.
4. **Transport failure:** distinguish a definite negative reply from a sink that receives
   the message but drops its final response. Verify the ambiguous event stays closed
   after the pause. The coordinated integration test drives real IAM HTTP, outbox,
   LocalStack SQS, the Telegraph consumer, the authenticated IAM authority and a
   loopback SMTP relay. It backdates the durable state to exercise the 119- and
   121-second sides of the boundary: the interim request creates no token or intent,
   the fresh request reaches SMTP, and relay acceptance establishes a new 60-second
   window. This verifies boundary behavior with fixture clocks; it does not
   qualify a deployed ingress or establish a remote relay's late-acceptance bound.

## 11. Other limitations

- **Timing side channel**: an eligible request does more work than an unknown one, as it already
  does at base. The response is identical; equalizing latency is not required by the story.
- **Admission `429` is unchanged**: the router limiter still answers `429` past its budget. It is
  orthogonal to issuance and applies to known and unknown addresses alike.
- **Rollout**: only writers running the new code enforce the cooldown. No backfill from reset
  tokens or old outbox rows is specified; a mixed-version rollout is not qualification evidence.
- **ADR 0301 stays `Accepted / Partial`**: this closes the separate-transaction gap for the reset
  request only. Signup, registration and the other IAM flows still record their outbox event in a
  separate transaction. Whether to update the ADR's reality statement is for the architect.

## 12. Index line proposed for `docs/contracts/README.md` (shared file, not edited here)

```markdown
- [`iam-password-reset-email-cooldown.md`](iam-password-reset-email-cooldown.md)
  — Proposed: durable one-minute IAM issuance limit per normalized address; claim, token and
  outbox event in one writer transaction. Separate Telegraph SMTP delivery evidence
  and residual retry risk for STORY-003.01 (ADR 0301 unchanged).
```
