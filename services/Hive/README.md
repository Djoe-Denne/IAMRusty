# Hive

Hive manages organizations, invitations, membership, work access and
organization key bindings for protected projects.

- Préfixe HTTP : `/hive` (compose : port hôte **8082**)
- Platform users enter through the gateway with a bound browser session and
  fresh proof. Only authorized administrators can manage key bindings.
- Configure `[[custody]]` for the selected mode. A newly created organization
  needs a successful scoped key test before its first protected write.
- AuthZ : OpenFGA type `organization` ; routes imbriquées via `with_permission_on_param`
- Events : `organization_*` / `member_*` → `sentinel-sync-events`

## Lancer

```bash
cargo run -p hive-migration -- up
cargo run -p hive-service
```

Config : `services/Hive/config/` (`HIVE_*`). Queues `enabled = false` par défaut.

## Documentation

- [Organization setup and recovery](../../docs/functional/organisation.md)
- [Service routes and permissions](../../docs/services/hive.md)
- [KMS, directory and peer configuration](../../docs/guides/enterprise-setup.md)
