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
