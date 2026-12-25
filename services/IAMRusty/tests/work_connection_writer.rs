//! Real IAM PostgreSQL writer, without a listener or a provider.
mod common;
#[path = "work_connection_writer/enrollment.rs"]
mod enrollment;
#[path = "fixtures/mod.rs"]
mod fixtures;
#[path = "support/totp_app_oracle.rs"]
mod totp_app_oracle;
#[path = "support/writer_barrier.rs"]
mod writer_barrier;

use std::{collections::BTreeMap, sync::Arc};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use iam_application::{
    command::work_connection::{
        apply_work_connection, discover_work_entry_connections, get_work_connection,
        list_work_connections, manage_work_entry_reference, work_connection_receipt,
        WorkConnectionChange,
    },
    usecase::work_connection::{
        EntryReferenceChange, EntryReferenceResult, WorkConnectionCatalogue, WorkConnectionFact,
        WorkConnectionTarget, WorkConnectionUseCase, WorkConnectionUseCaseImpl,
    },
};
use iam_configuration::{
    AppConfig, IdpConnectorConfig, WorkConnectionConfig, WorkConnectionVersion, WorkProtocol,
};
use iam_domain::{
    entity::identity::Identity,
    entity::work_connection::{
        view::{ConnectionState, TestStatus, HISTORY_LIMIT},
        Administration, ApprovedSlot, EntryAdmission, Fact, Operation, Receipt, Refusal,
        Registration, TestOutcome,
    },
    port::{
        browser_session::{
            BrowserGrant, BrowserLoginBootstrap, BrowserOperation, BrowserPasswordOutcome,
            BrowserProviderResult, BrowserSessionError, BrowserSessionStore, EnterpriseSelection,
            EnterpriseStart,
        },
        repository::{
            work_connection::{Mutation, WorkConnectionRepository, WriteError},
            IdentityRepository, OAuthTransactionWriteRepository, TokenReadRepository,
            TokenWriteRepository,
        },
        totp::TotpStore as _,
    },
};
use iam_infra::repository::{
    browser_session::PostgresBrowserSessionStore, identity_repository::SeaOrmIdentityRepository,
    oauth_transaction_write::SeaOrmOAuthTransactionWriteRepository,
    token_read::TokenReadRepositoryImpl, token_write::TokenWriteRepositoryImpl,
    totp::SeaOrmTotpStore, SeaOrmWorkConnectionRepository,
};
use rustycog::{command::GenericCommandService, permission::PrincipalRef};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use serial_test::serial;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const CREATE: Mutation<'static> = Mutation::Create { label: "Research" };
const DRAFT: Mutation<'static> = Mutation::Draft {
    label: "Operations",
    configuration_version: 2,
};

fn registration(seed: u8) -> Registration {
    Registration {
        organization_id: Uuid::new_v4(),
        connection_id: Uuid::new_v4(),
        registration_id: Uuid::new_v4(),
        authority_id: Uuid::new_v4(),
        authority_fingerprint: [seed; 32],
        issuer_fingerprint: [seed + 1; 32],
        slug_fingerprint: [seed + 2; 32],
    }
}

fn operation(version: Option<u64>) -> Operation {
    Operation {
        id: Uuid::new_v4(),
        correlation_id: Uuid::new_v4(),
        expected_version: version,
    }
}

const fn admin(principal: &PrincipalRef, registration: Registration) -> Administration<'_> {
    Administration::Current {
        organization_id: registration.organization_id,
        principal,
    }
}

async fn database() -> common::TestFixture {
    common::prepare_primary_fixture().await.unwrap();
    Box::pin(common::TestFixture::new(Arc::new(
        common::IAMRustyTestDescriptor,
    )))
    .await
    .expect("migrated IAM PostgreSQL fixture")
}

fn refused(result: &Result<Receipt, WriteError>, expected: Refusal) {
    assert_eq!(result.as_ref().err(), Some(&WriteError::Refused(expected)));
}

async fn history(db: &DatabaseConnection, connection: Uuid) -> Vec<serde_json::Value> {
    db.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT audit::text AS fact FROM iam_work_connection_audit
         WHERE connection_id=$1 ORDER BY version",
        [connection.into()],
    ))
    .await
    .unwrap()
    .iter()
    .map(|row| serde_json::from_str(&row.try_get::<String>("", "fact").unwrap()).unwrap())
    .collect()
}

fn configure_registry(config: &mut AppConfig) -> Registration {
    let origin = "https://platform.example";
    config.jwt.public_base_url = origin.into();
    config.jwt.issuer = config.jwt.platform_issuer();
    config.jwt.jwks_url = Some(format!("{origin}/iam/.well-known/jwks.json"));
    config.auth.jwt.platform_issuer = Some(config.jwt.issuer.clone());
    config.auth.jwt.jwks_url.clone_from(&config.jwt.jwks_url);
    for connector in &mut config.idp.connectors {
        for uri in &mut connector.redirect_uris {
            *uri = format!("{origin}{}", url::Url::parse(uri).unwrap().path());
        }
    }
    config.idp.connectors.push(IdpConnectorConfig {
        id: "research".into(),
        base_url: "https://connect.example/oauth-connect/research".into(),
        hmac_secret: "test-only-fixture".into(),
        pkce_supported: true,
        redirect_uris: ["callback", "signup-callback", "test-callback"]
            .map(|path| format!("{origin}/iam/api/auth/research/{path}"))
            .into(),
    });
    let target = registration(10);
    config.work_connections = vec![WorkConnectionConfig {
        organization_id: target.organization_id,
        registration_id: target.registration_id,
        connection_id: target.connection_id,
        authority_id: target.authority_id,
        slug: "research".into(),
        protocol: WorkProtocol::Oidc,
        issuer: "https://issuer.example/research".into(),
        namespace: "directory-a".into(),
        client_id: "iam-research".into(),
        default_version: 1,
        versions: [1_u8, 2]
            .map(|n| WorkConnectionVersion {
                version: u64::from(n),
                approved_fingerprint: [n; 32],
                deployed_fingerprint: [n; 32],
            })
            .into(),
    }];
    target
}

fn configure_ldap_registry(config: &mut AppConfig) -> Registration {
    let target = configure_registry(config);
    config.work_connections[0].protocol = WorkProtocol::Ldap;
    config
        .idp
        .connectors
        .iter_mut()
        .find(|provider| provider.id == "research")
        .unwrap()
        .redirect_uris
        .retain(|uri| !uri.ends_with("/signup-callback"));
    target
}

async fn registry_app(config: AppConfig) -> iam_setup::app::IAMRustyApp {
    Box::pin(iam_setup::app::build_app_state_with_event_publisher(
        config,
        common::mock_publisher(Arc::new(common::MockEventPublisher::new())),
        readiness::ComponentStatus::Injected,
        None,
    ))
    .await
    .expect("compose the complete IAM command registry on the fixture writer")
}

