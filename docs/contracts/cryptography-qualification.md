# Cryptography inventory and qualification protocol

STORY-022, baseline `4280ea35b97204eeee46a1064acb33484824f2b6`,
RustyCog `3c712be9259f6a7c89aed6fd1a12da967da6c68e`. The owner selected
**524288 KiB per Argon2id operation**. This overrides the open memory
choice in the [qualification plan](../plans/story-022-security-max-qualification.md).
Other memory bands are controls in a disposable experiment. An unsupported
deployment must fail closed. There is no production deployment, credential
backfill or legacy acceptance period in this exercise.

## Reproducible inventory

Run `python -B ops/crypto/inventory.py --json` from the repository with
the SDK initialized. For a historical inventory run the same scanner on
the named baseline. It emits only a revision, SDK pin, paths, boundaries,
families and line numbers. Baseline: 1,827 tracked source, configuration
and build inputs, 969 files with matching references, including 440
fixture paths. A mention, a dependency, and a reachable primitive call
are distinct. Inline tests and comments can match. Generated bundles,
secret files, lockfile contents, vendored code and the experiment harness
are outside this lexical pass. Review the resolved versions in `Cargo.lock`
and the SDK pin separately. The scanner cannot attest remote policy,
dynamic dispatch or the effective settings of a running peer.

The staged delivery on `c0e48de4` inspected 1,840 inputs and matched
981 files, including 446 fixtures. Relative to the earlier 1,838-input
candidate, both additional matches are the local IAM capacity test and
its observation helper. The application policy check covered 964 inputs.

### Owners and trust boundaries

* **IAM credentials.** `services/IAMRusty/infra/src/auth/password.rs`
  uses RustCrypto `argon2` 0.5.3 with library defaults and PHC output
  at baseline. Both the login and recovery adapters use it. The writer
  owns the stored binding, consecutive-failure policy and epoch. Pending
  factor and registration flows recheck the same authority. Password
  replacement and verified recovery use distinct transactions. Database
  backups inherit the stored representation. No new verifier may expose
  a raw Argon2 output. The software provider must be separate from both
  IAM and PostgreSQL. Hardware custody needs independent evidence.
* **Browser.** `crates/browser-session-proof/src/{reference,challenge,lib}.rs`,
  IAM's `repository/browser_session`, `workers/ext-authz/src/browser.rs`
  and `web/src/features/sign-in/browserKey.ts` share the current contract:
  a 32-byte random opaque reference, SHA-256 reference digest, ES256
  request proof, HMAC-SHA-256 challenge, issuer and current epoch. The
  gateway and writer also depend on separate replay and liveness state.
  The existing five-second recovery cutoff and logout horizon remain
  mandatory under [ADR 0417](../adr/0417-browser-only-platform-user-access.md)
  and [ADR 0316](../adr/0316-password-recovery-session-liveness.md).
  Server-side post-quantum signatures do not change the browser proof.
* **Recoverable fields.** IAM's `auth/totp.rs`, `repository/browser_session/preparation.rs`
  and provider signup/link paths use AWS-LC `aes-256-gcm` envelopes with
  random nonces and record binding. The authenticator key is an operator
  file. Preparation uses HKDF-SHA-256 and a distinct context. Challenge,
  enrollment, signup, reset and mail token purposes are separate. A
  successful key change in Hive does not rotate IAM secrets.
* **Signing.** `services/IAMRusty/infra/src/signing` and `token/jwt_encoder.rs`
  implement versioned issuer-specific signing. Current distributed
  verification includes `jsonwebtoken` 10.4.0/12.0.0, RustyCog and
  ext-authz. Keep the existing RS256/JWKS contract and the 4,096-byte
  slot and 1 MiB consumer ceilings. [ADR 0311](../adr/0311-crypto-privee-deleguee-aux-providers.md)
  delegates private operations in production. Test PEM, remote digest
  signing and a raw-message ML-DSA provider are different capabilities.
  Activation, publication, retirement, emergency revocation and cached
  keys are part of the proof.
