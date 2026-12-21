# Enterprise access and custody delivery

Baseline: `17a686b8f0bf778bbad2ea08c54c3ed41d2e8b33`. STORY-023 covers
enterprise sign-in, directory access and organization encryption. The
[final qualification](#samba-ad-and-managed-browser-evidence) uses Samba
AD and a managed browser on Ubuntu. The earlier records below document
what each preceding revision established.

## Sign-in

- **024 E1–3:** organization administrators test a directory, SAML or OIDC
  registration through a separate IAM test intent. Failed tests preserve the
  working revision. The gateway exposes activation, suspension and selection.
- **025 E1–3:** use independent Samba AD and OpenLDAP authorities to check
  stable identity, explicit linking, refusal and local factors. See the
  [provider boundary](work-connect.md#active-directory).
- **026 and 027 E1–3:** WorkConnect validates correlated signed SAML
  responses and persistent NameID. OAuthConnect validates OIDC discovery,
  PKCE, nonce, issuer, audience and subject. The IAM organization test
  uses ADR 0413's exact v2 DTOs and request authentication. Both peers bind the connector key
  to the canonical slug, exact issuer and client ID before dispatch
  (HKDF-SHA-512, salt `oodhive/idp-connect/work-oidc/v1`, each field prefixed
  by its eight-byte big-endian byte length, 32 output bytes). The dedicated
  `test-callback` identifies the work profile in OAuthConnect. IAM selects
  it from the validated work registration. Mismatched configurations fail
  request authentication with no second key. An OAuth-only completion cannot satisfy a
  work registration. Do not copy upstream tokens, attributes, authority
  evidence or assertions to the browser. Provider and subject remain the
  lookup key under the immutable authority registration. A different slug,
  protocol, namespace, issuer or client requires separate authority history.
- **028 E1–3:** use provider-managed integrated sign-in in the
  ordinary authorization-code flow. No workstation identity header or local
  device claim is an authenticator. Require a managed browser and provider
  for acceptance, plus an interactive control.

The [native integration tests](../../services/WorkConnect/tests/ad_contract.rs)
use a deterministic LDAPS peer. The isolated k6 shard `enterprise-ad` runs a
[Samba controller](../../ops/tests/k6/ci/samba_dc.py) with separate sign-in
and export credentials, a real Web bundle, IAM, OAuthConnect, WorkConnect
and Hive. A raw TCP forward preserves end-to-end TLS to Samba. Only
[targeted faults](../../ops/tests/k6/ci/samba_faults.py) return scripted
LDAP responses: an absent user SID, a different user SID, a changed GUID
and a disconnect during the second import. Successful logins and both
complete publications must have corresponding controller audit events.

The AD browser uses a non-forwardable Kerberos ticket. The provider verifies
the HTTP service ticket before forwarding an identity to a loopback Dex
connector. The test removes the ticket, requires an unanswered challenge
and exercises separate password login with local MFA. The OpenLDAP shard
keeps interactive consent enabled. The [qualification procedure](../guides/enterprise-setup.md#qualify-samba-ad-and-integrated-sign-in)
defines the evidence limits.

The [Playwright work-session journeys](../../web/e2e-login/work-session.spec.ts)
simulate an automatic or interactive provider return, local MFA, first-use
guidance, cancellation and an unanswered challenge followed by password sign-in. The loopback Twin
checks the operation proof and one-use return before admitting a synthetic
account. Keep these results distinct from a managed Windows device run.

**Backend k6 E2E: required** for 024–028 E1–3. Exercise the registered gateway,
real Web application, IAM, OAuthConnect, bridge where applicable, independent
providers, organization selection, first use, cancellation, local factors,
and protected actions. Keep the standalone bridge pilot separate.

## Provisioning and access

- **029 E1–4:** [conditional SCIM writes](scim.md) and read-only
  [snapshots](controlled-directory-provisioning.md) use the same WorkConnect
  journal. Interruption preserves the prior complete population. The
  AD case checks read-only, sealed generations from Samba AD alongside
  the independent OpenLDAP and SCIM controls.
  See [ADR 0420](../adr/0420-enterprise-provisioning-authority.md).
- **030 E1–3 and 031 E1–4:** current decisions honor overlapping rules and
  independent manual grants. A confirmed withdrawal blocks both sources of
  access. Recovery requires a fresh observation, a matching live IAM link
  and explicit approval. The owner accepted the directory administration
  screens on 2026-12-20.

**Backend k6 E2E: required** for all examples of 029–031. Observe actual
authorization after directory and SCIM changes, including pre-existing
sessions, delayed delivery and unrelated organization controls.

### Delivery evidence since the baseline

[PR #153](https://github.com/Djoe-Denne/IAMRusty/pull/153) merged with the
same tree as `683df573`. Its [hosted sign-in run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50594649028)
accepted 16 cases and 392 checks. Cancellation and unavailable navigation
left no authenticated session. The writer observed two unapproved SAML
attempts before expiry, then no retained payloads. Microsoft AD DS and
managed Windows SSO remain unqualified by these protocol fixtures.

The [directory campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50595470325)
on `4efd136c` accepted 470 checks, including an interrupted sealed import,
unchanged access during that interruption and an effective withdrawal
after a complete subsequent read. The writer confirmed 15 SCIM changes,
two sealed publications, three withdrawals and one recovery. Both cleanup
checks and certificate restoration passed. The separate final revision
check failed when the base advanced to `4188f1ff`. Requalification on the
updated merge is required.

The [next hosted campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50599380728)
on `c8708cc0` passed both the functional campaign and the final revision
check (16 cases, 470 checks, 457 requests). Both provider campaigns used
the exact same LDAP and SCIM effects. An additional native Hive test
observed an effective withdrawal, required HTTP 503 with no reported
outcome when the authority was unavailable, then observed a fresh effective
withdrawal when service returned. The [master push](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50597131122)
also independently verified the merged federation tree.

The [directory review campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50624526116)
on merge `45526734` passed 16 cases, 478 checks and 459 HTTP requests.
It covered a rejected intermediate SCIM rename, unchanged ETag, mapped-only
discovery, overlapping support, withdrawal of project counts and continuation,
and recovery. The three shard receipts agree on the five producer artifacts.

The [LDAP correction](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50626705694)
passed Clippy, coverage, SonarCloud and the final CI gate on `46fc2d15`.
The [branch workflow](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50627584517)
tested merge `848a539b` against `d0e75b46`. All 478 checks and 459 requests
passed, including the unified report, SAN restoration, independent cleanup
and final revision verification.

## Organization keys

The [custody campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50603934317)
on `29a152f0` passed 17 scenarios and 524 checks, including 52 organization
checks. See the [custody contract](organization-custody.md) for the provider,
writer and recovery boundaries. These results belong to that revision.

The [review campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50629433370)
on merge `3c863265` passed 17 scenarios, 551 checks and 598 HTTP requests.
All 71 custody checks passed, including interrupted confirmation and
partial key loss. Its producer ran the PostgreSQL and OpenBao integration
tests successfully. Two separate Manifesto lexical checks failed on a
comment. The wording was corrected and all 25 local absence checks passed.

- **032:** the creation API records one immutable choice and requires a
  successful key test before use. Manifesto stores only references for
  private organization project text. [Project materials](private-project-materials.md)
  add immutable messages, attachment chunks, drafts, search and local extractive
  summaries. The custody shard separately checks the encrypted PostgreSQL
  copy. Treat historical runs before this addition as project-text evidence only.
- **033:** the isolated provider exercises organization-scoped references,
  refusal and preservation of the active binding. A failed alternative
  selection cannot displace the current key.
- **034:** the writer distinguishes preparation from committed versions,
  rewraps recoverable dependencies in batches of four and retains explicit
  loss. A concurrent update published only the winning revision. The
  dedicated-key exercise recovered surviving dependencies and refused a
  complete restore when one copy was lost.
- **035:** current checks gate protected reads, writes, search, deferred
  verification and isolated restoration. STORY-035.01 E2 covers immediate
  withdrawal, recovery, isolation, redacted audit and provider request
  counts. The project processing check requires a fresh protected use when
  executing an earlier request. A third-party inference service and production
  queue remain outside the verified boundary.

**Backend k6 E2E: required** on the updated candidate with an isolated provider.

## Visual acceptance and deployed evidence

On 2026-12-20 the owner accepted both Chromium galleries: eight directory
states and twenty organization protection states. The three appearances at
360 and 1280 pixels used synthetic accounts, directories and provider
responses. The review included incomplete imports, rule confirmation,
recovery, organization creation, partial key loss and continued rotation
of recoverable data.

The [provider campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50633740565)
tested merge `c36ea9a9` with all 551 checks passing, including 71 custody
checks. The [combined campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50640209605)
tested merge `8bbbcea2` with 557 checks passing. Both verified SAN
restoration, independent cleanup and the final revision. The remaining
Microsoft and independent data-service questions were open at that revision.

### Deployed project materials and provider controls

The [first six-shard campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50698191666)
qualified merge `35611763` (head `cc03367c`, base `15b088b7`) using the five
artifacts from [CI attempt 1](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50696293396).
All 18 scenarios, 662 checks and 714 k6 HTTP requests passed. The six campaign
identities were distinct. The browser sandbox receipts, SAN restoration,
packaging cleanup, campaign cleanup and final PR revision check passed.
The Web job separately recorded 122 unique Playwright passes in four shards
with a simulated backend.

- `auth-work-ad-contract` passed 68 checks. IAM retained one AD fixture link
  and one automatic Dex link for the same employee, no provider credentials
  and no additional account. The separate directory writer recorded two
  sealed publications and one withdrawal after resumption. The independent
  `auth-work-ldap` case passed 217 checks. The AD and automatic OIDC
  evidence at that revision used scripted upstream identities.
- `auth-organization-custody` passed 108 checks. The enterprise writer held
  11 records for eight material purposes, 11 distinct wrapped keys and ten
  material copies in the application backup. The second editor could read
  the shared message and attachment. The draft, deferred job and answer
  remained exclusive to the author. A real provider refusal blocked new
  operations within an open session. Authorized processing resumed after
  explicit restoration. Both command log witnesses and the isolated physical
  restore passed. This run predates the additional editor checks for the two
  platform modes.

The [three-mode campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50702147225)
passed all 682 checks and 755 HTTP requests across the same 18 scenarios
on `3dfa82b5` (head `03edda08`, base `15b088b7`). The five application
builds passed in [producer attempt 1](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50700271533).
That CI run separately failed during Chromium installation on Web shard 4,
before the shard could execute. The earlier Web result applies to the
unchanged Web source. The CI gate requires its own green result.

The expanded custody case passed 128 checks. During enterprise refusal,
both platform organizations stored and retrieved drafts and messages with
attachments, searched protected indexes and generated local summaries. Hive
verified two independent platform inventories and nine material copies in
the shared snapshot. The application log checks covered individual queries
and questions. The physical restore and all cleanup checks passed.
The directory case recorded three successful connection tests, zero active
sessions for both actors, a post-bind rename check and one interrupted
export followed by an authoritative restart. The two Microsoft environments
remain unverified.

On 2026-12-21 the owner approved the revised organization creation
confirmation for Carnet commun, Forge ouverte and Agora at 360 and 1280
pixels. The six Chromium views used synthetic accounts and a simulated key
provider. The confirmation explains that search and local summarization
use the text of one authorized message.

[CI 50706759747](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50706759747)
and [k6 50708453388](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50708453388)
passed on `794a9a87` (head `4c1b69bb`, base `15b088b7`). The four Playwright
shards passed 122 distinct journeys. The six Kind shards passed 682 checks
and 755 requests across 18 scenarios, including all 128 checks in the
custody case. The five producer artifacts matched by ID and digest. SAN
restoration, all twelve cleanup receipts and the final revision check passed.

This closed the acceptance work for STORY-032, STORY-032.03 and STORY-035.
The owner merged [PR #162](https://github.com/Djoe-Denne/IAMRusty/pull/162)
as `91d9397c`. On 2026-12-21 the owner selected Samba AD and a managed
browser for STORY-025, STORY-028 and STORY-029. This replaces the earlier
Microsoft lab prerequisite. Microsoft AD DS, Windows, Edge and Entra
remain unverified. See [ADR 0424](../adr/0424-samba-ad-qualification.md).

### Samba AD and managed browser evidence

[PR #163](https://github.com/Djoe-Denne/IAMRusty/pull/163) tested head
`7fa2b2d1` on base `91d9397c` as merge `9a8a267b`. The merge and the
head share tree `70b26f30`. [CI attempt 1](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50779329933)
passed, including Clippy, WorkConnect tests and Sonar (99% new coverage,
0% duplication). The four Playwright shards recorded 31, 31, 31 and 30
distinct passes with no skips or retries. Six work-session journeys used
the contract Twin to check automatic and interactive returns, a required
local factor, first-use linking, a declined sign-in and password fallback
after an unanswered challenge.

[Hosted k6 attempt 1](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50780055391)
ran from 10:25 to 10:43 UTC on 2026-12-21 with k6 2.3.0 and Chrome for
Testing 159.0.8154.112. All six isolated Kind shards used the same five
producer artifacts, matched by ID and digest. All 18
scenarios passed: 690 named checks and 757 k6 HTTP requests. The browser
sandbox checks, SAN restoration, six campaign cleanups, six packaging
cleanups and [final revision check](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50780055391/job/156713857128)
passed. The receipts showed no owned container still running.

- **025 and 025.01:** the [AD shard](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50780055391/job/156703831555)
  passed 76 checks. Samba AD 4.19.5 recorded six successful user binds.
  The linked account survived a rename and move within scope. The same
  login at the independent LDAP authority, a disabled or out-of-scope
  object, inconsistent evidence and a recreated identity did not inherit
  the session or link. Reader rotation has separate native protocol coverage.
- **028 and 028.01:** the KDC recorded one HTTP service ticket. Apache
  challenged and authenticated four Dex callbacks: connection test, first
  use, linking and sign-in. Removing the ticket left a fresh browser context
  challenged. Password fallback required local MFA and conferred no new
  membership. Logout left the old cookie inert. IAM recorded two distinct
  links for one employee, no new account, no stored provider credentials
  and no open employee or administrator session.
- **029 and 029.02:** two complete Samba exports produced two sealed
  publications. Source audit and object revisions confirmed read-only
  imports. An interrupted read preserved the previous access decision.
  Resumption established one effective withdrawal while the unrelated
  organization remained accessible. The [independent LDAP shard](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50780055391/job/156703831475)
  passed all 217 checks, including SCIM, SAML and interactive OIDC.
- **Organization protection:** the [custody shard](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50780055391/job/156703831781)
  passed 163 checks, including 128 in `auth-organization-custody`.
  The three key modes, local summary processing, provider refusal and
  recovery, application snapshots and isolated physical PostgreSQL restore
  passed. The writers reported no prepared or unsettled protection records.

The [independent reviews](https://github.com/Djoe-Denne/IAMRusty/pull/163#issuecomment-7907490113)
and follow-ups for [replay protection](https://github.com/Djoe-Denne/IAMRusty/pull/163#issuecomment-7908220181)
and [fallback logout](https://github.com/Djoe-Denne/IAMRusty/pull/163#issuecomment-7908969407)
cover the implementation and subsequent test corrections.

This completes all 12 stories and 17 technical tasks in the approved
scope of STORY-023. Successful directory and
Kerberos exchanges used the isolated Samba controller. The managed Ubuntu
browser and [proposed Samba profile](../adr/0424-samba-ad-qualification.md)
define the interoperability boundary. A Microsoft AD DS controller, Windows
device, Edge and Entra tenant were outside the run.

## Password verification and transport

**022:** the [IAM password verifier](password-verifier.md) uses Argon2id
with 524288 KiB per operation and a dedicated software authority. IAM and
Hive use separate credentials for their private Transit connections.
The [browser session contract](iam-browser-session.md) still requires
an opaque reference, a fresh proof and current session authority.
No production backfill or legacy acceptance window is required.

**Backend k6 E2E: required** for deployed sign-in, renewal, revocation
and provider failures. Performance work is deferred to STORY-036 and
excluded from GitHub CI.
