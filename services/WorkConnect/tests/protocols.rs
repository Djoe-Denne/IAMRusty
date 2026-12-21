//! Native `RustyCog` HTTP, shared PostgreSQL, `OpenLDAP` and `SimpleSAMLphp`.

mod fixtures;
mod openldap_runs;
mod scim;
mod sealed_directory;

mod provisioning_claims {
    mod publication;

    use anyhow::{anyhow, ensure, Result};
    use sqlx::{PgPool, Row};
    use uuid::Uuid;
    use work_connect_domain::{
        port::repository::ProvisioningRepository,
        provisioning::{
            Admin, AdminPrincipal, Authority, Claim, ConfigRevision, DirectoryRevision, Epoch,
            Head, Position, Reason, Scope, SourceKind,
        },
    };
    use work_connect_infra::repository::Store;

    use super::fixtures::Lab;

    #[tokio::test]
    #[serial_test::serial]
    async fn source_claims_serialize_across_replicas_and_survive_reconnect() -> Result<()> {
        let mut lab = Lab::new();
        let result = exercise(&mut lab).await;
        lab.close().await?;
        result
    }

    pub fn initial(principal: AdminPrincipal) -> Claim {
        let organization = Uuid::new_v4();
        Claim {
            admin: Admin {
                organization,
                principal,
                fence: 7,
            },
            scope: Scope {
                organization,
                population: Uuid::new_v4(),
                source: Uuid::new_v4(),
            },
            kind: SourceKind::Ldap,
            fingerprint: [11; 32],
            expected: ConfigRevision(0),
            reviewed: None,
        }
    }