#[tokio::test]
#[serial]
async fn private_admin_requires_both_hive_identity_and_credential_before_dispatch() {
    use axum::http::StatusCode;
    use serde_json::json;
    let fixture = database().await;
    let mut config = common::fixture_config(&fixture).unwrap();
    let _keys = common::create_fixture_pem_files(&mut config).unwrap();
    let target = configure_ldap_registry(&mut config);
    let actor = json!({"issuer":config.jwt.platform_issuer(),"subject":Uuid::new_v4()});
    let token = Uuid::new_v4().simple().to_string();
    config.server.tls_enabled = true;
    config.server.tls_client_ca_path = "fixture-router-only".into();
    config.work_administration_hive_san = Some("hive.example.invalid".into());
    config.internal_service_token.clone_from(&token);
    let app = registry_app(config).await;
    let path = format!(
        "/internal/organizations/{}/work-connections/v1",
        target.organization_id
    );
    let reference = Uuid::new_v4();
    let call = json!({
        "actor":actor, "correlation_id":Uuid::new_v4(),
        "request":{"kind":"issue_reference","reference_id":reference,
                   "expires_at":chrono::Utc::now().timestamp()+300}
    });
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let mesh = LoopbackMtlsMesh::new();
    let mut server = rustycog::http::start_router_owned(app.router(), mesh.server_config())
        .await
        .expect("start loopback mTLS server");
    let base_url = format!("https://{}", server.local_addrs()[0]);
    let hive = Some("hive.example.invalid");

    // Forged in-process PeerClientCertificate without TLS VerifiedPeer must fail closed.
    let forged_status =
        forged_oneshot_call(app.router(), &path, &call, "hive.example.invalid").await;
    assert_eq!(forged_status, StatusCode::FORBIDDEN);

    for (peer, credential) in [
        (None, None),
        (Some("envoy-mesh"), None),
        (hive, Some("legacy-static-token")),
        (hive, Some(token.as_str())),
    ] {
        let response = private_call(&mesh, &base_url, &path, &call, peer, credential).await;
        assert_eq!(response.0, StatusCode::FORBIDDEN);
    }
    let mut forged = call.clone();
    forged["request"]["passed"] = json!(true);
    assert_eq!(
        private_call(&mesh, &base_url, &path, &forged, hive, None)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let (status, first) = private_call(&mesh, &base_url, &path, &call, hive, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(first["entry"].as_str().is_some_and(|s| s.len() == 43));
    let (status, replay) = private_call(&mesh, &base_url, &path, &call, hive, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay["status"], "already_issued");
    assert!(replay.get("entry").is_none());

    let now = tokio::time::Instant::now();
    server.request_shutdown(
        rustycog::http::HttpShutdownBudget::new(
            now + std::time::Duration::from_secs(2),
            now + std::time::Duration::from_secs(4),
        )
        .unwrap(),
    );
    assert!(!server.join().await.unwrap().forced);
}

struct LoopbackMtlsMesh {
    dir: tempfile::TempDir,
    ca: rcgen::Certificate,
    ca_key: rcgen::KeyPair,
}

impl LoopbackMtlsMesh {
    fn new() -> Self {
        let mut params = rcgen::CertificateParams::new(Vec::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "iam-work-admin-test-ca");
        params
            .key_usages
            .push(rcgen::KeyUsagePurpose::DigitalSignature);
        params.key_usages.push(rcgen::KeyUsagePurpose::KeyCertSign);
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let ca = params.self_signed(&ca_key).unwrap();
        Self {
            dir: tempfile::tempdir().unwrap(),
            ca,
            ca_key,
        }
    }

    fn leaf(
        &self,
        sans: &[&str],
        eku: rcgen::ExtendedKeyUsagePurpose,
    ) -> (rcgen::Certificate, rcgen::KeyPair) {
        let mut params = rcgen::CertificateParams::new(
            sans.iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<String>>(),
        )
        .unwrap();
        let start = std::time::SystemTime::now() - std::time::Duration::from_secs(30);
        params.not_before = start.into();
        params.not_after = (start + std::time::Duration::from_secs(3600)).into();
        params
            .key_usages
            .push(rcgen::KeyUsagePurpose::DigitalSignature);
        params.extended_key_usages.push(eku);
        let key = rcgen::KeyPair::generate().unwrap();
        (params.signed_by(&key, &self.ca, &self.ca_key).unwrap(), key)
    }

    fn server_config(&self) -> rustycog::config::ServerConfig {
        let (cert, key) = self.leaf(
            &["localhost", "127.0.0.1"],
            rcgen::ExtendedKeyUsagePurpose::ServerAuth,
        );
        let dir = self.dir.path();
        let cert_path = dir.join("server.crt");
        let key_path = dir.join("server.key");
        let ca_path = dir.join("ca.crt");
        std::fs::write(&cert_path, cert.pem()).unwrap();
        std::fs::write(&key_path, key.serialize_pem()).unwrap();
        std::fs::write(&ca_path, self.ca.pem()).unwrap();
        rustycog::config::ServerConfig {
            host: "127.0.0.1".into(),
            port: 0,
            tls_enabled: true,
            tls_port: 0,
            tls_cert_path: cert_path.to_string_lossy().into_owned(),
            tls_key_path: key_path.to_string_lossy().into_owned(),
            tls_client_ca_path: ca_path.to_string_lossy().into_owned(),
            tls_require_client_cert: false,
        }
    }

    fn client(&self, peer_san: Option<&str>) -> reqwest::Client {
        let mut builder = reqwest::Client::builder()
            .use_rustls_tls()
            .tls_built_in_root_certs(false)
            .no_proxy()
            .timeout(std::time::Duration::from_secs(5))
            .add_root_certificate(reqwest::Certificate::from_der(self.ca.der()).unwrap());
        if let Some(san) = peer_san {
            let (cert, key) = self.leaf(&[san], rcgen::ExtendedKeyUsagePurpose::ClientAuth);
            let pem = format!("{}{}", cert.pem(), key.serialize_pem()).into_bytes();
            builder = builder.identity(reqwest::Identity::from_pem(&pem).unwrap());
        }
        builder.build().unwrap()
    }
}

async fn forged_oneshot_call(
    app: axum::Router,
    path: &str,
    call: &serde_json::Value,
    peer_san: &str,
) -> axum::http::StatusCode {
    use axum::{
        body::Body,
        http::{header, Request},
    };
    use tower::ServiceExt as _;
    let cert = rcgen::generate_simple_self_signed(vec![peer_san.to_owned()]).unwrap();
    let mut request = Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(call.to_string()))
        .unwrap();
    request
        .extensions_mut()
        .insert(rustycog::http::PeerClientCertificate {
            der: cert.cert.der().to_vec(),
        });
    app.oneshot(request).await.unwrap().status()
}

async fn private_call(
    mesh: &LoopbackMtlsMesh,
    base_url: &str,
    path: &str,
    call: &serde_json::Value,
    peer: Option<&str>,
    legacy_token: Option<&str>,
) -> (axum::http::StatusCode, serde_json::Value) {
    let client = mesh.client(peer);
    let mut req = client
        .post(format!("{base_url}{path}"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(call.to_string());
    if let Some(token) = legacy_token {
        req = req.header("x-iam-internal-token", token);
    }
    let response = req.send().await.unwrap();
    let status = axum::http::StatusCode::from_u16(response.status().as_u16()).unwrap();
    if !status.is_success() {
        return (status, serde_json::Value::Null);
    }
    assert_eq!(
        response.headers()[reqwest::header::CACHE_CONTROL],
        "no-store"
    );
    let body = response.json::<serde_json::Value>().await.unwrap();
    (status, body)
}

#[tokio::test]
#[serial]
async fn reference_revocation_is_scoped_and_issue_replay_cannot_restore_it() {
    let fixture = database().await;
    let mut config = common::fixture_config(&fixture).unwrap();
    let _keys = common::create_fixture_pem_files(&mut config).unwrap();
    let target = configure_registry(&mut config);
    let other = registration(17);
    let actor = PrincipalRef::new(config.jwt.platform_issuer(), Uuid::new_v4()).unwrap();
    let catalogue = WorkConnectionCatalogue::from_config(&config).unwrap();
    let resolver = WorkConnectionUseCaseImpl::new(
        Arc::new(catalogue),
        Arc::new(SeaOrmWorkConnectionRepository::new(fixture.db())),
    );
    let app = registry_app(config).await;
    let commands = app.state().command_service;
    let reference = Uuid::new_v4();
    let expires_at = chrono::Utc::now().timestamp() + 300;
    let issue = |registration: Registration| {
        manage_work_entry_reference(
            &commands,
            admin(&actor, registration),
            registration.organization_id,
            reference,
            EntryReferenceChange::Issue { expires_at },
        )
    };
    let revoke = |registration: Registration| {
        manage_work_entry_reference(
            &commands,
            admin(&actor, registration),
            registration.organization_id,
            reference,
            EntryReferenceChange::Revoke,
        )
    };

    let EntryReferenceResult::Issued(entry) = issue(target).await.unwrap() else {
        panic!("a first issue must return the entry exactly once");
    };
    assert_eq!(
        resolver
            .organization_for_entry_reference(&entry)
            .await
            .unwrap(),
        Some(target.organization_id)
    );
    assert!(revoke(other).await.is_err());
    assert_eq!(
        resolver
            .organization_for_entry_reference(&entry)
            .await
            .unwrap(),
        Some(target.organization_id)
    );
    let EntryReferenceResult::Issued(other_entry) = issue(other).await.unwrap() else {
        panic!("another organization must be able to use the same reference ID");
    };
    assert!(matches!(
        revoke(target).await,
        Ok(EntryReferenceResult::Revoked)
    ));
    assert!(matches!(
        revoke(target).await,
        Ok(EntryReferenceResult::Revoked)
    ));
    assert!(matches!(
        issue(target).await,
        Ok(EntryReferenceResult::AlreadyIssued)
    ));
    assert_eq!(
        resolver
            .organization_for_entry_reference(&entry)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        resolver
            .organization_for_entry_reference(&other_entry)
            .await
            .unwrap(),
        Some(other.organization_id)
    );
}

#[tokio::test]
#[serial]
async fn entry_discovery_exposes_only_eligible_choices_of_its_organization() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let mut config = common::fixture_config(&fixture).unwrap();
    let _keys = common::create_fixture_pem_files(&mut config).unwrap();
    let target = configure_ldap_registry(&mut config);
    let other = registration(53);
    add_slot(&mut config, "finance", other);
    add_slot(
        &mut config,
        "inactive",
        Registration {
            organization_id: target.organization_id,
            ..registration(54)
        },
    );
    let actor = PrincipalRef::new(config.jwt.platform_issuer(), Uuid::new_v4()).unwrap();
    let catalogue = WorkConnectionCatalogue::from_config(&config).unwrap();
    for registration in [target, other] {
        let (slot, _) = catalogue
            .browser_slot(registration.organization_id, registration.connection_id)
            .unwrap();
        let auth = admin(&actor, slot.registration);
        let created = writer
            .apply(slot, auth, operation(None), CREATE)
            .await
            .unwrap();
        enable_fixture_connection(&db, &writer, slot, auth, created.audit.version).await;
    }

    let app = registry_app(config).await;
    let commands = app.state().command_service;
    let reference = Uuid::new_v4();
    let org = target.organization_id;
    let issue = manage_work_entry_reference(
        &commands,
        admin(&actor, target),
        org,
        reference,
        EntryReferenceChange::Issue {
            expires_at: chrono::Utc::now().timestamp() + 300,
        },
    );
    let EntryReferenceResult::Issued(entry) = issue.await.unwrap() else {
        panic!("expected a newly issued reference");
    };
    let choices = discover_work_entry_connections(&commands, entry.clone())
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(choices).unwrap(),
        serde_json::json!([{"connection_id": target.connection_id, "label": "Research", "signup_available": false}])
    );
    let (status, response) = post_browser_http(
        &app,
        "/api/browser/enterprise/connections",
        serde_json::json!({"entry": entry}),
        "https://platform.example",
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(
        response["connections"],
        serde_json::json!([{"connection_id": target.connection_id, "label": "Research", "signup_available": false}])
    );
    let (status, rejected) = post_browser_http(
        &app,
        "/api/browser/enterprise/connections",
        serde_json::json!({"entry": entry}),
        "https://foreign.example",
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::FORBIDDEN);
    assert!(rejected.get("connections").is_none());
    assert_enterprise_proof_required(&app, &entry, target.connection_id).await;
    assert!(matches!(
        manage_work_entry_reference(
            &commands,
            admin(&actor, target),
            org,
            reference,
            EntryReferenceChange::Revoke
        )
        .await,
        Ok(EntryReferenceResult::Revoked)
    ));
    assert!(discover_work_entry_connections(&commands, entry)
        .await
        .unwrap()
        .is_empty());
    assert!(discover_work_entry_connections(&commands, "invalid".into())
        .await
        .unwrap()
        .is_empty());
}

// The in-process TLS marker exercises router and origin admission; it is not
// evidence of the deployed TLS or gateway configuration.
async fn post_browser_http(
    app: &iam_setup::app::IAMRustyApp,
    path: &str,
    body: serde_json::Value,
    origin: &str,
) -> (axum::http::StatusCode, serde_json::Value) {
    use axum::{
        body::{to_bytes, Body},
        extract::ConnectInfo,
        http::{header, Request},
    };
    use tower::ServiceExt as _;

    let mut request = Request::post(path)
        .header(header::ORIGIN, origin)
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            4242,
        ))));
    let response = iam_http_server::browser_session::for_tls_listener(app.router())
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 8192).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn assert_enterprise_proof_required(
    app: &iam_setup::app::IAMRustyApp,
    entry: &str,
    connection_id: Uuid,
) {
    let origin = "https://platform.example";
    let (status, challenge) = post_browser_http(
        app,
        "/api/browser/challenge",
        serde_json::json!({
            "operation": "enterprise_start",
            "public_jwk": serde_json::from_str::<serde_json::Value>(&fixture_jwk()).unwrap(),
        }),
        origin,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert!(challenge["nonce"].is_string());
    let (status, response) = post_browser_http(
        app,
        "/api/browser/enterprise/start",
        serde_json::json!({"entry": entry, "connection_id": connection_id}),
        origin,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::UNAUTHORIZED);
    assert_eq!(response["error"]["code"], "session_unavailable");
    assert!(response.get("authorization_url").is_none());
}

#[tokio::test]
#[serial]
async fn full_registry_recovers_only_the_exact_committed_draft_after_material_retirement() {
    let fixture = database().await;
    let mut config = common::fixture_config(&fixture).unwrap();
    let _keys = common::create_fixture_pem_files(&mut config).unwrap();
    let target = configure_registry(&mut config);
    let org = target.organization_id;
    let registration = WorkConnectionTarget::Registration(target.registration_id);
    let connection = WorkConnectionTarget::Connection(target.connection_id);
    let actor = PrincipalRef::new(config.jwt.platform_issuer(), Uuid::new_v4()).unwrap();
    let authorized = || Administration::Current {
        organization_id: target.organization_id,
        principal: &actor,
    };
    let draft = |label: &str| WorkConnectionChange::Draft {
        label: label.to_owned(),
        configuration_version: 2,
    };
    let op = operation(Some(1));
    let original = {
        let app = registry_app(config.clone()).await;
        let commands = app.state().command_service;
        let create = WorkConnectionChange::Create {
            label: "Initial".into(),
        };
        apply_work_connection(
            &commands,
            authorized(),
            org,
            registration,
            operation(None),
            create,
        )
        .await
        .unwrap();
        apply_work_connection(
            &commands,
            authorized(),
            org,
            connection,
            op,
            draft("Replacement"),
        )
        .await
        .unwrap()
    };
    assert_eq!(original.fact, WorkConnectionFact::Drafted);
    assert_eq!(original.version, 2);
    config.work_connections[0]
        .versions
        .retain(|v| v.version == 1);
    let app = registry_app(config).await;
    let commands = app.state().command_service;
    let retry = Operation {
        correlation_id: Uuid::new_v4(),
        ..op
    };
    let replay =
        |auth, label| apply_work_connection(&commands, auth, org, connection, retry, draft(label));
    assert_eq!(
        replay(Administration::Denied, "Replacement")
            .await
            .unwrap_err()
            .code(),
        "work_connection_forbidden"
    );
    assert_eq!(replay(authorized(), "Replacement").await.unwrap(), original);
    assert_eq!(
        replay(authorized(), "Changed").await.unwrap_err().code(),
        "work_connection_conflict"
    );
    assert_eq!(
        work_connection_receipt(&commands, authorized(), org, op.id)
            .await
            .unwrap(),
        original
    );
    let fresh = operation(Some(2));
    let result = apply_work_connection(
        &commands,
        authorized(),
        org,
        connection,
        fresh,
        draft("New"),
    )
    .await;
    assert_eq!(result.unwrap_err().code(), "work_connection_invalid");
    assert_eq!(
        work_connection_receipt(&commands, authorized(), org, fresh.id)
            .await
            .unwrap_err()
            .code(),
        "work_connection_not_found"
    );
    assert_eq!(history(&fixture.db(), target.connection_id).await.len(), 2);
}

fn add_slot(config: &mut AppConfig, slug: &str, registration: Registration) {
    let mut connector = config.idp.connector("research").unwrap().clone();
    slug.clone_into(&mut connector.id);
    connector.base_url = connector.base_url.replace("research", slug);
    for callback in &mut connector.redirect_uris {
        *callback = callback.replace("research", slug);
    }
    config.idp.connectors.push(connector);
    config.work_connections.push(WorkConnectionConfig {
        organization_id: registration.organization_id,
        registration_id: registration.registration_id,
        connection_id: registration.connection_id,
        authority_id: registration.authority_id,
        slug: slug.to_owned(),
        issuer: format!("https://issuer.example/{slug}"),
        ..config.work_connections[0].clone()
    });
}

fn assert_redacted(value: &impl serde::Serialize) {
    let encoded = serde_json::to_string(value).unwrap();
    for forbidden in [
        "actor",
        "authority",
        "fingerprint",
        "issuer",
        "material",
        "policy",
        "correlation_id",
        "client_id",
        "namespace",
        "https://",
        "directory-a",
        "iam-research",
        "test-only-fixture",
        "request",
        "evidence",
    ] {
        assert!(
            !encoded.contains(forbidden),
            "unexpected field: {forbidden}"
        );
    }
}

async fn assert_scoped_recovery(
    commands: &GenericCommandService,
    actor: &PrincipalRef,
    local: Registration,
    foreign: Registration,
    outcome: iam_application::usecase::work_connection::Committed,
) {
    let org = local.organization_id;
    let crossed = PrincipalRef::new("https://other.example", actor.subject).unwrap();
    let other = PrincipalRef::new(actor.issuer.clone(), Uuid::new_v4()).unwrap();
    let read = |permission, organization| {
        work_connection_receipt(commands, permission, organization, outcome.operation_id)
    };
    assert_eq!(read(admin(actor, local), org).await.unwrap(), outcome);
    for unauthorized in [admin(&crossed, local), admin(&other, local)] {
        assert_eq!(
            read(unauthorized, org).await.unwrap_err().code(),
            "work_connection_not_found"
        );
    }
    let other_org = read(admin(actor, foreign), foreign.organization_id).await;
    assert_eq!(other_org.unwrap_err().code(), "work_connection_not_found");
    assert_eq!(
        read(Administration::Denied, org).await.unwrap_err().code(),
        "work_connection_forbidden"
    );
}

#[tokio::test]
#[serial]
async fn scoped_registry_lists_choices_and_recovers_only_the_actors_operation_after_revoke() {
    let fixture = database().await;
    let mut config = common::fixture_config(&fixture).unwrap();
    let _keys = common::create_fixture_pem_files(&mut config).unwrap();
    let first = configure_registry(&mut config);
    let org = first.organization_id;
    let second = Registration {
        organization_id: org,
        ..registration(20)
    };
    let foreign = registration(30);
    add_slot(&mut config, "science", second);
    add_slot(&mut config, "foreign", foreign);
    let actor = PrincipalRef::new(config.jwt.platform_issuer(), Uuid::new_v4()).unwrap();
    let app = registry_app(config).await;
    let commands = app.state().command_service;
    let auth = admin(&actor, first);
    let list = || list_work_connections(&commands, auth, org);
    let initial = list().await.unwrap();
    let mut ids = [first.registration_id, second.registration_id];
    ids.sort_unstable();
    assert_eq!(
        initial
            .registrations
            .iter()
            .map(|r| r.registration_id)
            .collect::<Vec<_>>(),
        ids
    );
    assert!(initial.connections.is_empty());
    assert_eq!(initial.registrations[0].configuration_versions, [1, 2]);
    assert_redacted(&initial);
    let create = |id| {
        apply_work_connection(
            &commands,
            auth,
            org,
            WorkConnectionTarget::Registration(id),
            operation(None),
            WorkConnectionChange::Create {
                label: "Research".into(),
            },
        )
    };
    assert_eq!(
        create(foreign.registration_id).await.unwrap_err().code(),
        "work_connection_not_found"
    );
    let created = create(second.registration_id).await.unwrap();
    assert_eq!(created.connection_id, second.connection_id);
    let partial = list().await.unwrap();
    assert_eq!(partial.registrations.len(), 1);
    assert_eq!(
        partial.registrations[0].registration_id,
        first.registration_id
    );
    assert_eq!(partial.connections[0].connection_id, second.connection_id);
    create(first.registration_id).await.unwrap();
    let connection = WorkConnectionTarget::Connection(second.connection_id);
    let revoked = apply_work_connection(
        &commands,
        auth,
        org,
        connection,
        operation(Some(1)),
        WorkConnectionChange::Revoke,
    )
    .await
    .unwrap();
    let after = list().await.unwrap();
    assert!(after.registrations.is_empty());
    assert_eq!(after.connections.len(), 2);
    assert!(after.connections[0].connection_id < after.connections[1].connection_id);
    let detail = get_work_connection(&commands, auth, org, second.connection_id)
        .await
        .unwrap();
    assert_eq!(detail.connection.state, ConnectionState::Revoked);
    assert_eq!(detail.connection.active_revision, None);
    assert_eq!(detail.history.len(), 2);
    assert_redacted(&detail);
    assert_redacted(&revoked);
    for outcome in [created, revoked] {
        assert_scoped_recovery(&commands, &actor, first, foreign, outcome).await;
    }
    let b = admin(&actor, foreign);
    let only_b = list_work_connections(&commands, b, foreign.organization_id)
        .await
        .unwrap();
    assert!(only_b.connections.is_empty());
    assert_eq!(
        only_b.registrations[0].registration_id,
        foreign.registration_id
    );
    let hidden =
        get_work_connection(&commands, b, foreign.organization_id, first.connection_id).await;
    assert_eq!(hidden.unwrap_err().code(), "work_connection_not_found");
}

#[tokio::test]
#[serial]
async fn detail_bounds_history_and_never_exposes_pending_test_material() {
    let fixture = database().await;
    let mut config = common::fixture_config(&fixture).unwrap();
    let _keys = common::create_fixture_pem_files(&mut config).unwrap();
    let target = configure_registry(&mut config);
    let org = target.organization_id;
    let principal = PrincipalRef::new(config.jwt.platform_issuer(), Uuid::new_v4()).unwrap();
    let auth = admin(&principal, target);
    let app = registry_app(config).await;
    let commands = app.state().command_service;
    let get = || get_work_connection(&commands, auth, org, target.connection_id);
    assert_eq!(get().await.unwrap_err().code(), "work_connection_not_found");
    let create = WorkConnectionChange::Create {
        label: "Research".into(),
    };
    let registration = WorkConnectionTarget::Registration(target.registration_id);
    apply_work_connection(&commands, auth, org, registration, operation(None), create)
        .await
        .unwrap();
    let connection = WorkConnectionTarget::Connection(target.connection_id);
    let change = |version, input| {
        apply_work_connection(
            &commands,
            auth,
            org,
            connection,
            operation(Some(version)),
            input,
        )
    };
    let last = u64::try_from(HISTORY_LIMIT).unwrap() + 2;
    for version in 1..last {
        let draft = WorkConnectionChange::Draft {
            label: format!("Revision {}", version + 1),
            configuration_version: 2,
        };
        change(version, draft).await.unwrap();
    }
    let started = change(last, WorkConnectionChange::Test { revision: last })
        .await
        .unwrap();
    let WorkConnectionFact::TestStarted { test_id, .. } = started.fact else {
        panic!("missing Test reference")
    };
    let detail = get().await.unwrap();
    assert_eq!(detail.connection.version, last + 1);
    assert_eq!(detail.connection.revision, last);
    assert_eq!(detail.connection.label, format!("Revision {last}"));
    assert_eq!(detail.connection.test_status, TestStatus::Pending);
    assert_eq!(detail.configuration_versions, [1, 2]);
    assert_eq!(detail.history.len(), HISTORY_LIMIT);
    let versions: Vec<_> = detail.history.iter().map(|entry| entry.version).collect();
    assert_eq!(versions, (4..=last + 1).collect::<Vec<_>>());
    assert_redacted(&detail);
    let serialized = serde_json::to_string(&detail).unwrap();
    assert!(!serialized.contains(test_id.to_string().as_str()));
    assert_eq!(
        work_connection_receipt(&commands, auth, org, started.operation_id)
            .await
            .unwrap(),
        started
    );
}

#[tokio::test]
#[serial]
async fn different_registrations_cannot_both_claim_an_absent_connection() {
    let fixture = database().await;
    let db = fixture.db();
    let first = SeaOrmWorkConnectionRepository::new(db.clone());
    let second = SeaOrmWorkConnectionRepository::new(Arc::new(
        writer_barrier::independent_writer(&db).await,
    ));
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32])]);
    let left = ApprovedSlot {
        registration: registration(60),
        default_version: 1,
        versions: &versions,
    };
    let id = left.registration.connection_id;
    let right = ApprovedSlot {
        registration: Registration {
            connection_id: id,
            organization_id: left.registration.organization_id,
            ..registration(65)
        },
        ..left
    };
    let observer = writer_barrier::independent_writer(&db).await;
    let lock = observer.begin().await.unwrap();
    let holder: i32 = lock
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid,
             pg_advisory_xact_lock(hashtext('iam.work.connection'),hashtext($1::uuid::text))",
            [id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    let release = async {
        writer_barrier::wait_for_blocked(&observer, holder, 2).await;
        lock.commit().await.unwrap();
    };
    let (a, b, ()) = tokio::join!(
        first.apply(
            left,
            admin(&principal, left.registration),
            operation(None),
            CREATE
        ),
        second.apply(
            right,
            admin(&principal, right.registration),
            operation(None),
            CREATE
        ),
        release
    );
    assert!(matches!(
        (a, b),
        (Ok(_), Err(WriteError::Refused(Refusal::WrongRegistration)))
            | (Err(WriteError::Refused(Refusal::WrongRegistration)), Ok(_))
    ));
    assert_eq!(history(&db, id).await.len(), 1);
}

