---
title: >-
  Manifesto
category: project
tags: [projects, orchestration, blueprint, visibility/internal]
sources:
  - docs/contracts/organization-custody.md
  - docs/contracts/controlled-directory-provisioning.md
  - services/Manifesto/application/src/usecase/project/protection.rs
  - "C:/Users/djden/.codex/attachments/486d0052-5759-4277-bcc1-9f209ce353d4/pasted-text.txt"
  - services/Manifesto/README.md
  - services/Manifesto/SETUP.md
  - services/Manifesto/IMPLEMENTATION_STATUS.md
  - services/Manifesto/src/main.rs
  - services/Manifesto/setup/src/app.rs
  - services/Manifesto/http/src/lib.rs
  - services/Manifesto/application/src/command/factory.rs
  - services/Manifesto/configuration/src/lib.rs
  - services/Manifesto/tests/common.rs
  - services/Manifesto/docs/rustycog-service-build-guide.md
  - services/Manifesto/docs/rustycog-hexagonal-web-service-guide.md
  - services/Manifesto/docs/rustycog-implementation-and-usage-guide.md
  - docs/adr/0401-manifesto-projets-composants-acl-cas.md
  - docs/adr/0007-closeout.md
  - docs/adr/0008-apparatus-p4-k8s-isolation-outside-manifesto.md
summary: >-
  Manifesto owns projects, components and project permissions. Hive protects organization project text; current access and recovery precede pagination.
provenance:
  extracted: 0.76
  inferred: 0.22
  ambiguous: 0.02
created: 2026-04-14T16:54:59.5971424Z
updated: 2026-12-20
---

# Manifesto

## Indexes

- [[projects/manifesto/concepts/index]] — concepts
- [[projects/manifesto/skills/index]] — skills
- [[projects/manifesto/references/index]] — references

Manifesto is the project-management service for oodhive. Use `[[projects/rustycog/references/index]]` for the shared service shell and crate behavior; use this page and the linked Manifesto references for the project-domain rules, service-specific wiring, and current runtime truth.

## RustyCog Baseline

- `[[projects/rustycog/references/index]]` is the canonical map for the shared command, config, HTTP, permissions, DB, event, and testing crates that Manifesto composes.
- `[[references/rustycog-service-construction]]` and `[[skills/building-rustycog-services]]` describe the default RustyCog service assembly flow that Manifesto follows with project-specific additions.
- Read `[[projects/rustycog/references/rustycog-command]]`, `[[projects/rustycog/references/rustycog-config]]`, `[[projects/rustycog/references/rustycog-http]]`, `[[projects/rustycog/references/rustycog-permission]]`, and `[[projects/rustycog/references/rustycog-testing]]` for the shared baseline that this project specializes.

## Service-Specific Differences

- Manifesto treats projects as assemblies of independently implemented components with their own lifecycle, visibility, and configuration flow.
- The composition root is recognizably RustyCog-shaped, but Manifesto adds project-, component-, and member-scoped permission fetchers plus its own `ManifestoCommandRegistryFactory`.
- Platform users authenticate through bound browser sessions. For [[projects/aiforall/concepts/organization-project-protection|protected projects]], Manifesto commits the reference and settlement decision with the project revision. Hive publishes the encrypted name and description after confirmation. Public visibility is refused for organization content.
- Public project/component resource reads use optional-auth routes plus a world-read use-case gate; private reads still require real access. Create-as-public and a later flip to public write `viewer@user:*`. `publish` does not — see [[projects/manifesto/concepts/org-owned-visibility-and-participation-limits]].
- Authenticated `GET /api/projects` applies [[projects/aiforall/concepts/enterprise-ldap-sign-in|current directory decisions]] and recovers authorized content before counts, offsets and continuation. A confirmed withdrawal also blocks direct access.
- Public self-join grants direct project read access (`POST /api/projects/{id}/join`). See [[projects/manifesto/concepts/immediate-membership-acl]] for direct membership.
- Component catalog integration is fail-closed.
- Component add/remove now treats component-instance ACL sync as part of the same consistency boundary and fails instead of silently drifting state.
- Apparatus status consumption is wired into startup when queue config resolves to a real consumer, while checked-in local/test configs keep queues disabled by default.
- `ComponentResponse.endpoint` and `access_token` still remain unset, so component provisioning handoff is the main product boundary that is still deliberately narrow.
- Partial project/member/component writes use [[concepts/optional-field-update]] (`FieldUpdate::Unchanged` vs `Set`) instead of nested `Option`.
- Manifesto remains the golden-path scaffold in [[concepts/architecture-coherence-across-services]] (logging désormais `setup_logging`, ADR 0100).