    // Test-only evidence. The repository has no production approval issuer.
    pub async fn seed_fence(pool: &PgPool, admin: Admin) -> Result<()> {
        sqlx::query(
            "INSERT INTO work_connect_claim_authority (organization_id, principal, fence)
             VALUES ($1, $2, $3)",
        )
        .bind(admin.organization)
        .bind(admin.principal.as_bytes())
        .bind(i64::try_from(admin.fence)?)
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn exercise(lab: &mut Lab) -> Result<()> {
        let writer = lab.writer().await?;
        let first = Store::connect(&writer).await?;
        let runtime = first.readiness_connection();
        let limits: (String, String) = sqlx::query_as(
            "SELECT current_setting('statement_timeout'), current_setting('idle_in_transaction_session_timeout')",
        )
        .fetch_one(runtime.get_postgres_connection_pool())
        .await?;
        ensure!(
            limits.0 == "3s" && limits.1 == "5s",
            "unexpected runtime limits"
        );
        let second = Store::connect(&writer).await?;
        let pool = PgPool::connect(&writer).await?;
        let subject = Uuid::new_v4();
        let ldap = initial(
            AdminPrincipal::from_verified("https://a.example", subject)
                .ok_or_else(|| anyhow!("invalid administrator fixture"))?,
        );
        let scim = Claim {
            admin: Admin {
                principal: AdminPrincipal::from_verified("https://b.example", subject)
                    .ok_or_else(|| anyhow!("invalid administrator fixture"))?,
                ..ldap.admin
            },
            scope: Scope {
                source: Uuid::new_v4(),
                ..ldap.scope
            },
            kind: SourceKind::Scim,
            fingerprint: [22; 32],
            ..ldap
        };
        let left = Authority::Administrator(ldap.admin);
        let right = Authority::Administrator(scim.admin);
        ensure!(first.claim(left, &ldap).await == Err(Reason::Denied));
        seed_fence(&pool, ldap.admin).await?;
        ensure!(first.claim(right, &scim).await == Err(Reason::Denied));
        seed_fence(&pool, scim.admin).await?;
        ensure!(first.claim(Authority::Denied, &ldap).await == Err(Reason::Denied));
        ensure!(first.claim(left, &scim).await == Err(Reason::Denied));
        let outdated = Admin {
            fence: 6,
            ..ldap.admin
        };
        let obsolete = Claim {
            admin: outdated,
            ..ldap
        };
        ensure!(
            first
                .claim(Authority::Administrator(outdated), &obsolete)
                .await
                == Err(Reason::Denied)
        );
        let race = tokio::join!(first.claim(left, &ldap), second.claim(right, &scim));
        let (winner, original, loser) = match race {
            (Ok(head), Err(Reason::Conflict)) => (head, ldap, scim),
            (Err(Reason::Conflict), Ok(head)) => (head, scim, ldap),
            other => return Err(anyhow!("expected one committed source, got {other:?}")),
        };
        ensure!(winner.binding.scope == original.scope);
        ensure!(winner.binding.kind == original.kind);
        ensure!(winner.binding.fingerprint == original.fingerprint);
        ensure!(winner.binding.config == ConfigRevision(1) && winner.binding.epoch == Epoch(1));
        ensure!(!winner.needs_cut);
        isolation(&first, &pool, original, winner).await?;
        competing_populations(&first, &second, &pool, original.admin.principal).await?;
        drop(first);
        drop(second);

        let restarted = Store::connect(&writer).await?;
        cutover(&restarted, &pool, winner, original, loser).await?;
        pool.close().await;
        Ok(())
    }

    async fn isolation(store: &Store, pool: &PgPool, original: Claim, winner: Head) -> Result<()> {
        let admin = Authority::Administrator(original.admin);
        let other_population = Claim {
            expected: winner.binding.config,
            scope: Scope {
                population: Uuid::new_v4(),
                ..original.scope
            },
            fingerprint: [33; 32],
            ..original
        };
        ensure!(store.claim(admin, &other_population).await == Err(Reason::Conflict));

        let organization = Uuid::new_v4();
        let other = Claim {
            admin: Admin {
                organization,
                ..original.admin
            },
            scope: Scope {
                organization,
                ..original.scope
            },
            kind: SourceKind::Ad,
            ..original
        };
        seed_fence(pool, other.admin).await?;
        let foreign = Claim {
            scope: other.scope,
            ..original
        };
        ensure!(store.claim(admin, &foreign).await == Err(Reason::Denied));
        let independent = store
            .claim(Authority::Administrator(other.admin), &other)
            .await;
        ensure!(independent.is_ok_and(|head| head.binding.scope == other.scope));
        Ok(())
    }

    async fn competing_populations(
        first: &Store,
        second: &Store,
        pool: &PgPool,
        principal: AdminPrincipal,
    ) -> Result<()> {
        let left = initial(principal);
        seed_fence(pool, left.admin).await?;
        let right = Claim {
            scope: Scope {
                population: Uuid::new_v4(),
                source: Uuid::new_v4(),
                ..left.scope
            },
            ..left
        };
        let actor = Authority::Administrator(left.admin);
        let race = tokio::join!(first.claim(actor, &left), second.claim(actor, &right));
        let ((Ok(winner), Err(Reason::Conflict)) | (Err(Reason::Conflict), Ok(winner))) = race
        else {
            return Err(anyhow!("expected one owner across competing populations"));
        };
        let rows: Vec<Uuid> = sqlx::query_scalar(
            "SELECT population_id FROM work_connect_provisioning_bindings WHERE organization_id = $1",
        )
        .bind(left.scope.organization)
        .fetch_all(pool)
        .await?;
        ensure!(rows == [winner.binding.scope.population]);
        Ok(())
    }

    async fn failed_head_update(store: &Store, pool: &PgPool, replacement: &Claim) -> Result<()> {
        // The disposable writer accepts the new binding but rejects its head.
        sqlx::query(
            "ALTER TABLE work_connect_provisioning_heads
             ADD CONSTRAINT fixture_first_epoch_only CHECK (epoch = 1)",
        )
        .execute(pool)
        .await?;
        let result = store
            .claim(Authority::Administrator(replacement.admin), replacement)
            .await;
        sqlx::query(
            "ALTER TABLE work_connect_provisioning_heads DROP CONSTRAINT fixture_first_epoch_only",
        )
        .execute(pool)
        .await?;
        ensure!(result == Err(Reason::Unavailable));
        let state: (i64, i64, i64, i64) = sqlx::query_as(
            "SELECT epoch, source_cursor, directory_revision,
                (SELECT count(*) FROM work_connect_provisioning_bindings WHERE organization_id = $1)
             FROM work_connect_provisioning_heads WHERE organization_id = $1",
        )
        .bind(replacement.scope.organization)
        .fetch_one(pool)
        .await?;
        ensure!(state == (1, 40, 12, 1));
        Ok(())
    }

    async fn cutover(
        store: &Store,
        pool: &PgPool,
        winner: Head,
        original: Claim,
        loser: Claim,
    ) -> Result<()> {
        let admin = Authority::Administrator(loser.admin);
        ensure!(store.claim(admin, &loser).await == Err(Reason::Conflict));
        let replacement = Claim {
            reviewed: Some(winner.binding),
            expected: winner.binding.config,
            ..loser
        };
        let unreviewed = Claim {
            reviewed: None,
            ..replacement
        };
        ensure!(store.claim(admin, &unreviewed).await == Err(Reason::Conflict));
        let organization = loser.scope.organization;
        sqlx::query(
            "UPDATE work_connect_provisioning_heads
             SET source_cursor = 40, directory_revision = 12, pending_gap = true
             WHERE organization_id = $1",
        )
        .bind(organization)
        .execute(pool)
        .await?;
        ensure!(store.claim(admin, &replacement).await == Err(Reason::Conflict));
        sqlx::query(
            "UPDATE work_connect_provisioning_heads SET pending_gap = false
             WHERE organization_id = $1",
        )
        .bind(organization)
        .execute(pool)
        .await?;
        failed_head_update(store, pool, &replacement).await?;
        let next = store
            .claim(admin, &replacement)
            .await
            .map_err(|reason| anyhow!("reviewed cutover failed: {reason:?}"))?;
        ensure!(next.binding.scope == loser.scope && next.binding.kind == loser.kind);
        ensure!(next.binding.epoch == Epoch(2) && next.binding.config == ConfigRevision(2));
        ensure!(next.cursor == Position(0) && next.revision == DirectoryRevision(12));
        ensure!(next.needs_cut);
        ensure!(store.claim(admin, &replacement).await == Err(Reason::Conflict));
        let stale = Claim {
            expected: next.binding.config,
            ..replacement
        };
        ensure!(store.claim(admin, &stale).await == Err(Reason::Conflict));
        let relabeled = Claim {
            reviewed: Some(next.binding),
            expected: next.binding.config,
            scope: winner.binding.scope,
            kind: SourceKind::Ad,
            ..replacement
        };
        ensure!(store.claim(admin, &relabeled).await == Err(Reason::Conflict));
        let narrowed_prior_source = Claim {
            kind: winner.binding.kind,
            fingerprint: [99; 32],
            ..relabeled
        };
        ensure!(store.claim(admin, &narrowed_prior_source).await == Err(Reason::Conflict));
        persisted_cutover(pool, original, replacement).await
    }

    async fn persisted_cutover(pool: &PgPool, original: Claim, replacement: Claim) -> Result<()> {
        let organization = replacement.scope.organization;
        let rows = sqlx::query(
            "SELECT epoch, source_id, source_kind, scope_fingerprint, config_revision,
                    reviewed_by, authority_fence FROM work_connect_provisioning_bindings
             WHERE organization_id = $1 ORDER BY epoch",
        )
        .bind(organization)
        .fetch_all(pool)
        .await?;
        ensure!(rows.len() == 2);
        for (row, (epoch, claim)) in rows.iter().zip([(1, original), (2, replacement)]) {
            let kind = match claim.kind {
                SourceKind::Ldap => "ldap",
                SourceKind::Ad => "ad",
                SourceKind::Scim => "scim",
            };
            ensure!(row.try_get::<i64, _>("epoch")? == epoch);
            ensure!(row.try_get::<i64, _>("config_revision")? == epoch);
            ensure!(row.try_get::<Uuid, _>("source_id")? == claim.scope.source);
            ensure!(row.try_get::<&str, _>("source_kind")? == kind);
            ensure!(row.try_get::<&[u8], _>("scope_fingerprint")? == claim.fingerprint);
            ensure!(row.try_get::<&[u8], _>("reviewed_by")? == claim.admin.principal.as_bytes());
            ensure!(row.try_get::<i64, _>("authority_fence")? == i64::try_from(claim.admin.fence)?);
        }
        let stored: (i64, i64, i64, bool) = sqlx::query_as(
            "SELECT epoch, source_cursor, directory_revision, needs_cut
             FROM work_connect_provisioning_heads WHERE organization_id = $1",
        )
        .bind(organization)
        .fetch_one(pool)
        .await?;
        ensure!(stored == (2, 0, 12, true));
        Ok(())
    }
}

use anyhow::{anyhow, ensure, Context, Result};
use fixtures::Lab;
use idp_connect_contract::{
    AuthorizeAuthenticationRequest, CompleteAuthorizationRequest, FederatedOAuthClient,
};
use oauth_connect_configuration::{
    OidcProfile, ProviderConfig, ProviderProfile, SecretsMode, TokenAuthMethod,
    VendorTransportSecurity,
};
use oauth_connect_infra::OidcClient;
use reqwest::{header, Client, Response, StatusCode};
use rustycog::http::HttpShutdownBudget;
use std::{fs, path::Path, time::Duration};
use tokio::time::Instant;
use url::Url;
use uuid::Uuid;
use work_connect_configuration::{Config, Provider};
use work_connect_domain::{
    digest,
    port::{repository::TransactionRepository, Authenticator, Evidence},
    Authorization, Failure, Transaction,
};
use work_connect_infra::{
    repository::Store, ActiveDirectory, CpuBudget, RegistrationSecrets, ServiceProvider,
};
use work_connect_setup::AppBuilder;

const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

#[tokio::test]
async fn ad_reader_rotation_requires_a_fresh_registration() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let trust = fixtures::certificates(105)?;
    let ca = write(dir.path(), "directory-ca", &trust.ca)?;
    let reader = Uuid::new_v4();
    let initial = Uuid::new_v4().simple().to_string();
    let path = write(dir.path(), "reader", &initial)?;
    let register = |secrets: &mut RegistrationSecrets| {
        ActiveDirectory::new(
            "ldaps://dc.example.invalid:636".into(),
            "OU=People,DC=example,DC=invalid".into(),
            &ca,
            reader,
            path.clone(),
            CpuBudget::default(),
            secrets,
        )
    };
    let mut catalogue = RegistrationSecrets::new()?;
    catalogue.reserve(&initial)?;
    ensure!(
        register(&mut catalogue).is_err(),
        "reader reused a client secret"
    );
    let mut catalogue = RegistrationSecrets::new()?;
    let first = register(&mut catalogue)?;
    ensure!(
        catalogue.reserve(&initial).is_err(),
        "client reused a reader password"
    );
    ensure!(first.start("first").await?.is_none());
    fs::write(&path, " ")?;
    ensure!(
        register(&mut catalogue).is_err(),
        "empty reader credential accepted"
    );
    fs::write(&path, Uuid::new_v4().simple().to_string())?;
    ensure!(matches!(
        first.start("second").await,
        Err(Failure::Unavailable)
    ));
    let next = register(&mut RegistrationSecrets::new()?)?;
    ensure!(next.start("third").await?.is_none());
    fs::write(&path, vec![b'x'; 4099])?;
    ensure!(
        register(&mut catalogue).is_err(),
        "oversized reader credential accepted"
    );
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn real_peers_issue_only_correlated_single_use_codes() -> Result<()> {
    let mut lab = Lab::new();
    let result = exercise(&mut lab).await;
    lab.close().await?;
    result
}

#[tokio::test]
#[serial_test::serial]
async fn enterprise_oidc_discovery_and_authorization_bypass_the_bridge() -> Result<()> {
    let mut lab = Lab::new();
    let result = fixtures::oidc::control(&mut lab).await;
    lab.close().await?;
    result
}

#[tokio::test]
#[serial_test::serial]
async fn signed_metadata_rotation_preserves_the_persistent_subject_after_a_mail_change(
) -> Result<()> {
    let mut lab = Lab::new();
    let result = exercise_metadata_rotation(&mut lab).await;
    lab.close().await?;
    result
}

async fn signed_subject(
    sp: &ServiceProvider,
    peer: &Client,
    expected_mail: &str,
) -> Result<String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    let selector = digest(&Uuid::new_v4().to_string());
    let request = sp.start(&selector).await?.context("SAML request")?;
    let (response, relay_state) = saml_post(peer, &request.location).await?;
    ensure!(relay_state == selector, "unexpected SAML correlation");
    // Fixture observation only. The real SP must independently validate the
    // signed input before any subject is accepted.
    let document = STANDARD.decode(&response)?;
    ensure!(
        std::str::from_utf8(&document)?.contains(expected_mail),
        "the IdP omitted its expected synthetic mail attribute"
    );
    let identity = sp
        .authenticate(
            Some(request.pending),
            Evidence::Assertion {
                response,
                relay_state,
            },
        )
        .await?;
    ensure!(
        !identity.is_empty() && identity != expected_mail,
        "unstable SAML identifier"
    );
    Ok(identity)
}