#[tokio::test]
#[serial]
async fn replicas_serialize_creation_replay_and_competing_cas_writes() {
    let fixture = database().await;
    let db = fixture.db();
    let first = SeaOrmWorkConnectionRepository::new(db.clone());
    let other = SeaOrmWorkConnectionRepository::new(Arc::new(
        writer_barrier::independent_writer(&db).await,
    ));
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32]), (2, [2; 32])]);
    let slot = ApprovedSlot {
        registration: registration(10),
        default_version: 1,
        versions: &versions,
    };
    let auth = admin(&principal, slot.registration);
    let create = operation(None);
    let (a, b) = tokio::join!(
        first.apply(slot, auth, create, CREATE),
        other.apply(slot, auth, create, CREATE)
    );
    let created = a.unwrap().audit;
    assert_eq!(b.unwrap().audit, created);
    assert_eq!(created.version, 1);
    let id = slot.registration.connection_id;
    let observer = writer_barrier::independent_writer(&db).await;
    let lock = observer.begin().await.unwrap();
    let holder: i32 = lock
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid FROM iam_work_connections
             WHERE connection_id=$1 FOR UPDATE",
            [id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    let release = async {
        writer_barrier::wait_for_blocked(&observer, holder, 2).await;
        lock.commit().await.unwrap();
    };
    let (left, right, ()) = tokio::join!(
        first.apply(slot, auth, operation(Some(1)), DRAFT),
        other.apply(slot, auth, operation(Some(1)), DRAFT),
        release
    );
    let (winner, loser) = if left.is_ok() {
        (left, right)
    } else {
        (right, left)
    };
    assert_eq!(winner.unwrap().audit.version, 2);
    refused(&loser, Refusal::StaleVersion);
    let retry = Operation {
        correlation_id: Uuid::new_v4(),
        ..create
    };
    assert_eq!(
        other.apply(slot, auth, retry, CREATE).await.unwrap().audit,
        created
    );
    refused(
        &first
            .apply(slot, auth, create, Mutation::Create { label: "Other" })
            .await,
        Refusal::OperationConflict,
    );
    let audit = history(&db, id).await;
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[1]["revision"], 2);
    let text = serde_json::to_string(&audit).unwrap();
    let subject = principal.subject.to_string();
    for private in [
        "Research",
        "Operations",
        "platform.example",
        subject.as_str(),
    ] {
        assert!(!text.contains(private));
    }
}

