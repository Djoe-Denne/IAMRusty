# Cryptography conformance record, 2026-12-20

**Decision.** The owner accepts the current limitation of two password
workers per IAM instance. The 60 successful logins/s objective remains
unqualified. Performance work is deferred to the separate
[STORY-036](../../obsidian/AI%20FOR%20ALL/projects/aiforall/product-backlog/tasks/story-036%20-%20Investigate-IAM-sign-in-and-authenticated-request-performance.md).
GitHub CI must not run performance tests.

The [inventory and protocol](cryptography-qualification.md) define the
trust boundaries and controls. The [password contract](password-verifier.md)
defines the stored record and operator permissions. Revisit the software
decision by 2027-01-19 or upon a relevant dependency or protocol change.
These checks do not confer independent security approval or certification.

## Password verification

The selected `STANDARD` profile uses Argon2id v19 with 524,288 KiB,
three passes, four logical lanes, an individual 16-byte salt and a
transient 32-byte output. The isolated known-answer test verifies the
published [RFC 9106 section 5.3](https://www.rfc-editor.org/rfc/rfc9106.html#section-5.3)
vector. Its inputs are confined to that test.

The application binds the verifier to the account and its metadata. An
independently authorized OpenBao 2.6.2 provider computes and verifies
HMAC-SHA-512. The native IAM test `it-f98999b4486b4d31bb7a86b3704da50d`
exercised the restricted role over the hybrid baseline, rotation across
two IAM listeners, a stopped provider, account binding, failure counts
and session counts. `HARDENED` and hardware `MAX` remain unavailable.

## Signatures and CMS

RustCrypto (`ml-dsa` 0.1.3, `slh-dsa` 0.2.0, `signature` 3.0.0) and
OpenSSL 3.5.4 cross-verified ML-DSA-87 and the SHAKE-256s, SHAKE-256f,
SHA2-256s and SHA2-256f SLH-DSA variants, individually and as four
detached [CMS](https://www.rfc-editor.org/rfc/rfc5652.html) pairs.
All 71 [pinned NIST ACVP samples](https://github.com/usnistgov/ACVP-Server/tree/a7f283cdc87d2d6dd93c1bac59e5622c5f9f8324/gen-val/json-files)
matched their expected verification outcomes: 11 valid and 60 rejected.
The controller pins the four public FIPS 204/205 signature verification
input digests. Sample conformance does not constitute CAVP validation.

Each pair uses independent private keys. The fixture CA and signer chains
are checked. The application rule requires both signatures over the same
content. A single signature, mismatched contents, missing or stale evidence
must fail. The lab shares a host and operator; independent administrative
custody and hardware isolation remain unverified. No variant is promoted
for artifacts, critical documents, trust manifests, privileged operations
or session authorizations.

The detached DER profile uses `id-data`, version 3 and two `SignerInfo`
entries identified by configured subject key identifiers. The first
32 bytes of SHA3-512 over each canonical SPKI identify its public key.
The content starts with ASCII `oodhive:cms-all:v1` and a zero byte, then
a purpose byte (1–5 in the order listed above), a nonzero big-endian
64-bit policy epoch, ML and SLH algorithm OIDs in DER each followed by
the corresponding 32-byte identifier, and a big-endian 16-bit body
length followed by 1–3900 bytes. The signed input is the DER SET OF
content-type and SHA-512 message-digest attributes, in pure mode with
empty signature context. The verifier reconstructs the content and pins
the algorithm, parameters, key and both results.

The `256s` pair is 34,419 raw bytes or 34,837 detached DER bytes;
`256f` is 54,483 raw bytes or 54,901 DER bytes. Both signatures depend
on the CMS digest, encoding, policy and issuer. The fixture uses SHA-512.
The complete SHAKE digest interoperability matrix and the optional
algorithm-protection attribute remain outside this check.
See [RFC 9882](https://www.rfc-editor.org/rfc/rfc9882.html),
[RFC 9814](https://www.rfc-editor.org/rfc/rfc9814.html) and
[OpenSSL CMS](https://docs.openssl.org/3.5/man1/openssl-cms/).

## Session conformance

References of 32 and 64 bytes encode to 43 and 86 base64url characters.
Each yields a 64-byte HMAC index. A dedicated OpenBao role checks
repeatability, independent references, key overlap, role withdrawal
and retirement. The browser continues to use its existing 32-byte
reference and fresh proof. No public bearer route is introduced.

RustCrypto and OpenSSL verified the published
[RFC 9964 Appendix A.1](https://www.rfc-editor.org/rfc/rfc9964.html#appendix-A.1)
JWS. The controller checked the public JWK thumbprint. The lab type has
no platform issuer or public endpoint. The isolated tests require proof,
factor completion, committed state, current scope and epochs, live keys
and policy. Cache entries cannot extend the original authority. Rotation
checks cover bounded overlap, immediate replacement, retirement and
reactivation at a new epoch. These checks use synthetic authority inputs.
No new session or signature profile is approved for deployment.

## Transport

On loopback, OpenSSL 3.5.4 negotiated TLS 1.3 and
`TLS_AES_256_GCM_SHA384`. Its server accepted both
[RFC 10024](https://www.rfc-editor.org/rfc/rfc10024.html) groups:
`X25519MLKEM768` and `SecP384r1MLKEM1024`. OpenBao 2.6.2 accepted
`X25519MLKEM768` and refused `SecP384r1MLKEM1024`. The refusal control
requires the actual alert, no certificate, no cipher, no negotiated
group and no HTTP exchange. A classical-only peer cannot satisfy MAX.

The Rust client uses `rustls` 0.23.46 with an explicit AWS-LC provider,
one group, one cipher, TLS 1.3 and private roots. The loopback server
observed the selected group and cipher. Classical-only and unrelated
trust roots were refused. Both Transit adapters require the explicit
software profile. The native Hive API and protected content test
`it-5ad480c17f334a0ba6bb985680172bfd` passed with these restrictions.
Other gateway, database, directory or external-provider legs, hardware
providers and MAX transport remain unqualified.

[NIST selected HQC for standardization](https://csrc.nist.gov/news/2025/hqc-announced-as-a-4th-round-selection).
The [selected algorithms register](https://csrc.nist.gov/Projects/post-quantum-cryptography/post-quantum-cryptography-standardization/selected-algorithms)
still listed its FIPS publication as forthcoming at this review. Track
the final standard, maintained implementations, peer support and wire
identifiers. The application does not enable HQC.

## What survives a failure

- **Password authority unavailable.** The stored record cannot authorize
  a session by itself. The real provider denial test observed HTTP 503,
  unchanged failure and session counts, and no new cookie. Recovery
  requires a provider for the new verifier. Revoke suspect roles, restore
  trusted authority and require verified recovery if custody is uncertain.
- **Database or backup exposure.** The writer stores a bounded versioned
  tag and public derivation metadata. The provider key and operating role
  remain separate. This depends on backup configuration and operator
  permissions. No physical backup or operator-host compromise was simulated.
- **One signing family unavailable.** Both signatures must cover the
  independently reconstructed content. A shared trust-store or issuer
  compromise remains material. Quarantine dependent authorizations and
  reissue under a new eligible key set after review.
- **Organization key withdrawal.** Every new operation requires live
  authorization. Successive project versions had distinct nonces and
  wrapped keys. Rewrapping preserves ciphertext and nonce. Recovery
  verification opens an isolated copy. See [organization custody](organization-custody.md)
  for restoration, version loss and the verified scope.
- **Policy regression.** The CI check rejects unsupported dependencies
  and algorithms, altered Argon2id costs or version, a wrong MAC purpose
  or digest, a weaker TLS selection and an inline or fixture profile in
  the deployment example. The controls mutate those production inputs
  and retain the original as a positive control.

## Reproduction

Use the native Windows Cargo slot. Run the conformance suite with
`cargo test --release --locked --manifest-path ops/crypto/qualification/Cargo.toml --lib --test argon2id --test sessions`.
Build the interoperability tools with
`cargo build --release --locked --manifest-path ops/crypto/qualification/Cargo.toml`.
Set `OPENSSL` to the verified OpenSSL 3.5.4 executable and `OODHIVE_TEST_BAO`
to the verified OpenBao 2.6.2 executable.

- Use the `signatures` binary with each named algorithm and `--interop`.
  `ops/crypto/cms_interop.py --release-dir <dir> <SLH-suite>` uses disposable
  fixture keys. `ops/crypto/public_vectors.py --release-dir <dir>` reads the
  pinned public inputs, optionally from `--offline <directory>`.
- Use `ops/crypto/rfc9964.py --release-dir <dir>` for the published JWS,
  `ops/crypto/session_lookup.py` for lookup and retirement and
  `ops/crypto/tls_groups.py` for the fixed local peer matrix.
- `python -B ops/crypto/policy.py` checks the versioned call-site and
  configuration rules. Its controls run with
  `python -B -m unittest discover -s ops/crypto -p 'test_policy.py'`.
  New libraries, indirect calls and deployment configuration still need
  review. CI does not authorize exceptions.
