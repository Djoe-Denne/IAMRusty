# Cryptography qualification results, 2026-12-20

**Decision: the end-to-end envelope remains unqualified.** The selected
password candidate is `STANDARD` with 512 MiB Argon2id and an independent
software MAC service. The measured latency and capacity do not establish
60 successful eligible logins per second. `HARDENED`, hardware `MAX`, the
MAX transport and the new signature/session profiles remain unavailable
as deployment choices. No result authorizes a fallback.

The [protocol and inventory](cryptography-qualification.md) define the
host, workload, controls and excluded systems. The [password contract](password-verifier.md)
defines the installed record, operator permissions, costs and failure rules.
Revisit the software decision by 2027-01-19 or upon a relevant dependency
or protocol change. These measurements do not confer independent security
approval or module certification.

**Delivery decision, 2026-12-20.** The owner accepts the measured throughput
limitation for the current delivery. Keep 512 MiB, three passes, four
logical lanes and two workers. This satisfies the explicit decision
required by STORY-022.02 criterion 4: the measured configuration does
not qualify. STORY-022 E8 remains open. Do not reserve capacity on the
strength of the component measurements.
[STORY-022.07](../../obsidian/AI%20FOR%20ALL/projects/aiforall/product-backlog/tasks/story-022.07%20-%20Investigate-password-login-capacity-and-authenticated-traffic-under-load.md)
owns the performance investigation. The security and functional checks,
including account revocation, remain in force.

## Password screen

