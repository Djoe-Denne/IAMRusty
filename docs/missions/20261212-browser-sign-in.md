# Browser sign-in and continuity: delivery evidence

Source baseline: `97d6fb5493fad5af6a3f6540b91b74cd7ba2e43b`. This tree
matches the tested merge preview of [PR #125](https://github.com/Djoe-Denne/IAMRusty/pull/125).
The [December 10 report](20261210-account-stories-delivery.md) is a dated
record of the live Chrome journeys. The later
[IAM tests](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48966739764/job/150609054984)
and [hosted gateway campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48968181490)
supply the missing backend observations. The hosted provider is a simulator.

## STORY-001: email signup

**Backend k6 E2E: not needed for reconciliation.** No signup or public-read
behavior changes. The five examples already had recorded evidence:

- **E1:** live Chrome rendered an independently published, active public
  project on entry and reload without signing in. The private control
  returned `403` and the generic unavailable page. Only the Taskboard
  catalogue metadata was synthetic. The [project tests](../../web/e2e-login/public-project.spec.ts)
  also exercise keyboard access, narrow layout and invalid paths.
- **E2–E3:** [PR #97](https://github.com/Djoe-Denne/IAMRusty/pull/97)
  covers username completion, verification mail and the distinction between
  incomplete and unconfirmed signup. The [pending sign-in tests](../../web/e2e-login/pending-email-sign-in.spec.ts)
  check when the resend action is offered.
- **E4–E5:** the [delivery record](../../obsidian/AI%20FOR%20ALL/projects/aiforall/product-evidence/web-signup-account-delivery.md)
  records confirmation from a real test email and separate password sign-in.
  The [verification fixture](../../web/e2e-login/email-verification.spec.ts)
  checks the expired-link explanation and anonymous resend action.

## STORY-002 and STORY-002.01: password sign-in

**Backend k6 E2E: covered** by `auth-browser-password-binding`,
`auth-browser-totp`, `auth-browser-logout` and `auth-browser-recovery-cutoff`.

- **E1–E2 / W1:** the live origin was Service status. Returning from there
  and opening sign-in directly led to that page and to home respectively,
  with the expected protected identity. The canonical project return uses
  the focused Web and IAM checks, not a second live origin claim.
- **E3 / W2:** the unknown-address and wrong-password responses and visible
  feedback matched, without a session. The [native B03/B04 cases](../../services/IAMRusty/tests/browser_session.rs)
  and [hosted factor case](../../ops/tests/k6/scenarios/auth/browser-totp.js)
  check the pending and completed factor states. A pending sign-in is not
  an authenticated account.
- **W3:** the [hosted binding case](../../ops/tests/k6/scenarios/auth/browser-password-binding.js)
  reads the right account and independently checks the missing-binding
  refusals. Expiration and revocation are covered below. [Web tests](../../web/e2e-login/sign-in.spec.ts)
  check focus, keyboard and reflow independently of IAM.

## STORY-010: continuing or ending a session

**Backend k6 E2E: covered** by the same binding, logout and recovery cases.
The [browser contract](../contracts/iam-browser-session.md) uses activity
renewal, not a second access-token lifetime.

- **E1, E3:** the recorded live browser stayed on the page, renewed and
  read the same account beyond the original idle deadline. A same-profile
  process restart restored a still-valid session. A separately inactive
  profile required sign-in after the deadline.
- **E2:** the [four-service logout case](../../ops/tests/k6/scenarios/auth/browser-logout.js)
  refuses further account use and renewal while a separate session survives.
  [Recovery](20261212-story-003-recovery.md) fences all earlier sessions.
  The [Web fixture](../../web/e2e-login/browser-binding.spec.ts) also observes
  that failed renewal removes the signed-in state and offers normal sign-in.
- **E4:** the hosted password-binding case refused both read and renewal
  without the matching browser key and retained successful owner controls.
  This is protocol evidence, not a claim that Chrome profile files were
  transferred between machines.

For **W3 and E2**, let `D = min(absolute expiry, idle expiry)` in the current
session state. The [worker](../../workers/ext-authz/src/replica_proof.rs)
requires both strict inequalities `now < absolute expiry` and `now < idle expiry`
for account use. The [writer](../../services/IAMRusty/infra/src/repository/browser_session.rs)
checks the same deadlines before renewal and caps the new idle deadline at
absolute expiry. Thus `now >= D` excludes both operations on that state,
including equality. A prior successful renewal can move the idle deadline;
reading alone cannot. The [PostgreSQL idle test](../../services/IAMRusty/tests/support/browser_account_idle.rs)
observes both transitions and the live inactive profile exercises the deployed
refusal. This argument concerns the server's deadline check, not client time
or a network latency guarantee.

## STORY-005: adding GitHub as a sign-in method

**Backend k6 E2E: required for E7** in `auth-provider-link-email`.
The [earlier evidence](../../obsidian/AI%20FOR%20ALL/projects/aiforall/product-evidence/web-signup-account-delivery.md)
covers E1–E6 and E8, including cancellation, conflicts and address ownership.
The December 10 owner observation confirms a real GitHub link and later
sign-in to the same account. It did not cover the retry after stale sign-in.

Let `a` be the original authentication time, `t` the decision time and `L`
the configured Link window, at most 600 seconds. The
[recency rule](../../services/IAMRusty/domain/src/port/browser_link.rs)
requires `0 ≤ t − a < L`. Renewal extends the idle deadline without replacing
`a`. Therefore, once `t ≥ a + L`, any number of ordinary renewals cannot make
the authentication recent again. The exact boundary is tested at 599,999
and 600,000 ms. The [native confirmation test](../../services/IAMRusty/tests/support/browser_link_http.rs)
checks that stale confirmation after a successful renewal invalidates the
attempt without changing the account, methods or session.

The [deployed case](../../ops/tests/k6/scenarios/auth/provider-link-email.js)
uses a 30-second limit only in its disposable chart. It verifies successful
renewal, refused Link, unchanged account and fresh password sign-in for
the same owner, followed by preview and explicit confirmation. No provider
exchange is allowed for the stale attempt. Three completed links must still
produce exactly three exchanges, with a fourth closed session for the stale
attempt. The [Chromium settings test](../../web/e2e-login/browser-binding.spec.ts)
uses controlled responses to exercise the in-page retry, required second
factor and return to settings without linking automatically.

## STORY-007 and STORY-007.03: signing in with a linked identity

**Backend k6 E2E: required for E1, E4, G1 and G3** in `auth-oauth-browser`.
GitHub is the provider covered by this delivery.

- **E1–E2 / G1:** [native B05](../../services/IAMRusty/tests/support/browser_github_session.rs)
  varies the address independently of the linked provider identity. An
  absent or changed address resolves to the same owner. An unlinked identity
  does not sign in by matching an email. The database assertions cover
  account, address and method counts. The hosted case checks identity again
  on the protected account route.
- **E3 / G1:** native B06 covers cancellation without an exchange or session.
  The connector failure test checks that failed exchanges make no business
  writes. The Web test requires a retryable error with no protected read.
- **E4 / G3:** [the Chromium protocol case](../../ops/tests/k6/scenarios/auth/oauth-browser.js)
  signs in twice after registration, checks `/status` and the direct-entry
  home destination, reads the same account and signs out after each. The
  parent checks one account, three closed sessions and three complete
  provider exchanges. The Web tests verify actual navigation, including a
  return to `/status` only after a required local factor.
- **E5 / G2 — conditional, not applicable to GitHub OAuth v1.** The
  [current contract](../contracts/iam-browser-session.md#6-github-e5-and-alternate-issuers)
  accepts no evidence from this provider as proof of sufficient MFA on the
  current sign-in. Thus the antecedent of E5 is false for every supported
  GitHub response. The absence of a local prompt when local TOTP is off is
  **not** a successful provider-MFA test. A future provider with accepted
  fresh evidence needs an explicit policy and a positive E5 case.
- **E6 / G2:** the native B07 test uses real IAM and PostgreSQL with a
  controlled connector. It observes a pending factor, no authenticated
  session or protected read, then successful completion for the original
  owner. The hosted no-local-factor journey and the rendered factor prompt
  exercise the other boundaries. No new interactive GitHub consent or
  GitHub MFA claim is inferred from simulated responses.

## Verification

The [first hosted attempt](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48972345564)
stopped between Chromium version validation and signup start. It did not
reach Link. The revised case separately checks the exact login shell's
HTTP status before using the browser API. This distinguishes the steps;
the original cause was not identified.

[CI 48973766714](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48973766714)
passed at head `edb6ca42`, including the corrected four-session database
fixture and [56 Web browser cases](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48973766714/job/150630461355).
The [deployed campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48975364967)
passed **193/193 named checks in 11 scenarios** on merge preview
`121e6b2036cf78ee34a6d8f4dd22c9bd478c79a5`. This includes the 59 Link
checks over 81 requests, 37 Chromium OAuth checks, 19 password-binding
checks, 24 TOTP checks, 20 logout checks and 12 recovery checks. The
[receipt](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48975364967/artifacts/16617169607)
matched SHA-256 `9c3c43f3c6702fd883c6f799c01391ba4191b4f8e2d774aae4cbc0c5fcbf9c19`
and the exact catalogue. All parent correlations, renderer sandbox,
restoration and cleanup passed with zero owned resources running.

Run `npm run test:login` in `web/` for the Web fixtures. From the repository
root, run `node --test ops/tests/k6/tests/browser-link.test.mjs ops/tests/k6/tests/browser-oauth.test.mjs`
for the offline scenario controls. The [hosted PR procedure](../../ops/tests/k6/ci/README.md#run-the-complete-campaign-on-a-pr)
checks the exact merge revision. Use the PR's verified receipt for the
deployed result, including the parent correlations, restoration and cleanup.
