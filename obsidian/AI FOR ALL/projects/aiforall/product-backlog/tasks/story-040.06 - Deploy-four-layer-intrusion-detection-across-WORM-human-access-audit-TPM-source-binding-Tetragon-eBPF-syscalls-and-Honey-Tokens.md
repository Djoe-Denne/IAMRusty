---
id: STORY-040.06
title: >-
  Deploy four-layer intrusion detection across WORM human-access audit, TPM
  source binding, Tetragon eBPF syscalls, and Honey-Tokens
status: Done
assignee: []
created_date: '2026-12-20T20:13:13Z'
updated_date: '2026-12-22T22:52:47Z'
labels:
  - security
  - technical
dependencies:
  - STORY-040.04
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0600-cloud-portable-opentofu-k8s-gitops.md
  - docs/adr/0602-observabilite-portable-otlp-lgtm.md
parent_task_id: STORY-040
priority: high
type: task
ordinal: 89000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Establish a four-layer, near-zero-false-positive runtime intrusion detection and active-deception grid capable of detecting both **compromised pods (`0-day` in-process RCE)** and **adversaries authenticating with valid stolen operator, Kubernetes, database, or OpenBao credentials**.

**Covers:** [STORY-040](story-040%20-%20Protect-legitimate-team-traffic-under-abuse-while-isolating-tenant-data-and-untrusted-plugins.md), E6 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillar 7.1-7.4). **Delivery wave:** Wave 1 (Sweet Spot 80/20 & Active Detection). **Relative effort:** M (`~1.5 weeks`).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Depends on: [STORY-040.04](story-040.04%20-%20Harden-supply-chain-with-distroless-images-cosign-admission-and-internal-bus-TLS-ACLs.md)
- Extends: [ADR 0600](../../../../../../docs/adr/0600-cloud-portable-opentofu-k8s-gitops.md), [ADR 0602](../../../../../../docs/adr/0602-observabilite-portable-otlp-lgtm.md)

## Detailed Architecture & Four Detection Layers

### Layer A — Human Access Detection via Zero-Human-Touch Pod Invariant & External WORM Audit Logs
- **Core insight (eliminating traditional SSH/admin noise):** Because all production containers run shell-free `distroless:nonroot` images deployed exclusively through `Flux` GitOps ([ADR 0600](../../../../../../docs/adr/0600-cloud-portable-opentofu-k8s-gitops.md)) and emit diagnostics via OTLP ([ADR 0602](../../../../../../docs/adr/0602-observabilite-portable-otlp-lgtm.md)), **legitimate human interactive access to production pods or secrets is strictly zero**.
- **Out-of-band WORM sink:** Stream Kubernetes API Audit Logs and `OpenBao` audit logs in real time to an append-only WORM storage bucket in an isolated security account outside `cluster-admin` delete authority.
- **Deterministic `< 5 s` P0 alert triggers (fire even when credentials are 100% valid `cluster-admin`):**
  1. Any `pods/exec`, `pods/attach`, `pods/ephemeralcontainers` (`kubectl debug`), or `pods/portforward` call (unless bound to an active, time-boxed break-glass ticket);
  2. Any `secrets/get`, `secrets/list`, or `secrets/watch` in application namespaces by any subject other than the owning workload `ServiceAccount` or `Flux`;
  3. Any out-of-band mutation to `Deployments`, `DaemonSets`, `NetworkPolicies`, `RuntimeClasses`, `Kyverno` policies, or `RoleBindings`/`ClusterRoleBindings` not authored by the `Flux` GitOps controller from a signed `master` commit.

### Layer B — Unattested External Source Detection via Hardware TPM Device Binding & Context Drift
- **Defeating stolen credentials replayed from external machines:** Gate control-plane endpoints (Kubernetes API server, `OpenBao` operator routes, break-glass bastions) behind an authenticated WireGuard/mesh overlay requiring **mutual TLS client certificates whose private keys reside non-exportably inside the operator workstation's hardware TPM 2.0 / Secure Enclave**, paired with FIDO2 hardware presence.
- **Immediate external-replay tripwire:** Any valid bearer token, kubeconfig credential, cloud IAM session, or privileged admin cookie presented **without** a valid TPM-attested device client certificate — or arriving from an unapproved external ASN/IP — is **rejected at the perimeter AND emits an immediate `UnattestedExternalSource` P0 intrusion alert**, exposing stolen credentials on their very first replay attempt.
- **Application session context drift (`IAMRusty` / Envoy):** Detect simultaneous active requests from disjoint ASNs or abrupt TLS `JA4` client-hello fingerprint changes on privileged sessions, forcing immediate step-up re-verification and emitting a security audit event.

