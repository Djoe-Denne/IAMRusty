# Overlay opt-in mesh AuthN — `kind-mesh` (ADR-0308)

**Pas le défaut.** Distinct de [`../kind`](../kind). **Ne pas** l’ajouter à `../kind/kustomization.yaml`.

Le HelmRelease Flux `../kind/helmrelease-envoy-gateway.yaml` reste **commenté** et hors `resources`. Flux n’est pas sur `aiforall-local`. 0308 reste **Accepted / Partial** (staleness non décidé, mesh non défaut, Flux commenté).

## Apply

Before applying the overlay, provision the independent IAM Transit authority
as described by the [verifier contract](../../../../../docs/contracts/password-verifier.md#operator-inputs).
The operator supplies the `iam-password-verifier` Secret in
`aiforall-platform`. Its required keys are `origin`, `key-id`, `version`,
`ca.crt` and `token`. The optional `previous-until` is the Unix timestamp
of an approved predecessor deadline. Keep the Secret outside Git. Only IAM
mounts the two files, without `subPath`, so an updated role can be reread.
Roll the deployment after changes to the other inputs.

Use the certificate's HTTPS service name for `origin`. The dedicated
egress rule permits IAM to reach TCP 8200 on pods labelled
`app.kubernetes.io/name=iam-password-verifier` in `aiforall-verifier`.
The provider operator must allow that source at ingress. No provisioner
or root credential is installed by this overlay.

```bash
# Contexte kind-aiforall-local uniquement. Ne pas viser kind-apparatus-p4-it.
pwsh ops/deploy/deploy-mesh.ps1
```

`deploy-mesh.ps1` compile ext-authz dans Docker, `kind load` les images déjà construites (`aiforall-*-service:latest`, ext-authz, postgres, openfga, alpine), régénère les certificats, puis applique le rendu de `kubectl kustomize --load-restrictor LoadRestrictionsNone`. Les ConfigMaps de config sortent du répertoire de l’overlay ; `kubectl apply -k` seul est refusé par le load restrictor. Kind ne compile pas les services.

## Contenu

| Ressource | Rôle |
|---|---|
| `platform-services.yaml` | Postgres in-cluster (sans hostPort 5432), OpenFGA, IAM, Hive, Telegraph, Manifesto. Image locale, `TRUSTED_GATEWAY_SAN=envoy-mesh`, certificat client obligatoire. Remplace les Deployments pause du même nom. `kubectl apply -k ops/deploy/apps/overlays/kind` les remet en pause. |
| `ext-authz` | Check HTTP JWT. JWKS `https://iam.aiforall-platform.svc.cluster.local:8443/iam/.well-known/jwks.json`. |
| `envoy-mesh` | Routes exactes signup, login, JWKS sans Check (`ExtAuthzPerRoute.disabled`). Préfixes `/iam/`, `/hive/`, `/telegraph/`, `/manifesto/`. Pas de filtre JWT Envoy. Admin sur `127.0.0.1:9901`. |

Les SAN DNS `*.aiforall-platform.svc.cluster.local` sont sur les certificats de service. Compose et un pod Kind branché sur le port hôte 5432 restent exclusifs : le `DROP DATABASE … WITH (FORCE)` du compose de base ne voit pas ce Postgres.

The former E2E shell launchers were retired on 2026-11-06. The
[hosted k6 campaign](../../../../tests/k6/ci/README.md) runs its own
disposable deployment. Its results do not qualify this optional overlay.
