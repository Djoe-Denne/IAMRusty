---
title: >-
  Projects Index
category: navigation
tags: [index, projects, navigation]
summary: >-
  Navigate the service hubs, shared RustyCog baseline, organization protection, managed sign-in and directory access evidence.
provenance:
  extracted: 0.9
  inferred: 0.08
  ambiguous: 0.02
updated: 2026-12-21
sources:
  - projects/aiforall/product-evidence/enterprise-access-and-protection.md
  - projects/aiforall/concepts/organization-project-protection.md
  - projects/aiforall/concepts/enterprise-ldap-sign-in.md
  - projects/iamrusty/concepts/password-verification-and-rotation.md
  - docs/adr/0413-oauthconnect-multi-instances-profils.md
  - _sources/opencode-workconnect-provisioning-20261219/inventory.json
---

# Projects Index

Use this page to navigate service hubs. Each project page links to its local concepts, skills, and references.

## Service Hubs

- [[projects/oauthconnect/oauthconnect]] — authenticator OAuth/OIDC multi-instances ; clés/JWKS/rotation/TLS, service distinct des comptes IAM.

- [[projects/aiforall/aiforall|oodhive]] — Platform map and [[projects/aiforall/product-evidence/enterprise-access-and-protection|enterprise access and protection evidence]] across services.
- [[projects/hive/hive]] - Organization domain service and integration workflows.
- [[projects/hive-events/hive-events]] - Shared event contracts for the Hive domain.
- [[projects/iamrusty/iamrusty]] - IAM and OAuth service architecture and runtime notes.
- [[projects/manifesto/manifesto]] - Project orchestration service and RustyCog blueprint docs.
- [[projects/lazaret/lazaret]] - P3 capability and data boundary (partial, ADR-0007).
- [[projects/telegraph/telegraph]] - Event-driven communication and notification service.
- [[projects/rustycog/rustycog]] - Shared Rust SDK and workspace building blocks.
- [[projects/sentinel-sync/sentinel-sync]] - Centralized OpenFGA authorization plus the event-to-tuple sync worker.

## Project Knowledge Areas

- Company administration: [[projects/aiforall/concepts/organization-project-protection|KMS and project recovery]] / [[projects/aiforall/concepts/enterprise-ldap-sign-in|work access]] / [[projects/iamrusty/concepts/password-verification-and-rotation|password protection]]
- oodhive: [[projects/aiforall/roadmap]] / [[projects/aiforall/concepts/index]] / [[projects/aiforall/decisions/index]] / [[projects/aiforall/skills/index]] / [[projects/aiforall/references/modular-monolith-runtime]] / [[projects/aiforall/references/cursor-history-2026-04-to-08]]
- oodhive delivery: [[projects/aiforall/references/session-workconnect-provisioning-20261219|STORY-029.02 session]] / [[projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219|nine agent contributions]]
- [[projects/iamrusty/concepts/index]] / [[projects/iamrusty/skills/index]] / [[projects/iamrusty/references/index]]
- [[projects/hive/concepts/index]] / [[projects/hive/skills/index]] / [[projects/hive/references/index]]
- [[projects/telegraph/concepts/index]] / [[projects/telegraph/skills/index]] / [[projects/telegraph/references/index]]
- [[projects/manifesto/concepts/index]] / [[projects/manifesto/skills/index]] / [[projects/manifesto/references/index]]
- [[projects/lazaret/concepts/index]] / [[projects/lazaret/skills/index]]
- [[projects/rustycog/references/index]]