### Layer C — Kernel-Space Behavioral Detection via Deterministic Rust eBPF Profiles (`Cilium Tetragon`)
- **Defeating `0-day` in-pod RCE when the attacker never touches Kubernetes APIs:** Compiled Rust binaries (`iam-service`, `hive-service`, `manifesto-service`, `telegraph-service`, `lazaret-service`) exhibit a rigid post-boot syscall envelope: event-loop I/O (`epoll_wait`, `read`, `write`, `sendto`, `recvfrom`, `futex`, bounded `mmap`/`brk`) solely toward contracted upstreams (`postgres:5432`, `redis:6379`, `openfga:8080`, `openbao:8200`).
- **Kernel-enforced `TracingPolicy` (`< 1%` CPU, invisible and tamper-proof from inside the container):** Emit a P0 alert and execute immediate kernel **`Sigkill`** + pod quarantine on:
  1. **Process spawn or dynamic code loading:** `execve`, `execveat`, process-creating `fork`/`clone`, `memfd_create`, `ptrace`, `bpf`, `unshare`/`setns`, or `mmap`/`mprotect` granting `PROT_EXEC` on `/tmp` or anonymous writable pages;
  2. **Post-boot secret or memory scraping:** `openat` on `/var/run/secrets/kubernetes.io/serviceaccount/token`, `/proc/*/mem`, `/proc/*/environ`, or `/etc/*` after readiness startup completes;
  3. **Unauthorized L3/L4 socket activity:** `tcp_connect` or `udp_sendmsg` (including unexpected DNS queries or east-west pod probing) outside the service's declared upstream VIPs/ports.

### Layer D — Active Deception via Zero-False-Positive Canary & Honey-Token Tripwires
- **Defeating cautious attackers enumerating resources with valid DB/K8s/OpenBao credentials:** Plant realistic, completely inert decoys that **zero legitimate code paths ever touch**:
  1. **Kubernetes Honey-Secrets** (`prod-pg-master-recovery-key`, `openbao-root-emergency-shard`) in service namespaces;
  2. **`OpenBao` Honey-Paths** (`kv/prod/legacy-admin-credentials`, `transit/keys/canary-archive`);
  3. **PostgreSQL Honey-Tenants & Honey-Rows** (`canary_organization_id` rows in `Hive`/`Manifesto` + decoy credential rows watched via `pgaudit` / read triggers);
  4. **Internal HTTP Honey-Endpoints** (unadvertised decoy admin routes returning `403` while paging security).
- Because legitimate access frequency is **mathematically `0`**, a single `SELECT`, `GET`, or `LIST` on any canary provides a **`100%` certainty, `0%` false-positive intrusion signal** and triggers automated session/certificate revocation.

- **Verification:** Synthetic breach-simulation integration tests exercising each of the 4 tripwires (`kubectl debug` audit alert, non-TPM credential replay rejection + alert, in-pod `execve`/`tcp_connect` `Tetragon` `Sigkill`, and SQL/K8s/OpenBao honey-token read alerts). `Backend k6 E2E: required` (`E6` on authorized Kind/staging cluster).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - External WORM Kubernetes and OpenBao audit pipelines fire a < 5 s P0 alert on any pods/exec, ephemeralcontainers, portforward, non-owner secrets/get|list, or non-Flux resource mutation even when executed with valid cluster-admin credentials.
- [x] #2 E2 - Control-plane endpoints reject valid credentials presented without a hardware TPM-attested device mTLS certificate (or from unapproved external ASNs) while emitting an UnattestedExternalSource P0 alert, and privileged IAM sessions trigger step-up on mid-session ASN/JA4 drift.
- [x] #3 E3 - Cilium Tetragon kernel eBPF policies enforce per-service Rust post-boot syscall and L3/L4 socket allowlists, immediately Sigkilling and alerting on any execve, memfd_create, post-boot SA token read, or unauthorized outbound connection.
- [x] #4 E4 - Inert Honey-Tokens planted in Kubernetes Secrets, OpenBao KV/Transit, PostgreSQL canary_organization_id rows, and decoy internal HTTP routes fire zero alerts under full functional test suites and trigger an immediate 100%-confidence alert + automated credential quarantine when read.
<!-- AC:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered in PR #177 (56/56 CI + SonarCloud + CodeQL PASS). Delivered all four IDS layers: Layer A WORM K8s/OpenBao audit policies & <5s P0 alerts; Layer B TPM 2.0 control-plane gate & IAMRusty ContextDriftDetector (ASN/JA4 drift -> RequireStepUp); Layer C Cilium Tetragon Rust eBPF TracingPolicy with Sigkill; Layer D K8s/OpenBao/PostgreSQL canary_organization_id & mounted IAMRusty HTTP Honey-Token tripwires (/_internal/admin/emergency-export, /_internal/keys/master-dump).
<!-- SECTION:FINAL_SUMMARY:END -->