* **Federation.** WorkConnect's `credentials.rs` checks reader rotation
  and duplicate configuration secrets in memory. LDAPS binds remain at
  the directory. `saml-rs` 0.8.0, XML signatures and signed metadata
  establish the SAML identity. The bridge and native OAuthConnect profiles
  use distinct issuers, nonce, PKCE S256 and OIDC keys. The IAM connector
  contract in `crates/idp-connect-contract` uses request HMAC-SHA-256;
  work OIDC binds the secret to the exact registration using HKDF-SHA-512.
  Rotate connector trust on both peers. Sealed directory fingerprints,
  SCIM receipts and approval fences are separate from sign-in.
* **Organization data.** Hive owns the envelope and Transit key reference.
  Manifesto stores only the protected project reference and revision.
  [The custody contract](organization-custody.md) covers per-record keys,
  current provider permission, binding continuity, archives and
  rewrapping. `aws-lc-rs` 1.19.0 and OpenBao 2.6.2 are the software
  controls. Keep every password, lookup and issuer key independent from
  organization wrapping. Telegraph's account notifications cannot carry
  private organization content.
* **Workloads.** The Apparatus contracts and operator use SHA-256 content
  and admission identities. Manifesto and Lazaret share grant snapshot
  semantics, including a scoped HS256 issuer. Lazaret separately handles
  runtime identities and provider-specific RS256/EdDSA policies. Workload
  credentials, JWT audiences, API keys, OpenFGA principal references and
  Sentinel Sync projections must not be interchanged with user credentials.
* **Transport and release.** `ops/deploy`, CI and `config` contain TLS,
  certificates, CA mounts, workload policy, database verification,
  image/SDK pins and artifact hashes. Rustls 0.23.46, OpenSSL, browser,
  Envoy, PostgreSQL, OpenFGA, provider and broker handshakes require
  separate observations. `ops/deploy/iam-session-replica/readiness.sql`
  currently formats a generation identifier with PostgreSQL `md5`; it
  provides no message authentication. No post-quantum production profile
  follows from a transitive `ml-dsa` or `slh-dsa` dependency.

### Compatibility and review

Review date: 2026-12-20. Revisit by **2027-01-19** or on any protocol,
key-provider or SDK change, whichever comes first. The following are
existing scoped interoperability decisions. They confer no blanket
permission for new uses. Independent security approval of a new profile
remains outstanding.

* SHA-1 is confined to the existing authenticator TOTP interoperability
  contract. Keep its explicit proof and enrollment policy. PKCE S256,
  ES256, JWK thumbprints, manifest digests, pinned checksums and existing
  HMACs follow their own named wire contracts. Use SHA3-512 for new
  unconstrained digests. Do not silently reinterpret stored bytes.
* RS256, HS256 and delegated signing follow existing ADRs and selected
  workload profiles until a complete alternative passes every issuer
  and verifier. HS256 is not a new SECURITY MAX issuer. A separate new
  symmetric JWT issuer would require HS512 and a dedicated random key of
  at least 64 bytes.
