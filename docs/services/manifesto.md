# Manifesto

Projets, composants, membership projet. Service de référence pour scaffolder.

- Préfixe : `/manifesto` — compose : **8083**
- [Browser admission](../platform/authn-jwt.md) preserves the principal's
  issuer and subject. Access checks include current directory decisions.
  OpenFGA uses `project` and `component`; sentinel-sync projects public
  visibility independently of the `publish` lifecycle operation.
- [Organization projects](../functional/projet.md#protected-organization-projects)
  require Hive for protected names and descriptions. Configure the
  [private peer](../guides/enterprise-setup.md#connect-manifesto-to-hive)
  and preserve the [transactional publication decision](../contracts/organization-custody.md#project-publication-and-reconciliation)
  when retrying after an uncertain result.
- Events : `project_created` / `project_visibility_changed` / `project_published` / `project_archived` / membre / permission → `sentinel-sync-events` ; conso optionnelle `component_status_changed` (`source=managed` sans `binding_id` ignoré, T1 P2 2026-09-12)
- Collaborateur HTTP : catalogue composants (`service.component_service`)

## Apparatus P1 — persistance (2026-09-12)

Extension 1:1 `apparatus_bindings` sur `project_components.id` (`component_id` UUID UNIQUE FK CASCADE, `digest` VARCHAR(128) NULL, `source` CHECK legacy|managed). Fichiers : `services/Manifesto/migration/src/m20260912_000012_create_apparatus_bindings_table.rs`, `services/Manifesto/infra/src/apparatus_backfill.rs`, `apparatus_mapping.rs`, `apparatus_outbox.rs`, `transaction.rs`, `services/Manifesto/http/src/handlers/components.rs`.

- up/down : `cargo run -p manifesto-migration -- up` / `cargo run -p manifesto-migration -- down` (migration additive réversible, up/down/up verts, T1 8/8).
- Backfill explicite : `backfill_apparatus_legacy` (`INSERT...SELECT` legacy `ON CONFLICT DO NOTHING`), idempotent 2 runs, `component_type` non réécrit (T2 5/5). Consentement/génération non ajoutés (ADR dédiée avant P2).

Tests reproductibles (P1 36 = T1-T6 28/28 + mapping 5/5 + T7 3/3 ; P0.1 42/42) :

- Hygiène : `cargo fmt --all -- --check` ; `cargo check -p manifesto-migration` ; `cargo check -p manifesto-infra` ; `cargo clippy` ciblé.
- Contract/sans infra (P0.1) : `cargo test -p apparatus-contracts --features test-harness` (30) ; `cargo test -p apparatus-reference-kv` (12).
- Contract/unit (P1) : `cargo test -p manifesto-infra apparatus_mapping` (mapping injectif 5/5, `check_pairs_injective`, `APPARATUS_MAPPING_COLLISION` v1).
- DB Postgres testcontainer : `cargo test -p manifesto-service --test apparatus_p1_t1_migration -- --test-threads=1` ; `apparatus_p1_t2_backfill` ; `apparatus_p1_t3_collisions` (0 second UUID) ; `apparatus_p1_t4_outbox`.
- AuthZ OpenFGA réel : `cargo test -p manifesto-service --test apparatus_p1_t5_acl -- --test-threads=1` (grants inchangés, revoke→403 TTL0, 0 nouveau type FGA, FGA 5 types).
- HTTP live + wiremock : `cargo test -p manifesto-service --test apparatus_p1_t6_http -- --test-threads=1` (alias `?binding`, POST 7 clés, GET==POST, list `{data}`, 0 second UUID).
- Gate : `cargo test -p manifesto-service --test apparatus_p1_t7_gate -- --test-threads=1` + `grep` bloquants T7 (0 token P2, 0 `VALID`/`VERIFIED` quotés, 5 routes).

## Apparatus P2 — réconciliation in-process (2026-09-12)

ADR-0006 **Accepted**, Réalité Implemented. Pas de gateway / K8s / 202 / nouvel event.

```
cargo test -p manifesto-service --test apparatus_p2_t1_events -- --test-threads=1
cargo test -p manifesto-service --test apparatus_p2_t2_migration -- --test-threads=1
cargo test -p manifesto-service --test apparatus_p2_t3_persist -- --test-threads=1
cargo test -p manifesto-service --test apparatus_p2_t4_resume -- --test-threads=1
cargo test -p manifesto-service --test apparatus_p2_t5_tick -- --test-threads=1
cargo test -p manifesto-service --test apparatus_p2_t6_runtime -- --test-threads=1
cargo test -p manifesto-service --test apparatus_p2_t7_cleanup -- --test-threads=1
cargo test -p manifesto-service --test apparatus_p2_t7_gate -- --test-threads=1
```

## Docs

- [`services/Manifesto/README.md`](../../services/Manifesto/README.md), [`services/Manifesto/docs/`](../../services/Manifesto/docs/)
- [../functional/projet.md](../functional/projet.md)
- [../guides/nouveau-service.md](../guides/nouveau-service.md)
