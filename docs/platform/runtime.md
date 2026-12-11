# Runtime : compose, standalone, monolithe

## Microservices (défaut)

```bash
git clone --recurse-submodules https://github.com/Djoe-Denne/IAMRusty.git oodhive
cd oodhive
docker compose up -d
```

Le compose démarre postgres, LocalStack, OpenFGA (migrate + run), crée les bases, puis `iam-service`, `telegraph-service`, `hive-service`, `manifesto-service`.

Outils (profil `tools`, hors `up` par défaut) :

```bash
docker compose --profile tools run --rm truncate-db
docker compose --profile tools run --rm verify-emails
docker compose --profile tools run --rm list-databases
```

`truncate-db` / `verify-emails` ciblent `iam_dev` par défaut (`TARGET_DB`).

## Standalone (dev crate)

RustyCog selects the TOML profile under `<Service>/config/` using `RUN_ENV`
(`development`, `test`, etc.). The loader defaults to `development`.
Service-specific overrides use prefixes such as `IAM_`, `HIVE_`, `TELEGRAPH_`,
and `MANIFESTO_`.

Exemples :

```bash
cargo run -p manifesto-service
cargo run -p sentinel-sync
```

Migrations : `cargo run -p manifesto-migration -- up` (même schéma pour `iam-migration`, `hive-migration`, `telegraph-migration` selon les crates du service).

## Monolithe modulaire

Package `oodhive-monolith`. Il **ne** appelle **pas** les `run()` des services : setup → extract `create_router(state)` → `start_background_tasks()` → un seul `compose_routes` ([`runtime/monolith/src/routes.rs`](../../runtime/monolith/src/routes.rs)).

Chemins identiques au standalone grâce aux `SERVICE_PREFIX` :

- `/iam/...`
- `/telegraph/...`
- `/hive/...`
- `/manifesto/...`
- `/health` (monolithe) et `/ready` (crate `readiness`, attaché sur le routeur composé)

Les tests d’intégration de chaque service doivent renvoyer une base URL **déjà préfixée** (`/hive`, …) pour rester valides dans les deux modes.

## Readiness

La crate [`crates/readiness/`](../../crates/readiness/) expose `/ready`. Les factories de queue rustycog peuvent **réussir en no-op** : un boot « OK » ne prouve pas que SQS/Kafka est live. Les probes doivent classer ce cas (voir le concept wiki `queue-readiness-signaling`).

`OpenFgaClientConfig.port = 0` : le client choisit un port libre (fixture test). En compose, OpenFGA écoute 8080 **dans** le réseau ; l’hôte mappe 8090.

## OpenFGA local

1. Compose démarre migrate puis `openfga run`.
2. Créer un store et pousser [`ops/openfga/model.fga`](../../ops/openfga/model.fga) (CLI `fga`, ou `ops/openfga/ensure-host-store.ps1` sur la chaîne hôte).
3. Injecter `HIVE_OPENFGA__STORE_ID`, `HIVE_OPENFGA__AUTHORIZATION_MODEL_ID` (idem `MANIFESTO_`, `TELEGRAPH_`, `SENTINEL_SYNC_`).

Sans store_id, les Check HTTP fail-closed (403 + log upstream).

Chaîne hôte (queues + worker) : `just up-infra` → `just monolith` (restart si queues off) → `just sentinel-sync`.

## Suite

- [overview.md](overview.md)
- [config-cheatsheet.md](config-cheatsheet.md)
- Wiki : `projects/aiforall/skills/running-aiforall-runtime-modes`
