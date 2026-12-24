# Lazaret

Frontière de capacités et de données, distincte de Manifesto.

- Préfixe : `/lazaret` — compose : **8084** (`8084:8080`)
- Santé : `GET /lazaret/health`, `GET /lazaret/ready`
- JWT utilisateur rustycog : `[auth.jwt]` consommateur (HS256, `iss=iamrusty`, `aud=aiforall`) pour `UserIdExtractor` / `AppState` seulement — **ce n’est pas** l’identité workload
- Identité workload (T3) : `[identity]` — CSR → certificat client (CA logicielle `platform-internal-ca`), puis jeton de session dédié (`iss`/`aud`=`lazaret`, EdDSA). `POST /lazaret/enroll`, `POST /lazaret/session` (pas de middleware IAM). Un jeton crypto-valide n’autorise pas l’appel (T4+)
- Hardened enrollment (2026-12-24): Lazaret fails closed when `RUN_ENV` is unset (`is_hardened_runtime(None) == true`), validates projected ServiceAccount tokens with standard Kubernetes `TokenReview` defaults (`authentication.k8s.io/v1` and `authentication.kubernetes.io/pod-uid`), and exposes `POST /lazaret/internal/enrollment-nonces` behind an mTLS `PeerSanGuard` (rejecting empty SANs and `envoy-mesh`, 1024-byte body cap) so `apparatus-operator` registers single-use nonces bound to `(binding_id, generation, pod_uid)` before enrollment. `VaultHttpSecretResolver` enforces HTTPS URLs (rejecting non-HTTPS except literal loopback `127.0.0.1` / `[::1]` without a CA bundle).
- Base : `lazaret_dev`
- OpenFGA : aucun type ce slice

## Docs

- [../guides/jwt-consommateur.md](../guides/jwt-consommateur.md)