const fn collisions(original: Registration, other: Registration) -> [Registration; 6] {
    [
        Registration {
            registration_id: original.registration_id,
            ..other
        },
        Registration {
            authority_id: original.authority_id,
            ..other
        },
        Registration {
            connection_id: original.connection_id,
            ..other
        },
        Registration {
            authority_fingerprint: original.authority_fingerprint,
            ..other
        },
        Registration {
            slug_fingerprint: original.slug_fingerprint,
            ..other
        },
        Registration {
            issuer_fingerprint: original.issuer_fingerprint,
            ..other
        },
    ]
}

#[tokio::test]
#[serial]
async fn revocation_preserves_reservations_and_receipts_remain_actor_scoped() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32])]);
    let original = registration(20);
    let slot = ApprovedSlot {
        registration: original,
        default_version: 1,
        versions: &versions,
    };
    let auth = admin(&principal, original);
    let create = operation(None);
    let created = writer.apply(slot, auth, create, CREATE).await.unwrap();
    writer
        .apply(slot, auth, operation(Some(1)), Mutation::Revoke)
        .await
        .unwrap();
    let recovered = writer
        .receipt(original, auth, create.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(recovered.audit, created.audit);
    let stranger = PrincipalRef::new("https://other.example", principal.subject).unwrap();
    let foreign = registration(30);
    for denied in [
        Administration::Denied,
        admin(&principal, foreign),
        admin(&stranger, original),
    ] {
        assert!(writer.receipt(original, denied, create.id).await.is_err());
    }
    refused(
        &writer
            .apply(
                slot,
                auth,
                operation(Some(2)),
                Mutation::Test { revision: 1 },
            )
            .await,
        Refusal::Revoked,
    );
    for registration in collisions(original, foreign) {
        let changed = ApprovedSlot {
            registration,
            ..slot
        };
        let authorized = admin(&principal, registration);
        refused(
            &writer
                .apply(changed, authorized, operation(None), CREATE)
                .await,
            Refusal::WrongRegistration,
        );
    }
    let other = ApprovedSlot {
        registration: foreign,
        ..slot
    };
    let other_auth = admin(&principal, foreign);
    refused(
        &writer.apply(other, other_auth, create, CREATE).await,
        Refusal::OperationConflict,
    );
    writer
        .apply(other, other_auth, operation(None), CREATE)
        .await
        .unwrap();
    assert!(writer
        .receipt(foreign, other_auth, create.id)
        .await
        .unwrap()
        .is_none());
    assert_eq!(history(&db, original.connection_id).await.len(), 2);
    assert_eq!(history(&db, foreign.connection_id).await.len(), 1);
}