The release matrix executed all 54 combinations, 11 samples each. The
published [RFC 9106 section 5.3](https://www.rfc-editor.org/rfc/rfc9106.html#section-5.3)
known-answer check ran before measuring each combination. The first
operation is separate. With ten warm samples, nearest-rank P95 and P99
both select the largest observation. Those estimates have low resolution.

At three passes and four logical lanes, warm median times for
64/128/256/512/1024/2048 MiB were 77.859, 161.807, 338.992, 694.445,
1511.261 and 3151.878 ms. The high-memory RFC control (2048 MiB, one
pass, four lanes) had median 1345.317 ms and P95/P99 1378.740 ms. At
the owner's 512 MiB, one/two/three passes with four lanes gave medians
of approximately 311/503/694 ms. Three passes retain the higher tested
work at this memory. Four lanes use the same lane count as both RFC
controls. They do not mean four operating-system threads. The selected
profile measured 699.342 ms cold, 757.659 ms P95/P99, 1.42 sequential
derivations/s, 7734.375 ms total process CPU and 528,376 KiB peak RSS.
Allocation and clearing are included. No smaller setting is accepted by
the application. Binary SHA-256:
`f03d3a299888a214e6e8b1089a5c2ac477bb14eb66ec94bfbd8e4ed889587584`.

The separate real OpenBao 2.6.2 provider smoke used 128-byte synthetic
messages and independent TLS connections. After one cold operation,
100 HMACs measured 12.902/26.501/27.217 ms at P50/P95/P99. Verification
measured 12.954/26.596/27.834 ms. This excludes the application's
metadata fences and does not measure a service quota. Operator denial,
restoration, a second version and retirement were observed. On the native
IAM writer, `it-f98999b4486b4d31bb7a86b3704da50d` exercised the restricted
role over the hybrid baseline, rotation across two IAM listeners, a stopped
provider, the account binding, failure count and session count.

### Offered load and accounting

The first four pilots used Tokio timer dispatch. At 120/s the Windows
timer missed 112–118 of 240 dispatches. They remain separate observations.
The second set used native deadline pacing (binary SHA-256
`a620d2299bb5a08bf09e763b7970ed889a4f16c4b214132df3f2af3fba2fe72a`).
These pilots preceded the explicit single-group TLS client. Each offered
720 valid verification tickets in 12 seconds. No ticket missed dispatch
in the second set. In order of increasing concurrency:

- One worker completed 16, including 15 inside the window, and shed 704.
  Latency was 767/818/818 ms; peak process working set 522 MiB.
- Two workers completed 30, including 28 inside the window, and shed 690.
  Latency was 809/823/828 ms; peak working set 1034 MiB.
- Four workers completed 51, including 47 inside the window, and shed 669.
  Latency was 983/1038/1060 ms; peak working set 2058 MiB.
- Eight workers completed 64, including 56 inside the window, and shed 656.
  Latency was 1561/1726/1764 ms; peak working set 4106 MiB.

The producer and verifier both bound concurrency. Each pilot had a
positive recovery and a separate refusal with the provider role withdrawn.
The two-worker deployment profile reserves 1 GiB for workspaces. More
workers increased throughput on this host while adding latency and
resident memory. Physical DRAM traffic was not observable. No measured
cost for external network, electricity, hardware, cloud APIs or operations
is available. A database or backup alone lacks the separate MAC key; loss
of the authority or its role requires immediate containment and independent
credential recovery. No password-distribution or compromise-rate estimate
is inferred from these timings.

### Sustained password verification

The optimized test at `c0e48de4a3c3b32ec691cd658a19af2af235673d`
used one AMD Ryzen 9 9950X (16 cores, 32 logical processors), 64 GiB
DDR5 (two 32 GiB modules configured at 6,000 MT/s), Windows 11 Pro x64
build 26300, Rust 1.99.1 MSVC and a separate OpenBao 2.6.2 process on
the same host over TLS. The application used the CPU. The operating
system reported 61.56 GiB visible. Test executable SHA-256:
`f217d13ea457fff7c42d9e95960e8daa6dc3f309ee86f3d1f7b1d70490ead459`.

Each measured window offered 36,000 valid verifications over 600 seconds
after a separate 120-second warmup. Latencies below are P50/P95/P99 of
successful verifications, including work that completed during drain.
Throughput counts only work finished inside the window. CPU seconds and
peak working set cover the whole test process, including warmup, overload
and controls, excluding the separate provider.

- A: 1,428 in time (2.38/s), two late, 34,570 shed. Latency
  828.450/892.532/927.198 ms, 1,440.875 CPU seconds, 1,084,387,328
  peak bytes. Recovery took 748.530 ms.
- B: 1,464 in time (2.44/s), two late, 34,534 shed. Latency
  803.905/866.640/931.066 ms, 1,439.500 CPU seconds, 1,084,907,520
  peak bytes. Recovery took 770.063 ms.
- C: 1,488 in time (2.48/s), two late, 34,510 shed. Latency
  795.277/838.166/870.120 ms, 1,446.094 CPU seconds, 1,084,911,616
  peak bytes. Recovery took 697.915 ms.

**Combined: 4,380 in 1,800 seconds, or 2.43/s.** Of 108,000 offers,
4.06% finished in time, six finished after the windows and 103,614
(95.94%) were shed. All three runs reached two concurrent verifications.
Each separate ten-second burst at 120/s completed 24 in time, two late
and shed 1,174. No schedule misses, provider errors, timeouts or
mismatches occurred in the nine phases. All three recovery checks
succeeded and withdrawal of the provider role denied verification.

The producer immediately sheds a ticket when both slots are occupied.
These counts are local admission outcomes. They do not measure HTTP
status codes, live traffic, authenticated requests or completed logins.
A P95 below one second for the accepted minority cannot demonstrate the
login latency or throughput objective.

The measured throughput gap is about 24.7 times for this one component.
This ratio cannot predict a replica count: adding workers to the same
machine already showed diminishing throughput gains and higher latency.
STORY-022.07 will measure the provider, memory, CPU and writer separately,
then repeat the mixed workload with independently resourced replicas.
Keep the current policy until a representative test establishes capacity.

## Signature and container screen

The same optimized RustCrypto build (`ml-dsa` 0.1.3, `slh-dsa` 0.2.0,
`signature` 3.0.0, single worker, system scheduling) used a fixed public
1024-byte message and new independent keys. The first operation was cold;
ten warm observations give the following medians in milliseconds for key
generation, signing and verification. Parentheses give P95/P99 for the
same operations. CPU covers the whole 11-iteration process, including
negative verification. Throughput is the reciprocal of the warm mean
operation time, not a sustained issuance guarantee.

- ML-DSA-87: 0.171/0.437/0.055 (0.200/1.349/0.063), 1896.42 signs/s,
  15.625 ms CPU, 5044 KiB peak RSS.
- SLH-DSA-SHAKE-256s: 62.829/760.616/1.047 (63.922/772.490/1.103),
  1.31 signs/s, 9046.875 ms CPU, 4688 KiB peak RSS.
- SLH-DSA-SHAKE-256f: 3.947/79.548/2.135 (4.029/80.927/2.216),
  12.54 signs/s, 968.750 ms CPU, 4768 KiB peak RSS.
- SLH-DSA-SHA2-256s: 12.989/185.287/0.256 (13.583/188.565/0.270),
  5.39 signs/s, 2203.125 ms CPU, 4708 KiB peak RSS.
- SLH-DSA-SHA2-256f: 0.817/17.741/0.485 (0.946/18.021/0.499),
  56.25 signs/s, 218.750 ms CPU, 4792 KiB peak RSS.

The signature binary SHA-256 is
`9e4622c51ad26c95e7bf4d6eee7de3eea0e685fa69422f93145adcefba83da22`.
The original controller recorded base `a04a86f5` for both grids; the
signature source was still a working-tree addition. This is separate
from the later CMS build. No signer quota was imposed in the component
test. CPU resolution is particularly coarse for ML-DSA. Even the fastest
measured single SLH worker fell below 60/s before account, database and
second-signature work. The SHAKE-256s reference remains the comparison
point. SHA2-256f merits further measurement for issuance; its size and
the shared CMS digest remain costs. No variant is promoted for artifacts,
critical documents, trust manifests, privileged or session authorizations.

Independent checks:

- [Pinned NIST ACVP samples](https://github.com/usnistgov/ACVP-Server/tree/a7f283cdc87d2d6dd93c1bac59e5622c5f9f8324/gen-val/json-files)
  matched all 71 external pure-mode verification results: 11 valid,
  60 rejected. Only `prompt.json` and `expectedResults.json` from the
  FIPS 204/205 signature verification directories are read. The controller
  pins all four file digests. This is sample conformance, not CAVP validation.
- RustCrypto and OpenSSL 3.5.4 cross-verified all five raw algorithms and
  all four detached [CMS](https://www.rfc-editor.org/rfc/rfc5652.html)
  pairs in both directions. Each pair uses independent private keys.
  The fixture CA and signer chains are checked; a one-signer CMS result is
  refused by the application rule. The two signers and CA in this local
  lab share a host and test operator. Independent administrative custody
  and hardware isolation were not demonstrated.
- The detached DER profile uses `id-data`, version 3 and two `SignerInfo`
  entries identified by configured subject key identifiers. The first
  32 bytes of SHA3-512 over each canonical SPKI identify its public key.
  The content starts with ASCII `oodhive:cms-all:v1` and a zero byte, then
  a purpose byte (1–5 in the order listed above), a nonzero big-endian
  64-bit policy epoch, ML and SLH algorithm OIDs in DER each followed by
  the corresponding 32-byte identifier, and a big-endian 16-bit body
  length followed by 1–3900 bytes. The signed input is the DER SET OF
  content-type and SHA-512 message-digest attributes, in pure mode with
  empty signature context. Recompute the digest from the expected full
  content. The verifier pins algorithm, parameters, key, content and both
  results. It rejects missing, truncated, mixed and stale evidence.
- The `256s` pair is 34,419 raw bytes or 34,837 detached DER bytes;
  `256f` is 54,483 raw bytes or 54,901 DER bytes. At 100,000 retained
  objects this means 3,483,700,000 or 5,490,100,000 bytes for the DER
  alone, before content, database overhead, WAL, replication and backups.
  SHA2-256f and SHA2-256s reduce reuse of SHAKE inside the pair. Both
  signatures still depend on the CMS digest, encoding, policy and issuer.
  The sample profile exercises SHA-512, not the complete SHAKE digest
  interoperability matrix or the optional algorithm-protection attribute.
  See [RFC 9882](https://www.rfc-editor.org/rfc/rfc9882.html),
  [RFC 9814](https://www.rfc-editor.org/rfc/rfc9814.html) and
  [OpenSSL CMS](https://docs.openssl.org/3.5/man1/openssl-cms/).

## Session comparison

The [isolated session experiment](cryptography-qualification.md#isolated-session-comparison)
ran 12 cases, 11 observations each, with all refusal controls satisfied.
Binary SHA-256 `8f53a051485af37414e618133b43b8c78b8785416e9b640e196a261acde45c11`
was built with the local session changes on base `c0e48de4`. Each process
uses the same 11 lookup indices per width. The first observation is cold.
For ten warm observations P95 and P99 both select the maximum. These
small samples compare implementations and cannot establish a capacity
limit for live users.

**Lookup.** The 32- and 64-byte references encode to 43 and 86 characters.
Each yields a 64-byte HMAC index. With 21 warm TLS operations per width,
provider P50/P95/P99 were 15.292/25.883/26.021 ms and
15.384/26.165/26.870 ms respectively. Both repeated lookups and distinct
indices were checked. During rotation the previous version stayed valid
until retirement. Role withdrawal denied access, retirement rejected the
old version and the new version remained usable. Keep the existing
32-byte browser reference. Doubling its length increases transport size
without changing the stored index size or qualifying another proof type.

**Opaque and JWT.** At 32/64 bytes the warm median local opaque check
took 1.7/1.8 microseconds on a 482-byte synthetic payload. The ML-DSA-87
comparator took 452.2/444.7 microseconds to issue and 73.1/72.3 microseconds
to check. Its compact token was 6,938 bytes including a 6,170-character
signature. Its one-key JWKS was 3,571 bytes, inside the 4,096-byte slot
and 1 MiB document budgets. This does not establish rotation capacity,
header compatibility or support across consumers. RustCrypto and OpenSSL
both verified the published [RFC 9964 Appendix A.1](https://www.rfc-editor.org/rfc/rfc9964.html#appendix-A.1)
JWS. The controller also checked the public JWK thumbprint. The lab type
has no platform issuer or public endpoint.

**Dual authorization.** With ML-DSA-87 and each SLH-DSA variant, the
following warm medians in milliseconds give issuance, full verification,
cache fill, authenticated cache hit and full verification when the cache
is missing, respectively. Within each entry the first sequence uses a
32-byte reference and the second uses 64 bytes.

- SHAKE-256s: 772.515 / 1.287 / 1.341 / 0.102 / 1.246;
  774.704 / 1.236 / 1.289 / 0.101 / 1.197.
- SHAKE-256f: 81.410 / 2.333 / 2.490 / 0.160 / 2.305;
  81.667 / 2.396 / 2.511 / 0.159 / 2.345.
- SHA2-256s: 194.857 / 0.449 / 0.517 / 0.102 / 0.425;
  189.359 / 0.444 / 0.507 / 0.102 / 0.405.
- SHA2-256f: 18.612 / 0.742 / 0.852 / 0.157 / 0.711;
  18.237 / 0.690 / 0.825 / 0.154 / 0.670.

Across those eight cases the warm P95/P99 ranged from 19.419 to
795.960 ms for issuance, 0.492 to 2.529 ms for full verification and
0.107 to 0.168 ms for a hit. Individual dual-case processes used
0.250–8.641 CPU seconds and peaked at 5.33–5.72 MiB. This includes
controls and initialization. Provider timings above are separate.

The cache reduces repeated signature work only. It cannot remove issuance,
lookup, current authorization or proof checks. The experiment rejected
changed binding, scope, lookup identity, policy, account epoch and
unavailable or partial issuance. Rotation tests covered a bounded overlap,
an immediate change, retirement and a new authorized profile. These tests
use synthetic decisions for current state. The live browser client,
database, gateway, cache service and distributed key propagation still
need separate evidence. No new session profile is approved.

## Transport screen

On loopback, OpenSSL 3.5.4 negotiated TLS 1.3 and
`TLS_AES_256_GCM_SHA384`. Its own server accepted both
[RFC 10024](https://www.rfc-editor.org/rfc/rfc10024.html) groups:
`X25519MLKEM768` (2472 handshake bytes read and 1472 written) and
`SecP384r1MLKEM1024` (3017 read and 1921 written). A classical-only server
refused the latter before certificate or HTTP exchange. A separate
OpenBao 2.6.2 TLS listener accepted `X25519MLKEM768` (2559 read and
1502 written) and refused `SecP384r1MLKEM1024`.

In the same order, total client CPU for ten warm processes was
156.25/125/125 ms. Median process times were 1022.6/1026.1/1023.1 ms.
These include process startup, the health request and shutdown; they
cannot be used as handshake latency. Retain the earlier inconclusive
refusal observations separately: OpenSSL displayed `Verification: OK`
when no peer certificate arrived. The final control requires the actual
failure alert, no certificate, no cipher, no negotiated group and no HTTP.

The Rust client uses `rustls` 0.23.46 with an explicit AWS-LC provider,
one group, one cipher, TLS 1.3 and private roots. The loopback server
observed the selected group and cipher. Classical-only and unrelated
trust roots were refused. Both Transit adapters require the explicit
software profile. The native Hive API and protected content test
`it-5ad480c17f334a0ba6bb985680172bfd` passed with these restrictions.
These results are specific to those clients. They do
not qualify other gateway, database, directory or external-provider legs,
an HSM, a new KEM or a MAX transport. The current trust and custody
limitations remain material.

[NIST selected HQC for standardization](https://csrc.nist.gov/news/2025/hqc-announced-as-a-4th-round-selection).
The [selected algorithms register](https://csrc.nist.gov/Projects/post-quantum-cryptography/post-quantum-cryptography-standardization/selected-algorithms)
still listed its FIPS publication as forthcoming at this review. Track
the final standard, maintained implementations, peer support and wire
identifiers. The application does not enable HQC.

## What survives a failure

- **Password authority unavailable or under load.** The stored record
  cannot authorize a session by itself. Reject the operation before
  committing any credential or factor transition. The real provider
  denial test observed HTTP 503 with unchanged failure and session counts;
  no new cookie was issued. Process saturation was tested independently.
  Recovery still requires a provider for the new verifier. An identity
  administrator must revoke suspect roles, restore a trusted authority
  and require verified recovery if key custody is uncertain.
- **Database or backup exposure.** The writer stores a bounded versioned
  tag and public derivation metadata. The independent provider key and
  operating role are outside those tables. This separation depends on
  backup configuration and operator permissions. No physical database
  backup or operator-host compromise was simulated. Metadata confidentiality
  is not provided by the password record.
- **One signing family or signing authority unavailable.** A positive
  answer from either family alone cannot complete ALL verification. Both
  signatures must cover the same independently reconstructed content.
  The remaining family can still reject incomplete or inconsistent evidence.
  A shared trust-store or issuer compromise remains material. Quarantine
  dependent authorizations and reissue under a new eligible key set after
  review. The isolated software tests cannot attest separate hardware
  failure domains.
- **Organization key withdrawal.** Generic record and actual project
  operations require live authorization. An earlier success cannot
  authorize a new read, write, search or deferred restore. The writer
  showed distinct nonces and wrapped keys for successive project versions.
  Rewrapping an existing envelope preserves its ciphertext and nonce;
  recovery verification only opens an isolated copy. The positive
  restoration procedure, loss of a required version and exact scope are
  described in [organization custody](organization-custody.md).
- **Policy regression.** The required CI check rejects unsupported
  primitive dependencies and algorithm call sites, altered Argon2id costs
  or version, a wrong MAC purpose or digest, a weaker TLS selection and
  an inline or fixture profile in the deployment example. A negative case
  outside the affected adapter cannot substitute for its production
  configuration. The refusal controls explicitly mutate those production
  inputs and keep the original as a positive control.

## Reproduction

Use the native Windows Cargo slot, release builds and temporary output
paths. Build the isolated workspace with
`cargo build --release --locked --manifest-path ops/crypto/qualification/Cargo.toml`.
Use `ops/crypto/measure.py password` and `ops/crypto/measure.py signatures`
with `--release-dir` and distinct new `--output` paths. Run the `signatures`
binary with each named algorithm and `--interop`. Set `OPENSSL` to the
verified 3.5.4 binary. `ops/crypto/cms_interop.py --release-dir <dir> <SLH-suite>`
uses only disposable fixture keys and deletes the temporary directory.
`ops/crypto/public_vectors.py --release-dir <dir>` fetches the four pinned
public inputs unless `--offline <directory>` is supplied.

For provider checks, set `OODHIVE_TEST_BAO` to the verified OpenBao 2.6.2
executable. Run `ops/crypto/tls_groups.py` for the fixed local peer matrix.
Build `cargo test --locked --release -p iam-service --test password_capacity --no-run`.
Pass the produced release test executable to `ops/crypto/capacity.py` with
`--binary`, a new `--output` path and one of `pilot-1`, `pilot-2`, `pilot-4`,
`pilot-8`, `steady-2`. Keep each result distinct, including failures.

With the same release directory, use `ops/crypto/rfc9964.py --release-dir <dir>`
for the published JWS and `ops/crypto/session_cases.py --release-dir <dir>
--output <new-file>` for the isolated session cases. The native IAM probe
uses `ops/tests/it-native.ps1 -Suite iam -TestBinary auth_login_capacity`
with an approved local testcontainer lease and the same provider variables.

`python -B ops/crypto/policy.py` checks the versioned call-site and
configuration rules in the required CI Format job. Its mutation controls
execute via `python -B -m unittest discover -s ops/crypto -p 'test_*.py'`.
These checks inspect known call forms, dependency declarations and static
configuration. Review of new libraries, indirect calls and deployment
configuration is still required. CI does not authorize an exception.
