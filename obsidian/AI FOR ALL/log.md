---
title: >-
  Wiki Log
category: journal
tags: [wiki, index]
sources:
  - projects/aiforall/references/account-lifecycle-and-k6-diagnostics-20261230.md
  - projects/aiforall/references/security-review-hardening-20261223.md
  - projects/aiforall/product-evidence/enterprise-access-and-protection.md
  - projects/aiforall/references/ci-k6-5shards-and-budget-gate-20261220.md
  - projects/aiforall/concepts/organization-project-protection.md
  - projects/aiforall/concepts/enterprise-ldap-sign-in.md
  - projects/iamrusty/concepts/password-verification-and-rotation.md
  - projects/aiforall/references/session-workconnect-ldap-20261219.md
  - projects/aiforall/references/session-workconnect-provisioning-20261219.md
  - projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219.md
  - _sources/opencode-workconnect-provisioning-20261219/inventory.json
  - projects/aiforall/references/session-workconnect-s01-20261218.md
  - projects/aiforall/references/session-story-closeout-handoff-20261210.md
  - projects/aiforall/product-evidence/web-signup-account-delivery.md
  - projects/aiforall/references/session-iam-recovery-delivery-20261129.md
  - docs/missions/20261108-oauth-documentation-wiki.md
summary: >-
  Append-only record of oodhive wiki ingestions, their scope, and their evidence limits.
provenance:
  extracted: 1.0
  inferred: 0.0
  ambiguous: 0.0
updated: 2026-12-30
---

# Wiki Log

- [2026-12-30] WIKI_UPDATE project=aiforall pages_updated=5 pages_created=1 source_commit=e1178085 source="projects/aiforall/references/account-lifecycle-and-k6-diagnostics-20261230.md" scope="PR #201 (STORY-015..019 Done, ADR 0425 account lifecycle, responsibilities, archival, content erasure, RLS/GDPR outbox hardening, rustls mTLS + dual-bind readiness fixes, k6 continue-on-failure + itemized diagnostics + deterministic fail-fast guard, and wave sizing retrospective; 71/71 CI checks + SonarCloud OK 90.0% on run 52627919680)"

- [2026-12-24] WIKI_UPDATE project=aiforall pages_updated=5 pages_created=0 source_commit=b8e4a926 scope="PR #184 (selective offline Goja DPoP preflight guard, work-ldap.js 503 retry, automatic parallel PR k6-e2e in ci.yml) and direct master anti-500 artifact download deduplication/retry (ops/ci/artifact_download.py & artifacts.py)"

- [2026-12-23] WIKI_UPDATE project=aiforall pages_updated=4 pages_created=1 source_commit=8312e0c9 rustycog_tag=v0.1.1-security.1 source="projects/aiforall/references/security-review-hardening-20261223.md" scope="PR #183 & rustycog PR #14 post-Fortress security review hardening (Kind, Rust, FIPS 204/205 PQ, strict DPoP payload_hash, Web/MV3/Tauri, supply-chain CI) and Goja single-serialization k6 lesson; CI 51414432246, CodeQL 51414432110, 6/6 k6 shards 51417941428"

- [2026-12-20] SCOPED_INGEST source="projects/aiforall/references/ci-k6-5shards-and-budget-gate-20261220.md" source_commit=a71ae9b2 pages_created=1 pages_updated=5 scope="PR #158 k6 5-shard rebalance, --local-daemon parallel packaging, standalone shared custody fixture, PR mergeable retry, ops/ci/budget_check.py mechanical CI budget gate, and hosted verification runs 50654046649 and 50654659815" taxonomy="reused existing tags"

- [2026-12-19] SCOPED_INGEST source="projects/aiforall/references/session-workconnect-provisioning-20261219.md" inventory="_sources/opencode-workconnect-provisioning-20261219/inventory.json" source_commit=e0f92b26 root_sessions=1 direct_children=9 further_descendants=0 native_messages=2450 visible_records=299 pages_created=2 pages_updated=16 scope="STORY-029.02 dormant provisioning core, nine subagent handoffs, native OpenLDAP evidence, interactive k6 and admin-merge boundaries, user/developer documentation, and remaining LDAP/AD/SAML work" taxonomy="no local taxonomy; reused existing tags" private_projections_published=false hidden_reasoning_published=false raw_tool_logs_published=false full_project_sync=false

- [2026-12-19] LINT scope="STORY-029.02 targeted new pages, wikilinks, frontmatter, summaries, inventory paths and navigation" issues_found=0 orphans=0 broken_links=0 stale=0 contradictions=0 prov_issues=0 missing_summary=0 fragmented_clusters=0 tracked_pages=357 new_page_links=10 incoming_links=8_each notes="one stale contract-index status corrected before the final pass"

- [2026-12-19] QMD_INCIDENT command="qmd update" contract_deviation=true built_in_clear_cache=true llm_cache="DELETE FROM llm_cache executed; prior count not captured; current 0; no restorable backup" out_of_scope_deactivations="artist-wiki=73 palais-mental-wiki=6" user_approved_restoration=true restored_active_and_fts="artist-wiki=73 palais-mental-wiki=6" other_refresh="devoir-civil-wiki one document updated; left as current-index refresh" initial_aiforall="39 new, 35 updated, 316 unchanged, 8 removed" evidence=".tmp/qmd-restore-outofscope-20261219.log"

- [2026-12-19] QMD_REFRESH collection=aiforall-wiki method="direct reindexCollection; clearCacheCalled=false; other collections unchanged" initial_targeted_result="0 new, 2 updated, 388 unchanged, 0 removed" embedding="198 chunks from 73 documents; existing embeddinggemma-300M Q8_0; no model/configuration change" retrieval="lexical CLI+MCP and vector MCP verified #fa9454 (6 chunks) and #2a3dc2 (5 chunks); qmd get line ranges verified" global_pending_outside_target=50 evidence=".tmp/qmd-reindex-aiforall-only-20261219.log and .tmp/qmd-embed-aiforall-workconnect-20261219.log"

- [2026-12-19] SCOPED_INGEST source="projects/aiforall/references/session-workconnect-ldap-20261219.md" source_commit=00beac70 root_sessions=1 direct_children=19 further_descendants=0 native_messages=2026 visible_records=161 pages_created=1 pages_updated=5 scope="PR #142 OpenLDAP delivery, AD DS limits, review findings, k6 provenance and STORY-029.02 handoff" taxonomy="no local taxonomy; reused existing tags"

- [2026-12-18] SCOPED_INGEST source="projects/aiforall/references/session-workconnect-s01-20261218.md" source_commit=c4916e8a root_sessions=1 direct_children=10 further_descendants=0 native_messages=2266 visible_records=169 pages_created=2 pages_updated=4 scope="WorkConnect S01, LDAP authority, review findings, hosted k6 and PR #132 closeout" taxonomy="no local taxonomy; reused existing tags"

- [2026-12-10] SCOPED_INGEST source="projects/aiforall/references/session-story-closeout-handoff-20261210.md" root_sessions=1 direct_children=3 further_descendants=0 native_messages=404 pages_created=1 source_commit=b8f2dc06 scope="published backlog handoff and historical IAM reviews"

- [2026-12-08T18:45:24Z] INGEST source="docs/contracts/web-signup-account.md" pages_updated=4 pages_created=1 mode=append source_commit=3e0405de961612a5dfb569068be37a9ea6bb73b0 scope="PR #97, published Backlog and CI evidence"

- [2026-12-08] NOTE source="user-supplied authentication infrastructure estimate" page="projects/aiforall/references/story-022-auth-infrastructure-estimate.md" scope="indicative costs and qualification assumptions for STORY-022"

- [2026-11-29] SCOPED_INGEST source="projects/aiforall/references/session-story-003-delivery-wave-20261129.md" scope="coordinator continuation, three independent Build roots and four new native reviewers; prior 37 child summaries retained" pages_created=2 source_commit=d8370222 full_project_sync=false

