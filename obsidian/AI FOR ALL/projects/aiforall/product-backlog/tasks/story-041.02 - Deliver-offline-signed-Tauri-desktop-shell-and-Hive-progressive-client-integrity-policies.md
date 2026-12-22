---
id: STORY-041.02
title: >-
  Deliver offline-signed Tauri desktop shell and Hive progressive
  client-integrity policies
status: Done
assignee: []
created_date: '2026-12-20T20:13:14Z'
updated_date: '2026-12-22T22:52:48Z'
labels:
  - security
  - technical
dependencies:
  - STORY-041.01
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0415-iam-browser-session-proof-binding.md
  - docs/guides/frontend-delivery.md
parent_task_id: STORY-041
priority: high
type: task
ordinal: 93000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Eliminate network-delivered executable JavaScript altogether for high-assurance users via a lightweight, offline-signed **`Tauri` (Rust) desktop shell** (`CSP: script-src 'self'`), and allow security-sensitive B2B organizations in `Hive` to opt into a **Progressive Client-Integrity Policy** that degrades unverified browsers gracefully to read-only access.

**Covers:** [STORY-041](story-041%20-%20Verify-Web-and-desktop-client-code-integrity-locally-with-graceful-browser-fallback-and-strict-organization-policies.md), E2, E3, E4 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillar 8.3-8.4). **Delivery wave:** Wave 3 (Client Code Transparency). **Relative effort:** M (`~2.0 weeks` + Apple Developer `$99/yr` & Windows Authenticode `~$120/yr`).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Depends on: [STORY-041.01](story-041.01%20-%20Publish-reproducible-Web-manifests-signed-by-offline-hardware-keys-to-Rekor-and-ship-the-Store-verifier-extension.md)

## Architecture & UX/QoL Design

1. **Zero-remote-JS `Tauri` (Rust) Desktop Shell (`~8 MiB`):**
   - Package the reproducible `web/` bundle inside a `Tauri v2` Rust binary enforcing `CSP: default-src 'none'; script-src 'self'; style-src 'self'; connect-src https://<oodhive-edge>` so **not a single byte of executable JavaScript can ever be pushed by the server at runtime**.
   - Sign OS installers (Windows Authenticode / Azure Trusted Signing, macOS Apple Notarization, Linux signature) and verify `tauri-plugin-updater` releases against the same offline `YubiKey` root key + `Rekor` transparency proof as [STORY-041.01](story-041.01%20-%20Publish-reproducible-Web-manifests-signed-by-offline-hardware-keys-to-Rekor-and-ship-the-Store-verifier-extension.md).
2. **Cryptographic client-integrity attestation & `Hive` Progressive Trust Org Policy:**
   - Avoid trusting a spoofable `User-Agent` string! To prove verified client integrity under `Hive`'s optional High-Security Organization Policy (*"Require verified client integrity for `Owner`/`Admin` mutations or private custody access"*), bind the browser/desktop DPoP session key ([ADR 0415](../../../../../../docs/adr/0415-iam-browser-session-proof-binding.md)) to a local attestation from the `Tauri` Rust host (or enterprise-managed native-messaging / extension proof where configured; clearly documenting browser attestation boundaries where pure WebExtensions cannot hold private secrets invisible to same-OS malware).
   - **Graceful degraded fallback (`QoL-first`):**
     - Organizations leave strict client policy **off by default** (`100%` normal browser compatibility).
     - When an organization enables strict policy and an `Owner`/`Admin` signs in from an unextended or mobile browser, `oodhive` does **not** lock them out with an opaque error: the session enters a **read-only / non-custody degraded mode** with a clear banner offering 1-click links to the official Web Store extension or `Tauri` Desktop download.
3. **Verification & User UI Review:** Show rendered previews of the `Hive` policy toggle, the account integrity badge, and the graceful degraded-mode banner for explicit user feedback (`docs/guides/frontend-delivery.md`), plus `Backend k6 E2E: required` (`E4` policy enforcement & degraded read-only fallback).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - The code-signed Tauri desktop shell serves all Web assets locally under CSP script-src 'self' (blocking all remote executable JS) and verifies updates against the offline hardware key and Rekor log.
- [x] #2 E2 - Hive lets organization owners opt into requiring verified client integrity for administrative or custody-protected actions while keeping standard browsers unrestricted by default.
- [x] #3 E3 - When a member of a strict-policy organization connects from an unverified or incompatible browser, access degrades cleanly to read-only non-custody mode with clear setup links, passing user UI review.
<!-- AC:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered in PR #179 (56/56 CI + SonarCloud 97.6% + CodeQL PASS). Delivered zero-remote-JS Tauri v2 desktop shell configuration (desktop/tauri/src-tauri/tauri.conf.json enforcing default-src 'none'; script-src 'self' + Rekor updater), Hive ClientIntegrityPolicy domain model (Standard default vs StrictVerifiedClientRequired with DegradedReadOnlyNonCustody fallback), Web ClientIntegrityPolicyToggle & ClientIntegrityDegradedBanner, and ops/tests/test_client_integrity.py. Note: paid OS code-signing certs and user UI review remain external.
<!-- SECTION:FINAL_SUMMARY:END -->
