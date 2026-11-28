# ADR 0318: Coordinate password reset issuance and delivery on the IAM writer

- Status: Proposed
- Date: 2026-11-28
- Related: [ADR 0104](0104-outbound-overrides-composition-root.md),
  [password reset cooldown contract](../contracts/iam-password-reset-email-cooldown.md)

## Context

IAM and Telegraph use separate PostgreSQL databases. If Telegraph drops a reset
intent issued during an SMTP recovery pause, IAM can still have committed its
one-minute issuance cooldown. A request at second 119 could therefore delay
another at second 121, despite the approved fixed 120-second recovery window.

## Proposed decision

IAM's writer owns the normalized-recipient issuance anchor, delivery window,
and event attempts. Issuance and delivery claims serialize on the same recipient
row. Issuance during a delivery window leaves the token table, outbox, and
issuance anchor unchanged. IAM records the event ID, recipient and writer-clock
issuance generation with its existing atomic issuance transaction.

Telegraph retains SMTP submission. It requests a durable grant with an event
UUID and a new attempt UUID and reports the observed result using those same
identifiers. Only IAM looks up the recipient and issuance generation. The
standalone transport uses an authenticated internal IAM API; the monolith
supplies the same capability in process as described in ADR 0104.

- `POST /iam/internal/password-reset-delivery/claim` takes `event_id` and
  `attempt_id`, and returns `{"granted":true}` or `{"granted":false}`.
- `POST /iam/internal/password-reset-delivery/complete` takes those identifiers
  and `outcome` (`accepted`, `unknown`, `retryable_rejection`, or
  `permanent_rejection`) and returns `{"retry":true}` or `{"retry":false}`.
- Missing or incorrect dedicated credentials are forbidden. If the writer is
  unavailable, the endpoint returns a temporary failure. Telegraph cannot send
  without a positive grant for the current attempt.

## Standalone configuration

Set IAM's `reset_delivery_token_file` and Telegraph's
`[reset_delivery].token_file` to files holding the same dedicated capability.
Mount at least 32 visible ASCII bytes via the runtime's secret mechanism.
Do not reuse a general IAM internal token or the session checkpoint token.
The standalone development Compose stack provisions a random value in a
dedicated volume, mounted read-only by IAM and Telegraph. Their IAM RPC
uses the existing IAM HTTPS listener and platform CA.

Set `[reset_delivery].base_url` to the verified IAM origin with its `/iam`
prefix. Set `ca_file` for a private trust root and `client_identity_file` for
a combined certificate and private-key PEM when the server requires mTLS.
The client requires HTTPS, does not follow redirects, and does not use
proxy environment variables.
Absent standalone coordination configuration leaves reset sending
unavailable; other mail continues through its existing path. Keep the two
RPCs outside the public ingress route inventory.

## Recovery and replay

The first recorded completion anchors 60 seconds after acceptance or 120
seconds after uncertainty. It consumes the attempt; a duplicate cannot extend
the window. A completion for an expired or superseded reservation cannot
reopen its event or move an address window. A durable submission reservation
covers up to 30 seconds of local SMTP work plus the 120-second recovery
period if the worker dies or the completion cannot be recorded. Only a distinct
event issued after that reservation is eligible after it expires. No transaction
spans SMTP or a remote call. Only a definite temporary rejection makes the same event retryable,
subject to the three-attempt limit. The existing late-acceptance exception
still applies.

## Alternatives

- Independent windows, an asynchronous pause notification, or a remote
  eligibility lookup leave a race between reading the window and committing
  issuance.
- A shared database connection would give Telegraph access to IAM storage and
  make Telegraph depend on IAM's schema and database permissions.
- Sending mail from IAM would move the SMTP integration out of Telegraph.

## Rollout boundary

Apply IAM migrations before coordinated processing. Drain or fence old reset
issuers and consumers before activating the new path; mixed versions do not
provide the guarantee. Preserve existing issuance anchors and terminal delivery
state when migrating any deployment that already ran a send gate. Rollback
after activation must suspend reset submissions rather than bypass coordination.
An older queued event with no IAM registration cannot receive a grant.
Previously issued recovery tokens retain their original validity.
