# IAM → OAuthConnect v2 — contrat de raccordement

Date : 2026-11-08. Base inspectée : `b028c2fdc213eee26f3e009392301955e920ce5f`. Canon secondaire de [ADR-0413](../adr/0413-oauthconnect-multi-instances-profils.md), **Accepted / Partial**, en application du [contrat principal §§3–7](oauthconnect-multi-instances.md#5-adaptation-iam-et-contexte-oidc) et de 0412. Ce document borne le lot utilisateur « raccordons IAM » ; il ne ratifie aucun nouveau choix métier et ne constate aucune implémentation IAM.

## 1. Autorité et périmètre

For enterprise connections, the
[2026-12-12 amendment to ADR 0413](../adr/0413-oauthconnect-multi-instances-profils.md#enterprise-login-exception--2026-12-12)
supersedes the email prerequisite and matching rules in sections 5 and 9.
Test login with a missing or changed email on an existing link, refusal to
select an account by email alone, and isolation across authorities. An
unlinked identity needs a separate signup or link operation.

- Déjà acceptés : nonce IAM indépendant et durable, API v2 authorize+complete, consommation writer avant complétion, migration additive nullable, LOGIN/LINK/RELINK uniformes et aucun fallback v1. Le présent texte précise les coutures et l'ordre d'exécution de ces invariants, pas une nouvelle frontière : **aucune nouvelle ADR** et aucun changement de Statut/Réalité de 0413.
- Connect est un acquis du lot précédent : le parent rapporte **295 PASS**. Ne pas rouvrir ses profils, OIDC/JWKS, AppState HMAC-only ou son listener ; l'[annexe de frontière service, dont §10](oauthconnect-oidc-service-boundary.md#10-amendement--appstate-hmac-only-sans-autorité-jwt), reste applicable. Ces preuves ne sont pas réexécutées ici et ne sont pas des preuves IAM.
- SDK `93b890ff7b821e9cb2e7d0aeb81957d098778a2f` immuable. IAM dépend du contrat vendor-neutral, jamais de `oauth-connect-infra`, JSONPath ou `openidconnect`. Pas de nouveau profil, claim riche, API métier, autorité JWT, cache de nonce ou harness.
- Slugs, UUID, clé `(provider/instance, external_id)`, règles d'email, routes navigateur et intentions restent inchangés. Ni migration `provider_tokens`, ni bulk relinking, ni bascule/configuration de déploiement, ni retrait des services legacy, ni reset DB. L'équivalence GitLab `sub == ancien id.to_string()` reste une condition **externe** de cutover, pas une preuve à fabriquer dans IAM. Ce contrat/plan QA n'autorise implicitement aucune extension de manifeste, configuration déployée ou SDK ; un besoin nouveau de cette nature retourne au parent pour autorisation distincte.

## 2. Types et coutures de domaine

Dans `services/IAMRusty/domain/src/entity/oauth_transaction.rs` :

- `OAuthTransaction` reçoit `authentication_nonce: Option<String>` : valeur originale nécessaire à la complétion, pas seulement son hash. `None` représente les lignes pré-migration, jamais un BEGIN v2 réussi.
- `BegunOAuthTransaction` reçoit `authentication_nonce: String`, en conservant `code_challenge: Option<String>` et `code_challenge_method: Option<String>`. Il porte le contexte autorisé pour START, **jamais** le verifier. Supprimer le Debug dérivé qui révélerait le nouveau champ ; employer un Debug expurgé, y compris lorsque ce type est imbriqué dans une commande.
- `BeginOAuthTransaction` ne reçoit pas de nonce fourni par l'appelant. `ConsumeOAuthTransaction` ne reçoit ni nonce d'authentification attendu, ni verifier : le callback ne peut choisir ou réparer ces secrets.
- `OAuthTransaction::begin` et `ConsumedOAuthTransaction::consume` conservent leurs signatures repository/input et leurs erreurs existantes. Le port `OAuthTransactionWriteRepository::{create,consume,purge_expired}` conserve ses signatures ; sa documentation et ses implémentations précisent désormais la purge des **deux** secrets.
- La couture de complétion du domaine remplace l'ancien helper `ConsumedOAuthTransaction::exchange_code` :

```rust
pub async fn complete_authorization(
    &self,
    client: &dyn FederatedOAuthClient,
    code: &str,
) -> Result<idp_connect_contract::ProviderAuthentication, DomainError>
```

Ce helper construit `CompleteAuthorizationRequest` depuis le code reçu et **le redirect, le verifier et le nonce de sa transaction consommée**, puis appelle exactement une fois le port v2. Pas de paramètre public `expected_nonce`, d'extracteur public de secrets, de construction libre de `ConsumedOAuthTransaction`, de Clone ajouté ou de méthode retournant un couple de secrets. Le helper ne fait ni SQL, ni identification de compte, ni persistance des tokens. Conserver les conversions d'erreurs génériques existantes ; pas de JSON, code ou nonce dans le message d'erreur.

Le domaine réutilise `ProviderAuthentication` du contrat, dont `tokens` et `profile` sont déjà les types vendor-neutral réexportés par IAM. Pas de nouveau DTO concurrent, ni d'exposition d'ID token. La signature empruntée ne constitue pas une garantie linéaire du langage : les orchestrations ne l'appellent qu'une fois ; aucun retry, fallback ou seconde complétion sur la même capacité n'est autorisé.

### 2.1 Amendement — types du port accessibles à l'application

2026-11-08, checkpoint documentaire propre **`0c82269ea5154e025520827d4e4e495b70b879d2`**. Couture localisée pendant la préparation de l'orchestration, sans réouverture du métier ni de Connect. Sources de ce checkpoint relues : `application/Cargo.toml` dépend de `iam-domain`, **pas** de `idp-connect-contract` ; `domain/src/port/service.rs:9` réexporte seulement `FederatedOAuthClient` ; `domain/src/entity/provider.rs:6` réexporte `ProviderTokens` et `ProviderUserProfile`. La crate contrat expose déjà les cinq types ci-dessous à sa racine (`crates/idp-connect-contract/src/lib.rs:23–30`). Leur présence dans les signatures du trait ne fournit pas à l'application un chemin d'import directement nommable pour construire ses requêtes ou implémenter un spy.

**Décision A, retenue : compléter la façade du port domaine existant**, dans le seul `services/IAMRusty/domain/src/port/service.rs`. L'ensemble explicite des réexports de cette couture devient :

```rust
pub use idp_connect_contract::{
    AuthorizeAuthenticationRequest, AuthorizeResponse, CompleteAuthorizationRequest,
    FederatedOAuthClient, FederatedOAuthError, ProviderAuthentication,
};
```

Ce bloc décrit l'export **à implémenter après intégration du document**, pas du code déjà livré par cet auteur. Il ajoute cinq réexports au trait déjà exposé ; **mêmes types et identité Rust**, sans copie de DTO, wrapper, conversion, sérialisation, nouvelle méthode ou changement des signatures/defaults du trait. Les réexports `entity::provider::{ProviderTokens, ProviderUserProfile}` restent inchangés ; pas de réexport wildcard du crate, des helpers HMAC, des constantes HTTP ou du récepteur `server`.

- **Production application** : `application/src/usecase/link_provider.rs` importe `AuthorizeAuthenticationRequest` et les types effectivement nécessaires depuis `iam_domain::port::service`, comme il y importe déjà `FederatedOAuthClient`. La requête authorize v2 est construite à la couture existante `LinkProviderUseCaseImpl::authorize_url`, avec le contexte `BegunOAuthTransaction` selon §3 ; LINK/RELINK utilisent la complétion depuis `ConsumedOAuthTransaction` selon §5. Cet accès aux types est nécessaire à la production, pas seulement à un test. Il n'autorise aucun getter de secrets ni nouvelle capacité.
- **Tests application** : leurs spies implémentent le même `iam_domain::port::service::FederatedOAuthClient` et nomment `AuthorizeAuthenticationRequest`, `CompleteAuthorizationRequest`, `AuthorizeResponse`, `ProviderAuthentication` et `FederatedOAuthError` par cette façade ; tokens/profil par les réexports domaine déjà présents. Pas de dépendance directe au contrat ajoutée uniquement sous `dev-dependencies`, d'API de fixture dans le domaine ou de fuite de `ConsumedOAuthTransaction` pour contourner ses champs privés.
- **B, non retenue pour ce lot** : ajouter `idp-connect-contract` à `application/Cargo.toml` (et faire évoluer le graphe/lock si nécessaire) fonctionnerait comme autre couture, mais introduirait une dépendance directe inutile alors que l'application consomme déjà le port via le domaine. Aucun manifeste, lockfile ou feature n'est à changer pour A.
- **C, non retenue** : ajouter un helper d'authorize sur `BegunOAuthTransaction` uniquement pour cacher ces types ferait évoluer une API sans besoin fonctionnel. Ne pas déplacer l'orchestration ni ajouter ce helper ; le helper de complétion consommée reste inchangé.

**Portée / seuil ADR** : réexport additif de types déjà publics du port vendor-neutral, application locale de 0407/0413 et de la séparation ports/adapters0103 ; pas de nouvelle frontière, protocole, route ou dépendance. **Aucune nouvelle ADR ni acceptation humaine requise**, aucun Statut/Réalité modifié. Blast radius borné : façade `iam-domain::port::service`, imports et spies `iam-application` ; les implémentations du port et services v1 restent compatibles.

**Précédence de préparation et preuve** : parent intègre/versionne cet amendement **avant** l'export réel, puis intègre/versionne l'export explicite et confirme la compilation de ses consommateurs avant de libérer l'auteur de tests application LINK/RELINK. Une vérification ciblée candidate, sous son slot unique, est `cargo check --locked -p iam-domain -p iam-application --all-targets` ; compilation nécessaire, **pas RED comportemental**. Aucun stub de succès/refus, nouveau comportement ni modification d'oracle n'est requis pour rendre ces types accessibles. Ensuite seulement, écrire/exécuter les témoins d'orchestration avec assertions sur authorize v2/complete et absence de v1, avant correction des orchestrations encore v1 ; absence de types, import invalide ou méthode inaccessible ne vaut jamais RED.

État rapporté par le parent à ce checkpoint : producteurs intégrés/compilés, **83 tests domaine, 4 writer unitaires et 22 HTTP PASS** sur leurs périmètres ; quatre tests natifs LOGIN candidats livrés **non exécutés**, tests application LINK/RELINK encore bloqués par cet accès aux types. Ni ces résultats partiels ni les candidats ne constituent une livraison de l'orchestration ou un RED LOGIN déjà observé. Aucun de ces runs n'est exécuté/réexécuté par cet auteur. Les garanties métier, le traitement legacy, G-5 conditionnel et le bilan rare groupé restent ceux des sections suivantes.

## 3. BEGIN et START : données exactes et précédences

1. Conserver l'admission provider/registry, l'intention et la cible authentifiées, le state signé, le cookie navigateur et la politique de redirect existants. `OAuthRouteContext::begin` reste la couture HTTP vers le BEGIN de domaine.
2. Après validation des entrées de BEGIN, générer **32 octets OsRng indépendants**, encodés base64url sans padding. Génération distincte de celle du verifier PKCE ; aucune dérivation depuis state, nonce du state, cookie ou challenge. Le format canonique est exactement 43 caractères décodables en 32 octets et réencodables à l'identique.
3. Persister la transaction avec `Some(authentication_nonce)` et le verifier éventuel sur le writer **avant** de retourner `BegunOAuthTransaction` et avant tout appel authorize ou réponse START réussie. Échec de création : pas d'appel Connect, pas de succès/cookie présenté comme START réussi. Le nonce s'applique même à un provider OAuth sans PKCE ; aucun branchement GitHub/GitLab/OIDC dans IAM.
4. Les coutures `OAuthService::generate_authorize_url` et `LinkProviderUseCaseImpl::authorize_url` passent à `authorize_authentication(&AuthorizeAuthenticationRequest)`. Corps : `redirect_uri` et `state` inchangés, `nonce = begun.authentication_nonce`, `code_challenge` et `code_challenge_method` copiés ensemble depuis `begun` (les deux absents, ou challenge exact + `S256`). Ne jamais reconstruire le challenge ailleurs ni envoyer le verifier au START.
5. La base de l'instance reçoit le suffixe `/v2/authorize`. IAM ne modifie pas l'URL vendor retournée pour y ajouter un nonce : Connect l'ajoute pour OIDC et l'omet pour OAuth. **Ne pas exiger un paramètre query nonce pour tous les providers** dans le garde navigateur : IAM ne connaît pas leur profil. Conserver la vérification de provenance/allowlist de l'URL et `validate_authorization_pkce`, notamment les paires absentes, incomplètes, dupliquées, non demandées ou différentes.

Le nouveau nonce n'est pas ajouté au state, au cookie ou aux paramètres publics de callback. Sa présence dans l'URL d'autorisation OIDC est attendue ; ce n'est ni une autorisation de le journaliser, ni une source pour le nonce attendu au retour. Un échec authorize laisse une transaction abandonnée jusqu'au cleanup existant ; pas de suppression compensatoire ni de réemploi automatique.

## 4. Callback : writer, refus legacy et non-rejeu

Ordre obligatoire, identique pour LOGIN/LINK/RELINK :

1. Inspecter/vérifier le state signé, le provider de route, l'intention/cible, le cookie navigateur et le contexte de redirect selon 0412 **avant** tout effet writer. Un état/cookie malformed n'autorise aucune consommation. Aucun nouveau paramètre query ne fournit une autorité manquante.
2. Sur le writer, garder **tous** les prédicats actuels : hashes state/nonce de state/browser, provider, opération, cible, redirect, expiration exacte, `consumed_at IS NULL`, horloge primaire et `SELECT … FOR UPDATE`. Aucune lecture replica comme capacité. Ajouter seulement `authentication_nonce` à la projection des secrets de la ligne verrouillée ; ne pas filtrer les lignes legacy en ajoutant un prédicat `authentication_nonce IS NOT NULL`.
3. Pour une ligne correspondante non expirée, charger ses valeurs originales, puis faire dans la même transaction l'UPDATE `consumed_at = clock_timestamp(), pkce_verifier = NULL, authentication_nonce = NULL`. Commit **avant** retour du record de consommation. Si SQL/commit échoue, erreur de stockage expurgée, jamais de capacité ni d'appel externe, même si l'issue du commit est incertaine.
4. `ConsumedOAuthTransaction::consume` garde ses contrôles post-writer (`consumed_at`, correspondance et validité) et exige un nonce durable au format canonique. Alors seulement il construit la capacité privée. Le helper de complétion ne fabrique aucune valeur de secours ; ses éventuels gardes défensifs refusent avant I/O.

**Cas legacy/corrompu tranché pour l'implémentation** : nonce SQL NULL, vide, mal formé ou non canonique sur une ligne dont les bindings sont valides ⇒ **consommation et purge commitée, puis refus générique `InvalidTransaction` sans capacité**, nouveau START requis. Ce n'est pas un refus « avant SQL » : seul le writer connaît ce champ. Ne pas créer une prélecture, le recevoir du navigateur, le générer au callback, revenir en v1 ou laisser le verifier stocké pour une seconde tentative. Le second callback ne trouve plus de ligne consommable. Une ligne dont les bindings ne correspondent pas reste intacte ; une ligne expirée reste du ressort du cleanup.

Cette précédence prolonge le consume existant avant validation de capacité ; elle n'accorde aucun privilège à un ancien state. Elle ne réinitialise ni l'état sur échec Connect, ni l'expiration, ni le cookie pour rendre un callback rejouable. Aucun succès partiel n'est récupérable après timeout/erreur : il faut repartir d'un START.

**Réconciliation QA Q-2** : l'oracle SQL legacy est donc fixé **avant** les tests : après callback authentique correspondant, `consumed_at IS NOT NULL`, les deux secrets SQL NULL, zéro complete et zéro fabrication de nonce ; bindings incorrects/ligne expirée suivent les exceptions ci-dessus. Ne pas ajouter une restauration ou une garantie nouvelle d'annulation réseau après commit. Le refus sans nonce et le non-rejeu ne dépendent jamais d'un succès fournisseur.

## 5. Orchestration et ordre métier inchangé

- **LOGIN**, `domain/src/service/oauth_service.rs:process_callback` : garder les gardes provider/redirect/`OAuthOperation::Login` avant I/O ; remplacer le bloc `consumed.exchange_code(...)` **puis** `client.user_profile(...)` par une seule complétion sur `consumed`, puis déstructurer `ProviderAuthentication { tokens, profile }`. Supprimer ce second appel profil, pas le métier qui suit.
- L'email reste exigé **avant tout lookup**, même pour une identité déjà liée. Ensuite priorité au lien provider+ID : email changé ne change pas l'UUID. Le rapprochement par email reste permis seulement selon `email_verified` et les règles actuelles ; absence de compte donne le même parcours incomplet. Ne pas introduire de matching username/email supplémentaire ni transformer l'absence d'email en succès LOGIN.
- Les tokens sont enregistrés après identification/autorisation métier selon l'ordre existant, puis JWT/inscription/refresh suivent leurs chemins actuels. Une erreur de complétion ne crée ni compte, ni lien, ni session, ni ligne `provider_tokens`. Pas de tokens partiels persistés pour pouvoir demander le profil ensuite.
- **LINK/RELINK**, `application/src/usecase/link_provider.rs:fetch_provider_profile` : même remplacement, depuis la seule capacité consommée ; le helper peut continuer à retourner le couple interne `(tokens, profile)` à ses callers après déstructuration. Garder les gardes de provider/redirect et les gardes d'opération/cible de `link_provider` et `relink_provider` **avant** complétion. Puis appeler les mêmes méthodes `ProviderLinkService::{link_provider_to_user,relink_provider_for_user}` sans changer leur ordre ni leur politique : **LINK** sans email admis et identité liée ailleurs refusée ; **RELINK** garde ses règles actuelles et son UUID cible, sans lui copier les gardes métier LINK.
- `application/src/usecase/oauth.rs` garde la transmission BEGIN/consume et les contrats d'erreur navigateur actuels. Les commandes `command/{oauth_login,provider}.rs` transportent les types élargis sans journaliser leurs secrets. Pas de seconde source d'autorité dans handlers ou usecases.

**Réconciliation QA Q-1 — compatibilité RELINK, pas nouvelle règle** : le corps de `domain/src/service/provider_link_service.rs:relink_provider_for_user` charge le user, exige un provider déjà lié, traite l'email selon sa politique RELINK puis sauvegarde le **nouveau** `provider_user_id`. Il ne porte pas le contrôle de conflit d'identité de LINK. Ne pas ajouter ce contrôle, exiger l'égalité ancien/nouvel ID ou changer la sémantique repository/DB pour ce raccord. Le résultat exact d'un RELINK vers une identité liée ailleurs dépend aussi des contraintes DB/repository, non établi par cette lecture : ne déclarer ni succès autorisé ni refus garanti. Si ce cas reste rouge/ambigu, le conserver dans le bilan rare **groupé en fin de lot**, avec l'effet constaté et l'arbitrage utilisateur nécessaire avant toute nouvelle politique. Cela ne dispense pas des gardes transactionnelles/cible et du refus sans effet après échec de complete.

## 6. Adapter HTTP IAM : v2, bornes et expurgation

Dans `infra/src/auth/http_connector.rs`, implémenter explicitement les deux méthodes **déjà présentes** du trait :

```rust
async fn authorize_authentication(
    &self, request: &AuthorizeAuthenticationRequest,
) -> Result<AuthorizeResponse, FederatedOAuthError>;
async fn complete_authorization(
    &self, request: &CompleteAuthorizationRequest,
) -> Result<ProviderAuthentication, FederatedOAuthError>;
```

- Utiliser `AUTHORIZE_AUTHENTICATION_PATH` et `COMPLETE_AUTHORIZATION_PATH`. La base configurée identifie l'instance (cible de déploiement : `/oauth-connect/{slug}`), le JSON ne choisit ni instance ni profil. Vérifier avant requête le format nonce et la cohérence PKCE déjà fixés par le contrat. Aucun appel v1 sur erreur HTTP, désérialisation, timeout ou refus de méthode v2 par un client legacy.
- Réutiliser le HMAC existant sur **POST / PATH complet / timestamp / octets JSON réellement envoyés**, fenêtre30s côté récepteur, clé propre à l'entrée. Signer le corps qui contient nonce/PKCE, pas une version reconstruite après signature ; ne pas réduire le PATH au suffixe. Conserver la normalisation héritée de clé HMAC et le Debug expurgé du connector.
- Conserver HTTPS vérifié et les racines additionnelles locales au client, les exceptions `SecurityMode` explicites et `redirect::Policy::none()`. Fixer connexion3s, conserver timeout total **10s par requête IAM→Connect, lecture comprise**. Ce timeout n'est pas la somme des délais des appels vendor exécutés par Connect ; il n'autorise ni retry ni garantie de succès pour tout scénario vendor lent. Aucun assouplissement TLS/global ni nouveau paramétrage ops.
- Remplacer la lecture `response.json()` non bornée par un reader privé avant `serde_json::from_slice`. Maximum lu/accepté **1 MiB**, avec comptage réel des octets reçus et arrêt avant accumulation au-delà ; `Content-Length` ne constitue pas la seule garde (absent, faux ou chunked). Si une compression est prise en charge, la limite porte aussi sur les octets décompressés ; ne pas annoncer gzip qualifié si le client actuel ne le décode pas. Une compression non prise en charge ne devient pas du JSON valide. Pas de `.text()`, `.bytes()` ou `.json()` préalable non borné, ni de dépendance sur l'implémentation Connect pour partager ce reader.
- Accepter seulement succès2xx + JSON décodable dans le DTO complet ; redirect3xx,401,autres erreurs, HTML, JSON tronqué et dépassement ⇒ catégorie `FederatedOAuthError` générique de l'opération, jamais résultat partiel. Ne pas lire/dumper le corps d'erreur pour l'expliquer ; ne pas propager les messages reqwest/serde contenant URL ou valeurs. Pas de nouveau code/enveloppe d'erreur publique.
- Tests sentinelles : code, verifier, nonce, tokens et corps Connect malveillant ne paraissent ni dans Debug des nouveaux types/commandes, ni dans les erreurs/logs ajoutés. Les logs de phase peuvent rester sans valeur sensible. Ne pas étendre ici cette correction en refonte générale des logs métier historiques.

**Compatibilité v1 hors parcours IAM** : conserver méthodes/DTO/constants v1 et defaults v2 refusants de `idp-connect-contract`. `GitHubConnect`, `GitLabConnect` et les preuves historiques de leur protocole restent consommateurs : ne pas supprimer ou réinterpréter leurs méthodes pour faire compiler IAM. L'adapter IAM peut garder ses méthodes v1 explicites pour compatibilité/tests ; aucune orchestration LOGIN/LINK/RELINK IAM ne les appelle ni n'utilise un default v1 comme validation OIDC. Le reader commun peut sécuriser les deux versions sans transformer v1 en fallback.

## 7. Migration additive et composition

- Nouvelle migration IAM, par exemple `migration/src/m20261108_000001_oauth_authentication_nonce.rs` (nom final unique confirmé par l'auteur) : ajouter `oauth_transactions.authentication_nonce TEXT NULL`, sans valeur par défaut, backfill, contrainte NOT NULL, nouveau tableau ou modification des autres colonnes/index/checks. Ne pas retoucher `m20220101_000001_initial_schema.rs`.
- `migration/src/lib.rs` ne référence actuellement que l'initiale : déclarer le nouveau module et **ajouter** son `Migration` après l'initiale dans `Migrator::migrations()`. Une DB existante ayant l'initiale enregistrée doit recevoir seulement le delta ; une DB neuve parcourt la chaîne complète. Le test de migration doit exercer cette registration réelle, pas seulement un ALTER isolé ou un schéma reconstruit.
- Mettre à jour `infra/src/repository/entity/oauth_transactions.rs` (`Option<String>`, Debug toujours expurgé), l'INSERT writer `create`, la projection/UPDATE `consume`, les constructeurs de records et fixtures. Le cleanup conserve son TTL et sa suppression bornée de lignes entières, sans retourner de secrets. Pas de nouvelle boucle/background task.
- En exploitation ultérieure : migration avant nouveau binaire. Rollback conserve la colonne nullable et reprend l'ancien binaire/config ; pas de `down`/suppression de colonne, reset ou migration exécutée dans ce lot documentaire. Ne pas annoncer ce plan comme un déploiement réalisé.
- `setup/src/app.rs:setup_http_idp_clients`, appelé par `setup_oauth_clients`, conserve registry immuable `Provider -> Arc<dyn FederatedOAuthClient>`, admission fail-closed complète avant écoute et slugs canoniques. Ni probe réseau v1/v2 au boot, ni client in-process Connect, ni branche profil/vendor, ni nouvelle configuration de secrets. Les URL de fixtures utilisent les bases d'instance v2 ; aucun changement automatique des configurations de déploiement réelles.
- **Monolithe** : `runtime/monolith/src/runtime.rs:run` appelle déjà `iam_setup::app::build_app_state(iam, None)` ; `config.rs` charge la même configuration IAM et `routes.rs` monte le router IAM. Il reçoit donc ce même adapter/registry HTTP, sans caller OAuth distinct à migrer ni `.nest` OAuthConnect à ajouter. Conserver la façade signer InProcess existante : elle n'a aucun rôle dans ce raccord d'authentification fédérée.

## 8. Ordre de livraison TDD et ownership

Le parent intègre ce contrat et le plan QA indépendant **avant les auteurs consommateurs** ; il possède le ledger et les points partagés. Pas de dépendance à une branche non intégrée.

1. **Transaction domaine + writer/migration** : commencer sans attendre l'adapter HTTP. Sur les coutures actuelles, caractériser persistance avant START, autorité/liaisons, consommation unique et purge ; étendre les oracles nonce/legacy/migration avec la surface de types nécessaire. Doubles unitaires au port pour le domaine, PostgreSQL réel pour les garanties writer/migration. Un scaffold de champ/API ne produit pas un RED comportemental à lui seul.
2. **Adapter HTTP**, indépendant du writer : les DTO/méthodes v2 existent déjà, donc écrire des appels effectifs contre le collaborateur HTTP sortant puis constater le refus default/absence de requête v2, les erreurs de protocole ou le défaut de borne avant correction. Client legacy seulement v1 ⇒ v2 refusé, zéro opération v1 ; aucune simulation de succès par composition token+profile.
3. **Après intégration des deux inputs**, adapter orchestration et START/callback, puis fixtures partagées. Un seul propriétaire pour la fixture IdP commune, les exports et changements de constructeurs transverses. Adapter `tests/fixtures/idp_connect/service.rs`, `tests/support/{browser_flow,verified_idp_tls}.rs` : réponses v2 groupées, receipts authorize/complete et comptage explicite d'absence v1 ; ne pas confondre ces receipts IAM avec les appels vendor internes de Connect.
4. Régressions sur le **diff intégré** : un callback valable fait un complete, un refus pré-writer n'en fait aucun, une erreur après consume n'est pas rejouable. Ne pas commencer l'orchestration avec des API stubs manquantes puis déclarer la compilation rouge comme TDD. Les champs nécessaires peuvent être intégrés explicitement comme préparation ; le RED doit atteindre une assertion comportementale avant GREEN sur le même oracle.

Les unités/IT de ce raccord n'attendent pas le fournisseur réel. Aucun E2E fournisseur, Kind, nouveau harness ou configuration de cutover n'entre dans cette séquence.

## 9. Validation bornée, à réconcilier avec le plan QA

Oracles prioritaires, sans imposer de nouveaux noms de tests :

Plan indépendant parent : `.cursor/qa-plans/20261108-iam-oauthconnect-v2.md` (lecture ciblée de G-5/G-7 et Q-1/Q-2, pas audit intégral ; à intégrer/versionner par le parent avant auteurs). Q-1 reste une ambiguïté de compatibilité à ne pas transformer en politique ; Q-2 est précisé au §4 ci-dessus.

- BEGIN persiste nonce canonique indépendant avant authorize, même sans PKCE ; erreur writer interdit authorize. Deux transactions/onglets ont des nonces indépendants sans changer le rôle du cookie. START transmet nonce+paireS256 exacts et aucun verifier.
- Consommation PostgreSQL réelle : un seul gagnant sous concurrence/verrou writer, aucun retour avant commit, nonce+verifier SQL NULL après consommation ; bindings incorrects intacts, expiration/cleanup conservés. Ligne legacy ou nonce corrompu consommés/purgés puis refusés sans I/O ; tentative suivante refusée. Migration sur préimage avec état legacy utile conservé.
- LOGIN : UUID par lien prioritaire malgré email changé, email absent refusé avant lookup même si lié, rapprochement email vérifié seulement, compte incomplet inchangé ; LINK sans email, conflits d'identité, RELINK et cible signée inchangés. Aucun effet métier après complete refusé.
- HTTP : vrai corps/PATH HMAC multi-instance, PKCE/nonce malformés avant émission, DTO v2 groupé et zéro v1 ; corps à la borne et au-delà, flux sans longueur, erreur/HTML/JSON invalide, timeout, redirect non suivi, CA/SAN et expurgation. Aucune assertion qui réussit seulement sur un prérequis TLS/auth non atteint ; ne pas prendre une erreur de construction pour l'oracle réseau visé.

**G-5, provenance ciblée conditionnelle** : après intégration, réemployer la couture de composition **existante** pour un vrai adapter IAM → router/listener Connect réel → vendor WireMock, avec jeux OIDC signés déjà livrés (nominal puis nonce/claim refusé) et constat d'absence d'effets IAM. Ne pas recopier la suite OIDC ni prendre un mock S2S pour une preuve cryptographique. Si cette couture n'est pas disponible dans le périmètre autorisé, signaler précisément le gap au parent ; pas de second harness, d'extension de manifeste ou de configuration/SDK implicite pour obtenir cette preuve. Les preuves locales possibles continuent sans prétendre fermer ce gap ou qualifier un fournisseur réel.

Cibles existantes repérées : `iam-domain --lib`, `iam-infra --lib`, `iam-application --lib`, `iam-http_server --lib`, `iam-setup --lib` ; IT `iam-service --test auth_transactions_postgres`, `oauth_browser_transactions`, `oauth_cleanup_lifecycle`, `auth_oauth_callback`, `auth_oauth_start`, `auth_oauth_provider_failures`, `relink_provider`, `verified_idp_https`. Les consumers transactionnels `app_cleanup_supervision` et `organization_account_guard` restent à recouper par le parent/QA. Les filtres et oracles définitifs viennent du plan indépendant, pas d'un « tout cargo ».

Après intégration, check ciblé `iam-service` et `oodhive-monolith`, fmt/Clippy des crates touchées, compatibilité du contrat et des services v1 conservés selon le diff. Commandes candidates uniquement, **aucune exécutée ici**. Windows natif, un slot Cargo parent, jobs24 du dépôt ; avant IT, préflight lifecycle/test-evidence et fixtures transitives, registre et teardown par l'exécutant autorisé. Aucun runtime réveillé pour le cadrage.

Une compilation invalide, un préflight bloqué ou un test non exécuté n'est ni RED comportemental ni PASS. Les rares/ambigus restant réellement rouges sont conservés et présentés **groupés fonctionnellement en fin de lot** (comportement attendu, intérêt, effet/risque, preuve et limites), pour que l'utilisateur décide réparer/supprimer. Aucune suppression, ignorance, baisse d'attente ou implémentation métier opportuniste pour verdir ces cas.

## 10. Sources, écarts et limites de preuve

- Autorité : ADR0413 + contrat principal §§3–7 ; garanties transactionnelles0412 ; ADR0200–0202 pour les frontières de test. Analogue local : effacement writer du verifier existant ; transport borné/composition de Connect déjà documentés dans [HTTP/secrets](oauthconnect-http-secrets-boundary.md), sans dépendance IAM à ses implémentations ni réouverture de ce lot.
- Sources réellement lues : `services/IAMRusty/domain/src/entity/oauth_transaction.rs`, `domain/src/port/repository/oauth_transaction_repository.rs`, `domain/src/service/oauth_service.rs`, `application/src/usecase/{oauth,link_provider}.rs`, `http/src/{oauth_browser.rs,handlers/auth.rs}`, `infra/src/auth/http_connector.rs`, `infra/src/repository/{oauth_transaction_write.rs,entity/oauth_transactions.rs}`, `setup/src/app.rs`, `migration/src/{lib,m20220101_000001_initial_schema}.rs` ; `crates/idp-connect-contract/src/{client,dto,server}.rs` ; callers monolithe et tests/fixtures cités ci-dessus.
- Impact **cross-module / API-contrat interne**, stockage transactionnel et adapter S2S : domaine, application/commandes, infra, HTTP, setup, migration et fixtures IAM ; vérification de composition monolithe, pas de nouvelle frontière publique. Références Serena de l'ancien helper : les deux orchestrations LOGIN et LINK/RELINK ; HIR de `BegunOAuthTransaction` : sept modules consommateurs, recoupés avec sources/références et fixtures hors graphe. Les résultats ne prouvent pas l'exhaustivité des macros/tests.
- Écarts observés à la base : IAM appelle encore authorize/token/profile v1, aucun nonce durable, purge du verifier seul et `signed_post` finit par `response.json()` non borné ; ce sont les écarts à la cible acceptée que ce raccord doit fermer. Les mentions « OIDC/service restent à réaliser » des photographies anciennes du contrat/ADR ne doivent pas faire rouvrir Connect livré ; actualisation de réalité/proofs finale au parent, sans promotion documentaire ici.
- QMD `#294f8d`, `obsidian/AI FOR ALL/projects/iamrusty/concepts/oauth-provider-linking.md`, annonce encore N+1 = nouveau service : conception antérieure **partiellement supersédée par0413**, pas autorité pour ce raccord. Collection QMD mise à jour au2026-10-31 : absence de résultat0413 n'est pas absence d'ADR ; aucun index/wiki modifié.
- Racine Serena canonique vérifiée ; sources IAM/contrat/monolithe canoniques comparées à la base `b028c2f` sans différence pertinente. Worktree documentaire hors index partagé : lectures de fichiers et patch ciblé, aucune activation/reconstruction. Aucun code, test, SDK, lockfile, Cargo, commit, ressource Docker/Kind/WSL ou déploiement créé/modifié/exécuté par cet auteur. Analyse statique seulement ; couverture/exécution IAM restent à prouver par les auteurs et le parent.
- Complément de preuve parent : baseline `cargo test --locked -p iam-domain --lib`, **53 PASS**, log `.tmp/iam-oauthconnect-v2/baseline-domain.log`. Résultat rapporté, non réexécuté ici : état de base avant raccord, **pas preuve nonce/v2**, pas clôture des oracles de ce document.

**Handoff** : intégrer ce fichier avec son renvoi principal avant auteurs/fixtures, réconcilier le choix explicite legacy/purge et les limites transport avec QA, puis livrer les tranches du §8. Pas d'escalade d'Accept requise tant que0413 est respectée ; toute nécessité de fallback, changement de clé d'identité/contrat public, baisse de garantie writer/TLS ou dépendance structurante retourne au parent et à l'humain avant modification. Publication, ledger et photographie ADR/digest éventuelle restent exclusivement au parent.
