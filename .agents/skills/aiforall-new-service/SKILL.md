---
name: aiforall-new-service
description: >-
  Platform checklist for adding a new oodhive RustyCog service (not just the
  Manifesto crate slice): events crate, OpenFGA model, sentinel-sync translator,
  docker-compose, oodhive-monolith nest, SERVICE_PREFIX, credential boundaries,
  `*OutboundOverrides`. Use when scaffolding a new bounded context,
  registering a service in the monolith or compose file, adding
  hive-events-style contracts, wiring a new OpenFGA type, or adding a
  cross-hexagon outbound port (HTTP vs InProcess, ADR 0104).
---

# New oodhive service (platform)

Crate shape lives in `.agents/skills/rustycog/references/building-rustycog-services.md`.
This skill is the **workspace wiring**. Human how-to: `docs/guides/nouveau-service.md`.

## When to use

- User asks to add a service beside Hive / Manifesto / Telegraph / IAM.
- Touching `runtime/monolith/src/routes.rs`, root `docker-compose.yml`, `ops/openfga/model.fga`, or `workers/sentinel-sync/src/translator/`.
- Adding a `*-events` crate or a new `SERVICE_PREFIX`.
- Adding a cross-hexagon outbound port (`*OutboundOverrides`, ADR 0104).

## Checklist (in order)

1. Vertical slice (domain → http → setup) like Manifesto. `SERVICE_PREFIX`, `create_router`, `create_prefixed_router`, `start_background_tasks` / `stop_background_tasks`.
2. Identify public browser, workload, and isolated test credential boundaries. Follow [ADR 0417](../../../docs/adr/0417-browser-only-platform-user-access.md) for public platform users.
3. New AuthZ type? Edit `ops/openfga/model.fga` + regenerate `ops/openfga/model.json`. Routes: `.authenticated()` then `with_permission_on` / `with_permission_on_param`.
4. `foo-events` workspace member. If the event changes FGA: translator module + register in `workers/sentinel-sync/src/main.rs`. Unknown events are silent no-ops.
5. `[queue.queues]` → physical queues (`sentinel-sync-events` or `telegraph-events`). Default `enabled = false`.
6. `MonolithRouters` + `.nest(foo_http::SERVICE_PREFIX, …)` in `runtime/monolith/src/routes.rs`. Do not call service `run()`.
7. Cross-hexagon outbound port? Field on the consumer `*OutboundOverrides` bag; InProcess bridge only in `runtime/monolith/`. Canonical: `.agents/skills/rustycog/references/outbound-overrides.md` (ADR 0104). Do not put `EventPublisher` in that bag.
8. Root `Cargo.toml` members, `docker-compose.yml` service + `create-databases` (`foo_dev`), host port ≥ 8084.
9. `tests/common.rs` returns a **prefixed** base URL. Use `TestOpenFga::allow` as needed. Use `create_jwt_token` only for isolated bearer fixtures whose test profile supports it.
10. Service README + `docs/services/<name>.md`.

## Forbidden

- Unprefixed standalone routes that diverge from monolith nests.
- Public platform-user bearer routes or treating isolated bearer tests as proof of browser admission.
- OpenFGA `object_type` not in `model.fga`.
- Domain event that should move AuthZ with no translator arm.
- Re-declaring `#[path = "fixtures/mod.rs"]` in every `*_test.rs`.
- DI / `HashMap` / consumer→provider crate / config `in_process` for outbound adapters (ADR 0104).

## Related

- `docs/guides/nouveau-service.md`
- `docs/platform/overview.md`
- `.agents/skills/rustycog/SKILL.md`
- `.agents/skills/rustycog/references/outbound-overrides.md` (ADR 0104)