async fn exercise_metadata_rotation(lab: &mut Lab) -> Result<()> {
    use fixtures::saml_idp::{edition, Edition};
    let writer = Store::connect(&lab.writer().await?).await?;
    let origin = "https://work.example.org";
    let issuer = format!("{origin}/work-connect/northwindsso");
    let entity = "https://sso.example.org/idp";
    let namespace = Uuid::new_v4();
    let (first_xml, first_cert, first_peer) =
        edition(lab, origin, namespace, Edition::Initial).await?;
    let build = |xml: &str, cert: &str| {
        ServiceProvider::new(
            &issuer,
            entity,
            xml,
            cert.to_owned(),
            writer.clone(),
            CpuBudget::default(),
        )
    };
    let first = build(&first_xml, &first_cert)?;
    let subject = signed_subject(&first, &first_peer, "alex@example.invalid").await?;

    // A replacement publishes newly signed metadata. The IdP entity, SP
    // entity and immutable workforce identifier remain the same.
    let (next_xml, next_cert, next_peer) =
        edition(lab, origin, namespace, Edition::Rotated).await?;
    ensure!(
        first_cert != next_cert,
        "the signing certificate did not rotate"
    );
    ensure!(matches!(
        build(&next_xml, &first_cert),
        Err(Failure::Denied)
    ));
    ensure!(matches!(
        build(&first_xml, &next_cert),
        Err(Failure::Denied)
    ));
    let next = build(&next_xml, &next_cert)?;
    ensure!(
        signed_subject(&next, &next_peer, "renamed@example.invalid").await? == subject,
        "rotation changed the subject"
    );
    Ok(())
}

