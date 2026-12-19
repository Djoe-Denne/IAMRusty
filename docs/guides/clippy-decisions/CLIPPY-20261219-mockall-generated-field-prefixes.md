# CLIPPY-20261219-mockall-generated-field-prefixes — Rename read-port methods behind mockall prefix findings

- Status: Proposed
- Date: 2026-12-19
- Rule: `clippy::struct_field_names`
- Issue / PR / commit: local campaign `.tmp/sonar-clippy-20261219`; no pull request yet.
- Approval: not obtained; identity, date and reference required before Accepted.
- Supersedes / superseded by: none.

## Context and conditions

Rust 1.99.1 with `clippy::pedantic` reports two findings at the `mock!` invocations in `services/IAMRusty/domain/src/service/oauth_service/missing_client_tests/tests_v2.rs`. Mockall 0.13.1 generates expectation structs whose fields use trait method names. All `TokenReadRepository` methods start with `get_`; all `UserEmailReadRepository` methods start with `find_`.

This proposal applies only to those two read ports and their verified declarations, implementations, macro declarations and callers. It does not apply to unrelated `IdentityRepository`, `UserReadRepository` or `EmailVerificationReadRepository` methods with similar names.

## Precedents consulted

The `aiforall-sonar-policy` campaign table requires `struct_field_names` correction by renaming the field and all callers, and forbids a new `allow`. No register entry covers mockall-generated expectation fields.

Upstream mockall PR #691 suppresses this lint on generated structs, but the changelog places it in Unreleased; released 0.15.0 does not contain it. Sources:
- https://github.com/asomers/mockall/pull/691
- https://github.com/asomers/mockall/blob/master/CHANGELOG.md

## Decision and justification

Rename the port methods and every consumer, preserving arguments, return types, async behavior and repository semantics:

- `get_provider_tokens` → `provider_tokens`
- `get_provider_link` → `provider_link`
- `get_user_provider_links` → `user_provider_links`
- `find_by_user_id` → `emails_for_user`
- `find_by_id` → `email_by_id`
- `find_by_email` → `email_by_address`
- `find_primary_by_user_id` → `primary_email_for_user`

The resulting generated fields have no shared prefix across either complete read-port expectation struct. This follows the project no-`allow` policy without changing runtime behavior or published HTTP/event contracts.

Alternatives rejected: renaming only the mock declarations would break trait implementations; a new `allow` would hide the finding contrary to policy; manual mocks would add substantial test-only code; upgrading to 0.15.0 would not include the upstream fix; tracking an unreleased git revision would add avoidable supply-chain and reproducibility risk.

## Example

```rust
// Before
async fn get_provider_tokens(&self, user_id: Uuid, provider: &Provider)
// After
async fn provider_tokens(&self, user_id: Uuid, provider: &Provider)
```

Callers change from `.get_provider_tokens(user_id, provider).await` to `.provider_tokens(user_id, provider).await`. Mockall expectations, if present, must use the corresponding generated `expect_provider_tokens` name; the current inventory found no existing expectation calls for these seven methods.

## Limits and counter-examples

Do not rename same-named methods on unrelated repository traits. Do not generalize this mapping to production structs whose fields are independently designed. If a released mockall version containing PR #691 is adopted later, this proposal can be reconsidered through a new reviewed decision rather than silently reverted.

## Validation and references

- Initial evidence: complete production/test Clippy JSONL snapshots preserved under `.tmp/sonar-clippy-20261219/run-initial`; both passes ended with `build-finished success:true`.
- Consumer evidence: Serena trait-specific references plus native exact-search classification of same-named methods on unrelated traits; Rust Code MCP `find_references` returned no hits and is not treated as evidence of absence.
- Final `cargo fmt --all -- --check`: passed. Final `just clippy-ci` through `cmd.exe`: exit code 0; both production and tests passes ended in `build-finished success:true`, with zero unique Clippy warnings and zero errors. Reports are preserved under `.tmp/sonar-clippy-20261219/validation/reopen/`.
- Behavior checks actually run: Rust architecture check; IAM domain 101/101 tests; IAM HTTP selected platform-user 3/3 tests; Hive infra 9/9 tests; targeted IdP contract 1/1 test; Web typecheck, build, scoped ESLint and 103/103 unit tests. Full local `npm run lint` remains blocked only by unrelated `web/.tmp/sillage-observatory` artifacts; campaign-scoped ESLint passes.
- Corrective diff: `.tmp/sonar-clippy-20261219/validation/campaign-final.patch`; its cryptographic identity is recorded in `.tmp/sonar-clippy-20261219/validation/manifest.md`.
- Integration/runtime E2E and hosted SonarCloud analysis: not run locally; hosted CI evidence is required. Approval reference: pending; this entry remains Proposed.