// Arrange the private IAM exchange result directly. This proves writer
// consumption only, not a browser round trip or provider verification.
async fn stage_result(db: &DatabaseConnection, test: Uuid, passed: bool) {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO iam_work_connection_test_results(test_id, passed) VALUES ($1,$2)",
        [test.into(), passed.into()],
    ))
    .await
    .unwrap();
}

async fn enable_fixture_connection(
    db: &DatabaseConnection,
    writer: &SeaOrmWorkConnectionRepository,
    slot: ApprovedSlot<'_>,
    auth: Administration<'_>,
    version: u64,
) -> u64 {
    let started = writer
        .apply(
            slot,
            auth,
            operation(Some(version)),
            Mutation::Test { revision: 1 },
        )
        .await
        .unwrap();
    let Fact::TestStarted { test_id, .. } = started.audit.fact else {
        panic!("missing test ID");
    };
    stage_result(db, test_id, true).await;
    let finished = writer
        .apply(
            slot,
            auth,
            operation(Some(started.audit.version)),
            Mutation::Finish { test_id },
        )
        .await
        .unwrap();
    writer
        .apply(
            slot,
            auth,
            operation(Some(finished.audit.version)),
            Mutation::Enable { revision: 1 },
        )
        .await
        .unwrap()
        .audit
        .version
}

async fn capture_admission(
    db: &DatabaseConnection,
    slot: ApprovedSlot<'_>,
    digest: [u8; 32],
) -> EntryAdmission {
    let tx = db.begin().await.unwrap();
    let capture = SeaOrmWorkConnectionRepository::capture_entry_admission(&tx, slot, digest)
        .await
        .unwrap()
        .expect("active reference and policy");
    tx.commit().await.unwrap();
    capture
}

async fn entry_admission_is_current(
    db: &DatabaseConnection,
    slot: ApprovedSlot<'_>,
    capture: EntryAdmission,
) -> bool {
    let tx = db.begin().await.unwrap();
    let current = SeaOrmWorkConnectionRepository::check_entry_admission(&tx, slot, capture)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    current
}

#[tokio::test]
#[serial]
async fn writer_admission_rejects_revoked_reference_and_reenabled_generation() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let actor = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32])]);
    let slot = ApprovedSlot {
        registration: registration(82),
        default_version: 1,
        versions: &versions,
    };
    let auth = admin(&actor, slot.registration);
    let org = slot.registration.organization_id;
    let created = writer
        .apply(slot, auth, operation(None), CREATE)
        .await
        .unwrap();
    let enabled_version =
        enable_fixture_connection(&db, &writer, slot, auth, created.audit.version).await;
    let expires_at = chrono::Utc::now().timestamp() + 300;
    for digest in [[42; 32], [43; 32]] {
        assert!(writer
            .issue_entry_reference(auth, org, Uuid::new_v4(), digest, expires_at)
            .await
            .unwrap());
    }

    let revoked = capture_admission(&db, slot, [42; 32]).await;
    let suspended = capture_admission(&db, slot, [43; 32]).await;
    assert!(entry_admission_is_current(&db, slot, revoked).await);
    writer
        .revoke_entry_reference(auth, org, revoked.reference_id)
        .await
        .unwrap();
    assert!(!entry_admission_is_current(&db, slot, revoked).await);
    assert!(entry_admission_is_current(&db, slot, suspended).await);

    let paused = writer
        .apply(
            slot,
            auth,
            operation(Some(enabled_version)),
            Mutation::Suspend,
        )
        .await
        .unwrap();
    assert!(!entry_admission_is_current(&db, slot, suspended).await);
    enable_fixture_connection(&db, &writer, slot, auth, paused.audit.version).await;
    assert!(!entry_admission_is_current(&db, slot, suspended).await);
    assert!(!entry_admission_is_current(&db, slot, revoked).await);
    let current = capture_admission(&db, slot, [43; 32]).await;
    assert!(entry_admission_is_current(&db, slot, current).await);
}

fn fixture_jwk() -> String {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let point = key.public_key_raw();
    serde_json::json!({
        "kty": "EC", "crv": "P-256",
        "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
        "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
    })
    .to_string()
}

