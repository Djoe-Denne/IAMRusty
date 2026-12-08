---
title: "STORY-022 — Progressive authentication infrastructure cost estimate"
category: references
tags: [security, architecture]
aliases: ["oodhive authentication budget", "Budget authentification oodhive"]
summary: "An indicative €50/month launch target for oodhive authentication. The €810/month scenario assumes three redundant bare-metal pools. Capacity remains unmeasured."
sources:
  - "User-supplied oodhive infrastructure estimate, 2026-12-08"
  - https://www.scaleway.com/en/pricing/virtual-instances
  - https://www.scaleway.com/en/blog/a-transparent-update-on-scaleway-pricing
  - https://labs.ovhcloud.com/en/shared-hsm
  - https://help.ovhcloud.com/csm/fr-kms-usage?id=
  - https://labs.ovhcloud.com/en/cloud-hsm/
  - https://aws.amazon.com/kms/pricing/
  - https://docs.aws.amazon.com/kms/latest/developerguide/hmac-create-key.html
created: 2026-12-08
updated: 2026-12-08
---

# STORY-022 — Progressive authentication infrastructure cost estimate

> [!summary]
> **Launch target: €50/month before tax in incremental authentication infrastructure**, with an estimated €35–45/month if the existing backend and database are reused. The €810+/month scenario assumes three separate bare-metal pools, each with a standby server. It is a high-availability scenario, not the minimum cost of SECURITY MAX primitives. These are planning estimates, not quotes, commitments or oodhive measurements.

## Deployment stages

| Stage | Indicative monthly budget before tax | Assumptions |
| --- | ---: | --- |
| Bootstrap | €35–45; target €50 | One authentication VM; reuse the backend and database. Optional external KMS budgeted in this scenario. |
| First customers | €75–100 | Separate application and authentication VMs, entry-level managed PostgreSQL, KMS and storage. |
| Growth | €150–300 | More instances, signer isolation and selective redundancy. |
| High availability | €810+ | Three independent specialized physical pools, each with its own standby. |

These scenarios exclude a dedicated HSM, heavy application workloads and staffing. Reprice the actual storage, backups, networking, key rotation and API traffic separately. Six servers at €134.99/month illustrate the €810 threshold (€809.94 before extras); the [Scaleway bare-metal rate](https://www.scaleway.com/en/blog/a-transparent-update-on-scaleway-pricing) establishes the arithmetic, not the suitability of that server.

### Scaleway Paris VM rates used in the estimate

| Instance | vCPU | RAM | Approx. €/month before tax |
| --- | ---: | ---: | ---: |
| DEV1-M | 3 | 4 GB | 14.74 |
| DEV1-L | 4 | 8 GB | 31.27 |
| BASIC3-X2C-4G | 2 | 4 GB | 28.79 |
| BASIC3-X4C-8G | 4 | 8 GB | 57.67 |
| BASIC3-X6C-12G | 6 | 12 GB | 98.98 |
| BASIC3-X8C-16G | 8 | 16 GB | 129.70 |

Monthly figures are approximate (730 hours). Confirm the [live regional pricing](https://www.scaleway.com/en/pricing/virtual-instances) and extras before ordering.

## Bootstrap candidate and security boundaries

- Start with a BASIC3-X2C-4G authentication VM (€28.79/month) beside the existing backend and database. Run the password worker, signing worker and opaque-session manager as separate processes with distinct identities, permissions, resource limits and interfaces. Keep revocation, key separation, cryptographic agility and abuse controls.
- Benchmark Argon2id with 256 MiB and bounded concurrency as a starting point. For uses that justify two signatures, benchmark ML-DSA-87 with SLH-DSA-SHA2-256f as one candidate under `ALL` verification. The [qualification plan](https://github.com/Djoe-Denne/IAMRusty/blob/030253006dc7a9fcc555d392d9f041db0e859155/docs/plans/story-022-security-max-qualification.md) keeps SHAKE-256s as the reference and compares all four category-5 variants. Neither 256 MiB nor SHA2-256f is a deployment decision.
- A shared authentication host remains a common failure and compromise domain. Process separation cannot promise what independent machines and signing authorities provide. Before claiming that a use meets `SECURITY MAX`, qualify its actual custody and isolation; a use requiring independent failure or compromise domains cannot obtain them from one host.
- Treat the `SECURITY MAX` cryptographic policy, deployment topology (`bootstrap`, `growth`, `enterprise`), and password-verifier protection (`STANDARD`, `HARDENED`, `MAX`) as separate axes. Bare metal and per-service redundancy are scale-up choices. An independent verifier-protection key remains mandatory; hardware is optional via the portable software `STANDARD` profile. A failed provider does not trigger an automatic downgrade; no unprotected intermediate verifier is persisted.

## Key service pricing and capability

- **OVHcloud KMS on HSM:** [€1 per key per month, with no request fees](https://labs.ovhcloud.com/en/shared-hsm). Its [documented API](https://help.ovhcloud.com/csm/fr-kms-usage?id=) lists AES-256 keys and encrypt/decrypt, and does not document HMAC. Evaluate it for `HARDENED` only after verifying that the actual AES-256-GCM operation and custody path meet the qualification contract, including nonce, context and rotation. An actor authorized to decrypt is outside the database-only theft guarantee. The bootstrap estimate reserves approximately €1–5/month for key service, subject to key count and usage.
- **AWS KMS:** [HMAC-SHA-512 is supported](https://docs.aws.amazon.com/kms/latest/developerguide/hmac-create-key.html), making it a provider-dependent candidate for `MAX`, subject to custody, access, quotas and latency qualification. The supplied cost model uses one key at US$1/month and US$0.03 per 10,000 calls, before any free-tier allowance. At one billable call per attempt, 10,000 / 100,000 / 1 million / 10 million attempts would cost **US$1.03 / US$1.30 / US$4 / US$31**. Confirm [regional and operation pricing](https://aws.amazon.com/kms/pricing/), eligible free-tier usage, tax, exchange rates and the actual number of calls per attempt. These figures are in US dollars.
- **OVHcloud Cloud HSM:** [PKCS#11 closed beta](https://labs.ovhcloud.com/en/cloud-hsm/) announced for **15 December 2026**, free by application during beta. General-availability pricing and HMAC-SHA-512 support for this use were not established by the announcement.

## Sizing assumptions to test

| Application requests/s | New logins/s | Indicative monthly auth compute |
| ---: | ---: | ---: |
| 10 | 0.1 | €29 |
| 100 | 1 | €29–58 |
| 1,000 | 10 | €99–175 |
| 10,000 | 100 | €500–1,000 |

The table assumes **one new login per 100 application requests** and excludes KMS, storage and systematic high availability. This ratio and the VM's sustainable throughput are unmeasured; shared vCPUs are not dedicated physical cores. Measure the live login mix, bursts, hostile-load behavior, Argon2id memory bandwidth, signature generation and verification, KMS latency and saturation, and end-to-end tail latency before relying on any tier. The story's 60 eligible logins/s qualification target is a separate workload, not a claim about the bootstrap VM. Passkeys can reduce password-hash work for authentications that use them and improve phishing resistance; conventional passkeys carry no implied post-quantum guarantee.

## Related

- [STORY-022 and STORY-022.03 update](https://github.com/Djoe-Denne/IAMRusty/pull/101)
- [[projects/aiforall/aiforall|AIForAll project]]
- [[projects/aiforall/references/auth-security-closure-20261029|Prior local authentication qualification]]
