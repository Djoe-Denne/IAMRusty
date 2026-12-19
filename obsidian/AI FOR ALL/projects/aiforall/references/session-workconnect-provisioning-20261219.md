---
title: >-
  WorkConnect STORY-029.02: dormant provisioning core and PR #144 closeout
category: references
tags: [iam, testing, architecture, workflow]
sources:
  - _sources/opencode-workconnect-provisioning-20261219/inventory.json
  - https://github.com/Djoe-Denne/IAMRusty/pull/144
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/50476954224
  - docs/adr/0420-enterprise-provisioning-authority.md
  - docs/contracts/enterprise-provisioning.md
  - docs/contracts/controlled-directory-provisioning.md
summary: >-
  Distills one lead session and nine subagents behind PR #144, separating native provisioning proof, interactive LDAP k6, the admin merge, and open LDAP/SAML work.
provenance:
  extracted: 0.95
  inferred: 0.05
  ambiguous: 0.0
created: 2026-12-19
updated: 2026-12-19
---

# WorkConnect STORY-029.02: dormant provisioning core and PR #144 closeout

This page distills OpenCode root session `ses_d748391b7ffetFXnsypRfN2Qwz` and its nine direct subagents through the user's ingestion request. It integrates the merged contracts and delivery evidence; it is not a transcript or a new qualification run. See the [[projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219|nine contribution records]] and [[projects/aiforall/concepts/enterprise-ldap-sign-in|enterprise identity boundaries]].

## Source boundary

- Boundary: user message `msg_28e0148b9001DrGmg6Q7pdMoFu`, root sequence 13799, created `2026-12-19T11:12:58.577Z`.
- Coverage: one root plus nine direct children, no further descendants; 2,450 native messages through the boundary and 299 user/assistant visible-text records used for distillation.
- Root export: 1,310 messages; the exact boundary is zero-based export index 1,274, so 1,275 messages are in scope and 35 later messages are excluded. Every child export completed before the boundary.
- Exclusion counters: 308 message records, 3,241 tool parts, and 2,477 reasoning parts. None of those payloads is published. Raw exports, private projections, hidden reasoning, and raw tool logs remain outside the vault.
- Official OpenCode export SHA-256 values, per-session counts, final-report message IDs, and the visible-projection hash are in `_sources/opencode-workconnect-provisioning-20261219/inventory.json`.

Later checkout or branch changes are outside this scoped ingestion. Existing user changes were preserved; no worktree was created or used.

## Delivered state