#[tokio::test]
#[serial]
async fn scheduled_cleanup_reclaims_abandoned_work_keys_without_another_browser_visit() {
    let fixture = database().await;
    let db = fixture.db();
    let config = common::fixture_config(&fixture).unwrap();
    let totp = Arc::new(SeaOrmTotpStore::new(db.clone(), None).unwrap());
    let store = PostgresBrowserSessionStore::new(
        db.clone(),
        config.jwt.platform_issuer(),
        config.jwt.public_base_url.clone(),
        totp,
    );
    let mut keys = Vec::new();
    for _ in 0..2 {
        let challenge = store
            .challenge_login(BrowserLoginBootstrap {
                public_jwk: &fixture_jwk(),
                operation: BrowserOperation::EnterpriseStart,
                generation: None,
                pending: None,
                session: None,
                guided_existing: false,
            })
            .await
            .unwrap();
        let reference = challenge.flow_reference.unwrap();
        keys.push(format!("{:x}", Sha256::digest(reference.as_bytes())));
    }
    let signup = store
        .challenge(
            BrowserOperation::EnterpriseSignupStart,
            None,
            Some(&fixture_jwk()),
        )
        .await
        .unwrap()
        .flow_reference
        .unwrap();
    // Abandon one Login and one Signup before Start, leaving a live sibling.
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "WITH expired AS (
             UPDATE iam_browser_states SET created_at=NOW()-INTERVAL '11 minutes',
                 expires_at=NOW()-INTERVAL '1 minute',idle_expires_at=NOW()-INTERVAL '1 minute'
             WHERE reference_hash IN ($1,$2) RETURNING login_generation)
         UPDATE iam_browser_login_generations SET expires_at=NOW()-INTERVAL '1 minute'
         WHERE generation_hash IN (SELECT login_generation FROM expired)",
        [
            keys[0].clone().into(),
            format!("{:x}", Sha256::digest(signup.as_bytes())).into(),
        ],
    ))
    .await
    .unwrap();
    let writer = SeaOrmOAuthTransactionWriteRepository::new(db.clone());
    let concurrent = writer_barrier::independent_writer(db.as_ref()).await;
    let held = concurrent.begin().await.unwrap();
    held.execute_unprepared("SELECT pg_advisory_xact_lock(4151205)")
        .await
        .unwrap();
    assert_eq!(writer.purge_expired(1).await.unwrap(), 0);
    let remaining = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT COUNT(*) AS n FROM iam_browser_states WHERE kind='pending'".to_owned(),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(remaining.try_get::<i64>("", "n").unwrap(), 3);
    held.commit().await.unwrap();
    // The generation becomes an orphan only in the following statement's snapshot.
    for _ in 0..3 {
        assert_eq!(writer.purge_expired(1).await.unwrap(), 0);
    }
    let row = db.query_one_raw(Statement::from_string(DbBackend::Postgres,
        "SELECT reference_hash,(SELECT count(*) FROM iam_browser_login_generations) AS generations
         FROM iam_browser_states JOIN iam_browser_challenges USING(reference_hash)
         WHERE kind='pending'".to_owned(),
    )).await.unwrap().unwrap();
    assert_eq!(
        row.try_get::<String>("", "reference_hash").unwrap(),
        keys[1]
    );
    assert_eq!(row.try_get::<i64>("", "generations").unwrap(), 1);
}

async fn start_enterprise_attempt(
    store: &PostgresBrowserSessionStore,
    selection: EnterpriseSelection,
) -> (String, BrowserGrant, EnterpriseStart) {
    let challenge = store
        .challenge_for_auth(
            BrowserOperation::EnterpriseStart,
            None,
            Some(&fixture_jwk()),
            false,
            None,
        )
        .await
        .unwrap();
    let reference = challenge.flow_reference.unwrap();
    // This writer test arranges the grant. It does not qualify the browser proof.
    let grant = BrowserGrant {
        reference_hash: format!("{:x}", Sha256::digest(reference.as_bytes())),
        operation: BrowserOperation::EnterpriseStart,
        user_id: None,
    };
    let started = store
        .start_enterprise(&grant, selection, "/")
        .await
        .unwrap();
    (reference, grant, started)
}

#[tokio::test]
#[serial]
async fn enterprise_browser_writer_refuses_callback_after_entry_revocation() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let mut config = common::fixture_config(&fixture).unwrap();
    let target = configure_ldap_registry(&mut config);
    let origin = config.jwt.public_base_url.clone();
    let issuer = config.jwt.platform_issuer();
    let catalogue = Arc::new(WorkConnectionCatalogue::from_config(&config).unwrap());
    let (slot, _) = catalogue
        .browser_slot(target.organization_id, target.connection_id)
        .unwrap();
    let actor = PrincipalRef::new(issuer.clone(), Uuid::new_v4()).unwrap();
    let auth = admin(&actor, slot.registration);
    let created = writer
        .apply(slot, auth, operation(None), CREATE)
        .await
        .unwrap();
    enable_fixture_connection(&db, &writer, slot, auth, created.audit.version).await;
    let reference_id = Uuid::new_v4();
    let digest = [91; 32];
    let expires = chrono::Utc::now().timestamp() + 300;
    assert!(writer
        .issue_entry_reference(auth, target.organization_id, reference_id, digest, expires)
        .await
        .unwrap());
    let totp = Arc::new(SeaOrmTotpStore::new(db.clone(), None).unwrap());
    let store =
        PostgresBrowserSessionStore::new(db, issuer, origin, totp).with_work_connections(catalogue);
    let (reference, _, started) = start_enterprise_attempt(
        &store,
        EnterpriseSelection {
            connection_id: target.connection_id,
            entry_digest: digest,
        },
    )
    .await;
    assert_eq!(started.provider.as_str(), "research");
    store
        .check_enterprise_callback(&reference, started.flow_hash, &started.provider)
        .await
        .unwrap();
    assert!(matches!(
        store
            .check_github_callback(&reference, started.flow_hash)
            .await,
        Err(BrowserSessionError::FlowUnavailable)
    ));
    writer
        .revoke_entry_reference(auth, target.organization_id, reference_id)
        .await
        .unwrap();
    assert!(matches!(
        store
            .record_enterprise_callback(
                started.flow_hash,
                &started.provider,
                BrowserProviderResult::Cancelled
            )
            .await,
        Err(BrowserSessionError::FlowUnavailable)
    ));
}

struct EnterpriseFactorOwner {
    account: Uuid,
    epoch: u64,
    seed: [u8; 20],
    enrolled_step: u64,
}

const WORK_SUBJECT: &str = "synthetic-work-subject";

async fn enroll_enterprise_factor(
    db: &Arc<DatabaseConnection>,
    store: &SeaOrmTotpStore,
    issuer: &str,
    connection_id: Uuid,
) -> EnterpriseFactorOwner {
    let user = fixtures::DbFixtures::create_user_with_email_password(
        db,
        "work-factor@example.invalid",
        "Fixture-WorkFactor-42!",
        Some("work-factor"),
    )
    .await
    .unwrap();
    let account = user.id();
    SeaOrmIdentityRepository::new(db.clone())
        .create(&Identity::platform(account, issuer))
        .await
        .unwrap();
    // This writer test starts from an already confirmed link, not a
    // delegated credential. It does not qualify the public Link journey.
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO provider_tokens (user_id, provider, provider_user_id, work_connection_id)
         VALUES ($1, 'research', $2, $3)",
        [account.into(), WORK_SUBJECT.into(), connection_id.into()],
    ))
    .await
    .unwrap();
    let enrollment = store.begin(account).await.unwrap();
    let seed = totp_app_oracle::seed_from_uri(&enrollment.otpauth_uri).unwrap();
    let enrolled_step = totp_app_oracle::usable_step(None).await.unwrap();
    store
        .confirm(
            account,
            enrollment.id,
            user.model().password_hash.as_deref().unwrap(),
            &totp_app_oracle::code(&seed, enrolled_step),
        )
        .await
        .unwrap();
    EnterpriseFactorOwner {
        account,
        epoch: user.model().auth_epoch.parse().unwrap(),
        seed,
        enrolled_step,
    }
}

#[tokio::test]
#[serial]
async fn directory_link_lookup_requires_a_committed_latch_and_exact_issuer_pair() {
    use iam_domain::port::directory_enrollment::{CloseS01, DirectoryEnrollmentFence, LinkLookup};
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let mut config = common::fixture_config(&fixture).unwrap();
    let target = configure_ldap_registry(&mut config);
    let issuer = config.jwt.platform_issuer();
    let catalogue = WorkConnectionCatalogue::from_config(&config).unwrap();
    let (slot, _) = catalogue
        .browser_slot(target.organization_id, target.connection_id)
        .unwrap();
    let actor = PrincipalRef::new(issuer.clone(), Uuid::new_v4()).unwrap();
    let auth = admin(&actor, slot.registration);
    let created = writer
        .apply(slot, auth, operation(None), CREATE)
        .await
        .unwrap();
    enable_fixture_connection(&db, &writer, slot, auth, created.audit.version).await;
    let directory = tempfile::tempdir().unwrap();
    let key = common::create_fixture_totp_key(&directory).unwrap();
    let totp = SeaOrmTotpStore::new(db.clone(), Some(&key)).unwrap();
    let owner = enroll_enterprise_factor(&db, &totp, &issuer, target.connection_id).await;
    let enrollment_id = Uuid::new_v4();
    let request = || LinkLookup {
        organization_id: target.organization_id,
        enrollment_id,
        connection_id: target.connection_id,
        provider_issuer: config.work_connections[0].issuer.clone(),
        issuer: issuer.clone(),
        subject: owner.account,
    };
    assert!(writer.confirmed_link(request()).await.is_err());
    let latch = CloseS01 {
        organization_id: target.organization_id,
        enrollment_id,
        intent_fingerprint: [29; 32],
    };
    writer.close_s01(latch).await.unwrap();
    let evidence = writer
        .confirmed_link(request())
        .await
        .unwrap()
        .expect("confirmed work subject");
    let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(WORK_SUBJECT.as_bytes()));
    assert_eq!(evidence.subject_digest, expected);
    assert!(evidence.revision > 0);
    let foreign = LinkLookup {
        issuer: "https://foreign.example/iam".into(),
        ..request()
    };
    assert!(writer.confirmed_link(foreign).await.unwrap().is_none());
    for wrong in [
        LinkLookup {
            provider_issuer: format!("{}/", request().provider_issuer),
            ..request()
        },
        LinkLookup {
            enrollment_id: Uuid::new_v4(),
            ..request()
        },
        LinkLookup {
            connection_id: Uuid::new_v4(),
            ..request()
        },
        LinkLookup {
            organization_id: Uuid::new_v4(),
            ..request()
        },
    ] {
        assert!(writer.confirmed_link(wrong).await.is_err());
    }
}