- [2026-11-29] SCOPED_INGEST source="projects/aiforall/references/session-iam-recovery-agent-contributions-20261129.md" root_sessions=1 direct_children=37 further_descendants=0 native_messages=7820 pages_created=2 scope="curated IAM delivery and recovery evidence; no private transcripts or tool logs" source_commit=3ce0bee1 full_project_sync=false

- [2026-11-08] INDEX_LIMIT scope="aiforall-wiki" qmd_refresh=false reason="CLI/SDK update installés appellent clearCache, interdit par le contrat local ; fichiers wiki versionnés ingérés, recherche indexée potentiellement en retard" global_configuration_changed=false

- [2026-11-08] SCOPED_INGEST source="docs/history/oauthconnect-iam-20261108/" scope="OAuthConnect/IAM session du6–8novembre et36feuilles accessibles ;37captures4458messages234pages, frontière12:25:19.929UTC" publication="distillation expurgée, inventaire et identifiants de provenance ; pas de projections privées/raisonnement/instructions internes" documentation="guide clés/JWKS/rotation/TLS/HMAC, sources et atlas versionné ; historiques7novembre conservés" limits="revues et tests antérieurs distingués ; aucune campagne runtime nouvelle ; G5/fournisseurs/sub GitLab/cutover restent ouverts ; rétention Docker précédente respectée" full_project_sync=false

- [2026-04-14T17:40:04.0639452Z] REBUILD archived_to="_archives/2026-04-14T17-40-04Z" previous_pages=27
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/README.md" pages_updated=0 pages_created=3 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/ARCHITECTURE.md" pages_updated=2 pages_created=1 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/API_REFERENCE.md" pages_updated=1 pages_created=1 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/DATABASE_CONFIGURATION.md" pages_updated=0 pages_created=2 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/JWT_CONFIGURATION_GUIDE.md" pages_updated=1 pages_created=1 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/OAUTH_SECURITY_GUIDE.md" pages_updated=2 pages_created=1 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/COMMAND_PATTERN.md" pages_updated=0 pages_created=2 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/COMMAND_RETRY_CONFIGURATION.md" pages_updated=2 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/TESTING_GUIDE.md" pages_updated=0 pages_created=3 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/FIXTURES_GUIDE.md" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/PROVIDER_FACTORY_GUIDE.md" pages_updated=0 pages_created=1 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/EMAIL_PASSWORD_AUTH_GUIDE.md" pages_updated=1 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/ERROR_HANDLING_GUIDE.md" pages_updated=1 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/INPUT_VALIDATION_GUIDE.md" pages_updated=1 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/KAFKA_INTEGRATION.md" pages_updated=1 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/KAFKA_EVENT_TESTING_GUIDE.md" pages_updated=2 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/docs/DEPLOYMENT_GUIDE.md" pages_updated=1 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/setup/src/app.rs" pages_updated=5 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/http/src/lib.rs" pages_updated=4 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/http/src/handlers/auth.rs" pages_updated=4 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/http/src/oauth_state.rs" pages_updated=2 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/domain/src/service/oauth_service.rs" pages_updated=1 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/domain/src/service/provider_link_service.rs" pages_updated=1 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/domain/src/service/auth_service.rs" pages_updated=1 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/application/src/command/factory.rs" pages_updated=2 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/application/src/usecase/password_reset.rs" pages_updated=1 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/configuration/src/lib.rs" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/config/default.toml" pages_updated=2 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/config/test.toml" pages_updated=4 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/tests/fixtures/db/mod.rs" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T17:46:37.6929647Z] INGEST source="services/IAMRusty/tests/signup_kafka.rs" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T18:18:24.0602572Z] INGEST source="README.md" pages_updated=2 pages_created=1 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/openspecs.yaml" pages_updated=1 pages_created=1 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/config/default.toml" pages_updated=2 pages_created=1 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/config/development.toml" pages_updated=5 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/config/test.toml" pages_updated=4 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/configuration/src/lib.rs" pages_updated=3 pages_created=1 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/setup/src/app.rs" pages_updated=5 pages_created=2 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/http/src/lib.rs" pages_updated=3 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/http/src/handlers/notification.rs" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/http/src/handlers/communication.rs" pages_updated=2 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="Telegraph/resources/permissions/notification.conf" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/application/src/command/factory.rs" pages_updated=2 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/application/src/usecase/event_processing.rs" pages_updated=2 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/domain/src/service/notification_service.rs" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="Telegraph/domain/src/service/permission_service.rs" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/domain/src/service/communication_factory.rs" pages_updated=2 pages_created=1 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/domain/src/entity/communication.rs" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/infra/src/event/consumer.rs" pages_updated=3 pages_created=2 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/infra/src/event/processors/mod.rs" pages_updated=2 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/infra/src/event/processors/email.rs" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/infra/src/event/processors/notification.rs" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/infra/src/template/tera_service.rs" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/migration/src/m20250201_000001_create_notification_tables.rs" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/resources/communication_descriptor/user_signed_up.toml" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/resources/communication_descriptor/password_reset_requested.toml" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/resources/communication_descriptor/user_email_verified.toml" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/resources/templates/user_signed_up_email.txt" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/resources/templates/user_email_verified_notification.txt" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/resources/templates/password_reset_requested_email.html" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/tests/common.rs" pages_updated=2 pages_created=1 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/tests/notification_http_endpoints_test.rs" pages_updated=2 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/tests/user_signup_event_test.rs" pages_updated=3 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/tests/user_email_verified_event_test.rs" pages_updated=3 pages_created=0 mode=append
- [2026-04-14T18:18:24.0602572Z] INGEST source="services/Telegraph/docker-compose.yml" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:43:59.2392590Z] MERGE archive="_archives/2026-04-14T17-40-04Z" restored_pages=14 merged_sources=28 live_preferred=true archive_excluded=true
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/Cargo.toml" pages_updated=1 pages_created=1 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/openspecs.yaml" pages_updated=3 pages_created=1 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/config/default.toml" pages_updated=4 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/config/development.toml" pages_updated=2 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/config/test.toml" pages_updated=4 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/configuration/src/lib.rs" pages_updated=2 pages_created=1 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/setup/src/app.rs" pages_updated=4 pages_created=2 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/http/src/lib.rs" pages_updated=4 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/http/src/error.rs" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/http/src/handlers/invitations.rs" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/application/src/command/factory.rs" pages_updated=5 pages_created=1 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/application/src/dto/common.rs" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/application/src/usecase/organization.rs" pages_updated=3 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/application/src/usecase/invitation.rs" pages_updated=3 pages_created=1 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/application/src/usecase/external_link.rs" pages_updated=3 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/application/src/usecase/sync_job.rs" pages_updated=3 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="Hive/domain/src/service/permission_service.rs" pages_updated=2 pages_created=1 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/domain/src/service/sync_service.rs" pages_updated=1 pages_created=1 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/domain/src/service/external_provider_service.rs" pages_updated=2 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/infra/src/external_provider/external_provider_client.rs" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/infra/src/event/event_adapter.rs" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/infra/src/repository/entity/hive_database_schema.sql" pages_updated=1 pages_created=1 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="Hive/resources/permissions/organization.conf" pages_updated=1 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/tests/common.rs" pages_updated=2 pages_created=1 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/tests/organization_api_tests.rs" pages_updated=4 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/tests/members_api_tests.rs" pages_updated=4 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/tests/external_link_api_tests.rs" pages_updated=3 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="services/Hive/tests/fixtures/external_provider/service.rs" pages_updated=2 pages_created=0 mode=append
- [2026-04-14T18:56:22.3888182Z] INGEST source="crates/hive-events/README.md" pages_updated=4 pages_created=0 mode=append
- [2026-04-14T20:08:52.0803248Z] INGEST source="docs/project/Archi.md" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T20:08:52.0803248Z] INGEST source="services/Manifesto/README.md" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T20:08:52.0803248Z] INGEST source="services/Manifesto/SETUP.md" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T20:08:52.0803248Z] INGEST source="services/Manifesto/docs/rustycog-service-build-guide.md" pages_updated=7 pages_created=0 mode=full
- [2026-04-14T20:08:52.0803248Z] INGEST source="services/Manifesto/docs/rustycog-hexagonal-web-service-guide.md" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T20:08:52.0803248Z] INGEST source="services/Manifesto/docs/rustycog-implementation-and-usage-guide.md" pages_updated=7 pages_created=0 mode=full
- [2026-04-14T20:08:52.0803248Z] INGEST source="services/Manifesto/IMPLEMENTATION_STATUS.md" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T20:08:52.0803248Z] INGEST source="services/Manifesto/src/main.rs" pages_updated=4 pages_created=0 mode=full
- [2026-04-14T20:08:52.0803248Z] INGEST source="services/Manifesto/configuration/src/lib.rs" pages_updated=5 pages_created=0 mode=full
- [2026-04-14T20:08:52.0803248Z] INGEST source="services/Manifesto/setup/src/app.rs" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T20:08:52.0803248Z] INGEST source="services/Manifesto/http/src/lib.rs" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T20:08:52.0803248Z] INGEST source="services/Manifesto/application/src/command/factory.rs" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T20:08:52.0803248Z] INGEST source="services/Manifesto/tests/common.rs" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/README.md" pages_updated=4 pages_created=0 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/IAMRusty/domain/src/entity/user.rs" pages_updated=0 pages_created=2 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/IAMRusty/domain/src/entity/user_email.rs" pages_updated=0 pages_created=2 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/IAMRusty/domain/src/entity/provider.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/IAMRusty/domain/src/entity/provider_link.rs" pages_updated=0 pages_created=2 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/IAMRusty/domain/src/entity/password_reset_token.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/IAMRusty/domain/src/entity/email_verification.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/IAMRusty/domain/src/entity/registration_token.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/IAMRusty/domain/src/entity/token.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Hive/domain/src/entity/organization.rs" pages_updated=0 pages_created=2 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Hive/domain/src/entity/organization_member.rs" pages_updated=0 pages_created=3 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Hive/domain/src/entity/organization_invitation.rs" pages_updated=0 pages_created=3 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Hive/domain/src/entity/permission.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Hive/domain/src/entity/resource.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Hive/domain/src/entity/role_permission.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Hive/domain/src/entity/organization_member_role_permission.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Hive/domain/src/entity/external_provider.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Hive/domain/src/entity/external_link.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Hive/domain/src/entity/sync_job.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/domain/src/entity/project.rs" pages_updated=0 pages_created=2 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/domain/src/entity/project_component.rs" pages_updated=0 pages_created=2 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/domain/src/entity/project_member.rs" pages_updated=0 pages_created=3 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/domain/src/entity/permission.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/domain/src/entity/resource.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/domain/src/entity/role_permission.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/domain/src/entity/project_member_role_permission.rs" pages_updated=0 pages_created=1 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Telegraph/domain/src/entity/communication.rs" pages_updated=2 pages_created=0 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Telegraph/domain/src/entity/delivery.rs" pages_updated=0 pages_created=2 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Telegraph/domain/src/entity/template.rs" pages_updated=0 pages_created=2 mode=append
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/README.md" pages_updated=2 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/application/src/usecase/project.rs" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/application/src/usecase/component.rs" pages_updated=4 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/application/src/usecase/member.rs" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/domain/src/service/permission_service.rs" pages_updated=2 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="Manifesto/domain/src/service/permission_fetcher_service.rs" pages_updated=3 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="Manifesto/infra/src/event/event_adapter.rs" pages_updated=1 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/infra/src/adapters/component_service_client.rs" pages_updated=1 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Manifesto/http/src/lib.rs" pages_updated=2 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="Telegraph/domain/src/service/permission_service.rs" pages_updated=1 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Telegraph/http/src/lib.rs" pages_updated=2 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="Hive/domain/src/service/permission_service.rs" pages_updated=2 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="services/Hive/http/src/lib.rs" pages_updated=2 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="rustycog/rustycog-http/src/builder.rs" pages_updated=1 pages_created=0 mode=full
- [2026-04-14T20:28:20.9129598Z] INGEST source="rustycog/rustycog-http/src/middleware_permission.rs" pages_updated=1 pages_created=0 mode=full

- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/README.md" pages_updated=4 pages_created=0 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="Cargo.toml" pages_updated=5 pages_created=2 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/Cargo.toml" pages_updated=4 pages_created=3 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-core/src/error.rs" pages_updated=4 pages_created=4 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-command/src/lib.rs" pages_updated=4 pages_created=3 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-command/src/registry.rs" pages_updated=5 pages_created=1 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-config/src/lib.rs" pages_updated=5 pages_created=3 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-db/src/lib.rs" pages_updated=4 pages_created=3 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-events/src/lib.rs" pages_updated=5 pages_created=3 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-events/src/event.rs" pages_updated=5 pages_created=1 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-http/src/lib.rs" pages_updated=5 pages_created=0 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-http/src/builder.rs" pages_updated=6 pages_created=3 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-http/src/middleware_permission.rs" pages_updated=6 pages_created=1 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-permission/src/lib.rs" pages_updated=5 pages_created=3 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-permission/src/casbin.rs" pages_updated=4 pages_created=0 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-logger/src/lib.rs" pages_updated=4 pages_created=2 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-testing/src/lib.rs" pages_updated=5 pages_created=2 mode=full
- [2026-04-15T17:15:56.0808743Z] INGEST source="rustycog/rustycog-server/src/health.rs" pages_updated=4 pages_created=3 mode=full
- [2026-04-19T10:59:36.2018024Z] WIKI_UPDATE project=rustycog pages_updated=20 pages_created=0 pages_deleted=1 source_cwd=C:/Users/djden/source/repos/AIForAll
- [2026-04-19T11:13:11.9941441Z] WIKI_UPDATE project=iamrusty pages_updated=9 pages_created=0 pages_deleted=0 source_cwd=C:/Users/djden/source/repos/AIForAll
- [2026-04-19T11:25:39.8066573Z] WIKI_UPDATE project=hive pages_updated=12 pages_created=0 pages_deleted=0 source_cwd=C:/Users/djden/source/repos/AIForAll
- [2026-04-19T11:38:52.5746779Z] WIKI_UPDATE project=telegraph pages_updated=13 pages_created=0 pages_deleted=0 source_cwd=C:/Users/djden/source/repos/AIForAll
- [2026-04-19T11:49:06.1450368Z] WIKI_UPDATE project=manifesto pages_updated=14 pages_created=4 pages_deleted=0 source_cwd=C:/Users/djden/source/repos/AIForAll
- [2026-04-19T12:08:26.9393504Z] WIKI_UPDATE project=iamrusty pages_updated=7 pages_created=0 pages_deleted=0 source_cwd=C:/Users/djden/source/repos/AIForAll
- [2026-04-19T12:08:26.9393504Z] WIKI_UPDATE project=telegraph pages_updated=7 pages_created=0 pages_deleted=0 source_cwd=C:/Users/djden/source/repos/AIForAll
- [2026-04-19T12:08:26.9393504Z] WIKI_UPDATE project=manifesto pages_updated=6 pages_created=0 pages_deleted=0 source_cwd=C:/Users/djden/source/repos/AIForAll
- [2026-04-19T12:08:26.9393504Z] WIKI_UPDATE project=aiforall pages_updated=2 pages_created=0 pages_deleted=0 source_cwd=C:/Users/djden/source/repos/AIForAll
- [2026-04-22T16:20:59Z] INGEST source="rustycog/rustycog-testing/src/wiremock/mod.rs" pages_updated=7 pages_created=2 mode=append topic=wiremock-usage
- [2026-04-22T16:20:59Z] INGEST source="services/Hive/tests/fixtures/external_provider/mod.rs" pages_updated=7 pages_created=0 mode=append topic=wiremock-usage
- [2026-04-22T16:20:59Z] INGEST source="services/Hive/tests/fixtures/external_provider/service.rs" pages_updated=7 pages_created=0 mode=append topic=wiremock-usage
- [2026-04-22T16:20:59Z] INGEST source="services/Hive/tests/fixtures/external_provider/resources.rs" pages_updated=7 pages_created=0 mode=append topic=wiremock-usage
- [2026-04-22T16:20:59Z] INGEST source="services/Hive/tests/external_link_api_tests.rs" pages_updated=7 pages_created=0 mode=append topic=wiremock-usage
- [2026-04-22T16:20:59Z] INGEST source="services/Telegraph/tests/fixtures/smtp/mod.rs" pages_updated=7 pages_created=0 mode=append topic=wiremock-usage
- [2026-04-22T16:20:59Z] INGEST source="services/Telegraph/tests/fixtures/smtp/service.rs" pages_updated=7 pages_created=0 mode=append topic=wiremock-usage
- [2026-04-22T16:20:59Z] INGEST source="services/Telegraph/tests/fixtures/smtp/resources.rs" pages_updated=7 pages_created=0 mode=append topic=wiremock-usage
- [2026-04-22T16:20:59Z] INGEST source="services/Telegraph/tests/fixtures/smtp/testcontainer.rs" pages_updated=7 pages_created=0 mode=append topic=wiremock-usage
- [2026-04-22T17:30:00Z] INGEST source="rustycog/rustycog-testing/src/permission/{mod,service,resources}.rs" pages_updated=9 pages_created=1 mode=append topic=openfga-mock-service
- [2026-04-22T17:30:00Z] INGEST source="rustycog/rustycog-permission/src/checker.rs" pages_updated=9 pages_created=0 mode=append topic=cache_ttl_seconds-config-field
- [2026-04-22T17:30:00Z] INGEST source="services/Manifesto/setup/src/app.rs" pages_updated=9 pages_created=0 mode=append topic=conditional-permission-cache-decoration
- [2026-04-22T17:30:00Z] INGEST source="services/Manifesto/config/test.toml" pages_updated=9 pages_created=0 mode=append topic=test-cache-disable
- [2026-04-22T17:30:00Z] INGEST source="services/Manifesto/tests/common.rs" pages_updated=9 pages_created=0 mode=append topic=openfga-fake-in-setup_test_server
- [2026-04-22T17:30:00Z] INGEST source="services/Manifesto/tests/component_api_tests.rs" pages_updated=9 pages_created=0 mode=append topic=denial-and-phase-flip-test-patterns
- [2026-04-22T18:30:00Z] INGEST source="rustycog/rustycog-permission/src/lib.rs" pages_updated=6 pages_created=1 mode=append topic=phase-1-wildcard-public-read
- [2026-04-22T18:30:00Z] INGEST source="rustycog/rustycog-permission/src/checker.rs" pages_updated=6 pages_created=0 mode=append topic=cache-bypass-for-wildcard-subject
- [2026-04-22T18:30:00Z] INGEST source="rustycog/rustycog-http/src/middleware_permission.rs" pages_updated=6 pages_created=0 mode=append topic=optional-middleware-wildcard-fallback
- [2026-04-22T18:30:00Z] INGEST source="rustycog/rustycog-http/tests/permission_middleware_tests.rs" pages_updated=6 pages_created=0 mode=append topic=optional-auth-wildcard-tests
- [2026-04-22T18:30:00Z] INGEST source="rustycog/rustycog-testing/src/permission/service.rs" pages_updated=6 pages_created=0 mode=append topic=mock_check_allow_deny_wildcard-helpers
- [2026-04-22T18:30:00Z] INGEST source="ops/openfga/model.fga" pages_updated=6 pages_created=0 mode=append topic=project-viewer-user-star-type-restriction
- [2026-04-22T18:30:00Z] INGEST source="services/Manifesto/tests/project_api_tests.rs" pages_updated=6 pages_created=0 mode=append topic=phase-1-test-fixes-auth-and-422
- [2026-04-23T19:10:00Z] WIKI_UPDATE source="cursor-transcript:0b156989-a24f-442c-a7bc-49d7bffe4677" pages_created=2 pages_updated=5 mode=append topic=test-relaxed-jwt-cargo-feature
- [2026-04-23T19:10:00Z] INGEST source="services/IAMRusty/infra/Cargo.toml" pages_updated=4 pages_created=2 mode=append topic=test-relaxed-jwt-feature-declaration
- [2026-04-23T19:10:00Z] INGEST source="services/IAMRusty/infra/src/token/registration_token_service.rs" pages_updated=4 pages_created=2 mode=append topic=registration-token-rs256-guard-gating
- [2026-04-23T19:10:00Z] INGEST source="services/IAMRusty/infra/src/token/jwt_encoder.rs" pages_updated=4 pages_created=2 mode=append topic=jwt-token-service-rs256-assert-and-with-hmac-gating
- [2026-04-23T19:10:00Z] INGEST source="services/IAMRusty/Cargo.toml" pages_updated=4 pages_created=2 mode=append topic=dev-dep-feature-activation
- [2026-04-23T19:10:00Z] INGEST source="services/IAMRusty/tests/utils/jwt.rs" pages_updated=2 pages_created=0 mode=append topic=remove-duplicate-rs256-guard-in-test-util
- [2026-04-23T19:10:00Z] INGEST source="services/IAMRusty/tests/auth_username_flow_part2.rs" pages_updated=2 pages_created=0 mode=append topic=relax-rsa-header-assertion
- [2026-04-23T19:10:00Z] INGEST source="services/IAMRusty/config/test.toml" pages_updated=3 pages_created=0 mode=append topic=test-config-uses-hs256-not-pem
- [2026-04-23T19:30:00Z] WIKI_UPDATE source="cursor-transcript:0b156989-a24f-442c-a7bc-49d7bffe4677" pages_created=1 pages_updated=4 mode=append topic=creating-testcontainer-fixtures-skill
- [2026-04-23T19:30:00Z] INGEST source="rustycog/rustycog-testing/src/common/sqs_testcontainer.rs" pages_updated=1 pages_created=1 mode=append topic=singleton-and-defensive-cleanup-pattern
- [2026-04-23T19:30:00Z] INGEST source="rustycog/rustycog-testing/src/common/service_test_descriptor.rs" pages_updated=1 pages_created=1 mode=append topic=non-defaulted-capability-flags
- [2026-04-23T19:30:00Z] INGEST source="services/Telegraph/tests/fixtures/smtp/testcontainer.rs" pages_updated=1 pages_created=1 mode=append topic=service-local-mailhog-testcontainer-fixture
- [2026-04-23T19:30:00Z] INGEST source="services/Telegraph/config/test.toml" pages_updated=1 pages_created=1 mode=append topic=fixed-mapped-port-vs-port-zero-tradeoff
- [2026-04-24T17:02:25Z] QUERY query="How does the OpenFGA service's stubs are working in integration tests" result_pages=4 mode=normal escalated=false
- [2026-04-24T19:05:00Z] WIKI_UPDATE project=AIForAll pages_updated=8 pages_created=1 source_cwd="c:/Users/djden/source/repos/AIForAll" topic=openfga-real-testcontainer-and-shared-config
- [2026-04-25T10:04:00Z] WIKI_UPDATE project=AIForAll pages_updated=5 pages_created=1 source_cwd="c:/Users/djden/source/repos/AIForAll" topic=modular-monolith-runtime-and-oodhive-monolith
- [2026-04-25T10:07:00Z] WIKI_UPDATE project=AIForAll pages_updated=1 pages_created=0 source_cwd="c:/Users/djden/source/repos/AIForAll" topic=matching-route-prefixes-in-microservice-and-monolith-modes
- [2026-04-25T10:10:00Z] WIKI_UPDATE project=AIForAll pages_updated=4 pages_created=2 source_cwd="c:/Users/djden/source/repos/AIForAll" topic=runtime-mode-skill-section
- [2026-04-25T10:11:00Z] WIKI_UPDATE project=AIForAll pages_updated=1 pages_created=0 source_cwd="c:/Users/djden/source/repos/AIForAll" topic=building-rustycog-services-runtime-mode-guidance
- [2026-04-25T10:13:00Z] WIKI_UPDATE project=AIForAll pages_updated=1 pages_created=0 source_cwd="c:/Users/djden/source/repos/AIForAll" topic=integration-test-prefix-guidance
- [2026-04-25T10:27:00Z] QUERY query="how does sqs event producing/consuming work ? even if SQS is a one2one queue, do we  have a mechanism to prod7uce sasme  event destinate to  several  service ?" result_pages=7 mode=normal escalated=false
- [2026-04-25T10:53:00Z] WIKI_UPDATE project=AIForAll pages_updated=11 pages_created=0 source_cwd="c:/Users/djden/source/repos/AIForAll" topic=sqs-fanout-queues-and-multi-queue-consumers
- [2026-04-25T11:42:00Z] WIKI_UPDATE project=AIForAll pages_updated=3 pages_created=1 source_cwd="c:/Users/djden/source/repos/AIForAll" topic=platform-roadmap-sentinel-sync-db-outbox
- [2026-04-26T12:56:00Z] WIKI_UPDATE project=AIForAll pages_updated=1 pages_created=0 source_cwd="c:/Users/djden/source/repos/AIForAll" topic=transaction-readiness-progress-and-iam-provider-adapters
- [2026-04-26T13:36:00Z] WIKI_UPDATE project=AIForAll pages_updated=6 pages_created=1 source_cwd="c:/Users/djden/source/repos/AIForAll" topic=rustycog-outbox-mermaid-diagrams
- [2026-08-30T16:17:00Z] QUERY query="judgment Sonar unwrap Send FromStr migrations duplicate_mod" result_pages=8 mode=normal escalated=false collection=aiforall-wiki
- [2026-08-31T09:45:00Z] WIKI_UPDATE project=AIForAll pages_updated=5 pages_created=1 source_cwd="c:/Users/djden/source/repos/AIForAll" topic=sonar-policy-and-testopenfga-it-harness
- [2026-08-31T13:30:00Z] WIKI_UPDATE project=AIForAll pages_updated=14 pages_created=11 source_cwd="c:/Users/djden/source/repos/AIForAll" topic=catchup-apr-aug-env-vault
- [2026-08-31T13:30:00Z] CLAUDE_HISTORY_INGEST projects=1 conversations=29 pages_updated=14 pages_created=11 mode=append source=cursor-transcripts path="C:/Users/djden/.cursor/projects/c-Users-djden-source-repos-AIForAll/agent-transcripts"
- [2026-08-31T13:30:00Z] CODEX_HISTORY_INGEST sessions=17 pages_updated=1 pages_created=0 mode=append note=inventoried-not-requoted cwd=AIForAll
- [2026-09-01T18:00:00Z] WIKI_UPDATE project=aiforall pages_updated=5 pages_created=1 source_cwd=C:/Users/djden/source/repos/AIForAll topic=handbook-jwt-hive-index-delta
- [2026-09-02T18:00:00Z] WIKI_UPDATE project=AIForAll pages_updated=16 pages_created=2 source_cwd=C:/Users/djden/source/repos/AIForAll topic=org-owned-visibility-and-participation-limits
- [2026-09-02T18:15:00Z] WIKI_UPDATE project=AIForAll pages_updated=5 pages_created=0 source_cwd=C:/Users/djden/source/repos/AIForAll topic=later-work-limit-ids-user-no-org-public-participate
- [2026-09-09T16:45:00Z] INGEST source="C:/Users/djden/.cursor/projects/c-Users-djden-source-repos-AIForAll/agent-transcripts" pages_updated=25 pages_created=7 mode=append conversations=8 since=2026-09-02T18:15:00Z
- [2026-09-09T16:45:00Z] CLAUDE_HISTORY_INGEST projects=1 conversations=8 pages_updated=25 pages_created=7 mode=append source=cursor-transcripts path="C:/Users/djden/.cursor/projects/c-Users-djden-source-repos-AIForAll/agent-transcripts"
- [2026-09-09T18:05:29Z] INGEST source="C:/Users/djden/.codex/attachments/486d0052-5759-4277-bcc1-9f209ce353d4/pasted-text.txt" pages_updated=12 pages_created=7 mode=append topic=apparatus-future-platform evidence_commit=bbf236eee7b5be08477de3ed30d34c6ff280e81b
- [2026-09-10T06:23:00Z] QUERY query="première milestone d'implémentation Apparatus (factory, SDK, ou premier Apparatus), architecture/design/code sans déploiement" result_pages=7 mode=normal escalated=false
- [2026-09-10T06:32:00Z] QUERY query="passer les propositions Apparatus sous forme d'ADR" result_pages=8 mode=normal escalated=false
- [2026-09-11T05:45:00Z] INGEST source="docs/adr/" pages_updated=12 pages_created=4 mode=append topic=apparatus-adr-and-p0
- [2026-09-11T05:45:00Z] CLAUDE_HISTORY_INGEST projects=1 conversations=4 pages_updated=12 pages_created=4 mode=append source=cursor-transcripts since=2026-09-09T16:45:00Z
- [2026-09-11T05:45:00Z] WIKI_UPDATE project=aiforall pages_updated=12 pages_created=4 source_cwd=C:/Users/djden/source/repos/AIForAll last_commit_synced=f6d2931 topic=apparatus-p0-and-orchestrator-harness
- [2026-09-12T09:30:00Z] INGEST source="docs/adr/" pages_updated=3 pages_created=5 mode=append topic=apparatus-adr-p1-proofs files=7
- [2026-09-12T09:30:00Z] INGEST source="docs/apparatus-p1-implementation-prompt.md" pages_updated=2 pages_created=2 mode=append topic=apparatus-p1-prompt
- [2026-09-12T09:30:00Z] INGEST source="docs/services/manifesto.md" pages_updated=1 pages_created=1 mode=append topic=apparatus-p1-service-doc
- [2026-09-12T09:30:00Z] CLAUDE_HISTORY_INGEST projects=1 conversations=7 pages_updated=9 pages_created=8 mode=append source=cursor-transcripts since=2026-09-11T05:45:00Z files=31 subagents_included=true
- [2026-09-12T09:30:00Z] CODEX_HISTORY_INGEST sessions=1 pages_updated=2 pages_created=0 mode=append source=codex-rollout cwd=AIForAll topic=p0-audit-readonly
- [2026-09-12T09:30:00Z] WIKI_UPDATE project=aiforall pages_updated=9 pages_created=8 source_cwd=C:/Users/djden/source/repos/AIForAll last_commit_synced=f6d2931 topic=apparatus-p1-and-adr-sync
- [2026-09-12T10:20:00Z] INGEST source="docs/adr/" pages_updated=15 pages_created=6 mode=append topic=vague-2-hexagone-tests-events-services-plateforme files=22
- [2026-09-12T10:20:00Z] INGEST source="C:/Users/djden/.cursor/projects/c-Users-djden-source-repos-AIForAll/agent-transcripts/6de9b375-2f3a-4301-9342-b9a00323c9a8/6de9b375-2f3a-4301-9342-b9a00323c9a8.jsonl" pages_updated=4 pages_created=6 mode=append topic=chat-adr-retroactives
- [2026-09-13T10:25:00Z] WIKI_UPDATE project=aiforall pages_updated=14 pages_created=1 source_cwd=C:/Users/djden/source/repos/AIForAll last_commit_synced=7455ee55abc4acec223a78c4d5bfeced5bb680f7 topic=apparatus-p2-partial-head-clean-wt vault="obsidian/AI FOR ALL" note="working-tree-clean P2-in-HEAD"
- [2026-09-13T10:25:00Z] INGEST source="docs/adr/0006-apparatus-p2-reconciliation-in-process.md" pages_updated=14 pages_created=1 mode=append topic=apparatus-p2-partial files=27_new+6_hash
- [2026-09-13T10:25:00Z] CLAUDE_HISTORY_INGEST projects=1 conversations=2 pages_updated=2 pages_created=1 mode=append source=cursor-transcripts parents=cd391d48,a5acce59 subagents_skipped=true
- [2026-09-17T10:55:00Z] WIKI_UPDATE project=aiforall pages_updated=16 pages_created=8 source_cwd=C:/Users/djden/source/repos/AIForAll last_commit_synced=e978cd0db05bb5d5443bc58a8e44c2a4751f8095 topic=lazaret-p3-partial-architecte-p2-implemented vault="obsidian/AI FOR ALL"
- [2026-09-17T10:55:00Z] INGEST source="docs/adr/0007-apparatus-p3-capability-boundary-after-accept.md" pages_updated=8 pages_created=6 mode=append topic=apparatus-p3-lazaret
- [2026-09-17T10:55:00Z] CLAUDE_HISTORY_INGEST projects=1 conversations=9 pages_updated=6 pages_created=2 mode=append source=cursor-transcripts parents=4f3bb8d7,a340bab3,0f84c7ec,03d5f1f8,90c57f76,ff6a8f77,cd391d48,804c422a,a5acce59 subagents_skipped=true since=2026-09-13T10:25:00Z
- [2026-09-17T12:57:00Z] QUERY query="ajouts récents Apparatus et Lazaret vs CI Manifesto validation" result_pages=6 mode=normal escalated=false
- [2026-09-18T13:30:00Z] QUERY query="ajouts récents Paravretius et Lazaret vs CI Manifesto validation run 35266261797" result_pages=6 mode=normal escalated=false
- [2026-09-18T13:45:00Z] WIKI_UPDATE project=aiforall pages_updated=10 pages_created=2 source_cwd=C:/Users/djden/source/repos/AIForAll last_commit_synced=9e85edd92a0f4e2007a75ebdb3c8d3ef9c29465a vault="obsidian/AI FOR ALL"
- [2026-09-20T10:35:00Z] WIKI_UPDATE project=aiforall pages_updated=19 pages_created=2 source_cwd=C:/Users/djden/source/repos/AIForAll last_commit_synced=a27ea5bf9b53bb6fde9e9da6a267f84f2e927333 vault="obsidian/AI FOR ALL"
- [2026-09-20T10:35:00Z] DATA_INGEST source=cursor-transcripts format=jsonl pages_updated=19 pages_created=2 mode=append subagents_included=true conversations=489
- [2026-09-20T10:35:00Z] CLAUDE_HISTORY_INGEST source=cursor-transcripts mode=append subagents_included=true conversations=489 pages_updated=19 pages_created=2 parents_new=75 nested_new=411 unchanged=48
- [2026-09-20T10:35:00Z] QMD_UPDATE collection=aiforall-wiki files_new=4 files_updated=24 files_unchanged=197 embed_chunks=117 embed_docs=28
- [2026-09-20T15:55:00Z] INGEST source="docs/adr/0008-apparatus-p4-k8s-isolation-outside-manifesto.md" pages_updated=8 pages_created=0 mode=append topic=adr-0008-accepted-unimplemented
- [2026-09-20T15:55:00Z] INGEST source="docs/adr/0008-app01-reconciliation.md" pages_updated=2 pages_created=1 mode=append topic=app01-reconciliation-methode
- [2026-09-20T15:55:00Z] INGEST source="docs/adr/0007-closeout.md" pages_updated=4 pages_created=1 mode=append topic=adec-closeout
- [2026-09-20T15:55:00Z] INGEST source="docs/apparatus-p4-implementation-prompt.md" pages_updated=2 pages_created=1 mode=append topic=p4-prompt
- [2026-09-20T15:55:00Z] INGEST source="docs/adr/0004-apparatus-capability-gateway.md" pages_updated=3 pages_created=0 mode=append topic=app05-ab-implemented
- [2026-09-20T15:55:00Z] INGEST source="docs/adr/0007-apparatus-p3-capability-boundary-after-accept.md" pages_updated=4 pages_created=0 mode=append topic=0007-implemented-adec
- [2026-09-20T15:55:00Z] INGEST source="docs/adr/README.md" pages_updated=3 pages_created=0 mode=append topic=vague1-0008
- [2026-09-20T15:55:00Z] WIKI_UPDATE project=aiforall pages_updated=13 pages_created=3 source_cwd=C:/Users/djden/source/repos/AIForAll last_commit_synced=a27ea5bf9b53bb6fde9e9da6a267f84f2e927333 vault="obsidian/AI FOR ALL" topic=append-0008-closeout-p4-prompt skipped_rs=1 skipped_other_new=168 skipped_other_mod=15 qmd=skip
- [2026-09-20T16:15:00Z] QUERY query="IAM identity providers GitHub GitLab common auth contract future extraction" result_pages=8 mode=normal escalated=false
- [2026-09-22T06:55:00Z] INGEST source="C:/Users/djden/.cursor/projects/c-Users-djden-source-repos-AIForAll/agent-transcripts" pages_updated=18 pages_created=3 mode=append conversations=10 parents_new=9 parents_changed=1 nested_new_or_changed=105 since=2026-09-20T10:35:00Z
- [2026-09-22T06:55:00Z] CLAUDE_HISTORY_INGEST source=cursor-transcripts mode=append subagents_included=true conversations=10 pages_updated=18 pages_created=3 vault="obsidian/AI FOR ALL" topic=p4-core-operator-idp-otlp
- [2026-09-22T06:55:00Z] WIKI_UPDATE project=aiforall pages_updated=18 pages_created=3 source_cwd=C:/Users/djden/source/repos/AIForAll vault="obsidian/AI FOR ALL" topic=chat-since-2026-09-20T10:35Z qmd=skip
- [2026-09-22T12:49:00Z] WIKI_UPDATE project=iamrusty pages_updated=11 pages_created=0 source_cwd=C:/Users/djden/source/repos/AIForAll topic=iam-idp-s5-s6-implemented
- [2026-09-27T09:20:00Z] INGEST source="C:/Users/djden/.cursor/projects/c-Users-djden-source-repos-AIForAll/agent-transcripts" pages_updated=20 pages_created=4 mode=append parents_touched=28 nested_touched=237 adr_sources=54 added=317 updated=2 since=2026-09-22T06:55:00Z skipped_current_session=91f31192
- [2026-09-27T09:20:00Z] WIKI_UPDATE project=aiforall pages_updated=20 pages_created=4 source_cwd=C:/Users/djden/source/repos/AIForAll last_commit_synced=2473baa7a54595931a4eff76a33431f56776db20 vault="obsidian/AI FOR ALL" topic=jwt-0304-gold-0605-idp-connect qmd=skip
- [2026-09-29T14:45:00Z] INGEST source="cursor-session-mesh-0308" pages_updated=5 pages_created=2 mode=append topic=mesh-ext-authz-e2e vault="obsidian/AI FOR ALL"
- [2026-10-01T16:45:00Z] INGEST source="C:/Users/djden/.cursor/projects/c-Users-djden-source-repos-AIForAll/agent-transcripts/23daa0aa-3a66-4665-8db4-80c94e4e20a7/23daa0aa-3a66-4665-8db4-80c94e4e20a7.jsonl" pages_updated=12 pages_created=5 mode=append topic=mesh-0308-gateway-trust vault="obsidian/AI FOR ALL"
- [2026-10-01T16:45:00Z] WIKI_UPDATE project=aiforall pages_updated=12 pages_created=5 source_cwd=C:/Users/djden/source/repos/AIForAll last_commit_synced=2473baa7a54595931a4eff76a33431f56776db20 vault="obsidian/AI FOR ALL" topic=mesh-authn-jwt-0308-s7 qmd=skip note=working-tree-uncommitted
- [2026-10-01T16:55:00Z] QMD_UPDATE collection=aiforall-wiki files_new=7 files_updated=12 files_unchanged=235 embed_chunks=89 embed_docs=19
- [2026-10-02T14:55:00Z] INGEST source="cursor-session-mesh-0308-close" pages_updated=5 pages_created=2 mode=append topic=mesh-kind-e2e-channels vault="obsidian/AI FOR ALL"
- [2026-10-02T14:55:00Z] WIKI_UPDATE project=aiforall pages_updated=5 pages_created=2 source_cwd=C:/Users/djden/source/repos/AIForAll vault="obsidian/AI FOR ALL" topic=0308-amendment-kind-e2e note=working-tree-uncommitted
- [2026-10-02T15:00:00Z] QMD_UPDATE collection=aiforall-wiki files_new=2 files_updated=7 files_unchanged=247 embed_chunks=59 embed_docs=9 note=qmd-update-scans-all-collections ff8-wiki-side=2new-2updated





