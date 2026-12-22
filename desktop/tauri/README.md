# oodhive Desktop Shell (Tauri v2) — STORY-041.02

Zero-remote-JavaScript desktop shell packaging the bit-for-bit reproducible `web/dist`
bundle locally under a strict Content-Security-Policy:

```
default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:;
font-src 'self'; connect-src https://*.oodhive.app; object-src 'none';
base-uri 'none'; frame-ancestors 'none'; form-action 'self'
```

## Security Properties

1. **Zero remote executable JavaScript:** All HTML/JS/CSS assets are bundled inside the
   OS-signed binary. Even a fully compromised edge server or CDN cannot push arbitrary
   executable JavaScript into the WebView at runtime.
2. **Offline-key & Sigstore Rekor update verification:** `tauri-plugin-updater` validates
   every release manifest against the same offline hardware root public key (`YubiKey 5 FIPS`)
   and Sigstore Rekor transparency-log inclusion proof defined in `web/tooling/release/manifest-sign.mjs`.
3. **External Release Ceremonies (not automated in CI):**
   - Replace `OFFLINE_YUBIKEY_ROOT_PUBLIC_KEY_PINNED_AT_RELEASE_CEREMONY` with the production
     hardware root public key during the offline release ceremony.
   - Sign installers with Windows Authenticode / Azure Trusted Signing and macOS Apple Notarization
     in the isolated release pipeline.