fn write(dir: &Path, name: &str, data: &str) -> Result<std::path::PathBuf> {
    let path = dir.join(name);
    fs::write(&path, data)?;
    Ok(path)
}

async fn expired_code_is_not_redeemable(writer: &str) -> Result<()> {
    let store = Store::connect(writer).await?;
    let key = digest("expired-fixture");
    let grant = Transaction::Approved {
        request: Authorization {
            client_id: "northwind".into(),
            redirect_uri: "https://work.example.org/callback".into(),
            response_type: "code".into(),
            scope: "openid".into(),
            state: "pending".into(),
            nonce: digest("fixture"),
            code_challenge: digest(VERIFIER),
            code_challenge_method: "S256".into(),
        },
        subject: digest("alex"),
    };
    store.insert(&key, grant).await?;
    // Advance just the disposable fixture's expiration, not either host clock.
    let pool = sqlx::PgPool::connect(writer).await?;
    let changed = sqlx::query(
        "UPDATE work_connect_proofs SET expires_at = now() - interval '1 second'
         WHERE id = $1 AND expires_at > now() AND expires_at <= now() + interval '60 seconds'",
    )
    .bind(&key)
    .execute(&pool)
    .await?;
    ensure!(changed.rows_affected() == 1, "code lifetime");
    ensure!(
        matches!(store.take(&key).await, Err(Failure::Denied)),
        "expired grant accepted"
    );
    check_idle_expiration(&store, &pool).await?;
    pool.close().await;
    Ok(())
}

async fn check_idle_expiration(store: &Store, pool: &sqlx::PgPool) -> Result<()> {
    // The failed redemption above left one expired grant. Include abandoned
    // attempts and a live replay reservation in the same disposable writer.
    sqlx::query(
        "INSERT INTO work_connect_proofs (id,payload,expires_at)
         SELECT 'idle-' || n, '{\"Pending\":{}}', now()-interval '1 second'
         FROM generate_series(1,32) n",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO work_connect_proofs (id,payload,expires_at) VALUES
         ('live-reservation',NULL,now()+interval '60 seconds'),
         ('live-attempt','{\"Pending\":{}}',now()+interval '60 seconds')",
    )
    .execute(pool)
    .await?;
    ensure!(store.expire_proofs().await? == 32, "unbounded cleanup");
    ensure!(
        store.expire_proofs().await? == 1,
        "abandoned proof retained"
    );
    ensure!(
        store.expire_proofs().await? == 0,
        "expired work counted twice"
    );
    let remaining: Vec<String> =
        sqlx::query_scalar("SELECT id FROM work_connect_proofs ORDER BY id")
            .fetch_all(pool)
            .await?;
    ensure!(
        remaining == ["live-attempt", "live-reservation"],
        "live proof lost"
    );
    // Remove only test controls before the protocol checks count reservations.
    sqlx::query("DELETE FROM work_connect_proofs WHERE id IN ('live-attempt','live-reservation')")
        .execute(pool)
        .await?;
    Ok(())
}