- [2026-10-03T15:10:00Z] INGEST source="opencode-conversation-2026-10-03-0308-closure" pages_updated=3 pages_created=6 mode=append topic=adr0308-proof-runtime-lifecycle vault="obsidian/AI FOR ALL"
- [2026-10-03T15:10:00Z] WIKI_SYNC project=aiforall last_commit_synced=043c7282d6f3d0434a7a0221dd6aaca4ee8d0cb0 note="preuve 0308 verte 35 OK ; migration Hive role_permissions ; runtime local arrete +8,5 Go ; gitlink rustycog dirty (pas de push)"
- [2026-10-03T15:14:00Z] QMD_UPDATE collection=aiforall-wiki files_new=6 files_updated=4 embed_chunks=65 embed_docs=10

- [2026-10-18T12:10:41.917812+00:00] DATA_INGEST project=aiforall native_sessions=19 exported_messages=792 evidence_files=50 pages_created=1 pages_updated=3 taxonomy=absent-existing-tags scope=mission-only
- [2026-10-18T17:39:25Z] DATA_INGEST project=aiforall scope=m6-proof-hardening-only native_sessions=10 exported_messages=1006 evidence_files=73 pages_created=1 pages_updated=4 source_type=native_mission_bundle inventory_sha256=4b224f7cf12142ed3921111bcbf7976d33d21663c992d0dfda16fa68646ecefb hidden_reasoning_and_tool_payload=excluded taxonomy=absent-existing-tags obsidian_cli=unavailable-filesystem-fallback
- [2026-10-18T17:39:25Z] LESSONS_PROMOTED project=aiforall agent_entry=AGENTS.md skill=aiforall-test-evidence rules=agent-handoff,infra-safety local_m6_replacements=accepted-not-production no_runtime_started=true
- [2026-10-18] ARCHIVE_VERIFIED project=aiforall files=83 messages=1006 sessions=10 evidence=73 yaml_pages=5 links=valid private_kubeconfig=absent lessons_commit=80918ca wiki_changes=local-only no_push=true qmd_global_reindex=false
- [2026-10-19T11:00:00+00:00] DATA_INGEST project=aiforall scope=ops-kind-runtime-validation-separation-only native_sessions=1 subagent_sessions=12 exported_messages=700 evidence_files=ledger+2review_briefings pages_created=3 pages_updated=0 taxonomy=existing-tags sources=7 committed_artifacts=mission_doc+contracts+qa_plan review_verdicts=BLOCK-then-PASS flakes_documented=2 debts_ratified=1 it_packages=5-of-5 runtime_not_started=true

