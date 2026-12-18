---
id: STORY-024.01
title: Decide the enterprise sign-in boundary owned by oodhive
status: Done
assignee: []
created_date: '2026-12-12T15:59:50Z'
updated_date: '2026-12-18T16:28:19Z'
labels:
  - enterprise
  - technical
dependencies: []
documentation:
  - docs/adr/0407-contrat-authn-federee-vendor-neutral.md
  - docs/contracts/oauthconnect-multi-instances.md
  - docs/adr/0417-browser-only-platform-user-access.md
  - docs/adr/0200-it-infra-reelle-rustycog-testing.md
  - docs/adr/0201-mocks-http-sortant-seulement.md
  - docs/contracts/k6-scenario-registration.md
  - docs/adr/0419-enterprise-sign-in-bridge.md
  - docs/contracts/work-connect.md
  - docs/services/work-connect.md
parent_task_id: STORY-024
type: spike
ordinal: 57000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Compare first-party protocol adapters with a small oodhive-operated LDAP/SAML-to-OIDC bridge. Preserve ownership of the journey, account linking and policy. Do not require an additional third-party identity server. Use maintained protocol libraries rather than custom cryptography.

**Covers:** [STORY-024](story-024%20-%20Configure-work-sign-in-for-my-organization.md), E1–E3. **Relative effort:** M.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)