async fn exercise(lab: &mut Lab) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let mut config: Config = toml::from_str(include_str!("../config/example.toml"))?;
    config.server.host = "127.0.0.1".into();
    config.server.port = 0;
    let tls = fixtures::certificates(104)?;
    config.server.tls_port = fixtures::free_port()?;
    config.server.tls_cert_path = write(path, "listener.crt", &tls.leaf)?
        .to_string_lossy()
        .into_owned();
    config.server.tls_key_path = write(path, "listener.key", &tls.key)?
        .to_string_lossy()
        .into_owned();
    let origin = format!("https://127.0.0.1:{}", config.server.tls_port);
    config.origin.clone_from(&origin);
    let writer = lab.writer().await?;
    expired_code_is_not_redeemable(&writer).await?;
    config.database_url_file = write(path, "writer", &writer)?;
    let password = Uuid::new_v4().simple().to_string();
    let (endpoint, ca) = fixtures::openldap::start(lab, &password).await?;
    let (metadata, certificate, peer) = fixtures::saml_idp::start(lab, &origin).await?;
    let mut registrations = Vec::new();
    for (index, item) in config.connections.iter_mut().enumerate() {
        item.redirect_uri = item
            .redirect_uri
            .replace("https://work.example.org", &origin);
        let secret = Uuid::new_v4().simple().to_string();
        item.client_secret_file = write(path, &format!("client-{index}"), &secret)?;
        item.signing_key_file = write(
            path,
            &format!("sign-{index}"),
            &fixtures::synthetic_key(300 + u64::try_from(index)?)?,
        )?;
        match &mut item.provider {
            Provider::AdDs { .. } => return Err(anyhow!("AD DS requires a separate target")),
            Provider::Ldap {
                endpoint: address,
                people_dn,
                ca_file,
            } => {
                address.clone_from(&endpoint);
                item.test_redirect_uri =
                    Some(item.redirect_uri.replace("/callback", "/test-callback"));
                item.signup_redirect_uri =
                    Some(item.redirect_uri.replace("/callback", "/signup-callback"));
                *people_dn = "dc=example,dc=org".into();
                *ca_file = write(path, "directory-ca", &ca)?;
            }
            Provider::Saml {
                metadata_file,
                certificate_file,
                entity_id,
            } => {
                *metadata_file = write(path, "idp.xml", &metadata)?;
                *certificate_file = write(path, "metadata.crt", &certificate)?;
                let sp = ServiceProvider::new(
                    &format!("{origin}/work-connect/{}", item.slug),
                    entity_id,
                    &metadata,
                    certificate.clone(),
                    Store::connect(&writer).await?,
                    CpuBudget::default(),
                )?;
                signed_response_reservations(&sp, &peer, &writer).await?;
            }
        }
        registrations.push((item.slug.clone(), item.redirect_uri.clone(), secret));
    }
    let app = AppBuilder::new(config).build().await?;
    let mut server = app.start().await?;
    let result = async {
        let client = ready_client(&origin, &tls.ca).await?;
        let mut subjects = Vec::new();
        for (slug, redirect, secret) in registrations {
            let rp = RelyingParty {
                origin: origin.clone(),
                client: client.clone(),
                slug,
                redirect,
                secret,
            };
            subjects.push(rp.exercise_callbacks(&password, &peer, &writer).await?);
        }
        ensure!(
            subjects.len() == 2 && subjects[0] != subjects[1],
            "subject isolation"
        );
        Ok(())
    }
    .await;
    let now = Instant::now();
    server.request_shutdown(HttpShutdownBudget::new(
        now + Duration::from_secs(5),
        now + Duration::from_secs(6),
    )?);
    ensure!(!server.join().await?.forced, "forced HTTP shutdown");
    result
}

async fn ready_client(origin: &str, ca: &str) -> Result<Client> {
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .use_rustls_tls()
        .add_root_certificate(reqwest::Certificate::from_pem(ca.as_bytes())?)
        .timeout(Duration::from_secs(12))
        .build()?;
    let ready = client
        .get(format!("{origin}/work-connect/ready"))
        .send()
        .await?;
    ensure!(ready.status() == StatusCode::OK, "writer readiness");
    let report: serde_json::Value = ready.json().await?;
    ensure!(
        report["status"] == "ready" && report["checks"]["database"]["status"] == "ok",
        "writer not ready"
    );
    Ok(client)
}