- [2026-10-27T19:27:11Z] INGEST source="_sources/opencode-telegraph-outbox-20261027/inventory.json" project=aiforall pages_created=5 pages_updated=8 navigation_updated=1 mode=append sources_snapshotted=14 native_sessions_exported=0 scope=lead-ledger-and-written-subagent-deliveries inventory_sha256=86808ce625f1cc28880f8a19e23f76ac44b61e95b4b65ec335b9d127218c2e52 hidden_reasoning=false raw_tool_logs=false taxonomy=absent-existing-tags obsidian_cli=unavailable-filesystem-fallback no_runtime_started=true

- [2026-10-29] INGEST sources="docs/contracts/20261029-auth-security-qualified-state.md;docs/adr/0504-validation-fonctionnelle-linux-k6.md;docs/contracts/k6-functional-linux.md;docs/missions/20261029-k6-recherche-et-enchainement.md" project=aiforall pages_created=2 pages_updated=2 navigation_updated=1 mode=append content_hashes=sha256 manifest=true native_sessions_exported=0 scope=session-decisions-and-canonical-written-subagent-conclusions hidden_reasoning=false raw_tool_logs=false taxonomy=absent-existing-tags no_runtime_started=true k6=proposed-unimplemented

- [2026-10-29] INGEST sources="docs/reviews/20261029-auth-security-final-evidence.md;docs/missions/20261029-auth-security-publication.md" project=aiforall pages_created=0 pages_updated=1 mode=append content_hashes=sha256 scope=durable-review-conclusions-and-worktree-integration-decisions raw_tool_logs=false no_runtime_started=true

