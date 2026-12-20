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

`python -B ops/crypto/policy.py` checks the versioned call-site and
configuration rules in the required CI Format job. Its mutation controls
execute via `python -B -m unittest discover -s ops/crypto -p 'test_*.py'`.
These checks inspect known call forms, dependency declarations and static
configuration. Review of new libraries, indirect calls and deployment
configuration is still required. CI does not authorize an exception.