[PR #144](https://github.com/Djoe-Denne/IAMRusty/pull/144) merged the recovered STORY-029.02 core on 2026-12-19. The merge commit is `e0f92b26dfe2c601475074cc25c633baa5d708e9`. Acceptance criteria remain unchanged and unchecked; merge is not story closure, deployment, or effective access withdrawal.

The merged slice contains:

- The recovered reducer and transactional writer, with scoped stable identities, ordered changes, receipts, stale-write fences, withdrawal history, and atomic publication metadata.
- A sealed, read-only OpenLDAP export reader with dedicated LDAPS authentication, critical paging, in-scope membership resolution, independent projection manifests, and bounded frame/read decoding.
- A SQLx transactional outbox intent and database claim/retry/acknowledge/quarantine boundary. No real broker worker is configured by this slice.
- A dormant IAM writer latch, Hive Local-organization reservation and exact acknowledgement, and a default-disabled private Hive-to-IAM close bridge for standalone and in-process composition.
- A dormant WorkConnect run processor: durable claim and attempt lease, LDAP outside the database transaction, stale attempt/head refusal, and one final transaction for staging, reducer outcome, publication, report, withdrawal facts, and outbox intent.
- Contracts, bounded k6 diagnostics, and the two-generation OpenLDAP witness. No public provisioning route, scheduler, administration screen, or production manifest channel was enabled.

## Authority decisions that remain binding

[ADR 0420](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/adr/0420-enterprise-provisioning-authority.md) and the provisioning contracts keep WorkConnect synchronization separate from IAM accounts/links/sessions and Hive organizations/rights. A directory observation creates no implicit account link, session, role, or OpenFGA tuple. Matching names, email addresses, or isolated UUIDs do not prove correlation. No LDAP/AD write-back is permitted.

Provisioning administration is dedicated to organizations Hive knows are **Local**. Unknown organizations remain excluded. Enrollment orders the durable effects as Hive reservation/S01 closure, IAM writer closure, then Hive recording of the exact acknowledgement. Both unconfirmed phases remain Pending; timeout does not reopen S01. During either Pending phase, organization DELETE returns a redacted `409 Conflict` without writer effects. Managed decommissioning is separate.

Authoritative imports require an immutable or verifiably frozen view plus proven full visibility. An incomplete read cannot establish absence, advance the published cursor, or create a removal. A complete nonempty-to-empty cut remains `PendingReview` until exact administrator confirmation; explicit individual deactivation does not wait for that review. Recorded withdrawal intent and event delivery are not effective enforcement.

## Evidence actually obtained

### Native provisioning and writer proof

- The bounded reader passed 73 native unit cases and six initial protocol cases. Standalone and monolith checks passed. Independent security and Rust performance reviews closed the dormant reader's pre-decode allocation/queue and late-deadline findings; this is not a process-memory measurement or production admission proof.
- The run processor passed an eight-case initial native run, then a nine-case review-hardening run and 73 unit cases. The hardening run covered raw LDAP writer refusal, no LDAP contact from stale/replaced attempts or terminal replay, changed-manifest conflict after a non-live lease, durable explicit withdrawal, expiry between journal and report update, same-cursor stale reports, and real complete-empty review with exact confirmation and supersession.
- The final ten-case native protocol run added the two-generation witness `b56b434c`. Real server-assigned `entryUUID` values survived an offline second generation. Rename and membership changes preserved scoped registry IDs; explicit deactivation and genuine absence produced distinct withdrawal facts; a restricted but successful read remained `Incomplete` with the prior publication intact. Seventeen owned fixtures were cleaned; container, image, and volume inventories matched baseline.
- IAM passed 20 real PostgreSQL writer cases and 197 native application/infra unit cases at its recorded checkpoint; a corrected timeout/retry oracle subsequently passed in CI. Hive passed 25 native cases, including exact Local reservation/recovery and both Pending deletion conflicts. The private bridge passed four IAM boundary cases and four Hive loopback TLS cases, plus standalone/monolith compilation. These are partial writer/transport proofs, not a joined production enrollment.
- PostgreSQL outbox checks proved rollback, stable event identity on replay, stale-token refusal, and durable quarantine. They did not prove broker acceptance, broker replay, or enforcement.

The earlier test review's T-1 through T-4 gaps were addressed by the later nine-case hardening evidence. Correctness C-1/C-2/C-3 and security S-1/S-2 passed static re-review for the dormant processor. Rust performance RP-1/RP-2 were addressed by pre-I/O staleness checks, remaining-lease bounds, and consistent report reads. RP-3 is only partially addressed: per-organization lease serialization, known-gap refusal, and local database waits exist, while global runtime admission, retry pacing, and retention remain activation work. RP-4 finalization-cost measurement remains open. Static verdicts and primary-executed evidence are different evidence classes.

### Hosted k6 and revision boundary

[Campaign 50476954224](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50476954224)/1 and its independent revision verification passed on test merge `63045f1c39c06fa1c50645a98c134a6fa21fcc81`, using producer CI `50476495341`/1 on head `ef1aa49e04353bc11f12a9848b84a1e165fe466e`.

- Producer CI passed all 60 jobs; CodeQL Rust and automation passed; the PR reported 63 passed and zero failed checks before merge.
- All 16 catalogue cases completed. `auth-work-ldap` passed 108/108 checks in one iteration and 21 requests, including every `cancel-*` case and `revoked-mfa-no-session`.
- SAN restoration, sandbox/renderer observation, packaging, and independent cleanup passed, with zero owned running resources.

This qualifies **interactive OpenLDAP sign-in**, not deployed provisioning and not Microsoft AD DS. The earlier `PR_E2E_MERGE_IDENTITY` admission failure was fixed by aligning the stale PR base. Earlier functional failures did not reproduce; no product root cause is claimed. No refusal diagnostic receipt was published on the green run because receipts are collected only for incomplete cases.

Backlog commit `bc18c9dc5375799783505bc122d396ad4b4ecce2` contained only the Backlog note. After normal merge was rejected by branch policy, the user explicitly authorized `gh pr merge 144 --merge --admin` and chose not to wait for the new head's checks. The resulting merge `e0f92b26` and backlog commit are **not** the qualified k6 head or tested merge. No new qualification is claimed for them.

## Work still required for closure

### LDAP/AD sign-in

OpenLDAP evidence does not close real Microsoft AD DS qualification. An isolated Microsoft environment must prove the AD profile, stable `objectGUID`, rename and duplicate-name behavior, read-only LDAPS, credential rotation, and post-bind identity verification. STORY-031.01 must still prove effective organization withdrawal across existing and new sessions, alternate sign-in methods, and delayed projections. STORY-025 E3 and STORY-025.01 E1 still need their owner review.

### STORY-029.02 and parent STORY-029

Production Hive-to-IAM enrollment and lost-reply recovery, all-writer latch enforcement, trusted operator manifests, bounded endpoint/egress/concurrency admission, scheduler/worker and durable reports, administration UI, real broker delivery, and exact-head deployed provisioning k6 remain open. Independent source no-write operation evidence is still required; a read-only fixture ACL alone is not an operation trace. Representative AD snapshot decoding and real isolated Microsoft qualification are also absent.

The parent story additionally needs public single-authority selection, administrator visibility of success/incomplete/unresolved states, and trusted person/access association. SCIM STORY-029.03 is required only when closing the entire parent. Group-rights mapping provenance belongs to STORY-030.01; effective withdrawal belongs to STORY-031.01.

### SAML

STORY-026/STORY-026.01 remains accepted intent with open criteria. Complete STORY-024.02 E3, then implement and qualify oodhive-initiated SAML 2.0 with an independent fixture, stable identity and request correlation, response validity and trust rotation, explicit signup/link, return to the original page, and failure without session. Oodhive must never collect the work password. Exact-head deployed k6 and owner review remain required. IdP-initiated SAML and global logout are outside STORY-023.

Related: [[projects/aiforall/references/session-workconnect-ldap-20261219|PR #142 OpenLDAP delivery]] · [[projects/aiforall/product-stories|Canonical product stories]] · [[projects/aiforall/skills/testing-k6-fixture-first|Evidence and fixture procedure]] · [[projects/aiforall/aiforall|oodhive project hub]].
