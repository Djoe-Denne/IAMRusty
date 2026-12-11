# Platform-user authentication retirement

This contract applies to IAM, direct and nested resource routers, and Envoy
Check. It implements the product boundary in
[ADR-0418](../adr/0418-retire-platform-user-bearer-authentication.md).

- IAM does not register the obsolete JSON user signup, sign-in, registration
  completion, OAuth start, link or relink, or token refresh routes. The shared
  provider callbacks require a valid browser-bound transaction and never fall
  through to a non-browser operation.
- The internal bearer-liveness lookup and its reserved fallback are removed.
  The replication checkpoint and reserved browser-session lookup remain
  separate capabilities. The reserved lookup accepts a browser-session digest
  from a verified workload connection and is kept off public ingress.
- An otherwise valid platform-user bearer credential cannot produce a
  principal or obtain access on a direct, nested or gateway resource route. It
  cannot become an anonymous read on an optional-auth route. Omitting credentials
  still works on routes that support guests.
- Browser cookies and key proofs grant access only through the supported
  browser admission flow. Omitting the browser setup does not enable another
  platform-user credential. Preserve current issuer-qualified identities and
  dedicated workload capabilities, without expanding their authorization.
- Recovery confirmation stays sessionless. Earlier browser sessions cannot
  renew after commit and cannot obtain new protected access at or after
  commit plus five seconds. Without a fresh admission decision the service
  temporarily refuses.

## Required evidence

Use the current profile throughout the hosted campaign. Assert issuance and
admission refusals with independent positive controls for browser login and
preserved credential types. Use the existing TLS/SAN good/bad/restored witness
on the live IAM health route, with the independent Envoy verification counters.
Use one signed-in browser session through the same HTTPS gateway to read the
IAM account, create an organization in Hive, list the account's notifications
in Telegraph, and create a private project in Manifesto. After logout, the
gateway refuses all four routes even with unused, still-fresh proofs issued
before logout. A separate session for the same account survives. The hosted
campaign owns the temporary organization and project and tears down their
disposable environment.

Qualify E3 with two independent browser sessions, a witnessed stale subscriber,
unused proofs of adequate freshness, and no upstream call when admission refuses.
Verification brackets the reset commit between sending confirmation and
receiving its successful response. A refusal received within five seconds of
the send bounds the start of denial; a separate request started at least five
seconds after the response tests the post-commit boundary. Observe the writer
epoch, blocked subscriber apply worker, upstream request counters, temporary
writer unavailability and subscriber catch-up independently.

The native PostgreSQL writer race verifies that concurrent browser renewal and
recovery serialize, that an old session cannot renew after the reset commits,
and that a newly authenticated session can access the account. The hosted
campaign verifies the five-second bound with replication stalled. Earlier
platform access JWT measurements remain historical evidence.

## Replaced fixture coverage

- **Signup and profile.** `browser_session` and `auth_complete_registration`
  cover address ownership, retry, draft isolation, username conflict and
  completion without a session. `user` and `profile_email_verification`
  retain partial writes, validation, account isolation and verified address
  updates through admitted browser accounts.
- **OAuth.** `browser_session` exercises signed GitHub start, independent
  transactions, mismatched provider and intent, PKCE, expiry, concurrent
  callback replay, failed connector calls, HMAC refusal, and rollback on
  writer failure. It also checks lookup by the linked provider identity even
  when the provider address is absent or belongs to another account. The
  PostgreSQL transaction tests retain lock, nonce-erasure and rollback
  assertions below the HTTP layer. The connector keeps its own protocol tests.
- **LINK.** The browser LINK writer and HTTP cases retain same-owner and
  cross-owner refusals, email conflict, recent-authentication checks and
  atomic persistence. The hosted browser LINK scenario checks verified,
  false-attestation and absent-attestation addresses. Public GitLab login and
  relink, and token replacement through relink, are retired behaviors.
- **Recovery.** `auth_password_reset` retains proof replay, durable password
  disablement and draft invalidation. The logical PostgreSQL rollback case
  makes recovery-proof deletion fail after the writer advances the account
  epoch, then observes the rollback independently on the subscriber.
  `browser_recovery_race` covers the old-session boundary against real browser
  renewal. Refresh-row rotation, purge, and insertion assertions came from the
  retired session protocol and do not describe cookie-session renewal.
