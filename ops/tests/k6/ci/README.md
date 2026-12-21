# Hosted Ubuntu k6 — health, browser OAuth, WorkConnect and TLS/SAN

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

Issuing a session challenge and admitting the protected request can both
require an IAM lookup. The browser helper spaces these calls by 50 ms across
the virtual user's browsers to respect the shared 25 ms minimum. Scenarios
that submit previously prepared proofs control their own deadlines. No
request is retried.

Both k6 browser clients derive the public JWK from the uncompressed P-256
point. [k6 2.3.0's JWK export](https://github.com/grafana/k6/blob/v2.3.0/internal/js/modules/k6/webcrypto/jwk.go#L212-L213)
can omit leading zero bytes. IAM requires 32 bytes per coordinate, so the
offline contract test covers a leading zero on each axis.

IAM runs with browser admission throughout the campaign. The signup scenario
creates the run-owned password accounts through IAM's browser endpoints. The
password recovery case uses the real confirmation flow; the parent reads the
outbox to supply the fixture's reset proof. It observes the writer epoch, a
paused logical apply worker and its catch-up, and an isolated interval when the
authoritative read is unavailable. The k6 scenario checks the five-second
cutoff against independent sessions. The first refusal must arrive within
five seconds of starting confirmation, a conservative bound on the commit.
The first probe starts at four seconds or, for a slower reset, three seconds
after confirmation returns, capped at 4.75 seconds from the request start.
This accounts for hashing before commit and the
[three-second replica proof lifetime](../../../../docs/contracts/password-recovery-replica-admission.md).
The cap reserves 250 ms for the edge. An admission, expired proof or refusal
received after the original five-second deadline still fails. A separate
device must also be refused at least five seconds after confirmation returns.
On failure, the parent can retain the status, elapsed confirmation and
probe times, and flags for proof lifetime and edge refusal. These fields
cannot turn a failing check into a pass. The SAN case restores the good
certificate even if the bad phase fails.

The IAM fixture uses an independent, disposable OpenBao 2.6.2 store and
TLS identity. Only its restricted HMAC and verification role reaches IAM.
Two fixed 512 MiB Argon2id slots require a 1536 MiB container limit including
service overhead. The hosted run is a functional test, not a capacity result.
`auth-browser-password-binding` verifies a protected writer record, suspends
the role, requires HTTP 503 with no new session or failure debit, and reads
the existing session. While the role is unavailable, empty and oversized
passwords must receive the same generic 401 for a known and an unknown
account. A second one-use operator step checks the writer and restores the role.
The parent exports only aggregate counts and never exports a verifier.

The case also exercises the signed-in password change
through the browser-only POST route. After an incorrect current password, it
retries with the original password, reads the account in the same session,
signs out and signs back in with the new password. The IAM integration test
in `services/IAMRusty/tests/browser_recovery_race.rs` independently checks
session counts and the absence of a reset email event. The k6 case exercises
HTTP, not the rendered settings form.

### Account protection

After provider linking, `auth-profile-email-request` and
`auth-profile-email-confirm` use the omitted-attestation account's saved
secondary address. The parent checks the exact saved-row proof, unchanged
signup flag, and single outbox intent. Only the confirmation case receives
the private fragment. SMTP delivery is checked by the Telegraph integration
suite, not inferred from that outbox entry.

`auth-browser-totp` activates a factor, replaces it after another sign-in,
and completes lost-app recovery without creating a session. It checks access
on the surviving and retired browsers, the retired app and normal sign-in
with the new app. No setup values or backup codes enter the report.
The password-binding, recovery-cutoff and TOTP scenarios check that one
mistake, a reset alone and a protected sign-in do not suggest activation.
The positive notice transition and one-time claim use the native IAM
HTTP/PostgreSQL fixture; see the [grouping invariant](../../../../docs/contracts/browser-account-protection.md).

### GitHub sign-in and explicit linking

The transport shard runs the SAN restoration and ingress boundary checks
before OAuth. A reset on one forwarded stream can end the entire `kubectl`
session after an HTTP check completes. The parent therefore closes its
tracked ingress forward, verifies exit, and opens a separate loopback
forward to the same Envoy pod for Chromium. A process that already exited
must have the expected tunnel-loss diagnostic. The new forward must prove
its own bind and pass a verified HTTPS `/login` check. Pod identity,
container IDs and restart counts remain fixed. OAuth runs once.

`auth-oauth-browser` uses Chromium, IAM, OAuthConnect and the run-owned
provider simulator. After signup and logout, two separate sign-ins must
return the same account, first for `/status` and then for `/`. The page
uses the browser API, not the rendered Web application. The parent checks
three provider exchanges and three terminated sessions for one new account.

`auth-provider-link-email` first lets the attested owner's authentication
age past the hosted fixture's **30-second** Link limit. After 31 seconds,
renewal must succeed while Link still requires reauthentication. The old
session must still see an unlinked account. After cleanup the same owner
signs in again, previews the provider identity and explicitly confirms.
The parent expects four closed sessions for three owners and only three
provider exchanges. The short limit applies only to the disposable test
chart. The product maximum is ten minutes. A direct run of this scenario
requires the same short-window fixture.

### Same-session admission across services

The campaign deploys standalone Hive, Telegraph, and Manifesto processes
behind the same HTTPS gateway as IAM. Each uses its own disposable database
and verifies the gateway's TLS identity. The logout case uses the session that
IAM issued to read the account, create a Hive organization, list Telegraph
notifications, and create a private Manifesto project. It checks that the
gateway refuses fresh, unused proofs from that session after logout while
an independent session for the same account survives. Envoy's upstream
counters independently confirm exactly one forwarded request per companion.

The companion executables and migrations come from **Build (Monolith)** in
the same CI attempt as IAM, OAuthConnect, and Ext Authz. Packaging verifies the
revision, ABI, and digest; the hosted campaign does not invoke Cargo.

### Work organization admission

The `auth-work-organizations` case reuses the first organization created
through Hive in the logout case. A different verified account creates the
second through the same gateway. The parent correlates API effects with the
two precise organization owners on Hive's writer. Only Hive publishes its
organization events to the disposable `sentinel-sync-events` queue. The real
Sentinel Sync worker projects to the campaign store and maintains its own
PostgreSQL ledger. No tuple or administration result is injected.

The first owner signs in with a new browser key, reads their organization,
lists its work connections, receives a denial for the other organization,
then issues, retries and revokes a sign-in reference. IAM requires the
run-specific Hive certificate identity and service credential. The reference
is never part of a public report. This HTTP case qualifies the prerequisites;
it does not assert an LDAP-authenticated IAM session.

### Organization protection and recovery

`auth-work-organizations` creates three organizations through the gateway
with explicit shared, dedicated and enterprise choices. An identical
creation replay must return the same organization. Changing an existing
intent must fail. `auth-organization-custody` runs before directory grants,
using the two actual administrators and a separate disposable OpenBao
2.6.2 Transit instance. Its TLS certificate is bound to the run. Only Hive
receives the three restricted workload credentials. The operator initializes
the in-memory instance and supplies opaque references to the scenario.
The deployment update checks the expected UID and prior configuration.
The disposable Hive deployment uses `Recreate` to retire the initial
process before activating the configured one. The parent verifies the
provider health endpoint from this Hive Pod using its mounted CA and
checks the receiver UID again. No provider credential is used by this probe.

The scenario verifies that missing setup, cross-organization administration,
an unapproved key and a failed replacement cannot admit a private write or
displace a working key. It uses Manifesto's project API and waits for the
real Sentinel Sync receipt. It exercises protected reads, edits and search,
rotation across two backups, interrupted work, explicit withdrawal, provider
refusal and reauthorization, and separate personal and dedicated projects.
The operator can perform only the fixed sequence of single-use actions via
the loopback channel. It observes version, copy, audit and opaque-reference
counts on the writers. A separate refusal occurs after k6 queues an archive
reference and before it requests a fresh proof for verification. The writer
must record the refused operation, preserve the prior verification time and
require explicit restoration. This models deferred submission by a client;
the native test also defers a task inside the process. A failed campaign
may report the last committed mode, operation and outcome from a closed list.
If the next administrative response fails validation, `custody_invalid_status`
records its HTTP status (`0` if no response arrived). Check both observations:
the last committed operation can precede the failure. No response body or
snapshot reference enters the diagnostic.

The parent temporarily blocks confirmation of the second enterprise
revision with a check constraint on the disposable Hive writer. It first
verifies the original publication. While the constraint is active, the
browser must receive no private text and the inventory must show only the
original version. The parent matches the committed Manifesto receipt to
the exact pending Hive preparation. It removes the constraint even on
error. The running dispatcher must finish publication without another
project mutation. A subsequent edit must succeed normally. The parent checks
three confirmed enterprise revisions, the failed setup's discard receipt
and no pending preparations or deliveries.
In the dedicated organization the isolated operator creates versions two
and three. It verifies the active writer version and both prior dependencies
before retiring version one on this disposable key. The scenario requires
version two's surviving record and backup copies to move to version three,
preserves the permanent loss in the report, and refuses a complete restore.
The case declares 128 checks and 247 HTTP requests. It exercises private
project messages, attachment chunks, drafts, term indexes, embeddings,
deferred summary execution and authorized retrieval. The operator revokes
provider access after the first summary and before the next job starts.
An initially unauthorized peer joins through the project membership API.
After Sentinel Sync confirms the projection, that editor can read the message
and attachment. The draft, deferred job and result remain exclusive to their
author. The writer checks the eight purposes, record and key counts, and
snapshot copies. During enterprise key refusal, repeat the editor operations
under both platform modes, verify the shared snapshot and require the writer
to attribute each set to its own current key and version. Never publish
project text or provider material.

For this shard, the RustyCog command registry emits informational events.
The parent pins the Hive and Manifesto containers, requires a completion
event for each protected command and checks their logs in memory for the
synthetic text, attachment and credential markers. Missing events or a
restarted container invalidate the check. The public result contains only
the number of verified services. This covers the two application log streams
at the selected levels and excludes infrastructure and third-party logs.

On `enterprise-custody` only, the disposable PostgreSQL pod permits
[local peer authentication for physical replication](https://www.postgresql.org/docs/15/auth-pg-hba-conf.html)
by the PostgreSQL OS user. The parent checks the Pod, ReplicaSet and
Deployment identities. It runs [pg_basebackup](https://www.postgresql.org/docs/15/app-pgbasebackup.html)
and [pg_verifybackup](https://www.postgresql.org/docs/15/app-pgverifybackup.html)
in a private temporary volume, starts the copy with only a private Unix
socket and logical workers disabled, compares the encrypted inventory and
stops the copy. No application connects to it and no old authorization is
restored. Only the integer verdict leaves the parent. See the
[coverage matrix](../../../../docs/contracts/organization-custody.md).

### LDAP, SAML and native OIDC session qualification

After the independent bridge pilot, `auth-work-ldap` binds an operator
registration to the actual Hive organization returned by the earlier API
case. Orion uses the existing disposable OpenLDAP user. Its ingress
policy permits LDAPS on TCP 6360 only from the same run's two bridge roles:
`work-connect` for the pilot and `work-orion` for the IAM journey. Nova
uses an independent OpenLDAP instance and CA, admitting only `work-orion`.
Lyra uses a separate SP registration at the signed SimpleSAMLphp peer.
Vega connects directly to [Dex](https://github.com/dexidp/dex/tree/v2.46.1)
with a synthetic `mockCallback` upstream and an independent issuer, client
and TLS endpoint. These fixtures cannot demonstrate managed Windows sign-in.
The bridge
has a separate issuer, cookie host and PostgreSQL writer. OAuthConnect uses
the in-cluster HTTPS authority; the browser resolves the same authority to a
loopback forward exposing only the interactive routes. IAM and OAuthConnect
restart with new run-owned configuration volumes, guarded by deployment UID
and prior volume identity. The browser does not receive service credentials.

The case uses the Web image's built assets and server, fresh Chromium contexts
and a non-exportable session key. It checks Test and explicit activation,
foreign mutation denial, stale version rejection, receipt recovery, failed
candidate isolation, restoration as an untested draft and suspension. A
successful Test before suspension cannot authorize resumption. A fresh Test
must restore the choice. The parent requires three successful Orion Test results,
one Orion failure, one successful Nova Test and successful Tests for both
federated registrations. Before any Link or Signup,
the parent verifies that only the administrator session was created and
ended, with no new user, work identity or owner grant. Terminal revocation
removes only the Orion choice and preserves the established account session.
Before this writer check, Chromium also starts four independent sign-ins
and [interrupts the provider navigation](https://grafana.com/docs/k6/latest/javascript-api/k6-browser/route/abort/)
to SimpleSAMLphp and Dex. Each case requires the exact cancellation or
unreachable-address error, no IAM callback or completion, no session and
the same sign-in choice after returning. These are browser-side faults.
They do not assert that a provider emitted an OAuth error or a SAML response.
At this checkpoint the parent requires exactly two unapproved Lyra attempts
with a live deadline of at most five minutes. Dex uses no bridge record.
After the case, the parent allows only those pending attempts to expire
on the original writer clock. The final gate requires an empty payload
inventory, including expired rows. It permits 15 seconds for cleanup after
the latest deadline. The parent never updates proof rows or their deadlines.
The [Dex consent handler](https://github.com/dexidp/dex/blob/v2.46.1/server/consent/consent.go)
can remember approval and its own Cancel action can end at the provider.
Both federated journeys require refusal before linking, explicit confirmation,
a local factor before admission, the exact account at the requested destination,
denial at the foreign organization and logout. Each logout requires the
confirmed `204`, the retained secure HttpOnly reference and a fresh account
challenge refused with `403` and `no-store`. This matches the
[session termination contract](../../../../docs/contracts/iam-browser-session.md).
The parent correlates all five
provider links with their expected connection IDs and checks for zero retained
vendor credentials. The scenario budget includes two additional TOTP steps.
The sign-in checks cover
cancelled and unlinked sign-in, explicit Link, actual TOTP enrollment, LDAP
return through MFA and current account identity. Chromium also submits a
wrong directory password after Link. Refusals require the exact IAM error,
HTTP 400 and no session cookie; an outage cannot satisfy a refusal check.
A separate authenticated API client revokes a second entry after LDAP
returns to the MFA screen.
Submitting a valid code must yield a conflict and no session. A fresh
browser uses the unaffected reference as the positive control. The parent
renames the linked entry, verifies the same `entryUUID`, denies password
authentication by directory policy and restores it, then withdraws and
restores the Service endpoint using the disposable peer's readiness gate.
A disabled bind must be refused with the correct password. An outage must
end at a bridge-local 503 without an IAM callback. While the directory is
still unavailable, the same browser must use the existing password and a
fresh local code, recover the same account and retain its organization
access boundaries. After restoration, final sign-in uses the
renamed entry without relinking. Two tabs must reach MFA independently;
only the first successful finalization can keep the browser session.
Before renaming Orion, the same login at the separate Nova directory
must not select the Orion account. Nova signup is cancelled, restarted
and confirmed with a manually supplied unverified address. The new user
has no access until the owner explicitly adds a read-only membership.
The parent verifies that principal's exact read grant, observes its published
event and Sentinel receipt, and the same session must read the organization
successfully but cannot suspend Orion. The disposable Hive instance sets
`HIVE_OPENFGA__CACHE_TTL_SECONDS=0` so the earlier denial cannot replace
the fresh decision on the projected grant. The campaign does not measure
production cache expiry. Native Hive tests separately warm a cached grant
before withdrawal. Only bounded counters and closed response observations
enter reports.

### Directory ownership and use

The final phase adds the Altair registration in a separate organization.
Nova and Altair use the same upstream account and distinct issuer-scoped
subjects. The user explicitly confirms both links. A third organization
provides an independent manual access control. The campaign uses consecutive
[Chromium contexts](https://grafana.com/docs/k6/latest/javascript-api/k6-browser/newcontext/)
and independently authenticated administrator clients. It never transfers
the user's browser state between them.

The private SCIM ingress listens through the campaign's loopback forward
on port 18450. Two independently generated tokens select separate bindings.
Only Hive can reach the private directory controller with its dedicated mTLS
identity and action credential. The first generation has no SCIM correlation.
The operator obtains the server-issued resource ID after creation, verifies
the original Nova directory identity and publishes an exact correlation.
No email, name or `externalId` enters that decision. Two immutable OpenLDAP
fixtures use independent read credentials, sealed markers, stable UUIDs and
an expected projection computed from the producer's LDIF. The operator
switches the controller to the second export and new correlation together
using a UID-checked, run-owned configuration change. On the first attempt,
the second export is deliberately unready. The administrator must see
`incomplete` with the previous publication and no effective withdrawal.
The same browser must retain the original grant. The parent verifies the
interrupted attempt on the writer and restores readiness on the same Pod
before the retry. Failure paths also restore readiness. Neither export
accepts directory writes.

Require an explicit group preview and confirmation, an inert privileged
name, independent justifications, loss of the final supporting grant,
and refusal of stale approval. Verify the same browser's direct and mapped
access after each withdrawal, a separate organization, administrative
recovery against newer positive evidence and a new login through Altair.
The parent correlates writer effects including blocks and consumed permits.
This fixture does not establish Microsoft AD DS or managed-device behavior.

The browser also lists the private project before confirmation, with
overlapping support, after the last removal, during withdrawal and after
approval. The provisioner submits an invalid intermediate username and
verifies that neither the ETag nor the current value changed.
The expanded case declares 217 checks and 133 k6 HTTP requests. It has a
540-second process deadline including the owned controller rollout. The
previous 360-second envelope covered only the sign-in flow. The parent
continues to require exactly one passing observation per declared check.

## Run the complete campaign on a PR

1. Wait for **Build (IAMRusty)**, **Build (OAuthConnect)**, **Build (Ext Authz)**,
   **Build (Monolith)** and **Web (build and Envoy smoke)** in the current PR's
   ordinary `CI` run to finish successfully. They save
   `k6-binaries-<role>-<run_id>-<attempt>` for seven days. The four Rust
   service bundles contain ordinary Linux debug executables. The Web artifact
   contains the release server and static assets copied from the tested image,
   and the exact checkout revision. The packager validates its API digest,
   revision, bounded file set and executable before inclusion in the recovery
   image. The gateway serves the Web runtime over pod-local loopback.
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
jobs alone may not republish all five bundles.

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

The automatic and PR-comment campaigns acquire all non-instrumented bundles
from the **same CI run, attempt, and SHA**. Each runner serializes
[REST transfers](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api#avoid-concurrent-requests)
and overlaps local extraction of verified bundles with the next download.
The inputs include `recovery` from **Build (Monolith)** and
`web` from **Web (build and Envoy smoke)**. Each archive's GitHub API `sha256:`
digest is verified before unzipping, followed by closed `aiforall.k6-binaries/v2`
manifest and ELF checks. `package.py` builds the four role container images
(`iam`, `oauth`, `ext-authz`, `recovery`) and runs network-isolated `ldd -v`
ABI probes in parallel, streams `images.tar.gz` through `gzip -1 -n`, and
verifies probe cleanup before image admission. `campaign.py` loads all four
images into Kind in a single batched `kind load docker-image` invocation and
creates all companion Deployments before waiting on `kubectl rollout status`.
The manual saved-images mode remains available separately. Neither mode falls
back to `latest`, a cache, or a Cargo rebuild.

The `recovery` bundle also carries the standalone `work-connect-service`
and `sentinel-sync` binaries for enterprise sign-in and authorization
fixtures. They are built by the same producer and checked against the
target inventory. Packaging does not start either process or qualify a
browser journey. When changing this inventory, use the PR-head workflow
described above: a harness with a different inventory cannot admit the bundle.

The `work-connect-browser` phase creates an isolated PostgreSQL writer,
OpenLDAP and SimpleSAMLphp peers and a standalone bridge. The browser
reaches the bridge on `https://127.0.0.1:18446` and the SAML peer on
`https://localhost:18447`. Distinct hosts keep their cookies separate.
Both use fresh certificates rooted in the campaign CA. Only the bridge
browser receives the run-scoped client and directory fixture inputs.
Inspect the named checks, `correlation.json` (`work_connect`), the distinct
`work_connect` receipt in `browser.json`, and cleanup. The expected two
reservations are the signed SAML response and assertion IDs. No unconsumed
authorization code or pending browser proof should remain. A successful
bridge test does not qualify the IAM enterprise sign-in journey.

### Parallel Kind matrix and non-mutating shard aggregation

`k6-e2e.yml` shards `jobs.e2e` across six parallel disposable Ubuntu/Kind VMs
(`strategy.matrix.shard`, `fail-fast: false`), partitioning `catalog.json` via
`campaign.py:shard_cases`:

- `transport-oauth`: `iam-health`, the three `auth-envoy-san-*` cases,
  `edge-request-limits`, `auth-oauth-browser` and the standalone
  `work-connect-browser` pilot. This shard owns SAN restoration. After
  restoration, `edge-request-limits` checks the declared host, an unknown
  authority, header syntax and both sides of the 16 KiB request limit.
  It uses a read-only health route and the protected method fallback, then
  verifies that a fresh connection still serves the `/login` HTML entry.
  The WorkConnect pilot sends an assertion with 80 synthetic entitlements.
  Chromium must observe exactly one successful POST redirect from the
  registered ACS with a request body over 16 KiB and at most 512 KiB.
  [Request.size()](https://grafana.com/docs/k6/latest/javascript-api/k6-browser/request/size/)
  supplies the length. The published check contains no assertion contents.
- `browser-account`: publishes the `auth-browser-signup-setup` case receipt,
  then runs `auth-provider-link-email`, `auth-profile-email-request`,
  and `auth-profile-email-confirm`. Finally `iam-request-shape` checks
  that an ordinary recovery request is acknowledged and that adding an
  undeclared field is rejected without reflecting inputs.
- `browser-protection`: `auth-browser-totp`, `auth-browser-password-binding`
  and `auth-browser-recovery-cutoff`. This shard owns the `password_binding` writer checks.
- `enterprise-custody`: `auth-browser-logout`, `auth-work-organizations` and
  `auth-organization-custody`, using the actual owner and its projected permissions.
- `enterprise-ldap`: `auth-work-ldap` with independent OpenLDAP, SAML, OIDC,
  sealed LDAP imports and SCIM provisioning.
- `enterprise-ad`: `auth-work-ad-contract` with a disposable Samba 4.19.5
  controller, an independent OpenLDAP authority and Kerberos-backed Dex.
  The parent requires successful Test results from all three authorities,
  the two expected employee links, zero stored provider credentials, and
  no open session for either the employee or the administrator. The AD and
  OpenLDAP jobs require independent clusters and distinct browser receipts.
  This campaign supplies no Windows device or Microsoft DC verdict.

Before any scenario, `load:kind:application-images` allows up to 480 seconds
to import the four saved application images into the owned cluster. A
timeout at this stage is an infrastructure failure. The 30-minute job limit
and the scenario and shard budgets still apply.

The AD shard builds its [third-party peer image](Dockerfile.samba) from the
pinned Ubuntu base. All domain data is generated in memory-backed Pod volumes.
Samba runs as a non-root user with only LDAP and the KDC on loopback. A
[Pod-local port setting](https://kubernetes.io/docs/tasks/administer-cluster/sysctl-cluster/#safe-and-unsafe-sysctls)
allows those listeners without adding capabilities. WorkConnect reaches
Samba over verified LDAPS through a byte-preserving forward. Only negative
phases serve the [scripted faults](samba_faults.py). Compare the read-only
export window with the controller audit, object revisions and independent
manifest. Only the operator advances the ordered phases on the original Pod.
Require an interrupted read, unchanged access, a complete restart, effective
withdrawal and an unrelated organization control.

The managed browser container uses a private, non-forwardable Kerberos
ticket obtained from the run's KDC via TCP loopback port 18452. Before
Chromium starts, [kvno](https://web.mit.edu/kerberos/krb5-1.20/doc/user/user_commands/kvno.html)
requests the provider's HTTP service ticket in that private cache. The browser
allowlist contains only the provider. A cookie-free readiness endpoint
initializes [Linux Chromium's GSSAPI support](https://github.com/chromium/chromium/blob/main/chrome/browser/net/system_network_context_manager.cc#L230-L259).
Allow the cold network service to settle on this endpoint only. Never
repeat the OIDC transaction. Every callback requires its own negotiation.
Chromium can restart its network service without its network sandbox for
Kerberos; retain the container controls, renderer sandbox and witness checks.
Do not install this policy on a workstation. At the provider, Apache
[authenticates with Kerberos](https://github.com/gssapi/mod_auth_gssapi)
and clears client-supplied identity headers before the
[Dex connector](https://dexidp.io/docs/connectors/authproxy/) on Pod
loopback. Its root filesystem is read-only. Point `KRB5RCACHEDIR` to the
provider's private memory-backed `/tmp` so [MIT Kerberos can record replays](https://web.mit.edu/kerberos/krb5-1.20/doc/basic/rcache_def.html).
The parent checks that the cache exists and is nonempty without reading
its contents. If an attempted Negotiate exchange keeps returning 401,
check that storage before changing credentials or browser policy.

Require four challenged callbacks (Test, first use, Link and
MFA-protected login), then remove the browser's ticket. A fresh context
must remain challenged. A separate password login still requires MFA and
cannot grant membership. After fallback, require a private `204` logout
response, a retained secure HttpOnly cookie and a fresh account challenge
refused with `403` and `no-store`. This verifies that the old reference
is inert under the [IAM session contract](../../../../docs/contracts/iam-browser-session.md).
The LDAP shard retains interactive Dex consent.
Never publish ticket caches, service keys, raw audit logs or callback URLs.

Each shard runs independent `always()` cleanup and uploads only the 12
allowlisted sanitized files under `campaign/public/` as
`k6-e2e-shard-<shard>-<run>-<attempt>`, plus
`k6-packaging-evidence-<shard>-<run>-<attempt>`.

A read-only downstream `jobs.report` job (which also runs `pr_qualification.py
verify-tree` before reading `.k6-pr-source` on PR runs) downloads all six
shard artifacts with `digest-mismatch: error` and invokes `reporting.py
merge-shards`:

- Requires each shard exactly once with its own 32-hex `run_id` and matching
  `selection.json`. The harness, target, SDK, packaging revision, tools, binary
  producer run and attempt, five artifact IDs and digests, and the digest of
  the packaging inputs must match. Each runner validates the image IDs it
  actually loads. The merged provenance records them per shard in
  `shard_images` because the runners package the same inputs independently.
- Requires successful `cleanup.json` (`owned_running == 0`), passed SAN
  restoration on `transport-oauth`, and produced every catalogue `cases/*.json`
  file.
- Preserves cryptographic run-binding **without mutating raw case or browser
  receipts**: `cases/<case>.json` and `browser.json` retain each shard's
  original `run_id`, while the merged `report.json` records
  `case_run_ids: {case: shard_run_id}` so `reporting.py project` validates every
  k6 summary and Chromium sandbox witness (`auth-oauth-browser`, `work_connect`,
  `ldap`, `ad_contract`) against its originating shard's `run_id`.
- Uploads the unified `k6-e2e-<run>-<attempt>` campaign artifact, projects
  `k6-e2e-report-<run>-<attempt>` (Allure site, `status.json`, `badge.json`,
  and sanitized results, even when a shard failed so diagnostic reports remain
  inspectable), and fails the job if a shard fails or the unified status
  is missing, incomplete or failed. Check the actual `status.json` when the
  PR listener still uses an earlier workflow revision. For a complete
  overview of all CI artifact families, see
  [CI Test Orchestration Framework and Attested Artifact Pipeline](../../../../docs/guides/ci-test-framework-and-artifacts.md).

On a scenario failure, the `Project sanitized public metrics and Allure results`
step prints the scenario and k6 exit code, including when no summary was written.
The job summary and Allure show the available allowlisted counters and named
check results. A failed check is `failed`; an observed pass from a failed phase
is still `broken` because it does not prove that the phase passed. Partial
observations are retained in the campaign artifact's `processes.json`, separate
from passing phase summaries. If `existing-session-survives-activation` fails,
`activation_account_status` reports the HTTP status of the account read when
available (`0` means no HTTP response). A `200` still requires the expected
account identity and response policy. Raw stdout/stderr, browser logs and
OAuth data remain private.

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
python -B -m unittest discover -s ops/tests/k6/tests -p "test_work_connect*.py" -v
node --test ops/tests/k6/tests/ad-browser.test.cjs ops/tests/k6/tests/custody-queue.test.cjs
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
