//! Real TLS for both private directions. The directory decision and provider
//! are scripted here; writer and browser assertions live in `organization_api_tests`.
use super::{
    app_state, dual_bind_config, ephemeral_port, generate_pki, install_crypto, reserve_dual_bind,
    wait_dual_bind_ready, wait_until_ready, write_pem, TestPki,
};
use async_trait::async_trait;
use axum::{
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use hive_application::command::{
    custody::{ProjectCommand, ProjectResult},
    directory::{ProjectAccess, ProjectReadQuery, ResolveDirectoryAccess, ResolveProjectReads},
};
use hive_configuration::{
    directory_enrollment::{DirectoryEnrollmentHttpConfig, ProjectPeer, WorkDirectoryHttpConfig},
    AppConfig,
};
use hive_domain::port::{
    directory::{Action, DirectoryClient, Request, Scope, Verdict},
    repository::directory_enrollment::EnrollmentError,
};
use hive_infra::work_directory::HttpDirectory;
use readiness::ReadinessProbe;
use rustycog::{
    command::{
        CommandError, CommandErrorMapper, CommandHandler, CommandRegistryBuilder,
        GenericCommandService,
    },
    http::{serve_router, PeerClientCertificate},
    permission::{Permission, PrincipalRef},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

const CONTROL: &str = "/work-connect/internal/directory/v1/control";
const PROJECT: &str = "/hive/internal/directory/v1/project-access";
const HEADER: &str = "x-hive-directory-decision";

fn credential() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn client_config(pki: &TestPki, origin: &str, token: &str, files: &std::path::Path) -> AppConfig {
    let mut config = AppConfig::default();
    config.directory_enrollment.http = Some(DirectoryEnrollmentHttpConfig {
        origin: origin.into(),
        identity_file: pki.client_cert_path.clone(),
        iam_ca_file: pki.client_ca_path.clone(),
        token_file: Some(write_pem(&files.join("close"), &credential())),
        link_token_file: Some(write_pem(&files.join("link"), &credential())),
        timeout_seconds: 3,
    });
    let identity = files.join("directory.pem");
    std::fs::write(&identity, &pki.client_identity_pem).unwrap();
    config.directory_enrollment.work_connect = Some(WorkDirectoryHttpConfig {
        origin: origin.into(),
        identity_file: identity.to_string_lossy().into_owned(),
        ca_file: pki.client_ca_path.clone(),
        token_file: write_pem(&files.join("control"), token),
    });
    config
}

fn response(input: &Value) -> Response {
    let action = &input["action"]["action"];
    if action == "pull" {
        return StatusCode::CONFLICT.into_response();
    }
    if action == "inspect" {
        return StatusCode::FORBIDDEN.into_response();
    }
    if action == "retire" {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    Json(json!({
        "binding":{"scope":{"organization":input["organization"],"population":input["population"],
            "source":input["profile"]},"kind":"Ldap","fingerprint":vec![8;32],
            "epoch":1,"config":1,"enabled":true},
        "cursor":17,"revision":11,"state":"complete","groups":[]
    }))
    .into_response()
}

#[tokio::test]
async fn control_requires_distinct_credentials_and_interprets_only_closed_replies() {
    install_crypto();
    let pki = generate_pki();
    let (mut server, reservations) = reserve_dual_bind(&pki);
    let origin = format!("https://127.0.0.1:{}", server.tls_port);
    let files = tempfile::tempdir().unwrap();
    let token = credential();
    let config = client_config(&pki, &origin, &token, files.path());
    let client = HttpDirectory::from_config(&config).unwrap();
    let mut invalid = config.clone();
    invalid
        .directory_enrollment
        .work_connect
        .as_mut()
        .unwrap()
        .origin = format!("{origin}/path");
    assert!(HttpDirectory::from_config(&invalid).is_err());
    let mut reused = config.clone();
    reused
        .directory_enrollment
        .http
        .as_mut()
        .unwrap()
        .token_file = Some(config.directory_enrollment.work_connect.unwrap().token_file);
    assert!(HttpDirectory::from_config(&reused).is_err());
    let router = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route(
            CONTROL,
            post(
                move |Extension(_): Extension<PeerClientCertificate>,
                      headers: HeaderMap,
                      Json(input): Json<Value>| async move {
                    if headers
                        .get("x-work-directory-control")
                        .is_none_or(|value| value != token.as_str())
                        || headers.contains_key("authorization")
                        || headers.contains_key("cookie")
                    {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    response(&input)
                },
            ),
        );
    server.tls_require_client_cert = true;
    let (http_port, tls_port) = (server.port, server.tls_port);
    drop(reservations);
    let handle = tokio::spawn(serve_router(router, server));
    wait_dual_bind_ready(&handle, &pki, http_port, tls_port).await;
    let scope = Scope {
        organization: Uuid::new_v4(),
        population: Uuid::new_v4(),
        source: Uuid::new_v4(),
    };
    let reply = client
        .execute(&Request::new(scope, Action::Report))
        .await
        .unwrap();
    assert!(reply.binding.scope == scope && reply.cursor == 17 && reply.revision == 11);
    for (action, expected) in [
        (Action::Pull, EnrollmentError::Conflict),
        (Action::Inspect, EnrollmentError::Denied),
        (
            Action::Retire {
                permit: Uuid::new_v4(),
            },
            EnrollmentError::Unavailable,
        ),
    ] {
        let denied = client.execute(&Request::new(scope, action)).await;
        assert!(matches!(denied,Err(reason) if reason==expected));
    }
    handle.abort();
    let _ = handle.await;
}

struct Decisions;

#[async_trait]
impl hive_application::organization_admission::OrganizationBudget for Decisions {
    async fn charge(
        &self,
        _: Uuid,
        _: hive_application::organization_admission::Operation,
    ) -> Result<(), hive_application::organization_admission::Refusal> {
        panic!("private workload requests must not spend an organization budget")
    }
}

#[async_trait]
impl CommandHandler<ResolveDirectoryAccess> for Decisions {
    async fn handle(&self, _: ResolveDirectoryAccess) -> Result<Verdict, CommandError> {
        Ok(Verdict::Independent)
    }
}

#[async_trait]
impl CommandHandler<ProjectCommand> for Decisions {
    async fn handle(&self, _: ProjectCommand) -> Result<ProjectResult, CommandError> {
        Ok(ProjectResult::Prepared {
            record: Uuid::from_u128(17),
        })
    }
}

#[async_trait]
impl CommandHandler<ResolveProjectReads> for Decisions {
    async fn handle(
        &self,
        _: ResolveProjectReads,
    ) -> Result<hive_domain::port::directory::ProjectReads, CommandError> {
        Ok(Some([Uuid::from_u128(42)].into()))
    }
}

async fn scoped_reads(client: &reqwest::Client, origin: &str, token: &str, actor: &Value) {
    let path = format!("{origin}/hive/internal/directory/v1/project-reads");
    let request = json!({"organization":Uuid::new_v4(), "actor":actor});
    let denied = client.post(&path).json(&request).send().await.unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let granted = client
        .post(&path)
        .header(HEADER, token)
        .json(&request)
        .send()
        .await
        .unwrap();
    assert_eq!(granted.status(), StatusCode::OK);
    assert_eq!(granted.headers()["cache-control"], "no-store");
    assert_eq!(
        granted.json::<Value>().await.unwrap(),
        json!([Uuid::from_u128(42)])
    );
}

impl CommandErrorMapper for Decisions {
    fn map_error(&self, _: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        CommandError::infrastructure("test", "unavailable")
    }
}

fn project_client(pki: &TestPki, identified: bool) -> reqwest::Client {
    let ca = std::fs::read(&pki.client_ca_path).unwrap();
    let mut builder = reqwest::Client::builder()
        .use_rustls_tls()
        .https_only(true)
        .no_proxy()
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_pem(&ca).unwrap())
        .timeout(Duration::from_secs(3));
    if identified {
        builder = builder.identity(reqwest::Identity::from_pem(&pki.client_identity_pem).unwrap());
    }
    builder.build().unwrap()
}

#[tokio::test]
async fn manifesto_decision_route_requires_the_verified_leaf_and_separate_operation_credential() {
    install_crypto();
    let pki = generate_pki();
    let port = ephemeral_port();
    let origin = format!("https://127.0.0.1:{port}");
    let token = credential();
    let peer = ProjectPeer {
        client_leaf_sha256: Sha256::digest(&pki.client_der).into(),
        token_sha256: Sha256::digest(token.as_bytes()).into(),
        custody_token_sha256: None,
    };
    let mut state = app_state();
    let registry = CommandRegistryBuilder::new()
        .register::<ResolveProjectReads, _>(
            "resolve_directory_project_reads".into(),
            Arc::new(Decisions),
            Arc::new(Decisions),
        )
        .register::<ResolveDirectoryAccess, _>(
            "resolve_directory_access".into(),
            Arc::new(Decisions),
            Arc::new(Decisions),
        )
        .build();
    state.command_service = Arc::new(GenericCommandService::new(Arc::new(registry)));
    let decisions = ProjectAccess::new(state.command_service.clone());
    let actor = PrincipalRef::new("https://platform.example/iam", Uuid::new_v4()).unwrap();
    assert!(matches!(
        decisions
            .reads(ProjectReadQuery {
                organization: Uuid::nil(),
                actor
            })
            .await,
        Err(CommandError::Validation { .. })
    ));
    let probe = Arc::new(ReadinessProbe::new("hive"));
    let server = dual_bind_config(&pki, 0, port, pki.client_ca_path.clone());
    let client = project_client(&pki, true);
    let handle = tokio::spawn(hive_http::serve_with_directory(
        state,
        server,
        probe,
        peer,
        Arc::new(Decisions),
    ));
    wait_until_ready(&handle, &client, &format!("{origin}/hive/ready")).await;
    let path = format!("{origin}{PROJECT}");
    let body = json!({"actor":PrincipalRef::new("https://platform.example/iam",Uuid::new_v4()).unwrap(),
        "organization":Uuid::new_v4(),"project":Uuid::new_v4(),"action":Permission::Read});
    let admitted = || client.post(&path).header(HEADER, &token);
    for invalid in [
        project_client(&pki, false)
            .post(&path)
            .header(HEADER, &token),
        client.post(&path),
        client.post(&path).header(HEADER, credential()),
        admitted().header(HEADER, &token),
        admitted().header("cookie", "unrelated=browser"),
        admitted().header("authorization", "unrelated"),
        admitted().header("origin", "https://example.invalid"),
    ] {
        assert_eq!(
            invalid.json(&body).send().await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        admitted()
            .query(&[("override", "1")])
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        admitted().json(&json!({})).send().await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    let granted = admitted().json(&body).send().await.unwrap();
    assert_eq!(granted.status(), StatusCode::OK);
    assert_eq!(granted.headers()["cache-control"], "no-store");
    assert_eq!(granted.json::<Value>().await.unwrap(), "independent");
    scoped_reads(&client, &origin, &token, &body["actor"]).await;
    handle.abort();
    let _ = handle.await;
}

#[tokio::test]
async fn project_content_has_an_independent_workload_credential_and_a_private_receipt() {
    install_crypto();
    let pki = generate_pki();
    let port = ephemeral_port();
    let origin = format!("https://127.0.0.1:{port}");
    let decision = credential();
    let content = credential();
    let peer = ProjectPeer {
        client_leaf_sha256: Sha256::digest(&pki.client_der).into(),
        token_sha256: Sha256::digest(decision.as_bytes()).into(),
        custody_token_sha256: Some(Sha256::digest(content.as_bytes()).into()),
    };
    let mut state = app_state();
    let registry = CommandRegistryBuilder::new()
        .register::<ProjectCommand, _>(
            "protect_project".into(),
            Arc::new(Decisions),
            Arc::new(Decisions),
        )
        .build();
    state.command_service = Arc::new(GenericCommandService::new(Arc::new(registry)));
    let probe = Arc::new(ReadinessProbe::new("hive"));
    let server = dual_bind_config(&pki, 0, port, pki.client_ca_path.clone());
    let client = project_client(&pki, true);
    let handle = tokio::spawn(hive_http::serve_with_directory(
        state,
        server,
        probe,
        peer,
        Arc::new(Decisions),
    ));
    wait_until_ready(&handle, &client, &format!("{origin}/hive/ready")).await;
    let path = format!("{origin}/hive/internal/directory/v1/project-content");
    let action = "x-hive-project-custody";
    let valid = || client.post(&path).header(action, &content);
    let body = json!({
        "actor": PrincipalRef::new("https://platform.example/iam", Uuid::new_v4()).unwrap(),
        "organization": Uuid::new_v4(), "project": Uuid::new_v4(), "revision": 0,
        "operation": {"action":"prepare", "record":Uuid::from_u128(17),"payload":"synthetic-private-content"}
    });
    for refused in [
        project_client(&pki, false)
            .post(&path)
            .header(action, &content),
        client.post(&path).header(action, &decision),
        client.post(&path).header(HEADER, &decision),
        client
            .post(format!("{origin}{PROJECT}"))
            .header(action, &content),
        valid().header(HEADER, &decision),
        valid().header(action, &content),
        valid().header("cookie", "unrelated=browser"),
        valid().header("authorization", "unrelated"),
        valid().header("origin", "https://example.invalid"),
    ] {
        assert_eq!(
            refused.json(&body).send().await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }
    for invalid in [
        valid().query(&[("extra", "true")]).json(&body),
        valid().body(body.to_string()),
        valid().json(&json!({"action":"prepare"})),
        valid().json(&"x".repeat(16384)),
    ] {
        assert_eq!(
            invalid.send().await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
    let response = valid().json(&body).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"result":"prepared","record":Uuid::from_u128(17)})
    );
    handle.abort();
    let _ = handle.await;
}
