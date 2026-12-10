# Account stories delivery wave

The wave started from `e576624a1adf9adf96ee860951c46258f5bc8483`, after checking
the deliveries since the handoff snapshot `b8f2dc06b24e6dd54a142142e767e112b6d781aa`.
The Backlog examples remain the acceptance contract.

## What changed

- **STORY-001 E1:** The Web shell serves the canonical project URL through
  the exact GET/HEAD edge rule. The page reads the existing Manifesto project
  endpoint anonymously. It renders the title and description of an eligible
  project, or a generic unavailable state. This change uses the existing
  Manifesto authorization and public/active rule.
- **STORY-002 E1 and STORY-007 E4:** The canonical project URL can be stored
  as the return destination at password sign-in or GitHub START. IAM validates
  it before storing it, the writer constrains the stored pathname, and the Web
  accepts the returned pathname after verifying the bound account. Returning
  to the project still performs the ordinary project read.
- **STORY-005 E7:** The owner approved a ten-minute maximum for established
  authentication, including any required factor. Enabled deployments reject
  values above 600 seconds. A timestamp at the configured limit is stale.
  Link admission still checks current evidence at start and confirmation;
  renewal does not reset that evidence.
- **STORY-002 W3 and STORY-010 E4:** The registered `auth-browser-password-binding`
  scenario distinguishes a bound HTTPS account read and renewal from the
  same run-owned cookie without the original key. It also checks the generic
  invalid-credentials response with separate no-session assertions.

## Evidence and limits

The Windows-native IAM configuration, application, and domain unit lanes
passed 35, 37, and 92 tests respectively. The `it-native.ps1 -Suite iam
-TestBinary browser_session` lane passed 26 tests with TLS and real Postgres.
The linked GitHub cases in that lane use an outbound connector fixture.
The native project-return checks exercise the persisted pathname with
password sign-in and linked-GitHub completion. They do not use the deployed
Web edge. The native session cases also cover an explicitly aged idle deadline,
confirmed logout with an independent live-session control, and browser
revocation after recovery. They do not imply real-browser process restart.

The `auth_password_reset` integration lane passed 35 tests with one existing
ignored case. Its staged Link writer check observed a prepared attempt
becoming stale, successful ordinary session renewal, refusal of confirmation,
and invalidation of the attempt without changing the account or its methods.
The Web login and project Chromium fixture suite passed 53 tests, including
keyboard access and reflow at 320 CSS pixels. The two targeted Web unit files
passed 51 tests. The hosted runner's Python checks and k6 catalogue inspection
also passed offline; they do not prove execution through the deployed gateway.

- **001:** [PR #97](https://github.com/Djoe-Denne/IAMRusty/pull/97) and its
  [delivery record](../../obsidian/AI%20FOR%20ALL/projects/aiforall/product-evidence/web-signup-account-delivery.md)
  support E2–E5. The E1 browser fixture failed on the missing project heading
  on the baseline and passed after the change; the static server test also
  changed from `404` to `200`. The browser fixtures use synthetic project data.
  The local full lab then served a normally published active project through
  the real HTTPS edge. A fresh Chrome profile rendered its title and
  description without a credential header, on direct entry and reload. An
  existing private project returned `403` and rendered the generic
  unavailable state. The repository catalog fixture supplied only Taskboard
  metadata for setup; the owner API, publication, ACL sync and reads were real.
- **002:** [PR #104](https://github.com/Djoe-Denne/IAMRusty/pull/104) records
  the previous direct sign-in and protected account read. Web and IAM unit
  tests caught the fallback from the project path to `/` on the baseline and
  passed after the return allowlist was updated. In live Chrome, password
  sign-in returned to Service status or to the home page in direct entry and
  verified the expected account. Both wrong-password and unknown-address
  cases returned the same refusal and no session. The shared protected read
  still needs deployed denial evidence for missing binding, expiration and
  applicable revocation. Renewable access and an ended session are different
  cases in the approved W3 example.
- **005:** E1–E6 and E8 retain the evidence in the #97 delivery record. The
  native configuration test reproduced the 601-second acceptance on the
  baseline; the corrected IAM configuration suite passed 35 tests. The
  staged Link browser journey refused an attempt after ten minutes with `409`,
  despite a preceding successful session renewal. The owner reported passing
  the nominal Link-and-login journey, including explicit confirmation.
  Confirmation specifically after a stale attempt remains open.
- **007:** [PR #70](https://github.com/Djoe-Denne/IAMRusty/pull/70) and
  [PR #104](https://github.com/Djoe-Denne/IAMRusty/pull/104) support the linked
  identity and fallback-factor contract with scoped provider fixtures. The
  [historical run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48125431228/job/147690317079)
  skipped the OAuth browser E2E job. The owner subsequently reported passing
  actual GitHub sign-in on the local HTTPS candidate after linking, with
  return to Service status and the same account. Optional direct entry and
  factor variants were not confirmed by that report. GitHub OAuth supplies
  no accepted evidence of sufficient MFA on the current sign-in, so E5 is
  conditional; the oodhive factor remains required when enabled. The local
  lab initially lacked its TOTP key mount; after enabling the existing
  deployment option, Chrome opened and cancelled enrollment for a confirmed
  password account. This is separate from GitHub-plus-TOTP sign-in.
- **010:** The browser uses a persistent opaque cookie with a stored proof key.
  Current Web renewal extends the idle deadline before expiry on trusted
  user activity, with no independent browser access-token deadline. The owner
  accepted this transparent activity-driven renewal as the browser behavior
  for E1. Live Chrome received renewal `204`, kept the original page with zero
  main-frame navigations, and read the same protected account after the old
  30-minute idle deadline. Live same-profile process restart restored a valid
  session; a separately inactive profile required sign-in after the deadline.
  A confirmed password recovery also denied the old browser's account
  challenge. The deployed [password-binding case](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48556824134)
  passed all 14 named checks across 24 requests, including copied-cookie and
  unrelated-signer controls. This was HTTP evidence; the encompassing run
  failed before the existing logout case and did not verify cleanup.

The first hosted Web smoke and the corresponding local candidate both
identified an Envoy startup failure: the combined static route expression
compiled to 178 RE2 instructions against the existing limit of 100. The
project pathname now has its own regex route with the same GET/HEAD and
credential-stripping rules. No regex size limit was raised.

STORY-003 is outside this wave. Any observation of password recovery here
applies only to the supported browser-session outcome in STORY-010 E2.