* Use [RFC 9964](https://www.rfc-editor.org/rfc/rfc9964.html) for the
  single-signature ML-DSA-87 comparator: empty context, raw JWS signing
  input, AKP public JWK, 2,592 public key bytes and 4,627 signature bytes.
  A 256s or 256f SLH signature is not another compact JWT field. A pair
  needs an independently interoperable format and a mandatory ALL policy.
  A shared trust store, digest, SHAKE implementation or signer control
  plane can affect both signatures.
* Test [RFC 10024](https://www.rfc-editor.org/rfc/rfc10024.html) groups
  on individual links. No TLS 1.2 or classical-only exchange can satisfy
  the sensitive MAX gate. HQC remains a tracking item. A provider with
  unverified key custody or negotiation remains unqualified.

## Frozen experiment envelope

The current [IAM verifier candidate](password-verifier.md) is a separate
fresh-install change. See [component results](cryptography-results.md)
for the measurements and the boundaries that remain unqualified.

The only targets are disposable local processes and the repository's
authorized isolated test fixtures. Windows 11 build 26300, Ryzen 9 9950X
(16 cores, 32 logical CPUs), two 32 GiB DDR5 modules configured at 6000,
native Rust 1.99.1, Windows MSVC x64, default OS scheduling. Record actual
versions and admission counts per attempt. No cloud fees are incurred by
the local provider. Electricity, operator, storage and hardware acquisition
prices are unknown. Report CPU time per completion, operations and bytes;
never turn unknown prices into a zero-cost estimate. No hardware counters
or firmware state are inferred from the nominal DIMM rate.

1. Use generated disposable keys, fresh random salts and fixed non-secret
   message shapes. The workload label is `oodhive-022-v1`. Check correctness
   before measuring. Do not emit passwords, verifiers, inputs to the MAC
   service, authorization values, keys or provider responses. Capture
   only timings, sizes, counters, versions and closed errors.
2. Measure release software Argon2id v19, 16-byte salt, 32-byte output,
   64/128/256/512/1024/2048 MiB, passes 1/2/3 and lanes 1/2/4. These
   include the two [RFC 9106 controls](https://www.rfc-editor.org/rfc/rfc9106.html#section-4).
   Include allocation and cleanup. Record a cold operation and at least
   ten further samples per combination. The application candidate is
   512 MiB with no variable memory from input. Compare work throughput
   separately from hardware DRAM traffic. Use a fixed worker limit,
   explicit rejection before expensive work, and an isolated MAC service.
3. Use the same release build, CPU and 1,024-byte context-bound message
   for ML-DSA-87 and category-5 SLH-DSA SHAKE-256s/256f and SHA2-256s/256f.
   Record key generation, signing and verification separately. Verify
   independent OpenSSL fixtures and published controls. For each pair
   require independent keys and the same exact message. A successful
   component measurement alone cannot authorize an application format.
4. Compare opaque references of 32 and 64 random bytes. Bind a candidate
   authorization to its purpose, profile, issuer, audience, subject,
   authorization ID, session lookup, browser key, account and policy epochs,
   scope, issue time and expiry. Validate both signatures and current
   authority; retired keys, wrong purpose, stale state, incomplete issuance
   and unavailable authorities must deny. Cache results never extend
   authority. No real account data or bearer credentials are used.
5. Target 60 successful eligible logins/s with P95 ≤1,000 ms. Count every offered
   operation including refusals and timeouts. Separately measure cold
   and warm latency, CPU, peak process working set and memory bandwidth
   where observable. A component run is a screening measurement. Full
   capacity qualification requires three two-minute warmups followed by
   ten-minute steady runs, overload and recovery under the common
   login/renewal/read mix. Insufficient capacity, missing hardware,
   incomplete interop or a missing measurement yields **unqualified**.
   Do not reduce the requested memory or remove a required check to pass.
6. Repeat in a clean deployment through the browser-bound API. Retain the
   existing account, factor, recovery, renewal, revocation and gateway
   decisions. **Backend k6 E2E: required** for changed deployed behavior.
   Use separate local evidence for the inventory, provider and algorithms.
   Capture a failed run and its correction as separate results.

### Password component workload (fixed before the first run)

Use the release `iam-service` test target `password_capacity`. The controller
`ops/crypto/capacity.py` has no target URL or credential input. The fixture
creates a fresh account identifier, fixed synthetic input, independent salt
and real disposable OpenBao 2.6.2 Transit authority for each process. The
four-thread Tokio runtime invokes the installed verifier in process. Timing
includes the provider's metadata checks, MAC verification and workspace
erasure. The scheduler has no queue: a ticket late by a full interval counts
as missed, a full worker pool sheds it immediately, and nothing retries it.

Use 1, 2, 4 and 8 worker pilots (3 s at 60/s, 12 s at 60/s, 2 s at
120/s). For the two-worker deployment profile perform three separate trials
of 120 s at 60/s, 600 s at 60/s and 10 s at 120/s. Drain each phase; report
in-window completions and total completions through drain separately.
Require a successful cold control, a successful verification after overload
and refusal with MAC access withdrawn. Count all offered tickets, outcomes
and dispatch lag. Durations use nearest-rank percentiles. Observe total
process CPU and peak working set before acknowledging the test result.
Neither includes the provider's process. Physical memory bandwidth, traffic
outside the host, the browser, database, factors, signing, liveness and
authorization are outside this component screen. No component result can
qualify the end-to-end envelope.

The initial Windows pilots missed 112–118 of 240 overload dispatch
deadlines with the Tokio timer. Keep those observations separate. A second
driver uses native deadline waits on the producer thread, with no change
to the host timer configuration, offer rate, deadline for counting a miss,
worker limits or outcome checks. Repeat the pilots before the steady runs.

### Isolated session comparison

The test owner generates eleven independent references per width. The
lookup service sees `oodhive:lab:session-lookup:v1`, a zero byte, four
big-endian version bytes and the unpadded base64url reference. A separate
TLS OpenBao identity can request only the `session-lookup` HMAC-SHA-512
operation. The in-memory verifier receives only the resulting 64-byte
indices. Repeating the lookup must give the same result. After the
comparison, verify version overlap, denied use, retirement of version 1
and continued version 2 lookup. No raw reference is recoverable from the
index to re-index an absent client; require reauthentication at retirement.

The lab signs an exact compact UTF-8 JSON object with sorted field names,
integer timestamps, no whitespace and a fixed synthetic vocabulary. All
binary fields use unpadded base64url. Include `iss`, `aud`, `sub`, `jti`,
`purpose`, `profile`, `binding`, `lookup`, `lookup_version`, `account_epoch`,
`policy_epoch`, `scope`, `iat` and `exp`. The CMS comparator wraps this
body in the purpose-5 frame specified in the [qualification record](cryptography-results.md).
The JWT comparator covers the encoded protected header and payload joined
by an ASCII period. Its protected `typ` is `oodhive-lab+jwt`. Only the
independently selected ML-DSA-87 public AKP key is eligible. `kid` is the
SHA-256 JWK thumbprint over exactly `alg`, `kty` and `pub` in that order.

The untrusted cache holds only a bounded deadline and an integrity tag.
An independent verifier-owned key authenticates a fixed domain separator,
SHA3-512 of the expected complete frame, SHA3-512 of the exact signed DER
and the big-endian deadline. Only successful dual verification can fill
it. Expiry is the minimum of the session expiry, original checkpoint
deadline and four seconds after insertion. A missing entry requires both
checks; a corrupt entry is refused. Recheck proof, factor, committed state,
current scope, policy, account epoch, profile, key status, expiry and
checkpoint independently at every use.

The model uses controlled writer and proof decisions and the same eleven
lookup results per width across all modes. Compare issue, full check,
cache fill, positive read and cache-unavailable processing separately.
Physical storage, live browser proof generation, login, permission
propagation and gateway transport are outside this model. The real browser
keeps its existing 32-byte opaque reference and proof contract. No public
bearer route or alternate production session format is introduced.

### IAM sign-in and authenticated reads

STORY-022.07 starts with a local diagnostic. Use the `auth_login_capacity`
release test, one native IAM TLS listener, eight Tokio threads, the
PostgreSQL testcontainer, a fixture event publisher and a separate real
OpenBao 2.6.2 process. Set up 16 synthetic verified accounts with no
enrolled factor. Establish 128 independent sessions, including an initial
read for each one. The native client implements the browser protocol;
there is no Web rendering, public gateway or external network in this test.
The test does not measure an enrolled user's MFA journey or the replica
path. It must not be used to qualify the deployed service.

Keep the eight HTTP permits and two STANDARD workers. One source generates
all traffic. In this fixture alone, use one-second rate windows for 180
source attempts, 10 per account and 4,096 challenges. These values allow
the test to distinguish capacity from per-source policy. Never use these
budgets to describe the default service or change deployed limits.

- Use waves of 1, 4, 8, 16, 32, 64 and 128 sessions. Run at least ten
  waves and at least 128 observations per width. Measure challenge, proof
  creation, GET and confirmed identity together. In a separate sweep,
  obtain each fresh proof first and time the synchronized GETs alone.
  Record HTTP entries, status categories and peak handlers from router
  entry to response creation. Include I/O waits. Count any proof or
  identity failure; client wave size and peak handlers are separate.
- Offer 60 new password sign-ins/s for ten seconds. Repeat for five
  seconds with ten waves of 32 established readers at 500 ms intervals.
  No retries. Count missed dispatches and drain all operations. Record
  issuance and first protected read from the scheduled start, including
  proof creation. Require the issued cookie, expected identity, successful
  independent read and matching writer session delta. Record HTTP 429 and
  503 separately. A 503 alone cannot identify a specific internal cause.
- Verify that established reads overlapped password handlers and that an
  additional sign-in and protected read succeed after pressure. Quantiles
  use successful observations; report all denominators and failures
  separately. Sequential waves do not establish maximum sustained throughput.