#[tokio::test]
#[serial]
async fn equal_oidc_subjects_follow_their_immutable_issuer_registrations() {
    use iam_domain::port::repository::UserReadRepository as _;
    use iam_infra::repository::user_read::UserReadRepositoryImpl;

    let fixture = database().await;
    let db = fixture.db();
    let mut config = common::fixture_config(&fixture).unwrap();
    let first = configure_registry(&mut config);
    let second = Registration {
        organization_id: first.organization_id,
        ..registration(52)
    };
    add_slot(&mut config, "science", second);
    let catalogue = WorkConnectionCatalogue::from_config(&config).unwrap();
    let actor = PrincipalRef::new(config.jwt.platform_issuer(), Uuid::new_v4()).unwrap();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let lookup = UserReadRepositoryImpl::new(db.clone());
    let mut linked = Vec::new();
    for target in [first, second] {
        let (slot, provider) = catalogue
            .browser_slot(target.organization_id, target.connection_id)
            .unwrap();
        let auth = admin(&actor, slot.registration);
        let created = writer
            .apply(slot, auth, operation(None), CREATE)
            .await
            .unwrap();
        enable_fixture_connection(&db, &writer, slot, auth, created.audit.version).await;
        // A confirmed link in the first issuer cannot serve the other one.
        assert!(lookup
            .find_by_provider_user_id(provider, WORK_SUBJECT)
            .await
            .unwrap()
            .is_none());
        let user = fixtures::DbFixtures::user()
            .username(format!("oidc-{}", provider.as_str()))
            .commit(db.clone())
            .await
            .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO provider_tokens (user_id, provider, provider_user_id, work_connection_id)
             VALUES ($1, $2, $3, $4)",
            [
                user.id().into(),
                provider.as_str().into(),
                WORK_SUBJECT.into(),
                target.connection_id.into(),
            ],
        ))
        .await
        .unwrap();
        linked.push((provider, user.id()));
    }
    assert_ne!(linked[0].1, linked[1].1);
    for (provider, id) in linked {
        let selected = lookup
            .find_by_provider_user_id(provider, WORK_SUBJECT)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(selected.id, id);
    }
    // Issuer substitution with the original slug, client and slot IDs must
    // not inherit either link after a configuration reload.
    config.work_connections[0].issuer = "https://issuer.example/replacement".into();
    let replaced = WorkConnectionCatalogue::from_config(&config).unwrap();
    let (slot, _) = replaced
        .browser_slot(first.organization_id, first.connection_id)
        .unwrap();
    refused(
        &writer
            .apply(
                slot,
                admin(&actor, slot.registration),
                operation(None),
                CREATE,
            )
            .await,
        Refusal::WrongRegistration,
    );
}

#[tokio::test]
#[serial]
async fn work_identity_is_readable_as_a_link_but_never_as_a_credential() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let actor = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32])]);
    let slot = ApprovedSlot {
        registration: registration(21),
        default_version: 1,
        versions: &versions,
    };
    writer
        .apply(
            slot,
            admin(&actor, slot.registration),
            operation(None),
            CREATE,
        )
        .await
        .unwrap();
    let user = fixtures::DbFixtures::user()
        .username("identity-only")
        .commit(db.clone())
        .await
        .unwrap();
    let provider = "research".parse().unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO provider_tokens (user_id, provider, provider_user_id, work_connection_id)
         VALUES ($1, 'research', $2, $3)",
        [
            user.id().into(),
            WORK_SUBJECT.into(),
            slot.registration.connection_id.into(),
        ],
    ))
    .await
    .unwrap();
    let read = TokenReadRepositoryImpl::new(db.clone());
    let write = TokenWriteRepositoryImpl::new(db.clone());
    assert!(read
        .provider_tokens(user.id(), &provider)
        .await
        .unwrap()
        .is_none());
    assert!(write
        .save_provider_tokens(
            user.id(),
            &provider,
            "another-subject".into(),
            iam_domain::entity::provider::ProviderTokens {
                access_token: "fixture-credential".into(),
                refresh_token: None,
                expires_in: None,
            }
        )
        .await
        .is_err());
    write
        .delete_provider_tokens(user.id(), &provider)
        .await
        .unwrap();
    let link = read
        .provider_link(user.id(), &provider)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.provider_user_id, WORK_SUBJECT);
    assert!(read
        .provider_tokens(user.id(), &provider)
        .await
        .unwrap()
        .is_none());
}

async fn await_enterprise_factor(
    store: &PostgresBrowserSessionStore,
    selection: EnterpriseSelection,
    owner: &EnterpriseFactorOwner,
) -> BrowserGrant {
    let (reference, grant, started) = start_enterprise_attempt(store, selection).await;
    store
        .check_enterprise_callback(&reference, started.flow_hash, &started.provider)
        .await
        .unwrap();
    store
        .record_enterprise_callback(
            started.flow_hash,
            &started.provider,
            BrowserProviderResult::Linked {
                user_id: owner.account,
                auth_epoch: owner.epoch,
                subject: WORK_SUBJECT.into(),
            },
        )
        .await
        .unwrap();
    let mut complete = BrowserGrant {
        reference_hash: grant.reference_hash,
        operation: BrowserOperation::Complete,
        user_id: Some(owner.account),
    };
    assert!(matches!(
        store.finish_github(&complete).await,
        Ok(BrowserPasswordOutcome::PendingFactor)
    ));
    complete.operation = BrowserOperation::Mfa;
    complete
}

