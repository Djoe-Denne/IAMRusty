# Hosted Ubuntu k6 — health, browser OAuth, and TLS/SAN

Le workflow `k6-e2e` exécute une pile autonome sur une VM Ubuntu jetable, en
manuel ou automatiquement depuis la CI de base après les builds. Le
[contrat Proposed](../../../../docs/contracts/k6-three-scenario-ubuntu-ci.md)
décrit ses frontières. Première campagne complète mesurée :
[run43461703946](https://github.com/Djoe-Denne/IAMRusty/actions/runs/43461703946),
34checks et corrélations parent PASS, restauration/cleanup PASS.
Voir le [bilan et ses limites](../../../../docs/missions/20261113-k6-ubuntu-e2e-results.md).
Un succès des seuls helpers Python ou du packaging ne qualifie pas l'E2E.

Première voie **automatique avec Allure/Pages** qualifiée :
[run43473245852](https://github.com/Djoe-Denne/IAMRusty/actions/runs/43473245852),
source741d0435, E2E34/34 et publication PASS en parallèle des couvertures.
[Bilan et limites](../../../../docs/missions/20261113-k6-auto-reporting-results.md) :
la CI globale de ce run reste rouge sur une IT Manifesto distincte.

## Éléments livrés

- `evidence.py` validates the ordered catalogue, fresh named-check summaries,
  process exit, OAuth correlation, and SAN causality and restoration.
- `inputs.py`, `config/*.toml.in` : secrets neufs et configurations publiques
  fermées, sans import de configuration opérateur ; chargées par les vrais
  services dans la campagne qualifiée sur les images applicatives indiquées.
- `config/envoy.yaml` : profil navigateur TLS, upstreams mTLS vérifiés,
  ext-authz fail-closed, stripping principal et exemptions exactes OAuth/health.
- `chart/` renders the isolated fixtures in the owned Kind run. The
  `ciEnabled: true` profile adds the IAM alias and real ext-authz workload.
  It does not authorize deploying into a pre-existing lab.
- `pki.py` creates run-owned signing keys and TLS identities, including the
  same-CA SAN controls, without importing them into system trust.

### Session replica bootstrap

The hosted campaign uses a separate subscriber database in its owned
PostgreSQL 15 instance. It applies the production publication, subscriber,
and readiness SQL, with a separately created slot for same-cluster apply.
The gateway receives the read-only subscriber login and distinct IAM
workload capabilities. The fixture does not use a hosted or local shared
database, operator PKI, or a pre-existing cluster.

Before running the catalogue, the parent verifies that a checkpoint from
the actual gateway probe reached the initialized subscriber. The bootstrap
boolean in the public admission receipt is only evidence of that step.

The disposable IAM fixture starts in compatibility mode for the existing
SAN, OAuth and provider-link witnesses. The parent registers the browser test
accounts through the existing fixture API before switching the owned IAM
deployment to the browser-serving profile. The browser cases run with legacy
credential routes closed. The parent switches back only for the historical
JWT recovery witnesses below. Each switch waits for rollout and for the
gateway to route to the current IAM endpoint.

After the catalogue, the parent creates dedicated accounts and uses the
real IAM reset HTTP flow. It reads verification and reset proofs from the
run-owned outbox; the mail relay is outside this scenario. One IAM deployment
exercises authoritative direct `/api/me` over a loopback-only listener with a
local JWKS publisher; the other uses the trusted Envoy
gateway certificate. Both observe the old and new password sessions against
the same writer. The nominal case also rotates the old session after requesting
reset and verifies that confirmation revokes the replacement. Fresh gateway
decision totals and a separate mTLS Envoy authority listener corroborate
the source of mesh verdicts. The nominal case also verifies the signed-in
password-change exception and uses the run-only signer to witness a legacy
JWT without an epoch claim.
The degraded case locks writes to the subscriber's epoch table, leaving reads
and readiness available. It checks the writer and subscriber epochs independently
and verifies the logical apply worker is waiting for that table. After the lock
ends, a fresh gateway proof and exact decision counts verify replica admission.
With apply still paused, a separate timed writer lock blocks the authoritative read. The
presented current token must get `503` without reaching IAM's protected route.
Measurements begin before the confirmation request; only statuses, counts,
and relative times are retained in the public receipt.

A test listener uses the same one-second Check filter and IAM profile route.
Its relay receives a real positive Check from the gateway, then attempts to
deliver it after at least 1.25 seconds. The receipt requires Envoy's `503`,
the relay's late-positive witness, no new requests in the IAM downstream
cluster, and a subsequent successful control on the normal listener.

The two concurrent HTTP writer cases hold the test account row and verify
the order of the blocked renewal and reset statements before releasing it.
The receipt distinguishes reset-first refusal from rotation-first success
followed by revocation of the returned session.

### Monolith admission preview

An authorized same-repository PR preview may select `recovery_workloads`
when dispatching `k6-e2e.yml` on the PR's branch. The additional native
bundle must come from the monolith build in the same ordinary CI attempt
as IAM, OAuthConnect, and Ext Authz. It includes the monolith, three
standalone services and four migration binaries. Packaging verifies revision, ABI, and digest
with the existing mechanism; the hosted campaign does not invoke Cargo.
The `/k6-e2e` comment and automatic post-merge catalogue continue to use the
three standard bundles.

After all four producer builds succeed, run:

```bash
gh workflow run k6-e2e.yml --ref "$PR_HEAD_BRANCH" \
  -f pr_number="$PR_NUMBER" -f recovery_workloads=true
```

The preview runs the real monolith in a separate owned pod with private
backing databases for the other services. Its IAM router shares the
authoritative writer with standalone IAM. Nested service verifiers call
the monolith's own loopback IAM authority, and the nested observation
starts from a reset committed through the monolith. The same Hive, Telegraph and
Manifesto checks run against their standalone deployments, which use the
standalone IAM authority over TLS. The test checks Hive and Manifesto
anonymous reads separately from a revoked bearer. During an independently
witnessed authority outage, presented credentials get temporary refusals,
anonymous reads continue, and the Manifesto write count remains unchanged.
It also reads a seeded binding through Manifesto's separate workload JWT
path before and after reset and checks that a platform bearer cannot use
that path.

The preview also copies the companion route matches from the opt-in Kind
Envoy overlay into the disposable ingress, using separately deployed
service processes with gateway-only mTLS admission. It records healthy
replica attribution and checks Envoy's per-service upstream counters to
distinguish revoked or malformed credentials from requests that actually
reached the services. An absent credential takes the guest route without
calling Check.
The issuer-isolation case registers a run-owned organization signing key
through IAM and verifies its published scope. It checks that an organization
JWT with the same UUID still reaches Hive after reset, does not gain access
to an IAM platform account, and cannot use a lookalike issuer. An unrelated
platform account must remain admitted in the same window.

## Run the complete campaign on a PR

1. Wait for **Build (IAMRusty)**, **Build (OAuthConnect)**, and **Build (Ext Authz)**
   in the current PR's ordinary `CI` run to finish successfully. They save
   `k6-binaries-<role>-<run_id>-<attempt>` for seven days. They are the usual
   debug Linux executables, not LLVM coverage outputs.
2. On an open, same-repository PR targeting `master`, an authorized repository
   writer posts exactly:

   ```text
   /k6-e2e
   ```

3. Open **PR comment — full k6 E2E from saved binaries** in Actions. The summary
   identifies the PR merge, producer run and attempt. Check the campaign,
   independent cleanup, and final revision verification. Allure is downloadable
   from the run; the PR workflow neither posts a success to the required CI
   check nor publishes to Pages.

Admission chooses the newest ordinary CI run and attempt for the exact current
head/base pair. API artifact metadata identifies the PR head; the executable
manifests, verified merge checkout and published results identify the GitHub
merge commit. A missing role (including a skipped selective build), failed
build, expired artifact, mismatched merge or digest, or a PR updated during
the campaign fails the request. There is no lookup of older attempts, Cargo
fallback, or substitution from `master`. Run or wait for the ordinary builds
to produce a coherent current attempt before trying again; a rerun of failed
jobs alone may not republish all three bundles.

The comment listener must first exist on `master`. For pre-merge validation of
changes to the listener or harness, a writer can run the existing reusable
workflow on the PR's **own head branch**, supplying its number:

```bash
gh workflow run k6-e2e.yml --ref "$PR_HEAD_BRANCH" -f pr_number="$PR_NUMBER"
```

This uses the same admission, campaign, packaging and freshness checks; it
does not test delivery of actual comment events. Neither mode accepts forks,
operator credentials, arbitrary artifact IDs, or an existing cluster. The
listener only runs PR code after live write-authorization and merge checks,
with a read-only token, no inherited secrets, no persisted checkout
credentials and no Actions cache.

## Package saved `master` builds

La matrice `build` de `ci.yml` utilise Ubuntu24.04 et conserve les sorties
**dev/debug non instrumentées** pour IAM (migration comprise), OAuthConnect et
ext-authz. Ce sont les mêmes compilations que les jobs de build, pas celles
de la couverture. Aucun cache ou ancien binaire n'est utilisé comme fallback.
Les trois bundles sont nommés `k6-binaries-<role>-<run_id>-<attempt>` et conservés
sept jours, avec SHA256, provenance, flags et métadonnées ELF.

Le workflow **`k6-images.yml`** est indépendant et manuel. Lorsque ces trois jobs
build sont verts et leurs bundles disponibles, il peut tourner même si les IT
de la CI productrice ne sont pas terminées :

```bash
gh workflow run k6-images.yml --ref master \
  -f producer_run_id="$RUN_ID" \
  -f producer_attempt="$ATTEMPT" \
  -f target_sha="$TARGET_SHA"
```

These three inputs refer to one explicit `master` CI run, attempt, and
application SHA. This saved-image packaging route does not accept PR runs.
Wrong producer or attempt, incomplete builds, expiry, instrumentation, or
corruption fail without an automatic rebuild.

`artifacts.py` vérifie la provenance API et le digest de l'archive avant extraction.
`binaries.py` vérifie ensuite le manifeste fermé, chaque hash et les métadonnées
ELF. `package.py` utilise les Dockerfiles existants avec le runtime Ubuntu24
épinglé, normalise les chemins sans rebaptiser le profil réel en release, et
vérifie les dépendances des quatre exécutables via des probes `ldd -v` isolées
du réseau. Aucun service n'est démarré par cette vérification.

Le résultat est un artefact `k6-images-<run_id>-<attempt>` contenant uniquement
`images.tar.gz`, `provenance.json`, `cleanup.json` et `docker-resources.jsonl`. Il est lui aussi
conservé sept jours. Les probes sans état sont arrêtées et retirées par ID ;
aucun prune ou retrait d'image préexistante. Les images restent sur le runner
jetable et sont exportées en archive, sans push de registry ou secret opérateur.
La fermeture Python est doublée d'une étape indépendante `always()` : reçus
contemporains et IDs/labels recoupés, arrêt gracieux des seules probes possédées,
inventaire final. Un label sans reçu permet de détecter une fermeture incertaine,
jamais d'adopter la ressource. Conflit ou preuve incomplète bloque le succès ;
une annulation dure de la VM peut toujours empêcher la collecte finale.

La provenance distingue **applications T / SDK S / harness H**. H peut différer
de T pour corriger les tests sans reconstruire les applications, à condition que
la seam d'inventaire soit compatible. L'entrypoint IAM provient toujours de T.
Un vert de ce workflow prouve seulement packaging et résolution ABI, **pas E2E**.

### Première réutilisation réellement vérifiée

[Run indépendant43420550908](https://github.com/Djoe-Denne/IAMRusty/actions/runs/43420550908),
job129secondes (11:52:50→11:54:59UTC, 2026-11-13) : trois images empaquetées
depuis les bundles du runCI43415018528/attempt1, quatre ELF résolus, trois probes
retirées et cleanup indépendant PASS. Aucun Cargo/unit/IT dans ce consumer.
Applications `1ca9a4c8`, SDK `93b890ff`, harness `8f614eb3` : réutilisation H≠T
effective. Ce temps observé n'inclut pas une campagne E2E et n'est pas un SLA.

Artefact réutilisable : **`k6-images-43420550908-1`**, ID **`14033787265`**,
expiration annoncée **2026-11-20 11:54:52UTC**. Archive `images.tar.gz` SHA256 :
`8dfd67758e2f2bafefc0c5178f8c8cab9a4725f8cfc570ed570a55afb0596e57`.
Les tags et IDs des trois images sont dans sa provenance ; la campagne E2E
vérifie ce bundle, sans reconstruire les applications.

## Exécuter la campagne avec des images sauvegardées

Depuis un checkout autorisé du dépôt, choisir un **run de packaging** réussi,
son attempt exact et le SHA applicatif complet attesté par ses images :

```bash
gh workflow run k6-e2e.yml --repo Djoe-Denne/IAMRusty --ref master \
  -f image_run_id="$IMAGE_RUN" \
  -f image_attempt="$IMAGE_ATTEMPT" \
  -f target_sha="$TARGET_SHA"
```

Le consumer vérifie workflow/run/attempt/IDs/hash/provenance avant utilisation.
Expiration ou incompatibilité = refus ; aucun fallback Cargo. Un nouveau run
de packaging peut réutiliser les bundles producteur encore valides. Si ceux-ci
ont aussi expiré, une nouvelle production nécessite son propre mandat ; pas
de reconstruction cachée. Le run ci-dessus ne lance ni UT/IT applicatifs ni
couverture LLVM, et n'utilise aucune image applicative instrumentée.

`campaign.py` crée le Kind mono-nœud possédé, les dépendances, secrets et PKI
neufs, les forwards et le profil NSS privé. Il exécute health, SAN bon/mauvais/
restauré, puis le vrai scénario OAuth navigateur, et reçoit les34checks nommés
ainsi que les deltas exacts. Une sortie k6 nulle seule ne suffit jamais.

`campaign_browser.py` construit uniquement l'image d'outillage k6/Chromium avant
les mesures. Le navigateur tourne en Docker non-root, rootfs readonly,
capdropALL, NoNewPrivs et docker-default ; profil seccomp ciblé/pinné sans
privileged ni sysctl global. Le témoin exige renderer possédé, namespaces user
ET pid distincts, seccomp2 avec filtre additionnel et aucun drapeau de bypass.
Les titres Chromium Linux réécrits sont décodés sans exécution de commande.

Réseauhost uniquement dans la VM GitHub jetable pour conserver les origines
IAM127.0.0.1:18443/IdPlocalhost:18445 et l'isolation du cookie host-only. Seule
la case privée RW est montée sous `/run/case` (chemin court pour les sockets
Chromium) avec trois fichiers d'entrée publics readonly ; aucun socket Docker,
kubeconfig ou clé privée. Les scripts métiers et leurs assertions ne sont pas
remplacés par une sonde. Le workflow `k6-browser-container.yml` reste un diagnostic
manuel distinct, explicitement NOT_E2E_SANDBOX_TRIAL, jamais une qualification OAuth.

Le parent tente la restauration SAN avant teardown, ferme les enfants et le
conteneur navigateur, puis le cluster/volume reçus. Chaque retrait est lié aux
IDs/reçus contemporains, pas aux seuls labels. Une étape indépendante always
revérifie le cleanup. Seuls les fichiers publics explicitement allowlistés sont
uploadés dans `k6-e2e-<run_id>-<attempt>` pour sept jours : aucun raw log, profil,
token/cookie, URL OAuth query, kubeconfig ou clé. Aucun runtime local n'est
démarré ou nettoyé par cette campagne hébergée.

## Déclenchement automatique et rapports

Only `push/master` calls the E2E automatically after the builds. Coverage and
Sonar remain independent of this campaign. The PR comment is separate and
opt-in; forks are not admitted.

Le mode automatique acquiert les trois bundles non instrumentés du **même
run/attempt/SHA**, avec les mêmes contrôles API/digest/ELF que le mode manuel.
Il empaquette les images sans Cargo, ferme les probes et vérifie leur cleanup
avant admission locale. Le SHA applicatif est donc celui de la CI courante,
pas celui du run historique43420550908. Le mode manuel saved-images demeure
disponible séparément ; aucun fallback «latest», cache ou recompilation cachée.

Les résultats publics expurgés alimentent :
- `k6-e2e-report-<run>-<attempt>` :HTML Allure, page d'accueil, status.json/badge.json
  et résultats Allure JSON, sans attachments/logs privés.
- Le résumé du job GitHub :statut et34contrôles prouvés.
- [GitHub Pages](https://djoe-denne.github.io/IAMRusty/) et son badge README :
  dernier run automatique publié, source/harness/SHA et lien au run affichés.

Allure contient les34contrôles fonctionnels et un cas distinct pour le contrat
parent (deltas, sandbox, restauration, cleanup). Les checks absents sont **non
prouvés/broken**, pas des passes inventées. Même avec34checks verts, un contrat
parent rouge rend le badge rouge. Les timings et l'historique de tests ne sont
pas inventés ;aucun historique inter-runs persistant n'est configuré ici.

On a scenario failure, the `Project sanitized public metrics and Allure results`
step prints the scenario and k6 exit code, including when no summary was written.
The job summary and Allure show the available allowlisted counters and named
check results. A failed check is `failed`; an observed pass from a failed phase
is still `broken` because it does not prove that the phase passed. Partial
observations are retained in the campaign artifact's `processes.json`, separate
from passing phase summaries. Raw stdout/stderr, browser logs and OAuth data
remain private.

Le générateur Allure2.46.2 est acquis en répertoire temporaire, par URL/version,
taille et SHA256 épinglés dans allure.lock.json, puis extraction sans liens ni
traversée. Aucun outil global/local Java installé par le parent ;le CLI Java
s'exécute sur le runner Ubuntu. Un échec de génération empêche la publication
d'un rapport HTML incomplet. Les preuves brutes autorisées de la campagne sont
toujours conservées dans l'artefact existant, séparé du site.

On `push/master`, a separate job stages the sanitized report as
`github-pages-<run>-<attempt>`. The serialized deployment job grants
`pages: write` and `id-token: write` only there. Before it deploys, it allows
up to five lookups for the exact staged artifact ID, then rechecks the
current master SHA and run attempt. These retries do not rerun k6. It
publishes reports of failed E2E runs too, but never from a PR, fork, or stale
attempt. A deployment-only rerun cannot use an artifact from an older attempt.
The E2E job keeps read-only permissions. Packaging evidence (provenance,
cleanup, receipts, not images) remains in
`k6-packaging-evidence-<run>-<attempt>`.

### Sonar et E2E :deux métriques distinctes

Les badges Sonar natifs exposent le quality gate, la couverture, les ratings et
les duplications du vrai projet `Djoe-Denne_IAMRusty`. Pas de token dans le README.
Le [catalogue API SonarCloud](https://sonarcloud.io/api/webservices/list) consulté
le13novembre2026 ne propose pas de création de métrique custom. L'import
[Generic execution](https://docs.sonarsource.com/sonarqube-cloud/analyzing-source-code/test-coverage/generic-test-data.md)
est un format de résultats lié aux **fichiers tests analysés**, pas une métrique
arbitraire34/34 ;le périmètre Rust actuel n'est pas élargi pour le simuler.
Les E2E sont donc exposés dans Allure/Pages/JSON, sans les mélanger au LCOV UT/IT.

## Validation hors cluster

Outils existants explicites : `AIFORALL_HELM` et `AIFORALL_K6`, sinon recherche
PATH (replis Windows existants conservés pour les tests locaux). Les outils ne
sont pas téléchargés par les tests. Les scripts CI devront vérifier les pins
avant de définir ces variables ; leur présence seule ne prouve pas la version.

```text
python -B -m unittest discover -s ops/tests/k6/tests -p "test_ci_*.py" -v
```

Les tests de rendu utilisent réellement Helm ; ceux du projecteur exécutent
réellement k6 sans requête réseau ni lancement Chromium. Un outil absent donne
un skip explicite, jamais une preuve de qualification.

## Portée de la qualification

Le résultat est lié aux **images applicatives T**, au SDK S et au harness H
indiqués dans provenance.json, pas implicitement au HEAD applicatif courant.
La campagne finale utilise T=`1ca9a4c8`, S=`93b890ff`, H=`bc143cc8` ; les corrections
coverage90 postérieures à T ne sont pas qualifiées par ces images. Pas de mesure
Sonar/90%, de campagne maintenance/mTLS complète, de charge ou de qualification
de tout le lab. Aucun workflow historique suspendu n'est réactivé et aucun
statut ADR/contrat Proposed n'est promu par un run vert.
