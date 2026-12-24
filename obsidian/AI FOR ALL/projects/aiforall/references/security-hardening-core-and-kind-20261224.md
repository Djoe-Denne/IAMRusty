---
title: >-
  Core & Kind Security Hardening Wave (2026-12-24)
category: references
tags: [security, rust, kubernetes, dpop, reference]
sources:
  - projects/aiforall/aiforall.md
  - projects/aiforall/references/security-review-hardening-20261223.md
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0322-sealed-email-invitations.md
  - docs/contracts/iam-browser-session.md
  - docs/contracts/browser-session-edge-admission.md
  - docs/services/lazaret.md
summary: >-
  Distills the 2026-12-24 pre-production security hardening wave covering legacy invite removal, Lazaret mTLS enrollment nonces, internal PeerSanGuard + 1h PKI, end-to-end step-up freshness, and Kind PSS restricted manifests.
provenance:
  extracted: 0.9
  inferred: 0.08
  ambiguous: 0.02
created: 2026-12-24
updated: 2026-12-24
---

# Core & Kind Security Hardening Wave (2026-12-24)

Following a full-stack static security audit across the Rust workspace, Envoy mesh, and Kind/Helm deployment manifests, this consolidated pre-production wave closed the remaining high-priority gaps across five batches without legacy compatibility shims. Chrome MV3 extension changes and the monitoring/alerting stack were intentionally kept out of scope for a dedicated follow-up effort. ^[extracted]

## Architectural & Security Decisions

### 1. Legacy Invitation Removal & Boundary Quick Wins

- **Removed `POST /hive/api/invitations/{token}/accept`:** Eliminated the URL-path invitation token route completely (`404`) so sealed single-use invitation tokens can only be submitted in the JSON body of `POST /hive/api/invitations/accept`, preventing access-log and proxy URL leakage ([ADR 0322](../../../docs/adr/0322-sealed-email-invitations.md)). ^[extracted]
- **Fail-closed `ext-authz` issuer & header provenance:** Made `EXT_AUTHZ_PLATFORM_ISSUER` mandatory (non-empty, no whitespace) at worker startup and removed JSON body header merging (`merge_check_body_headers`) so bearer tokens supplied only in Check request bodies cannot smuggle authentication. ^[extracted]
- **Transport, bind, template & DTO tightening:** Enforced HTTPS on `Lazaret`'s `VaultHttpSecretResolver` (loopback IP exception only without CA bundle), bound all host ports in `docker-compose.yml` to `127.0.0.1:`, validated Telegraph email template URLs against non-HTTPS / userinfo / control characters, and added `#[serde(deny_unknown_fields)]` on IAM `organization_signer` and Telegraph `communication` request DTOs. ^[extracted]

### 2. Point A — Fail-Closed `Lazaret` Enrollment & Operator mTLS Nonces

- **Fail-closed runtime default:** Flipped `Lazaret`'s `is_hardened_runtime(None)` to `true` when `RUN_ENV` is unset and fixed Kubernetes `TokenReview` defaults to `authentication.k8s.io/v1` and `authentication.kubernetes.io/pod-uid`. ^[extracted]
- **Why the Manifesto P3 gate required a closed lexical witness:** `apparatus_p3_t2_gate` bans raw `"k8s"` / `"kubernetes"` substrings inside `services/Lazaret/*/src` to prevent leaking P4 Kubernetes orchestration into the P3 capability boundary. Rather than weakening the gate or retaining broken defaults, the two exact protocol string literals were registered as closed fragments in `services/Manifesto/tests/fixtures/runtime_gate_contract.json`, matching the existing pattern for `services/Lazaret/infra/src/runtime_identity.rs`. ^[inferred]
- **mTLS nonce registration loop:** Added `POST /lazaret/internal/enrollment-nonces` behind `PeerSanGuard` (explicitly rejecting empty SANs and `envoy-mesh`, 1024-byte body limit) and wired `workers/apparatus-operator` (`enrollment_nonce.rs`) to inject a 64-hex CSPRNG nonce, Downward API `metadata.uid`, and 600 s projected `ServiceAccount` token (`audience: lazaret-enroll`), deleting the plugin Pod fail-closed if nonce registration fails. ^[extracted]

### 3. Point B — Internal S2S `PeerSanGuard` & 1-Hour Kind Workload PKI

- **Header smuggling & peer-identity defense:** Rejected duplicate internal token headers (`get_all != 1`) on IAM internal routes and enforced mTLS `PeerSanGuard` + `DefaultBodyLimit` across IAM (`organization_signer`, `session_checkpoint`, `browser_fallback`, `reset_delivery`) and Manifesto (`grant-snapshot` restricted to `lazaret-service` / `lazaret`, never `envoy-mesh`). ^[extracted]
- **Short-lived Kind S2S certificates:** Reduced workload certificate lifetimes for `iam-service`, `hive-service`, `telegraph-service`, `manifesto-service`, and `ext-authz` to `1 h` (`3600 s`) in both `ops/deploy/kind-local-pki.ps1` and `ops/scripts/generate-platform-mesh-certs.sh`, aligning S2S leaves with `envoy-mesh` and `hive-address`. ^[extracted]

