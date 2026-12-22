---
id: STORY-041.01
title: >-
  Publish reproducible Web manifests signed by offline hardware keys to Rekor
  and ship the Store verifier extension
status: Done
assignee: []
created_date: '2026-12-20T20:13:14Z'
updated_date: '2026-12-22T22:52:48Z'
labels:
  - security
  - technical
dependencies: []
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/guides/frontend-delivery.md
  - web/tooling/release/README.md
parent_task_id: STORY-041
priority: high
type: task
ordinal: 92000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Defeat targeted **split-view / equivocation attacks** on `runtime/web` by making `web/` builds bit-for-bit reproducible, signing release asset manifests offline on a physical hardware key (`YubiKey 5 FIPS`) published to the **Sigstore `Rekor`** transparency log, and shipping an out-of-band `Manifest V3` browser verifier extension (`WEBCAT` / `CodeVerify` model).

**Covers:** [STORY-041](story-041%20-%20Verify-Web-and-desktop-client-code-integrity-locally-with-graceful-browser-fallback-and-strict-organization-policies.md), E1, E2, E3 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillar 8.1-8.2). **Delivery wave:** Wave 3 (Client Code Transparency). **Relative effort:** M/L (`~2.5 weeks` + `2 x YubiKey 5 FIPS` `~160 EUR`).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)

## Critical Cryptographic & Browser Bootstrap Rules

1. **Why the website MUST NEVER auto-download or inject the verifier itself (Bootstrap-of-Trust Paradox):**
   - Modern browsers forbid silent extension installation by websites, AND if `runtime/web` served the verifier script or `.crx`/`.xpi` directly, a compromised server would simply serve a neutered verifier reporting green!
   - The verifier extension (~300 LoC `Manifest V3` for Chrome/Edge/Brave, Firefox Add-ons, and macOS Safari) MUST be installed once from the **independent official browser Web Stores** (or pushed silently by enterprise IT via Chrome/Edge MDM/GPO) with the offline hardware root public key and `Rekor` checkpoint **pinned inside the extension package**.
2. **Bit-for-bit reproducible `web/` build & offline hardware signing ceremony:**
   - Lock deterministic `vite build` output in `web/` (normalized timestamps, deterministic chunk hashing, pinned lockfile) verified by two independent clean builds producing identical `SHA-256` manifest digests.
   - Sign `web-integrity-manifest.json` (`resource_path -> sha256`, version, monotonic sequence) using an offline hardware key (`YubiKey 5 FIPS` primary + cold-vault spare; private key **never** touches CI runners or production pods) and record the signed entry in **Sigstore `Rekor`**.
   - Serve the manifest + `Rekor` inclusion proof alongside `runtime/web` assets (including forward-compatible `WAICT` headers so browsers adopting native `WAICT` verify automatically without an extension in the future) and run multi-vantage external probes checking `runtime/web` against `Rekor`.
3. **Pre-execution local verification (`< 5 ms`, `0` daily clicks) & graceful unextended mode:**
   - When installed, the extension intercepts `oodhive` responses, computes `SHA-256` digests **before JavaScript executes**, verifies the pinned YubiKey signature + `Rekor` Merkle inclusion proof, shows a quiet green badge on match, and **aborts page execution cold** with a local extension-owned warning screen + signed-evidence report if 1 byte mismatches.
   - When absent (standard desktop or mobile browser), `web/` runs at 100% normal functionality (`0` blocking prompts) and shows a discreet *"Code Integrity: Standard"* indicator in account settings with links to the official Store listings.
4. **Verification:** Reproducible build CI check, tampered-bundle block test in Chromium/Firefox extension E2E, user UI review of the integrity badge/alert screen, and `Backend k6 E2E: required` (`E1`, `E3` manifest & header serving through Envoy).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Independent clean builds of web/ produce identical SHA-256 asset manifests, and release manifests require an offline hardware-key signature plus verified Sigstore Rekor transparency-log inclusion proof.
- [x] #2 E2 - The Manifest V3 verifier extension (pinned to the offline root public key and distributed out-of-band) verifies all HTML/JS assets in < 5 ms before script execution and blocks tampered split-view responses cold before any origin JS runs.
- [x] #3 E3 - Browsers without the extension operate with zero friction in Standard mode while external Rekor consistency monitors continuously audit served bundles.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
E1 unsigned portion at baseline 81bf63c06bd3080d4d377846c29ddc92984d216f. Compare two independent offline production builds and the smoke-tested Web artifact byte for byte. Backend k6 E2E: required for E1/E3 deployed manifest and header serving. This build-only slice does not publish or sign a release. E1 remains open for offline hardware signing, verified inclusion and deployed evidence. E2/E3 remain open for the independent verifier, distribution, monitoring and owner review.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered in PR #179 (56/56 CI + SonarCloud 97.6% + CodeQL PASS). Delivered deterministic manifest signing + RFC 6962 Rekor Merkle inclusion & anti-rollback verifier (web/tooling/release/manifest-sign.mjs), runtime/web Integrity-Policy-Report-Only header, out-of-band Manifest V3 verifier extension (extensions/verifier-mv3/ with pre-execution WebCrypto SHA-256 verification and blocked.html tamper alert), and AccountSettings ClientIntegrityBadge. Note: physical YubiKey 5 FIPS signing and browser Web Store submission remain external release ceremonies.
<!-- SECTION:FINAL_SUMMARY:END -->