async fn factor_and_session_state(db: &DatabaseConnection, account: Uuid) -> (i64, i32, i64) {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT last_used_step, login_attempts,
                (SELECT COUNT(*) FROM iam_browser_states WHERE user_id = $1 AND kind = 'session') AS sessions
             FROM totp_credentials WHERE user_id = $1",
            [account.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    (
        row.try_get("", "last_used_step").unwrap(),
        row.try_get("", "login_attempts").unwrap(),
        row.try_get("", "sessions").unwrap(),
    )
}

async fn hold_factor_debit(
    db: &DatabaseConnection,
    account: Uuid,
) -> (sea_orm::DatabaseTransaction, i32) {
    let tx = db.begin().await.unwrap();
    let pid = tx
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid FROM totp_credentials WHERE user_id = $1 FOR UPDATE",
            [account.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    (tx, pid)
}

#[tokio::test]
#[serial]
async fn revocation_between_factor_debit_and_session_commit_blocks_enterprise_login() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let mut config = common::fixture_config(&fixture).unwrap();
    let target = configure_ldap_registry(&mut config);
    let issuer = config.jwt.platform_issuer();
    let catalogue = Arc::new(WorkConnectionCatalogue::from_config(&config).unwrap());
    let org = target.organization_id;
    let (slot, _) = catalogue.browser_slot(org, target.connection_id).unwrap();
    let actor = PrincipalRef::new(issuer.clone(), Uuid::new_v4()).unwrap();
    let auth = admin(&actor, slot.registration);
    let created = writer
        .apply(slot, auth, operation(None), CREATE)
        .await
        .unwrap();
    enable_fixture_connection(&db, &writer, slot, auth, created.audit.version).await;
    let directory = tempfile::tempdir().unwrap();
    let key = common::create_fixture_totp_key(&directory).unwrap();
    let totp = Arc::new(SeaOrmTotpStore::new(db.clone(), Some(&key)).unwrap());
    let owner = enroll_enterprise_factor(&db, &totp, &issuer, target.connection_id).await;
    let store =
        PostgresBrowserSessionStore::new(db.clone(), issuer, config.jwt.public_base_url, totp)
            .with_work_connections(catalogue);
    let revoke_id = Uuid::new_v4();
    let expires_at = chrono::Utc::now().timestamp() + 300;
    for (reference, digest) in [(revoke_id, [71; 32]), (Uuid::new_v4(), [72; 32])] {
        assert!(writer
            .issue_entry_reference(auth, org, reference, digest, expires_at)
            .await
            .unwrap());
    }
    let select = |entry_digest| EnterpriseSelection {
        connection_id: target.connection_id,
        entry_digest,
    };
    let revoked = await_enterprise_factor(&store, select([71; 32]), &owner).await;
    let control = await_enterprise_factor(&store, select([72; 32]), &owner).await;
    let before = factor_and_session_state(&db, owner.account).await;
    let step = totp_app_oracle::usable_step(Some(owner.enrolled_step))
        .await
        .unwrap();
    let code = totp_app_oracle::code(&owner.seed, step);

    let observer = writer_barrier::independent_writer(&db).await;
    let (held, pid) = hold_factor_debit(&observer, owner.account).await;
    let revoke = async {
        writer_barrier::wait_for_blocked(&observer, pid, 1).await;
        writer
            .revoke_entry_reference(auth, org, revoke_id)
            .await
            .unwrap();
    };
    let release = async {
        // The MFA writer has locked the reference and is waiting to debit
        // the factor. Revocation queues ahead of the final session writer.
        writer_barrier::wait_for_blocked(&observer, pid, 2).await;
        held.commit().await.unwrap();
    };
    let (denied, (), ()) =
        tokio::join!(store.finish_github_factor(&revoked, &code), revoke, release);
    assert!(matches!(denied, Err(BrowserSessionError::FlowUnavailable)));
    assert_eq!(
        factor_and_session_state(&db, owner.account).await,
        (before.0, before.1 + 1, before.2)
    );
    assert!(matches!(
        store.finish_github_factor(&control, &code).await,
        Ok(BrowserPasswordOutcome::Authenticated { user_id, .. }) if user_id == owner.account
    ));
    let after = factor_and_session_state(&db, owner.account).await;
    assert_eq!(after.0, i64::try_from(step).unwrap());
    assert_eq!(after.2, before.2 + 1);
}

#[tokio::test]
#[serial]
async fn failed_append_rolls_back_reservation_and_never_rebinds_material() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let registration = registration(50);
    let auth = admin(&principal, registration);
    let versions = BTreeMap::from([(1, [1; 32]), (u64::MAX, [3; 32])]);
    let slot = ApprovedSlot {
        registration,
        default_version: 1,
        versions: &versions,
    };
    let create = operation(None);
    // The operator version passes domain admission but exceeds PostgreSQL
    // BIGINT when pinning material, after the reservation insert.
    let oversized = ApprovedSlot {
        default_version: u64::MAX,
        ..slot
    };
    refused(
        &writer.apply(oversized, auth, create, CREATE).await,
        Refusal::Exhausted,
    );
    assert!(writer
        .receipt(registration, auth, create.id)
        .await
        .unwrap()
        .is_none());
    writer.apply(slot, auth, create, CREATE).await.unwrap();
    let replacement = BTreeMap::from([(1, [9; 32])]);
    let drifted = ApprovedSlot {
        versions: &replacement,
        ..slot
    };
    let draft = Mutation::Draft {
        label: "New label",
        configuration_version: 1,
    };
    let op = operation(Some(1));
    refused(
        &writer.apply(drifted, auth, op, draft).await,
        Refusal::InvalidConfiguration,
    );
    assert!(writer
        .receipt(registration, auth, op.id)
        .await
        .unwrap()
        .is_none());
    let accepted = writer.apply(slot, auth, op, draft).await.unwrap();
    assert_eq!(accepted.audit.version, 2);
    let tamper = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE iam_work_connection_history SET activated=true WHERE operation_id=$1",
            [op.id.into()],
        ))
        .await;
    assert!(tamper.is_err());
    assert_eq!(history(&db, registration.connection_id).await.len(), 2);
}

#[tokio::test]
#[serial]
async fn inconsistent_latest_snapshot_fails_closed_without_a_new_version() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32]), (2, [2; 32])]);
    let slot = ApprovedSlot {
        registration: registration(70),
        default_version: 1,
        versions: &versions,
    };
    let auth = admin(&principal, slot.registration);
    writer
        .apply(slot, auth, operation(None), CREATE)
        .await
        .unwrap();
    // Append a malformed fixture row without disabling journal immutability.
    let id = slot.registration.connection_id;
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO iam_work_connection_history
         (connection_id, version, revision, operation_id, activated, policy, receipt, checksum)
         SELECT connection_id, 2, revision, $2, false, policy, receipt, $3
         FROM iam_work_connection_history WHERE connection_id=$1 AND version=1",
        [id.into(), Uuid::new_v4().into(), vec![0_u8; 32].into()],
    ))
    .await
    .unwrap();
    let result = writer.apply(slot, auth, operation(Some(2)), DRAFT).await;
    assert_eq!(result.err(), Some(WriteError::Unavailable));
    let approved = BTreeMap::from([(id, slot.registration)]);
    let list = writer.list(auth, &approved).await;
    assert_eq!(list.err(), Some(WriteError::Unavailable));
    let detail = writer.get(auth, slot.registration).await;
    assert_eq!(detail.err(), Some(WriteError::Unavailable));
    assert_eq!(history(&db, id).await.len(), 2);
}

#[tokio::test]
#[serial]
async fn finish_needs_stored_evidence_and_rollback_uses_only_the_activated_revision() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32]), (2, [2; 32])]);
    let slot = ApprovedSlot {
        registration: registration(40),
        default_version: 1,
        versions: &versions,
    };
    let auth = admin(&principal, slot.registration);
    let apply = |version, action| writer.apply(slot, auth, operation(Some(version)), action);
    writer
        .apply(slot, auth, operation(None), CREATE)
        .await
        .unwrap();
    let start = operation(Some(1));
    let test = Mutation::Test { revision: 1 };
    let started = writer.apply(slot, auth, start, test).await.unwrap();
    let Fact::TestStarted { test_id, .. } = started.audit.fact else {
        panic!("missing Test ID")
    };
    assert_eq!(
        writer.apply(slot, auth, start, test).await.unwrap().audit,
        started.audit
    );
    let finish = Mutation::Finish { test_id };
    refused(&apply(2, finish).await, Refusal::InvalidTest);
    stage_result(&db, test_id, true).await;
    let other = PrincipalRef::new("https://other.example", principal.subject).unwrap();
    refused(
        &writer
            .apply(
                slot,
                admin(&other, slot.registration),
                operation(Some(2)),
                finish,
            )
            .await,
        Refusal::InvalidTest,
    );
    let finish_op = operation(Some(2));
    let verified = writer.apply(slot, auth, finish_op, finish).await.unwrap();
    assert_eq!(verified.audit.fact, Fact::TestFinished(TestOutcome::Passed));
    refused(&apply(3, finish).await, Refusal::InvalidTest);
    let enabled = apply(3, Mutation::Enable { revision: 1 }).await.unwrap();
    assert_eq!(enabled.audit.generation, 1);
    let replay = writer.apply(slot, auth, finish_op, finish).await.unwrap();
    assert_eq!(replay.audit, verified.audit);
    assert_eq!(history(&db, slot.registration.connection_id).await.len(), 4);
    apply(4, DRAFT).await.unwrap();
    let second = apply(5, Mutation::Test { revision: 2 }).await.unwrap();
    let Fact::TestStarted { test_id, .. } = second.audit.fact else {
        panic!("missing replacement Test ID")
    };
    refused(
        &apply(6, Mutation::Finish { test_id }).await,
        Refusal::InvalidTest,
    );
    assert_eq!(history(&db, slot.registration.connection_id).await.len(), 6);
    stage_result(&db, test_id, false).await;
    let failed = apply(6, Mutation::Finish { test_id }).await.unwrap();
    assert_eq!(failed.audit.fact, Fact::TestFinished(TestOutcome::Failed));
    assert_eq!(failed.audit.previous_active_revision, Some(1));
    let detail = writer.get(auth, slot.registration).await.unwrap().unwrap();
    assert_eq!(detail.connection.active_revision, Some(1));
    assert_eq!(detail.connection.revision, 2);
    assert_eq!(detail.connection.state, ConnectionState::Enabled);
    assert_eq!(detail.connection.test_status, TestStatus::Failed);
    refused(
        &apply(7, Mutation::Enable { revision: 2 }).await,
        Refusal::NotVerified,
    );
    apply(7, DRAFT).await.unwrap();
    refused(
        &apply(8, Mutation::Rollback { revision: 2 }).await,
        Refusal::WrongRevision,
    );
    let rollback = apply(8, Mutation::Rollback { revision: 1 }).await.unwrap();
    assert_eq!(rollback.audit.revision, 4);
    assert_eq!(rollback.audit.generation, 1);
    refused(
        &apply(9, Mutation::Enable { revision: 4 }).await,
        Refusal::NotVerified,
    );
    let suspended = apply(9, Mutation::Suspend).await.unwrap();
    assert_eq!(suspended.audit.generation, 2);
    assert_eq!(
        history(&db, slot.registration.connection_id).await.len(),
        10
    );
}