async fn signed_response_reservations(
    sp: &ServiceProvider,
    peer: &Client,
    writer: &str,
) -> Result<()> {
    let selector = digest("first browser");
    let original = sp.start(&selector).await?.context("SAML request")?;
    let other = sp
        .start(&digest("second browser"))
        .await?
        .context("second SAML request")?;
    ensure!(original.pending != other.pending, "distinct SAML requests");
    let (signed, relay_state) = saml_post(peer, &original.location).await?;
    ensure!(
        relay_state == selector,
        "IdP did not preserve the request selector"
    );
    let evidence = || Evidence::Assertion {
        response: signed.clone(),
        relay_state: relay_state.clone(),
    };
    ensure!(
        matches!(
            sp.authenticate(Some(other.pending), evidence()).await,
            Err(Failure::Denied)
        ),
        "signed response accepted for unrelated request"
    );
    let submit = || sp.authenticate(Some(original.pending.clone()), evidence());
    ensure!(!submit().await?.is_empty(), "original request denied");

    // This disposable writer has processed exactly one signed response. Leave only
    // one of its two IDs in conflict, in turn, without assuming insertion order.
    let pool = sqlx::PgPool::connect(writer).await?;
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM work_connect_proofs WHERE payload IS NULL AND expires_at > now()",
    )
    .fetch_all(&pool)
    .await?;
    ensure!(ids.len() == 2, "response and assertion not both reserved");
    for id in ids {
        let parked = digest(&Uuid::new_v4().to_string());
        move_reservation(&pool, &id, &parked).await?;
        ensure!(
            matches!(submit().await, Err(Failure::Denied)),
            "partial reservation conflict admitted"
        );
        let partial: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM work_connect_proofs WHERE id = $1)")
                .bind(&id)
                .fetch_one(&pool)
                .await?;
        ensure!(!partial, "partial reservation survived rollback");
        move_reservation(&pool, &parked, &id).await?;
    }
    pool.close().await;
    Ok(())
}

async fn move_reservation(pool: &sqlx::PgPool, from: &str, to: &str) -> Result<()> {
    let changed =
        sqlx::query("UPDATE work_connect_proofs SET id = $2 WHERE id = $1 AND payload IS NULL")
            .bind(from)
            .bind(to)
            .execute(pool)
            .await?;
    ensure!(changed.rows_affected() == 1, "reservation fixture");
    Ok(())
}