- [2026-10-29] INGEST sources="docs/reviews/20261029-authz-proposals-carried-forward.md;docs/reviews/20261029-worktree-consolidation.md;docs/missions/20261029-auth-security-publication.md" project=aiforall sources_new=2 sources_updated=1 pages_created=0 pages_updated=1 mode=append content_hashes=sha256 scope=worktree-conservation-review-and-nonnormative-proposals no_runtime_started=true

- [2026-10-29] INGEST sources="docs/reviews/20261029-worktree-consolidation.md;docs/missions/20261029-auth-security-publication.md" project=aiforall sources_new=0 sources_updated=2 pages_created=0 pages_updated=1 mode=append content_hashes=sha256 scope=native-mission-archival-confirmed owned_worktrees_remaining=0 no_runtime_started=true

- [2026-10-31T10:33:52.784Z] INGEST sources="k6 Windows contracts, guide, mission1, reports99/106/107 and WSL archive README" project=aiforall sources_new=9 sources_updated=2 pages_created=0 pages_updated=6 navigation_updated=2 mode=append content_hashes=sha256 source_commit=410d8168bbb5344c2d831475829a6c6319c34322 scope=written-k6-proof-and-closeout-only native_sessions_exported=0 hidden_reasoning=false raw_tool_logs=false taxonomy=absent-existing-tags-preserved obsidian_cli=not-running-filesystem-fallback qmd_index_refresh=not_requested no_runtime_started=true
- [2026-10-31T10:33:52.784Z] CONTEXT_INGEST source="k6 closed mission; two retained backup scripts and associated visible results" mode=inspect scripts_inspected=2 candidates_created=0 candidates_promoted=0 catalog_changed=false historical_scripts_reexecuted=false exhaustive_native_trace=false