## Apparatus

Le rationnel reste [[projects/manifesto/concepts/apparatus-platform]]. **P0** : [[projects/manifesto/concepts/apparatus-p0-contracts]]. **P1** persistance : [[projects/manifesto/concepts/apparatus-p1-persistence]]. **P2** réconciliation in-process (**Implemented**) : [[projects/manifesto/concepts/apparatus-p2-reconciliation]]. **P3** frontière = [[projects/lazaret/lazaret]] (**Implemented**, A-DEC 2026-09-20). Moteur P4 = [[projects/manifesto/decisions/0008-apparatus-p4-k8s]] (**Accepted / Implemented**, Kind V1, crate [[projects/manifesto/concepts/apparatus-p4-operator]]). Gates préprod : [[projects/manifesto/decisions/0009-0011-gates-preprod]]. Factory / host restent hors livré (ADR 0406). Zéro token `k8s` sous `services/Manifesto/*/src`.

Les ADR vague 1 0001–0008 sont **Accepted** ([[projects/manifesto/decisions/index]]). Réalité : **0001 Partial**, 0002–0008 Implemented. 0009/0010 et le mécanisme Serving/KPA 0012 restent Proposed / Unimplemented ; 0011 est **Rejected**, historique conservé. Aucune clôture pré-prod globale. Photographie service : ADR 0401 — [[projects/aiforall/decisions/0400-services-runtime]].

## Related

- [[projects/rustycog/references/index]] - Canonical shared framework map that the service pages below build on.
- [[references/rustycog-service-construction]] - Generic RustyCog construction flow that Manifesto specializes.
- [[projects/manifesto/concepts/project-ownership-and-publication-lifecycle]] - Ownership bootstrap, defaults, and publish/archive transitions.
- [[projects/manifesto/concepts/org-owned-visibility-and-participation-limits]] - Org-owned visibility, join, list/GET, publish vs public.
- [[projects/manifesto/concepts/immediate-membership-acl]] - DB membership gate and Suspended matrix.
- [[projects/manifesto/concepts/membership-restore-and-cas]] - Grace restore, owner CAS, outbox in the same UoW.
- [[projects/manifesto/concepts/component-instance-permissions]] - Generic versus per-instance component permission model.
- [[projects/manifesto/concepts/component-catalog-and-fallback-adapter]] - External component catalog integration and fail-closed behavior.
- [[projects/manifesto/references/manifesto-entity-model]] - Project, component, membership, and project-scoped RBAC entities.
- [[projects/manifesto/references/manifesto-api-and-permission-flows]] - Live route and permission behavior.
- [[projects/manifesto/references/manifesto-event-model]] - Events emitted and consumed by the service.
- [[projects/manifesto/references/manifesto-runtime-and-configuration]] - `MANIFESTO_*` config loading, queue posture, and runtime wiring.
- [[projects/manifesto/references/manifesto-testing-and-fixtures]] - DB-backed API harness plus focused runtime/auth/client tests.
- [[projects/manifesto/skills/extending-manifesto-project-service]] - Practical workflow for adding commands, routes, permissions, events, and tests.
- [[projects/lazaret/lazaret]] - P3 capability boundary; Manifesto remains owner of the binding snapshot.

## Open Questions

- Later work: L-PARTNERSHIP remains open on [[projects/manifesto/concepts/org-owned-visibility-and-participation-limits]]. Join, Internal, immediate ACL, and restore/CAS shipped 2026-09.
- Apparatus : P2 Implemented ; P3 Lazaret Partial dans `e978cd0`. P4+ Factory/K8s. Plan : [[projects/manifesto/references/apparatus-implementation-plan]]. ADR 0406.
- If queue-backed operation becomes more common outside local/test, should the checked-in config examples start surfacing explicit broker settings?

## Sources

- [[projects/manifesto/references/manifesto-service]] — Product model, runtime wiring, and project-service ADR summary
- [[projects/rustycog/references/index]] — Shared crate-level baseline for the runtime this service specializes
- [[references/rustycog-service-construction]] — Manifesto-authored RustyCog build and wiring guides
- [[skills/building-rustycog-services]] — Practical workflow distilled from those guides