async fn directory_attempt(start: Response) -> Result<String> {
    ensure!(start.status() == StatusCode::OK, "directory form missing");
    let html = start.text().await?;
    ensure!(html.contains("Work username"), "LDAP form");
    let (attempt, _) = html
        .split_once(r#"type="hidden" name="attempt" value=""#)
        .and_then(|(_, tail)| tail.split_once('"'))
        .context("directory attempt")?;
    Ok(attempt.to_owned())
}

struct RelyingParty {
    origin: String,
    client: Client,
    slug: String,
    redirect: String,
    secret: String,
}

impl RelyingParty {
    async fn relying_party(&self, issuer: String) -> Result<OidcClient> {
        let provider = ProviderConfig {
            id: self.slug.clone(),
            client_id: self.slug.clone(),
            redirect_uris: vec![self.redirect.clone()],
            scopes: vec!["openid".into()],
            pkce_supported: true,
            secrets_mode: SecretsMode::Direct,
            client_secret: Some(self.secret.clone()),
            hmac_secret: Some(Uuid::new_v4().simple().to_string()),
            client_secret_ref: None,
            hmac_secret_ref: None,
            ca_cert_file: None,
            transport_security: VendorTransportSecurity::Verified,
            token_auth_method: TokenAuthMethod::ClientSecretBasic,
            profile: ProviderProfile::Oidc(OidcProfile {
                issuer,
                allowed_endpoint_origins: vec![self.origin.clone()],
            }),
        };
        let secret = rustycog::config::secrets::SecretValue::new(self.secret.clone())
            .map_err(|_| anyhow!("synthetic client configuration"))?;
        Ok(OidcClient::new(&provider, secret, self.client.clone()).await?)
    }

    fn issuer(&self) -> String {
        format!("{}/work-connect/{}", self.origin, self.slug)
    }

    async fn begin(
        &self,
        connector: &OidcClient,
        state: &str,
        nonce: &str,
    ) -> Result<(Response, String)> {
        let authorization = connector
            .authorize_authentication(&AuthorizeAuthenticationRequest {
                state: state.into(),
                nonce: nonce.into(),
                redirect_uri: self.redirect.clone(),
                code_challenge: Some(digest(VERIFIER)),
                code_challenge_method: Some("S256".into()),
            })
            .await
            .map_err(|_| anyhow!("OAuthConnect authorization"))?;
        ensure!(
            authorization
                .authorization_url
                .starts_with(&format!("{}/authorize?", self.issuer())),
            "wrong authority"
        );
        let start = self
            .client
            .get(authorization.authorization_url)
            .send()
            .await
            .map_err(|_| anyhow!("authorization transport"))?;
        let binding = start
            .headers()
            .get(header::SET_COOKIE)
            .context("correlation")?
            .to_str()?;
        ensure!(
            binding.contains("HttpOnly") && binding.contains("Secure"),
            "cookie attributes"
        );
        let cookie = binding.split(';').next().context("cookie")?.to_owned();
        Ok((start, cookie))
    }

    fn directory_login(
        &self,
        origin: &str,
        password: &str,
        attempt: &str,
    ) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}/ldap", self.issuer()))
            .header(header::ORIGIN, origin)
            .form(&[
                ("attempt", attempt),
                ("user", "alex"),
                ("password", password),
                ("action", "login"),
            ])
    }

    async fn directory_refusals(&self, password: &str) -> Result<()> {
        let connector = self.relying_party(self.issuer()).await?;
        for state in ["refused", "empty", "cancelled"] {
            let (start, cookie) = self.begin(&connector, state, &digest(state)).await?;
            let attempt = directory_attempt(start).await?;
            let post = if state == "refused" {
                self.directory_login(&self.origin, &Uuid::new_v4().simple().to_string(), &attempt)
            } else if state == "empty" {
                self.directory_login(&self.origin, "", &attempt)
            } else {
                self.client
                    .post(format!("{}/ldap", self.issuer()))
                    .header(header::ORIGIN, &self.origin)
                    .form(&[("action", "cancel"), ("attempt", attempt.as_str())])
            };
            let done = post.header(header::COOKIE, cookie).send().await?;
            let callback = self.callback(&done, state)?;
            ensure!(
                callback
                    .query_pairs()
                    .any(|(k, v)| k == "error" && v == "access_denied"),
                "expected only original state and denial for {state}"
            );
        }
        let cases = [
            ("https://other.invalid", false),
            (self.origin.as_str(), true),
        ];
        for (origin, duplicate) in cases {
            let (start, cookie) = self
                .begin(&connector, "binding", &digest("binding"))
                .await?;
            let attempt = directory_attempt(start).await?;
            let binding = if duplicate {
                format!("{cookie}; {cookie}")
            } else {
                cookie
            };
            let post = self
                .directory_login(origin, password, &attempt)
                .header(header::COOKIE, binding);
            let reason = if duplicate {
                "duplicate binding"
            } else {
                "wrong origin"
            };
            expect_error(post, "invalid_request")
                .await
                .context(reason)?;
        }
        Ok(())
    }

    fn callback(&self, done: &Response, state: &str) -> Result<Url> {
        ensure!(done.status() == StatusCode::SEE_OTHER, "provider return");
        let target = done.headers().get(header::LOCATION).context("callback")?;
        let location = Url::parse(target.to_str()?)?;
        ensure!(
            location
                .as_str()
                .starts_with(&format!("{}?", self.redirect))
                && location.fragment().is_none(),
            "callback mismatch"
        );
        ensure!(
            location.query_pairs().count() == 2
                && location
                    .query_pairs()
                    .any(|(k, v)| k == "state" && v == state),
            "state mismatch"
        );
        Ok(location)
    }

    async fn directory_code(&self, connector: &OidcClient, password: &str) -> Result<String> {
        let state = Uuid::new_v4().simple().to_string();
        let (start, cookie) = self.begin(connector, &state, &digest(&state)).await?;
        let attempt = directory_attempt(start).await?;
        let done = self
            .directory_login(&self.origin, password, &attempt)
            .header(header::COOKIE, cookie)
            .send()
            .await?;
        self.callback(&done, &state)?
            .query_pairs()
            .find_map(|(k, v)| (k == "code").then(|| v.into_owned()))
            .context("directory grant missing")
    }

    async fn exchange_refusals(&self, password: &str, writer: &str) -> Result<()> {
        let connector = self.relying_party(self.issuer()).await?;
        let request = |client: &str, secret: &str| {
            self.client
                .post(format!("{}/token", self.issuer()))
                .basic_auth(client, Some(secret))
        };
        let exchange = |code: &str, client: &str, secret: &str, redirect: &str| {
            request(client, secret).form(&[
                ("grant_type", "authorization_code"),
                ("redirect_uri", redirect),
                ("code", code),
                ("code_verifier", VERIFIER),
            ])
        };

        // Only one live grant exists on this disposable writer at this point.
        let expired = self.directory_code(&connector, password).await?;
        let pool = sqlx::PgPool::connect(writer).await?;
        let changed = sqlx::query(
            "UPDATE work_connect_proofs SET expires_at = now() - interval '1 second'
             WHERE payload IS NOT NULL AND expires_at > now()
             AND expires_at <= now() + interval '60 seconds'",
        )
        .execute(&pool)
        .await?;
        pool.close().await;
        ensure!(changed.rows_affected() == 1, "expected one live grant");
        expect_error(
            exchange(&expired, &self.slug, &self.secret, &self.redirect),
            "invalid_grant",
        )
        .await
        .context("expired grant")?;

        let code = self.directory_code(&connector, password).await?;
        let test_callback = self.redirect.replace("/callback", "/test-callback");
        expect_error(
            exchange(&code, &self.slug, &self.secret, &test_callback),
            "invalid_grant",
        )
        .await
        .context("registered Test callback cannot redeem a login grant")?;
        let other = format!("{}/other", self.redirect);
        expect_error(
            exchange(&code, &self.slug, &self.secret, &other),
            "invalid_grant",
        )
        .await
        .context("wrong callback")?;
        let wrong = Uuid::new_v4().simple().to_string();
        for (client, secret) in [(&wrong, &self.secret), (&self.slug, &wrong)] {
            expect_error(
                exchange(&code, client, secret, &self.redirect),
                "invalid_client",
            )
            .await?;
        }
        let accepted = exchange(&code, &self.slug, &self.secret, &self.redirect)
            .send()
            .await?;
        ensure!(
            accepted.status() == StatusCode::OK,
            "client or callback rejection consumed the valid grant"
        );

        let code = self.directory_code(&connector, password).await?;
        expect_error(
            request(&self.slug, &self.secret).form(&[
                ("grant_type", "authorization_code"),
                ("redirect_uri", self.redirect.as_str()),
                ("code", code.as_str()),
            ]),
            "invalid_request",
        )
        .await
    }

    async fn exercise_callbacks(
        mut self,
        password: &str,
        peer: &Client,
        writer: &str,
    ) -> Result<String> {
        let subject = self.login(password, peer).await?;
        if self.slug == "northwind" {
            self.directory_refusals(password).await?;
            self.exchange_refusals(password, writer).await?;
            let login = self.redirect.clone();
            for path in ["/test-callback", "/signup-callback"] {
                self.redirect = login.replace("/callback", path);
                ensure!(
                    self.login(password, peer).await? == subject,
                    "LDAP authority changed"
                );
            }
        }
        Ok(subject)
    }

    async fn login(&self, password: &str, peer: &Client) -> Result<String> {
        let nonce = digest("synthetic-nonce");
        let issuer = self.issuer();
        let connector = self.relying_party(issuer.clone()).await?;
        let (start, cookie) = self.begin(&connector, "only-state", &nonce).await?;
        let submitted = if self.slug == "northwind" {
            let attempt = directory_attempt(start).await?;
            self.directory_login(&self.origin, password, &attempt)
        } else {
            let (response, relay_state) =
                saml_post(peer, start.headers()[header::LOCATION].to_str()?).await?;
            self.client
                .post(format!("{issuer}/acs"))
                .form(&[("SAMLResponse", response), ("RelayState", relay_state)])
        };
        let submitted = submitted.header(header::COOKIE, cookie);
        let done = submitted.try_clone().context("form copy")?.send().await?;
        ensure!(
            done.status() == StatusCode::SEE_OTHER,
            "provider return failed"
        );
        ensure!(
            submitted.send().await?.status() == StatusCode::BAD_REQUEST,
            "duplicate provider return"
        );
        self.complete(&connector, nonce, done).await
    }

    async fn complete(
        &self,
        connector: &OidcClient,
        nonce: String,
        done: Response,
    ) -> Result<String> {
        let location = self.callback(&done, "only-state")?;
        let pairs = location
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        let code = pairs.get("code").context("code missing")?;
        let complete = CompleteAuthorizationRequest {
            redirect_uri: self.redirect.clone(),
            code: code.to_string(),
            code_verifier: Some(VERIFIER.into()),
            expected_nonce: nonce,
        };
        let (a, b) = tokio::join!(
            connector.complete_authorization(&complete),
            connector.complete_authorization(&complete)
        );
        ensure!(
            a.is_ok() != b.is_ok(),
            "expected one validated OAuthConnect result"
        );
        let auth = a.or(b).map_err(|_| anyhow!("no identity"))?;
        ensure!(
            auth.profile.email.is_none() && auth.tokens.refresh_token.is_none(),
            "unexpected authority"
        );
        ensure!(!auth.profile.id.is_empty(), "missing stable subject");
        Ok(auth.profile.id)
    }
}