### 4. Point C — End-to-End `< 300 s` Step-Up Freshness

- **Non-refreshable freshness timestamp:** Added `step_up_verified_at` to `iam_browser_states` and the replicated `iam_browser_session_admission` projection, propagated through `ext-authz` and Envoy via `x-principal-step-up-verified-at`. Session `/renew` extends the idle deadline only and never refreshes `step_up_verified_at`. ^[extracted]
- **Interactive step-up route & six protected actions:** Added `POST /iam/api/browser/step-up` (consuming an active TOTP code, or email+password strictly when no active TOTP is enrolled) and enforced `< 300 s` freshness (`403` + `Cache-Control: no-store` + `{error_code: "step_up_required", action, max_age_secs: 300}`) across all six `HighBlastRadiusAction` routes in `Hive`, `Manifesto`, and `IAMRusty`. ^[extracted]
- **Why `check_header_step_up` avoids the word `gateway`:** `Manifesto`'s `apparatus_p1_t7_gate` forbids `"gateway"` anywhere in `services/Manifesto/*/src` to prevent P2+ capability-gateway coupling; naming the shared helper `check_header_step_up` in `crates/browser-session-proof` keeps the helper reusable across all three services without weakening the Manifesto boundary gate. ^[inferred]

### 5. Point D — Kind & Helm Manifest Hardening

- **`kind-minimal` Helm chart:** Enabled Redis `protected-mode yes`, `TLSv1.3`, `maxmemory 128mb` / `noeviction`, and external `aclSecret: redis-acls` (`aclfile /etc/redis-acl/users.acl`), keeping `tls-auth-clients no` because the Rust admission clients authenticate via server-CA TLS plus per-service ACL credentials rather than client X.509 certificates. Disabled OpenBao UI (`ui = false`) with `tls_min_version = "tls13"`, added `readOnlyRootFilesystem: true` + memory `/tmp` on application pods, and scoped `kind-local-native-ingress` to explicit ingress/egress ports. ^[extracted]
- **`kind-mesh` overlay:** Moved `test-platform.pem` / `.pub` from `configMapGenerator` to `secretGenerator`, pinned `:latest` images to `:local`, added `EXT_AUTHZ_PLATFORM_ISSUER`, enforced PSS `restricted` + `readOnlyRootFilesystem: true`, switched inter-service calls/JWKS to HTTPS `:8443`, dropped `:8080` service/gateway exposure, and removed unrestricted `allow-mesh-e2e-apk` egress. ^[extracted]
- **`ops/deploy/p4/` & `kind-demo-monolith`:** Replaced `hostPath: /var/lib/apparatus-admission` and the UID-0 `fix-store-perms` initContainer with PVC `apparatus-admission-store` + pod `fsGroup: 65534`, lifting `aiforall-apparatus` to `pod-security.kubernetes.io/enforce: restricted` across every namespace; narrowed `allow-oodhive-compose-egress` from `0.0.0.0/0` to `192.168.65.254/32`; removed all `curl -k` and plaintext enroll calls from `enroll-job.yaml`. ^[extracted]

## Verification Boundaries

- **Verified locally (offline, Docker/Kind stopped):** Full `python -B ops/ci/preflight.py` passed (rustfmt, 100-line Sonar guard across 57 Rust files, `ci-inventory`, `budget-check`, `contract-proof`, `architecture-check`, CI-parity Clippy production + tests across 20 crates, unit tests, all 4 Manifesto Apparatus gates, `ops/tests` Python contracts, `k6-node-tests`, `k6-goja-dpop-protocol`, and 504 `k6-python-tests`), plus `kubectl kustomize` offline rendering on `kind-mesh`, `p4`, and `kind-demo-monolith` and `cargo test --no-run` on integration test suites. ^[extracted]
- **Deferred to hosted CI:** Helm template tests (`test_minimal_native_{redis,openbao,browser}.py`, `test_ci_render.py` — no local `helm` binary on PATH), Docker/Postgres integration suites, SonarCloud, CodeQL, and hosted 6-shard Kind `k6-e2e`. ^[extracted]

## Related Pages

- [[projects/aiforall/aiforall|oodhive platform overview]]
- [[projects/aiforall/references/security-review-hardening-20261223|Post-Fortress Security Review Hardening (PR #183 & rustycog #14)]]
- [[projects/lazaret/lazaret|Lazaret P3 capability boundary]]
- [[projects/aiforall/concepts/https-platform-mesh|HTTPS platform mesh]]
- [[projects/aiforall/concepts/s2s-internal-token-revoke|S2S internal token and revocation]]
- [[projects/aiforall/concepts/mesh-gateway-principal-trust|Mesh gateway principal trust]]