- [2026-10-31] INGEST source="docs/missions/20261031-k6-auth-handover.md" project=aiforall sources_new=1 pages_created=0 pages_updated=2 navigation_updated=1 mode=append content_hashes=sha256 scope=auth-mission-stopped-no-live-auth-pass taxonomy=absent-existing-tags-preserved native_sessions_exported=0 no_runtime_started=true
- [2026-10-31] CONTEXT_INGEST source="stopped k6 auth mission; retained operator scripts and visible associated results" mode=inspect candidates_created=0 candidates_promoted=0 catalog_changed=false historical_scripts_reexecuted=false exhaustive_native_trace=false reason="mutating campaign operators excluded; decoding/classification/inventory comparison already covered by validated helpers"

- [2026-11-08T14:43:13Z] INGEST source="docs/history/ops-oauthconnect-20261108/;docs/missions/20261108-ops-oauthconnect.md;scoped ops sources" project=aiforall mode=append sources_new=12 sources_modified=0 pages_created=3 pages_updated=9 content_hashes=sha256 manifest=true source_commit=1866517e88ea40949574b2baa2e6da45d4b34bd1 native_sessions=2 messages_before_boundary=175 boundary=2026-11-08T14:32:54.690Z native_message_pages=5 direct_child_inventory_pages=2 hidden_reasoning=false raw_tool_logs=false private_projections_published=false scope="current root and independent infra-verifier; no replay of prior IAM leaves; HTTPS choice and static/live distinction preserved" taxonomy=absent-existing-tags obsidian_cli=not-running-filesystem-fallback qmd_refresh=false no_runtime_started=true full_project_sync=false
- [2026-11-08T14:43:13Z] CROSS_LINK scope="12 touched wiki pages only" pages_scanned=12 links_added=36 pages_modified=12 new_pages_without_incoming_links=0 confidence="explicit names and canonical responsibilities; no weak speculative links" baseline_broken_targets=3
- [2026-11-08T14:43:13Z] TAG_AUDIT scope="12 touched wiki pages only" tags_normalized=0 unknown_tags=0 pages_modified=12 taxonomy="absent; only tags already used by related pages retained; no global taxonomy created"
- [2026-11-08T14:43:13Z] INDEX_LIMIT scope="aiforall-wiki new OAuthConnect ops pages" qmd_refresh=false reason="previously inspected installed update paths call clearCache, forbidden by local policy; no global configuration/cache/index mutation; file ingest complete, new search results may lag"

