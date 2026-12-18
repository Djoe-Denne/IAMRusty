---
title: >-
  WorkConnect S01: first LDAP session through the public gateway
category: references
tags: [iam, testing, workflow]
sources:
  - opencode:ses_d9068c575ffe7JmwtVmmaU6vDr
  - https://github.com/Djoe-Denne/IAMRusty/pull/132
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/50329614474
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/50331972404
  - docs/contracts/organization-connections.md
  - docs/contracts/work-connect.md
  - ops/tests/k6/ci/README.md
summary: >-
  PR 132 proved LDAP, explicit account linking, TOTP and real access decisions. Includes ten agent contributions, failed-run diagnosis and the limits of the green result.
provenance:
  extracted: 1.0
  inferred: 0.0
  ambiguous: 0.0
created: 2026-12-18
updated: 2026-12-18
---

# WorkConnect S01: first LDAP session through the public gateway

[PR #132](https://github.com/Djoe-Denne/IAMRusty/pull/132) merged into `master` as [`c4916e8a`](https://github.com/Djoe-Denne/IAMRusty/commit/c4916e8ab26fcc76d26f0a10a6a72669ebef0fa7) on 18 December 2026. S01 paused batches 04 and 05 to answer one question: **can a person return from LDAP, complete local MFA and use the correct IAM account with its existing permissions?** The deployed answer was yes. See [[projects/aiforall/concepts/enterprise-ldap-sign-in|service ownership and the revocation rule]].

## What the green run established

The [hosted k6 run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50331972404) used the compiled Web application, gateway, IAM, OAuthConnect, WorkConnect, OpenLDAP, Hive, Sentinel Sync, PostgreSQL and OpenFGA. The data was synthetic. Neither sessions, links, factors, Test results nor permission tuples were injected.

- `auth-work-organizations` passed 12 checks. Hive created two organizations through the API. The parent observed the actual owner events on the writer and their completion in the Sentinel Sync ledger.
- `work-connect-browser` passed 25 independent bridge checks with OpenLDAP and SimpleSAMLphp. Its test relying party could not substitute for the IAM session.
- `auth-work-ldap` passed 41 checks. The administrator tested and activated a draft. The user explicitly linked the directory identity, enrolled TOTP, then signed in from a fresh browser. Cancellation, wrong password, unlinked identity and revocation during MFA produced no session. A separate valid entry led back to the requested page. The same account obtained HTTP 200 in its organization and 403 in the other.
- The writers recorded one verified Test, one link and one factor. No additional users, grants, delegated credentials, outstanding bridge proofs or sessions after logout remained. All three Chromium executions had sandbox, renderer and cleanup evidence. SAN restoration and independent cleanup passed.

Across the catalogue: **16 scenarios, 301 checks exactly once, 332 k6 HTTP requests**. Chromium traffic is counted separately from k6 HTTP. The [freshness check](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50331972404/job/155273540786) passed.

## Revisions matter

The tested head was `1df1c36b`, merge snapshot `7755eda6`. All five bundles came from [CI 50329614474](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50329614474) attempt 1. The CI gate passed on attempt 2; SonarCloud reported 91.6% coverage on new code. The first attempt's IAM cleanup test did not observe its expected failure event within ten seconds. Earlier runs passed, and the retry passed without an IAM change. The precise timing cause was not established.

The owner authorized merging after `9340f12c` changed only the three Backlog Markdown files. The merge used the newer base `0f8172bb`, which had independent Web dependency and CodeQL updates. Do not attribute the earlier k6 result to that different tree. The original PR already had 9,539 additions before S01; 4,261 were in test and harness paths. File counts do not tell which tests were failing.

## How the failures were separated

1. **Router coverage.** Finalizing RustyCog before nesting left metrics and protocol routes outside common middleware. `dc3d924f` moved finalization after registration. `10aecf39` pinned the exact token form limit: 8,192 bytes reach client validation (401); 8,193 are rejected as an invalid request (400).
2. **Owner read denied.** [The first failed read](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50299290479) did not identify a cause. [The next run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50304774472) found the event but no publication. RustyCog needed an explicit HTTPS `endpoint_url` for the cluster SQS hostname. `b1619b90` corrected the clients. Waiting for the event and the worker receipt kept the test independent of timing guesses.
3. **Browser return blocked.** A local Chrome experiment reproduced rejection of a cross-origin 303 under self-only `form-action`. `27d04666` included the exact accepted HTTPS callback on the form. The POST stayed on the bridge. This fixed a real browser constraint, but [the next hosted run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50316967968) still failed before the expected redirect.
4. **Directory unreachable.** [The instrumented run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50325406594) observed a valid cookie, POST and Origin, directory HTTP 503, no callback and an empty proof store. The OpenLDAP policy admitted `work-connect` but omitted `work-orion`. `1df1c36b` admitted both roles from the same run and namespace on TCP 6360 only. The subsequent full run passed. This was an administrator Test failure, not a linked-user outage test.

The reusable diagnostic sequence is in [[projects/aiforall/skills/testing-k6-fixture-first|the k6 fixture guide]].

## What the ten child sessions contributed

The child sessions reviewed intermediate revisions or proposed proof designs. Their findings were not independent approvals of the final merge.

- **HTTP correctness** (`ses_d905b87dfffeln27QecHOsBbTT`) traced middleware coverage in standalone and embedded mounts. **Test review** (`ses_d9057f3f4ffeCg7DIUm2SzdyZn`) identified the missing exact body-limit proof.
- **Admission design** (`ses_d905a959effeuM6SYMb6Jg1JxE`) separated deployment-only activation from immediate revocation. The owner chose immediate revocation. **Browser proof design** (`ses_d90482eabffeaXqFN1rjiR8Aai`) specified independent browser contexts, real API setup and causal permission checks.
- **Reference security** (`ses_d902704f5ffebxondWVXBkeZws`) identified a cross-organization reference-ID existence leak. **Writer correctness** (`ses_d901d5b92ffefXeoNolDM4IHw1`) verified the organization-scoped key and independent reuse of an ID across organizations in `d468ae42`.
- **Atomic session design** (`ses_d9020bbb3ffeDCzuNBTjAUgCXk`) placed admission state alongside the browser attempt. **Admission review** (`ses_d90173743ffemidM34qmjlSn7O`) caught a test that skipped re-verification after suspension. `93c7c93a` exercised Test → Finish → Enable before checking that the old generation was refused.
- **Session security** (`ses_d8ffc94dbffekgAi1QCkgoXUmT`) checked provider binding, lock order and missing-attempt rejection. `13353cb1` added the writer proof that racing revocation does not consume the MFA step. **Discovery security** (`ses_d8ff25357ffedbBGr89UVCJfwE`) reviewed label scoping, ordering and redaction, and flagged lock contention and safe label rendering for the public route.

## Decisions and remaining work

Only **Carnet commun**, **Forge ouverte** and **Agora** remain. The obsolete preference falls back to Carnet commun in Web and on the separate directory form. Narrow and wide previews used synthetic data; browser previews are distinct from deployed authentication evidence.

- [[projects/aiforall/product-backlog/tasks/story-024.01 - Decide-the-enterprise-sign-in-boundary-owned-by-oodhive|STORY-024.01]] — Done. The boundary decision is documented; ADRs 0419 and 0421 remain Proposed.
- [[projects/aiforall/product-backlog/tasks/story-024.02 - Manage-organization-connections-and-explicit-account-links|STORY-024.02]] — In Progress. Full lifecycle, enterprise signup and blocking after alternate sign-in remain open.
- [[projects/aiforall/product-backlog/tasks/story-025.01 - Integrate-Active-Directory-and-LDAP-sign-in|STORY-025.01]] — In Progress. AD, rename, equal names across directory authorities, disabled identity and outage during linked sign-in remain unverified.

S01 stopped here. The SAML pilot and Dex discovery do not close the end-to-end SAML or direct OIDC stories. See [[projects/aiforall/concepts/functional-catalogue-and-test-evidence|the distinction between a checked scenario and a delivered story]].

## Source coverage

OpenCode root `ses_d9068c575ffe7JmwtVmmaU6vDr` through ingestion request `msg_289ff3acf001142PXG0gvNGrEx`: 1,997 native records, plus 269 across ten direct children and no further descendants. The 169 user or assistant records with visible text were the narrative source. The merged contracts, Backlog and run receipts determine the outcome. This is a scoped distillation, not a transcript or full project sync.