async fn expect_error(request: reqwest::RequestBuilder, expected: &str) -> Result<()> {
    let response = request.send().await?;
    ensure!(
        !response.headers().contains_key(header::LOCATION),
        "unexpected redirect"
    );
    if expected == "invalid_client" {
        let challenge = response
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .context("missing client challenge")?
            .to_str()?;
        ensure!(
            response.status() == StatusCode::UNAUTHORIZED
                && challenge
                    .split_ascii_whitespace()
                    .next()
                    .is_some_and(|scheme| scheme.eq_ignore_ascii_case("Basic")),
            "expected Basic client challenge"
        );
    } else {
        ensure!(response.status() == StatusCode::BAD_REQUEST, "expected 400");
    }
    let body: serde_json::Value = response.json().await?;
    ensure!(
        body["error"] == expected
            && ["code", "access_token", "id_token", "refresh_token"]
                .iter()
                .all(|field| body.get(*field).is_none()),
        "expected {expected} without grant or tokens"
    );
    Ok(())
}

async fn saml_post(client: &Client, target: &str) -> Result<(String, String)> {
    ensure!(
        target.starts_with("https://127.0.0.1:"),
        "unexpected fixture IdP"
    );
    let response = client
        .get(target)
        .send()
        .await
        .map_err(|_| anyhow!("SAML transport"))?;
    ensure!(
        response.status() == StatusCode::OK,
        "SAML IdP status {}",
        response.status()
    );
    let html = response
        .text()
        .await
        .map_err(|_| anyhow!("SAML form transport"))?;
    let field = |name: &str| -> Result<String> {
        let attribute = format!("name=\"{name}\"");
        let value = html
            .split("<input")
            .find(|s| s.contains(&attribute))
            .and_then(|s| s.split_once("value=\""))
            .and_then(|(_, s)| s.split_once('"'))
            .context("SAML form field")?
            .0;
        Ok(value
            .replace("&#x2B;", "+")
            .replace("&#x2F;", "/")
            .replace("&#x3D;", "=")
            .replace("&#x2D;", "-")
            .replace("&#x5F;", "_"))
    };
    Ok((field("SAMLResponse")?, field("RelayState")?))
}
