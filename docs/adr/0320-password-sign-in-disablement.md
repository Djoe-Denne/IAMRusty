# ADR-0320 — Disable password sign-in after consecutive mismatches

- Status: **Proposed**
- Date: 2026-11-29
- Scope: `STORY-003` E6

## Context

Temporary HTTP throttling does not persistently disable a compromised
authentication method. E6 requires disabling password sign-in for the
affected account and restoring it by verified recovery with a replacement
password. Existing sessions and independently usable authentication methods
do not inherit the password lockout.

[NIST SP 800-63B-4 §3.2.2](https://pages.nist.gov/800-63-4/sp800-63b/authenticators/#throttle)
permits at most 100 consecutive failures per account and authenticator and
permits a lower limit. The
[UK NCSC password guidance](https://www.ncsc.gov.uk/collection/passwords/updating-your-approach#tip2-password-collection)
recommends allowing five to ten attempts when lockout is used. AIForAll uses
ten definitive password mismatches. HTTP throttling remains independent.

## Decision

Keep a consecutive failure count and a durable disabled flag on the
authoritative user row. Count an admitted password mismatch once
against the current password hash, across sources and email aliases for the
same account. Resuming an incomplete password signup checks the same
binding and shares that budget. The tenth mismatch disables password sign-in.
Temporarily throttled requests, unknown accounts, missing password bindings,
TOTP failures, and a signed-in password change do not count as mismatches.

Read the password credential from the writer. Verify its hash outside the
transaction, then compare that exact binding under the user-row lock before
recording a mismatch or issuing a session. Refuse disabled password sign-in
with the existing generic credentials error. Successful password session
issuance clears the streak in its existing transaction, including the
second-factor check when applicable. Password-based registration cannot
issue a session while the method is disabled; sessionless registration and
OAuth retain their existing checks.

Password registration continuations carry the account epoch from the
verified credential snapshot. Their signed epoch must match the writer's
under the user-row lock, so a continuation issued before a verified reset
cannot be used after it. Legacy unbound password continuations are valid
only for accounts still at epoch zero; otherwise the holder must obtain a
new continuation through the current password. OAuth continuations do not
use this password-specific check.

Verified link recovery alone clears a disabled flag while atomically
replacing the password and applying the existing epoch advance and session
revocation. It does not issue a new session. A signed-in password change
may clear a below-limit streak for the replaced credential but cannot clear
a disablement. No timer or change to the temporary rate limit clears it.

## Deployment and verification

Apply the additive migration before serving the new code. Existing accounts
start enabled with a zero count; there is no trusted failure history to
backfill. Old password-serving binaries do not enforce the flag and must
not serve password login traffic once enforcement is in use.

Verify the threshold, sessionless recovery and subsequent explicit sign-in
through the real IAM HTTP/PostgreSQL integration path. Check concurrent and
stale password proofs at the writer boundary, and verify that only a fresh
password registration continuation can complete registration after recovery.
These tests do not require a Kind deployment, load generation, or an
external email provider.
