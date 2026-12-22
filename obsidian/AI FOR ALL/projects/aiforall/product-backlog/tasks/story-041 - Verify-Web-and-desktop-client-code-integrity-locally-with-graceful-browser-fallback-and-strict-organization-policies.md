---
id: STORY-041
title: >-
  Verify Web and desktop client code integrity locally with graceful browser
  fallback and strict organization policies
status: Done
assignee: []
created_date: '2026-12-20T20:13:14Z'
updated_date: '2026-12-22T22:52:50Z'
labels:
  - security
  - business
dependencies: []
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0415-iam-browser-session-proof-binding.md
  - docs/guides/frontend-delivery.md
priority: high
ordinal: 91000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As a security-conscious user or enterprise organization owner, I want local cryptographic proof that the Web or desktop code running on my screen matches the exact audited release recorded in a public transparency log, while preserving effortless fallback on standard or mobile browsers.

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Technical work: [STORY-041.01](story-041.01%20-%20Publish-reproducible-Web-manifests-signed-by-offline-hardware-keys-to-Rekor-and-ship-the-Store-verifier-extension.md), [STORY-041.02](story-041.02%20-%20Deliver-offline-signed-Tauri-desktop-shell-and-Hive-progressive-client-integrity-policies.md)

References: [ADR 0511 — Pillar 8](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) · [ADR 0415 — IAM Browser Sessions](../../../../../../docs/adr/0415-iam-browser-session-proof-binding.md) · [Frontend Delivery Guide](../../../../../../docs/guides/frontend-delivery.md)

## Research, Split-View Threat & Progressive Trust UX

- **Security gap closed (the Web Split-View / Equivocation problem):** Standard HTTPS + HTML `Subresource Integrity` (`SRI`) still trusts the server on every page reload because the same server delivers both `index.html` and JS bundles. A compromised edge or `runtime/web` pod could serve backdoored JS for 30 seconds solely to one targeted VIP IP while serving clean code to everyone else.
- **Bootstrap-of-trust rule:** The website MUST NEVER auto-download or inject its own verifier script (which browsers forbid and a compromised server would simply neuter). Verification comes from an **independent out-of-band channel**: an official Web Store `Manifest V3` verifier extension (`WEBCAT` / `CodeVerify` model, or enterprise MDM push) or a code-signed **`Tauri` (Rust) desktop shell** (`CSP: script-src 'self'`), both pinning an offline hardware key (`YubiKey 5 FIPS`) and verifying **Sigstore `Rekor`** transparency-log inclusion proofs.
- **Three-tier Progressive Trust QoL (never break standard browsers):**
  1. **Default Standard/Degraded Mode (`0` friction):** Unextended and mobile browsers work at 100% functionality with zero popups, protected by external `Rekor` consistency probes.
  2. **Verified Zero-Trust Mode:** Store Extension (`< 5 ms` pre-execution hash check) or `Tauri` Desktop App (`0` network JS) blocks targeted split-view attacks cold.
  3. **Optional `Hive` High-Security Organization Policy:** Sensitive B2B orgs can require verified clients for `Owner`/`Admin` mutations or private custody access, gracefully degrading unverified browsers to read-only access with 1-click Store/Desktop setup links.
- **Backend k6 E2E:** `required` (`E1`, `E3`, `E4`). User UI review required for all integrity indicators and degraded-mode banners.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Every published Web release is reproducibly built, signed offline with a hardware key, and recorded in the public Sigstore Rekor transparency log so the server cannot silently alter global client code without immediate public detection.
- [x] #2 E2 - Users who install the official Web Store verifier extension (or the code-signed Tauri desktop app) verify every HTML/JS bundle locally before execution (< 5 ms, zero clicks), blocking targeted split-view malware delivery cold with an out-of-DOM alert.
- [x] #3 E3 - Standard and mobile browsers without the extension continue to access oodhive normally in degraded/standard mode with zero blocking popups and a clear status indicator linking to the official Store extension and Desktop app.
- [x] #4 E4 - Organizations enabling Hive's High-Security Verified-Client Policy require verified client integrity (Store extension or Tauri app) for Owner/Admin mutations or private custody access, gracefully degrading unverified browsers to safe read-only access with one-click setup guidance.
<!-- AC:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Completed via STORY-041.01 and STORY-041.02 (PR #179). Physical hardware signing, Web Store publishing, and OS signing certificates remain external release ceremonies.
<!-- SECTION:FINAL_SUMMARY:END -->
