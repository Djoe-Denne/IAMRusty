# Cheatsheet configuration

Les sections `server`, `database`, `logging`, `queue`, `command` sont des **contrats rustycog**. Ne pas inventer de formes parallèles. `load_config_part("server")` lit les overrides `SERVER_*`, **pas** le préfixe service.

## Préfixes env

| Service | Préfixe | Exemple |
|---|---|---|
| IAMRusty | `IAM_` | `IAM_PASSWORD_VERIFIER__ORIGIN`, `IAM_PASSWORD_VERIFIER__VERSION` |
| Hive | `HIVE_` | `HIVE_OPENFGA__STORE_ID`, `HIVE_QUEUE__ENABLED` |
| Manifesto | `MANIFESTO_` | `MANIFESTO_OPENFGA__AUTHORIZATION_MODEL_ID` |
| Telegraph | `TELEGRAPH_` | `TELEGRAPH_QUEUE__ENABLED` |
| sentinel-sync | (config dédiée) | store / queue du worker |

Use a double underscore for nested keys (`password_verifier.version` → `IAM_PASSWORD_VERIFIER__VERSION`).

## Sections partagées

```toml
[server]
host = "0.0.0.0"
port = 8080
tls_enabled = false

[database]
host = "postgres"          # ou localhost
port = 5432                # 0 = port libre (tests)
db = "hive_dev"
[database.creds]
username = "postgres"
password = "postgres"

[logging]
level = "debug"

[command.retry]
max_attempts = 0           # 0 = pas de retry
base_delay_ms = 50
max_delay_ms = 5000
backoff_multiplier = 2.0
use_jitter = false

[queue]
type = "sqs"
enabled = false
# … region, account_id, host, port, creds LocalStack
default_queues = ["…"]
[queue.queues]
# event_type = ["physical-queue", …]
```

## Browser access and key configuration

Platform users use [browser session admission](authn-jwt.md). Keep
workload credentials separate. The [enterprise setup guide](../guides/enterprise-setup.md)
includes examples and the order in which to configure the services.

- IAM `[password_verifier]`: `profile = "standard"`, independent HMAC key,
  exact version, private CA and role files. See [operator inputs](../contracts/password-verifier.md#operator-inputs).
- Hive `[[custody]]`: one approved wrapping key per entry. Supply
  `organization` for `dedicated` and `enterprise` only.
- Standalone Manifesto `[directory_access]`: separate `token_file` and
  `custody_token_file` for the private Hive peer.
- IAM and Hive `[directory_enrollment]`: opt-in managed directory support.
  WorkConnect owns approved `directory_exports` and `scim` registrations.

## OpenFGA (consommateurs Check)

```toml
[openfga]
scheme = "http"
host = "openfga"           # compose
port = 8080                # 0 en test (random)
# store_id / authorization_model_id via env
cache_ttl_seconds = 0      # tests : skip cache
```

## Files spécifiques Telegraph

`[queues.telegraph-events]` n’est **pas** le contrat rustycog générique : c’est le routage interne event → mode (`email` / `notification`) + template.

## Pièges

- `config/default.toml` n’est pas toujours mergé automatiquement — vérifier le loader du service.
- Queues `enabled = false` en default/dev/test : un `type = "sqs"` ne démarre pas le transport.
- Secrets HMAC et `postgres:postgres` sont dans Git pour le local — **jamais** en prod (TOML production déjà vidés pour JWT).