- [2026-11-12T16:45:10Z] DATA_INGEST project=aiforall source="docs/history/iac-k6-qa-20261112/" source_commit=24d2a527ed1332d623a94e9c4b0e5127315e98ea mode=append sources_new=14 sources_modified=0 pages_created=3 pages_updated=8 native_sessions=23 direct_children=22 further_descendants=0 user_assistant_messages=3209 visible_records_private=636 boundary=2026-11-12T16:33:38.370Z native_message_pages=114 child_inventory_pages=24 reasoning_parts_excluded=6253 tool_parts_excluded=4068 private_projections_published=false raw_tool_logs=false scope="IaC and native Kind; three k6 scenarios qualified at54a19ba; conservative Python cleanup; fixture-first skills; QA proportionality; historical reviews and live proof kept distinct" obsidian_cli=not-running-filesystem-fallback runtime_started=false full_project_sync=false
- [2026-11-12T16:45:10Z] CROSS_LINK scope="10 content/navigation pages touched plus append-only log" new_pages=3 strategy="merge existing k6/runtime/harness notes; link reference, procedure and QA concept from project and area indexes" global_vault_rewrite=false
- [2026-11-12T16:45:10Z] TAG_AUDIT scope="touched pages only" taxonomy="absent; existing related tags reused" tags_normalized=0 new_tags_added=0
- [2026-11-12T16:45:10Z] INDEX_LIMIT scope="aiforall-wiki ingestion IaC/k6/QA" qmd_refresh=false reason="No index/cache/model/global configuration mutation during this ingest; indexed retrieval may lag updated markdown" file_ingest_complete=true

- [2026-11-13] DATA_INGEST project=aiforall source="docs/history/ci-k6-reporting-20261113/" mode=append root=ses_e2f50a8f4ffegiKcR00QyAu8Tb native_sessions=5 direct_children=4 further_descendants=0 native_messages=1519 visible_records=287 child_inventory_pages_exhausted=6 sources_new=3 pages_created=3 pages_updated=4 source_commit=7e7fc9656a84e8ecc843fc09af58c75c196e55ea boundary=msg_1d61a435a001lMwCrquAvZa46s reasoning_parts_excluded=2064 tool_parts_excluded=1538 private_projections_published=false scope="Rust pin; CI gates; IAM/OAuth catalogue and exact oracles; Ubuntu bundles; Chromium diagnostics; manual and automatic E2E; Allure/Pages; independent reviews" CI_global_green=false Manifesto_IT_unresolved=true runtime_started=false full_project_sync=false
- [2026-11-13] CROSS_LINK scope="seven touched wiki files" new_pages=3 strategy="session reference, functional catalogue and reporting linked from index/project/k6 concept" taxonomy="absent; existing tags reused" obsidian_cli="not running; file patch fallback" raw_tool_logs=false hidden_reasoning=false
- [2026-11-13] INDEX_PLAN collection=aiforall-wiki files=7 method="native QMD per-document content/document/FTS indexing" clearCache=false cleanup=false deactivation=false model_configuration_changed=false verification=pending
- [2026-11-13] INDEX_VERIFIED collection=aiforall-wiki files=7 new_pages=3 updated_pages=4 method="QMD native insertContent/updateDocument/insertDocument with transaction and existing DB/root verification" clearCache=false cache_rows_before=0 cache_rows_after=0 cleanup=false deactivation=false MCP_query_get=true session_docid=5e0500 embeddings="77 chunks/7 documents/7s, existing embeddinggemma-300M configuration" raw_sources_indexed=false other_collections_changed=false

- [2026-12-19T18:05:00Z] WIKI_UPDATE project=aiforall source_commit=737d2089 rustycog_commit=3c712be pages_created=1 pages_updated=3 scope="CI flakiness root causes (k6 single-IP 429, browser-oauth 25ms fallback spacing, LocalStack 3.0.2 exit 245, vitest-v8 negative BRDA) and Sonar S3699/Web coverage (PR #149, rustycog #9)" full_project_sync=false
- [2026-12-19T18:05:00Z] INDEX_VERIFIED collection=aiforall-wiki new_pages=1 updated_pages=3 method="guarded reindexCollection (clearCacheCalled=false, otherCollectionsUnchanged=true) + qmd embed -c aiforall-wiki (29 chunks/4 docs/6s)" docid=#be0bbd
- [2026-12-20T10:35:00Z] WIKI_UPDATE project=aiforall source_commit=767f146b rustycog_commit=3c712be pages_created=2 pages_updated=4 scope="CI test orchestration framework & 4 attested artifact custody flows (clippy-acquire-base, LPT coverage shards, non-instrumented k6 bundles, 3-shard Kind E2E non-mutating merge), SessionCheckpoint 50ms spacing with Argon2 opt-level=3, and PR #157 hosted benchmarks (full CI+Sonar 28m->17m28s, IAM max shard 14m36s->6m33s)" full_project_sync=false
- [2026-12-20T10:35:00Z] CROSS_LINK scope="6 touched wiki pages" new_pages=2 links_verify=true taxonomy="absent; canonical existing tags reused (<=5 per page)"
- [2026-12-20T15:58:00Z] WIKI_UPDATE project=aiforall source_commit=9c25f5e6 pages_created=2 pages_updated=10 scope="Organization creation, KMS references, project key rotation and backups, work sign-in, managed directory access, browser sessions and IAM password verification" full_project_sync=false
- [2026-12-20T15:58:00Z] CROSS_LINK scope="Company setup, work access and password protection linked from the vault, project and service indexes" taxonomy="No local taxonomy; reused existing organizations, security, architecture and iam tags" managed_stories_changed=false
- [2026-12-21T10:44:23Z] WIKI_UPDATE project=aiforall source_commit=7fa2b2d1 pages_created=1 pages_updated=9 full_project_sync=false scope="STORY-023: Samba AD sign-in and read-only imports, Kerberos browser SSO and fallback, effective withdrawal, organization keys and private project processing" evidence="CI 50779329933 and hosted k6 50780055391 on merge 9a8a267b; Microsoft interoperability remains unverified" source_cwd="."
- [2026-12-21T10:44:23Z] CROSS_LINK scope="Linked [[projects/aiforall/product-evidence/enterprise-access-and-protection|enterprise qualification evidence]] from the vault, project and product indexes and related concepts" taxonomy="Reused existing tags" managed_stories="Maintained separately through the Backlog CLI"

- [2026-12-24T13:15:00Z] WIKI_UPDATE project=aiforall base_commit=3e47796f branch=security/harden-core-and-kind-20261224 pages_created=1 pages_updated=4 full_project_sync=false scope="Core & Kind security hardening wave: legacy path-token invite removal, fail-closed ext-authz issuer, Lazaret mTLS enrollment nonces, S2S PeerSanGuard + 1h Kind PKI, <300s step_up_verified_at end-to-end, and Kind/Helm PSS restricted + Redis ACL + TLSv1.3 hardening" evidence="ops/ci/preflight.py PASS locally; hosted CI/k6 pending PR checks" source_cwd="."
- [2026-12-24T13:15:00Z] CROSS_LINK scope="5 touched wiki files" new_pages=1 links_verify=true taxonomy="No local taxonomy; reused existing security, rust, kubernetes, dpop, reference tags" managed_stories="Untouched (Backlog CLI only)"