References: [Federated sign-in](../../../../../../docs/adr/0407-contrat-authn-federee-vendor-neutral.md) · [Provider profiles](../../../../../../docs/contracts/oauthconnect-multi-instances.md) · [Browser access](../../../../../../docs/adr/0417-browser-only-platform-user-access.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Trace each supported journey to an owner and document what can be reused, what is missing and what remains unverified against a pinned revision, including the enterprise OIDC path.
- [x] #2 E2 - Compare interoperability, deployment footprint, upgrade burden, library maintenance, operational cost and failure isolation. Record a proposed decision and unresolved choices before implementing either option.
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
### E1 — Exercise the protocol boundaries

Use real, disposable peers for interoperability and controlled doubles for specific failures. Start with OpenLDAP, SimpleSAMLphp and Dex. Run them separately first, then point the SAML IdP at the same LDAP directory to exercise both paths with the same synthetic workforce. Dex represents an enterprise OIDC issuer, not the proposed oodhive bridge. None of these test peers is a required production dependency.

**Candidate images.** Registry metadata checked on 2026-12-12. These are candidate pins, not evidence of a successful run. Select by digest, confirm the runner architecture and record the actual image used.

- **LDAP:** [OpenLDAP](https://github.com/osixia/container-openldap) — `osixia/openldap:2.6.15` ([manifest](https://hub.docker.com/v2/repositories/osixia/openldap/tags/2.6.15), `sha256:b804ae8b3f3e50be7315916e929ad7b21897a2f7eb3a482096967f509c61d264`). Exercise TLS, users, groups, membership changes and renames.
- **SAML 2.0:** [SimpleSAMLphp](https://simplesamlphp.org/docs/stable/simplesamlphp-idp.html) — [Cirrus image](https://github.com/cirrusidentity/docker-simplesamlphp) `cirrusid/simplesamlphp:v2.5.3.1.20261023T014150` ([manifest](https://hub.docker.com/v2/repositories/cirrusid/simplesamlphp/tags/v2.5.3.1.20261023T014150), `sha256:ae33d1faa5ce1ca0171ffb30916261bdb90bc4e734154db254c9735de8696240`). This tag lists Linux AMD64 and ARM64; the shorter `v2.5.3.1` tag listed only ARM64. Exercise metadata, signed assertions, oodhive-initiated browser redirects and trust-material rotation.
- **OIDC:** [Dex](https://dexidp.io/docs/getting-started/) — `dexidp/dex:v2.46.1` ([manifest](https://hub.docker.com/v2/repositories/dexidp/dex/tags/v2.46.1), `sha256:65b72ca0f4b0bf6d4ada84ec21da8851782563404ac7b8f926923d27ceced9ab`). Verify discovery, the browser return and stable issuer/subject identity.
- **AD compatibility:** [Samba AD DC](https://github.com/samba-in-kubernetes/samba-container#ad-dc) — `quay.io/samba.org/samba-ad-server:v0.10` ([release](https://github.com/samba-in-kubernetes/samba-container/releases/tag/v0.10), `sha256:325a5eca5b6094748572b041c8e74c76f32d0f896374796d31fe6e0592745b17`). Upstream requires privileges for filesystem attributes. Reserve this for a separately authorized, isolated lab outside routine CI. Check stable IDs, groups, renames and disabled users. Samba does not qualify Microsoft AD DS or managed Windows SSO; use Windows Server and a supported managed browser for those claims (STORY-025.01, STORY-028.01).

**Test layers and ownership**

1. Unit tests use in-memory doubles for explicit account linking, organization isolation and the separation between authentication and grants. Use [WireMock only for outbound HTTP](../../../../../../docs/adr/0201-mocks-http-sortant-seulement.md), for example timeouts, an unavailable provider or incomplete responses. Exercise directory interruptions with the directory fixture. Synchronization and group rules belong to STORY-029–031.
2. Follow the [real integration harness](../../../../../../docs/adr/0200-it-infra-reelle-rustycog-testing.md). Run Rust natively on Windows. Use real PostgreSQL and, where permissions are evaluated, real OpenFGA. Start typed fixtures on demand under the protocol owner's `tests/fixtures/{openldap,samba_ad,saml_idp,oidc}/`, with `testcontainer.rs` and synthetic `resources/`. Use dynamic ports, bounded protocol readiness checks, isolated test data and cleanup by recorded container ID on success and failure.
3. Prefer [Testcontainers Rust `GenericImage`](https://docs.rs/testcontainers/0.23.3/testcontainers/struct.GenericImage.html) for the selected pins. At `5276366a`, the workspace's [OpenLDAP module](https://docs.rs/testcontainers-modules/0.11.6/src/testcontainers_modules/openldap/mod.rs.html) defaults to `bitnami/openldap:2.6.8`, whose public tag returned 404. The [Dex module](https://docs.rs/testcontainers-modules/0.12.1/testcontainers_modules/dex/) is in the separate 0.12.1 dependency line. Check compatibility before reuse.
4. For deployed evidence, use [k6 and Chromium](../../../../../../docs/contracts/k6-scenario-registration.md) through the gateway: select the organization, complete the provider round trip and applicable local checks, return to the intended page and verify account identity and effective access. Include cancellation, refusal, an unchanged link after rename and equal names in separate organizations. A simulated response cannot prove interoperability.

### E2 — Compare the two designs

Compare **A**, direct first-party adapters, with **B**, an oodhive-operated LDAP/SAML-to-OIDC bridge. Keep enterprise OIDC as a common control. Use the same revision, peer digests, users, groups, browser, workload and host budget. Keep account linking, second-factor policy, session issuance and authorization under oodhive control in both designs. Avoid a required third-party identity server.

Record which cases were observed, simulated or unverified. Compare protocol coverage, implementation complexity, library maintenance, upgrades, deployment footprint, latency, CPU, peak memory, operating cost and the impact of one provider failing on other organizations. Report startup separately from steady-state measurements. Recommend a boundary and list open decisions; this spike does not approve either implementation.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
At 7f04f28d, ADR 0419 compares direct adapters and WorkConnect. The user requested the study followed by the RustyCog bridge described in docs/contracts/work-connect.md. Backend k6 E2E: required for the implemented E1 journeys (gateway, browser, IAM and OAuthConnect); deployed verification pending. E2 design findings are not performance measurements.

E1: ADR 0419 traces IAM, OAuthConnect, WorkConnect and Hive ownership at 7f04f28d and distinguishes missing and unverified paths. Native protocols tests verified LDAP and SAML through the real OAuthConnect client, PostgreSQL single-use redemption and the separate Dex discovery/authorization control. E2: ADR 0419 compares both designs and records open choices; no matched cost benchmark. The additional service delivery remains in progress: gateway/IAM Chromium verification is blocked by the GitHub-only browser operation. The isolated pilot is not hosted proof.

S01 / PR #132: the isolated WorkConnect pilot passed all 25 named checks against real OpenLDAP and SimpleSAMLphp in [hosted run 50282283408](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50282283408), repeated in [50287489496](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50287489496). This covers the bridge, not an IAM session. Backend k6 E2E: required. The platform gate is the separate auth-work-ldap case with the compiled Web bundle, local MFA and effective access. Neither pilot ratifies ADR 0419 or establishes direct OIDC or a cost comparison.

S01 closeout - PR #132, 1df1c36b. The deployed verification supersedes the earlier pending status. [CI](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50329614474) passed on attempt 2. [Hosted k6](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50331972404) used the five saved builds from attempt 1 of the same revision and passed 16 scenarios and 301 named checks, including 25 for the bridge and 41 for the public LDAP journey. The real IAM callback, explicit Link, MFA, identity, return, Hive authorization and cleanup were verified. This closes the boundary decision and its S01 deployment gate. ADRs 0419 and 0421 remain Proposed; full SAML and direct OIDC journeys are separate stories.
<!-- SECTION:NOTES:END -->
