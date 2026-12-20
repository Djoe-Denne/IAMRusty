mod provisioning;

use super::{
    digest, Arc, Authenticator, Authorization, BeginFailure, BeginOutcome, Bridge, Connection,
    Evidence, Failure, Signer, Transaction, TransactionRepository,
};
use crate::command::{
    BeginAuthorizationCommand, CommandRegistryFactory, CompleteAuthenticationCommand,
    RedeemAuthorizationCodeCommand, WorkConnectMetrics,
};
use async_trait::async_trait;
use rustycog::{
    command::{CommandContext, CommandError, GenericCommandService},
    config::CommandConfig,
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
};
use uuid::Uuid;
use work_connect_domain::port::Redirect as Upstream;

const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CALLBACK: &str = "https://app.example.org/callback";

#[derive(Default)]
struct Pending(Mutex<HashMap<String, Transaction>>);

#[async_trait]
impl TransactionRepository for Pending {
    async fn insert(&self, key: &str, value: Transaction) -> Result<(), Failure> {
        let previous = self
            .0
            .lock()
            .map_err(|_| Failure::Unavailable)?
            .insert(key.into(), value);
        assert!(previous.is_none());
        Ok(())
    }

    async fn take(&self, key: &str) -> Result<Transaction, Failure> {
        self.0
            .lock()
            .map_err(|_| Failure::Unavailable)?
            .remove(key)
            .ok_or(Failure::Denied)
    }
}

struct TestPeer;

#[async_trait]
impl Authenticator for TestPeer {
    async fn start(&self, _: &str) -> Result<Option<Upstream>, Failure> {
        Ok(None)
    }
    async fn authenticate(&self, _: Option<String>, evidence: Evidence) -> Result<String, Failure> {
        match evidence {
            Evidence::Directory(user, password) if user == "pat" && password == "valid" => {
                Ok("another-id".into())
            }
            Evidence::Directory(_, password) if password == "valid" => Ok("fixed-id".into()),
            _ => Err(Failure::Denied),
        }
    }
}

#[async_trait]
impl Signer for TestPeer {
    fn jwks(&self) -> &'static str {
        "{}"
    }
    async fn sign(
        &self,
        _: &Connection,
        subject: String,
        nonce: String,
        _: String,
    ) -> Result<String, Failure> {
        assert_eq!(nonce, digest("nonce"));
        Ok(subject)
    }
}

fn bridge(store: Arc<Pending>, org: u128) -> Bridge {
    Bridge::new(
        Connection {
            organization: Uuid::from_u128(org),
            issuer: "https://work.example.org/test".into(),
            client_id: "client".into(),
            redirect_uri: CALLBACK.into(),
            test_redirect_uri: None,
            signup_redirect_uri: None,
        },
        "synthetic",
        Arc::new(TestPeer),
        store,
        Arc::new(TestPeer),
    )
}

fn request() -> Authorization {
    Authorization {
        client_id: "client".into(),
        redirect_uri: CALLBACK.into(),
        response_type: "code".into(),
        scope: "openid".into(),
        nonce: digest("nonce"),
        state: "opaque=1&extra".into(),
        code_challenge: digest(VERIFIER),
        code_challenge_method: "S256".into(),
    }
}

fn proof(user: &str) -> Evidence {
    Evidence::Directory(user.into(), "valid".into())
}

#[tokio::test]
async fn login_test_and_signup_codes_are_bound_to_the_selected_callback() {
    let mut bridge = bridge(Arc::default(), 1);
    let test = "https://app.example.org/test-callback";
    let signup = "https://app.example.org/signup-callback";
    bridge.client.test_redirect_uri = Some(test.to_owned());
    let invalid_signup = || Authorization {
        redirect_uri: signup.to_owned(),
        code_challenge_method: "plain".into(),
        ..request()
    };
    assert!(matches!(
        bridge.begin(invalid_signup()).await,
        Err(BeginFailure::Denied)
    ));
    bridge.client.signup_redirect_uri = Some(signup.to_owned());
    let error = format!("{signup}?state=opaque%3D1%26extra&error=invalid_request");
    assert!(matches!(
        bridge.begin(invalid_signup()).await,
        Err(BeginFailure::Redirect(url)) if url.as_str() == error
    ));
    let callbacks = [CALLBACK, test, signup];
    for selected in callbacks {
        let start = || Authorization {
            redirect_uri: selected.to_owned(),
            ..request()
        };
        let Ok(pending) = bridge.begin(start()).await else {
            panic!("registered callback was rejected");
        };
        let returned = bridge
            .finish(&pending.handle, Some(proof("alex")))
            .await
            .unwrap();
        assert_eq!(returned.as_str().split('?').next(), Some(selected));
        let code = returned.query_pairs().find(|(k, _)| k == "code").unwrap().1;
        for other in callbacks.into_iter().filter(|uri| *uri != selected) {
            assert!(matches!(
                bridge
                    .redeem("client", "synthetic", other, &code, VERIFIER)
                    .await,
                Err(Failure::Denied),
            ));
        }
        assert!(bridge
            .redeem("client", "synthetic", selected, &code, VERIFIER)
            .await
            .is_ok());
        let Ok(cancel) = bridge.begin(start()).await else {
            panic!("registered callback was rejected");
        };
        let denied = bridge.finish(&cancel.handle, None).await.unwrap();
        assert_eq!(denied.as_str().split('?').next(), Some(selected));
        assert!(denied
            .query_pairs()
            .any(|(k, v)| k == "error" && v == "access_denied"));
    }
}

fn service(
    connections: BTreeMap<String, Bridge>,
) -> (GenericCommandService, Arc<WorkConnectMetrics>) {
    registry(connections, Arc::new(provisioning::Writer::default()))
}

fn registry(
    connections: BTreeMap<String, Bridge>,
    writer: Arc<dyn work_connect_domain::port::repository::ProvisioningRepository>,
) -> (GenericCommandService, Arc<WorkConnectMetrics>) {
    let mut config = CommandConfig::default();
    config.retry.max_attempts = 3;
    let (registry, metrics) = CommandRegistryFactory::create_work_connect_registry(
        connections,
        Some(writer),
        None,
        &config,
    );
    (GenericCommandService::new(Arc::new(registry)), metrics)
}

#[derive(Default)]
struct FailingProvider(AtomicUsize);

#[async_trait]
impl Authenticator for FailingProvider {
    async fn start(&self, _: &str) -> Result<Option<Upstream>, Failure> {
        Ok(None)
    }

    async fn authenticate(&self, _: Option<String>, _: Evidence) -> Result<String, Failure> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(Failure::Unavailable)
    }
}

#[tokio::test]
async fn unavailable_provider_is_not_replayed_or_reclassified_as_denial() -> Result<(), CommandError>
{
    let mut connection = bridge(Arc::default(), 1);
    let peer = Arc::new(FailingProvider::default());
    connection.upstream = peer.clone();
    let (registry, _metrics) = service(BTreeMap::from([("east".to_owned(), connection)]));
    let start = BeginAuthorizationCommand::new("east".into(), request());
    let BeginOutcome::Started(pending) =
        registry.execute_once(start, CommandContext::new()).await?
    else {
        panic!("valid begin must start a transaction");
    };
    let complete = || {
        CompleteAuthenticationCommand::new(
            "east".into(),
            pending.handle.clone(),
            Some(proof("synthetic-login")),
        )
    };
    assert!(matches!(
        registry
            .execute_once(complete(), CommandContext::new())
            .await,
        Err(CommandError::Infrastructure { .. })
    ));
    assert!(matches!(
        registry
            .execute_once(complete(), CommandContext::new())
            .await,
        Err(CommandError::Validation { .. })
    ));
    assert_eq!(peer.0.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn registered_connection_cannot_consume_another_connections_code() -> Result<(), CommandError>
{
    let shared = Arc::new(Pending::default());
    let (registry, _metrics) = service(BTreeMap::from([
        ("east".into(), bridge(shared.clone(), 1)),
        ("west".into(), bridge(shared, 2)),
    ]));
    let start = BeginAuthorizationCommand::new("east".into(), request());
    let BeginOutcome::Started(transaction) =
        registry.execute_once(start, CommandContext::new()).await?
    else {
        panic!("valid begin must start a transaction");
    };
    let finish =
        CompleteAuthenticationCommand::new("east".into(), transaction.handle, Some(proof("alex")));
    let callback = registry.execute_once(finish, CommandContext::new()).await?;
    let code = callback
        .query_pairs()
        .find(|(k, _)| k == "code")
        .ok_or_else(|| CommandError::validation("missing_code", "Missing code"))?
        .1
        .into_owned();
    let redeem = |slug: &str| {
        RedeemAuthorizationCodeCommand::new(
            slug.into(),
            "client".into(),
            "synthetic".into(),
            CALLBACK.into(),
            code.clone(),
            VERIFIER.into(),
        )
    };
    for slug in ["west", "unknown"] {
        assert!(matches!(
            registry
                .execute_once(redeem(slug), CommandContext::new())
                .await,
            Err(CommandError::Validation { .. })
        ));
    }
    let issued = registry
        .execute_once(redeem("east"), CommandContext::new())
        .await?;
    assert_eq!(
        issued.id_token,
        bridge(Arc::default(), 1).client.subject("fixed-id")
    );
    Ok(())
}

#[test]
fn command_diagnostics_exclude_proofs_credentials_and_client_secrets() {
    let handle = digest("browser-binding");
    let start = BeginAuthorizationCommand::new("east".into(), request());
    let finish = CompleteAuthenticationCommand::new(
        "east".into(),
        handle.clone(),
        Some(Evidence::Directory(
            "private-user".into(),
            "private-password".into(),
        )),
    );
    let exchange = RedeemAuthorizationCodeCommand::new(
        "east".into(),
        "client".into(),
        "private-secret".into(),
        CALLBACK.into(),
        digest("code"),
        VERIFIER.into(),
    );
    let rendered = format!("{start:?} {finish:?} {exchange:?}");
    for sensitive in [
        CALLBACK,
        VERIFIER,
        "private-",
        &handle,
        &digest("code"),
        "opaque=",
        &digest("nonce"),
    ] {
        assert!(!rendered.contains(sensitive));
    }
}

fn erased_begin_failure(error: &BeginFailure) -> Failure {
    match error {
        BeginFailure::Unavailable => Failure::Unavailable,
        BeginFailure::Denied | BeginFailure::Redirect(_) => Failure::Denied,
    }
}

async fn code(client: &Bridge, user: &str) -> Result<String, Failure> {
    let start = client
        .begin(request())
        .await
        .map_err(|error| erased_begin_failure(&error))?;
    let url = client.finish(&start.handle, Some(proof(user))).await?;
    assert!(client
        .finish(&start.handle, Some(proof(user)))
        .await
        .is_err());
    let fields = url.query_pairs().collect::<HashMap<_, _>>();
    assert_eq!(fields["state"], "opaque=1&extra");
    assert_eq!(fields.len(), 2);
    Ok(fields["code"].to_string())
}

#[tokio::test]
async fn only_the_bound_client_can_obtain_one_result_even_with_shared_storage(
) -> Result<(), Failure> {
    let store = Arc::new(Pending::default());
    let a = bridge(store.clone(), 1);
    let b = bridge(store, 2);
    let login = code(&a, "alex").await?;
    assert!(b
        .redeem("client", "synthetic", CALLBACK, &login, VERIFIER)
        .await
        .is_err());
    assert!(a
        .redeem("client", "wrong", CALLBACK, &login, VERIFIER)
        .await
        .is_err());
    let redeem = || a.redeem("client", "synthetic", CALLBACK, &login, VERIFIER);
    let (left, right) = tokio::join!(redeem(), redeem());
    assert_ne!(left.is_ok(), right.is_ok());
    let first = left.or(right)?;
    let renamed = code(&a, "sam").await?;
    let second = a
        .redeem("client", "synthetic", CALLBACK, &renamed, VERIFIER)
        .await?;
    assert_eq!(first.id_token, second.id_token);
    assert_ne!(first.access_token, second.access_token);
    let distinct = code(&a, "pat").await?;
    let other = a
        .redeem("client", "synthetic", CALLBACK, &distinct, VERIFIER)
        .await?;
    assert_ne!(first.id_token, other.id_token);
    Ok(())
}

#[tokio::test]
async fn mismatched_proof_and_reused_verifier_never_issue_tokens() -> Result<(), Failure> {
    let a = bridge(Arc::default(), 1);
    let start = a
        .begin(request())
        .await
        .map_err(|error| erased_begin_failure(&error))?;
    assert!(a
        .finish(
            &start.handle,
            Some(Evidence::Assertion {
                response: String::new(),
                relay_state: digest(&start.handle),
            })
        )
        .await
        .is_err());
    let login = code(&a, "alex").await?;
    for verifier in ["wrong", VERIFIER] {
        assert!(a
            .redeem("client", "synthetic", CALLBACK, &login, verifier)
            .await
            .is_err());
    }
    Ok(())
}

#[tokio::test]
async fn refusal_and_cancel_return_only_state_and_error() -> Result<(), Failure> {
    let a = bridge(Arc::default(), 1);
    for proof in [
        None,
        Some(Evidence::Directory("alex".into(), "refused".into())),
    ] {
        let start = a
            .begin(request())
            .await
            .map_err(|error| erased_begin_failure(&error))?;
        let response = a.finish(&start.handle, proof).await?;
        assert_eq!(
            response.as_str(),
            "https://app.example.org/callback?state=opaque%3D1%26extra&error=access_denied"
        );
    }
    Ok(())
}

#[tokio::test]
async fn invalid_authorize_values_redirect_only_to_the_registered_callback() {
    let a = bridge(Arc::default(), 1);
    let cases = [
        (
            Authorization {
                response_type: "token".into(),
                ..request()
            },
            "unsupported_response_type",
        ),
        (
            Authorization {
                scope: "openid profile".into(),
                ..request()
            },
            "invalid_scope",
        ),
        (
            Authorization {
                code_challenge_method: "plain".into(),
                ..request()
            },
            "invalid_request",
        ),
        (
            Authorization {
                code_challenge: "short".into(),
                ..request()
            },
            "invalid_request",
        ),
        (
            Authorization {
                nonce: "short".into(),
                ..request()
            },
            "invalid_request",
        ),
    ];
    for (invalid, expected) in cases {
        match a.begin(invalid).await {
            Err(BeginFailure::Redirect(url)) => {
                let fields: HashMap<_, _> = url.query_pairs().collect();
                assert_eq!(fields.len(), 2, "{url}");
                assert_eq!(fields["error"], expected, "{url}");
                assert_eq!(fields["state"], "opaque=1&extra", "{url}");
                assert!(url.as_str().starts_with(&format!("{CALLBACK}?")), "{url}");
            }
            _other => panic!("expected redirect for {expected}"),
        }
    }
    let mut invalid_state = request();
    invalid_state.state = String::new();
    match a.begin(invalid_state).await {
        Err(BeginFailure::Redirect(url)) => {
            let fields: HashMap<_, _> = url.query_pairs().collect();
            assert_eq!(fields.len(), 2, "{url}");
            assert_eq!(fields["state"], "", "{url}");
            assert_eq!(fields["error"], "invalid_request", "{url}");
        }
        _other => panic!("expected redirect with exact empty state"),
    }
    for invalid in [
        Authorization {
            redirect_uri: "https://evil.example/callback".into(),
            ..request()
        },
        Authorization {
            client_id: "other-client".into(),
            ..request()
        },
    ] {
        assert!(
            matches!(a.begin(invalid).await, Err(BeginFailure::Denied)),
            "unvalidated client or callback must never redirect"
        );
    }
}

#[tokio::test]
async fn command_metrics_aggregate_real_registry_outcomes() -> Result<(), CommandError> {
    let (registry, metrics) = service(BTreeMap::from([(
        "east".to_owned(),
        bridge(Arc::default(), 1),
    )]));
    let start = BeginAuthorizationCommand::new("east".into(), request());
    let BeginOutcome::Started(_) = registry.execute_once(start, CommandContext::new()).await?
    else {
        panic!("valid begin must start a transaction");
    };
    let wrong_secret = RedeemAuthorizationCodeCommand::new(
        "east".into(),
        "client".into(),
        "wrong-secret-sentinel".into(),
        CALLBACK.into(),
        digest("code"),
        VERIFIER.into(),
    );
    assert!(matches!(
        registry
            .execute_once(wrong_secret, CommandContext::new())
            .await,
        Err(CommandError::Validation { .. })
    ));
    let rendered = metrics.render();
    assert!(rendered.contains(
        "work_connect_commands_total{command_type=\"begin_authorization\",outcome=\"success\"} 1\n"
    ));
    assert!(rendered.contains(
        "work_connect_commands_total{command_type=\"redeem_authorization_code\",outcome=\"failure\"} 1\n"
    ));
    assert!(rendered.contains(
        "work_connect_command_duration_milliseconds_count{command_type=\"redeem_authorization_code\"} 1\n"
    ));
    assert!(!rendered.contains("wrong-secret-sentinel"));
    assert!(!rendered.contains("\"east\""));
    Ok(())
}

#[tokio::test]
async fn authorize_rejections_redirect_through_the_command_service() -> Result<(), CommandError> {
    let (registry, _metrics) = service(BTreeMap::from([(
        "east".to_owned(),
        bridge(Arc::default(), 1),
    )]));
    let execute = |request: Authorization| {
        let registry = &registry;
        async move {
            registry
                .execute_once(
                    BeginAuthorizationCommand::new("east".into(), request),
                    CommandContext::new(),
                )
                .await
        }
    };
    let token_request = Authorization {
        response_type: "token".into(),
        ..request()
    };
    assert!(matches!(
        execute(token_request).await,
        Ok(BeginOutcome::Redirect(ref url))
            if url.as_str() == "https://app.example.org/callback?state=opaque%3D1%26extra&error=unsupported_response_type"
    ));
    let mut empty_state = request();
    empty_state.state = String::new();
    assert!(matches!(
        execute(empty_state).await,
        Ok(BeginOutcome::Redirect(ref url))
            if url.as_str() == "https://app.example.org/callback?state=&error=invalid_request"
    ));
    for state in ["a".repeat(600), "a b".to_owned()] {
        let mut rejected = request();
        rejected.state.clone_from(&state);
        match execute(rejected).await {
            Ok(BeginOutcome::Redirect(url)) => {
                let fields: HashMap<_, _> = url.query_pairs().collect();
                assert_eq!(fields.len(), 2, "{url}");
                assert_eq!(fields["state"], state, "{url}");
                assert_eq!(fields["error"], "invalid_request", "{url}");
            }
            _other => panic!("present invalid state must redirect with exact state"),
        }
    }
    let evil = Authorization {
        redirect_uri: "https://evil.example/callback".into(),
        ..request()
    };
    assert!(matches!(
        execute(evil).await,
        Err(CommandError::Validation { .. })
    ));
    Ok(())
}

#[tokio::test]
async fn authorize_error_precedence_is_method_then_scope_then_malformed() -> Result<(), CommandError>
{
    let (registry, _metrics) = service(BTreeMap::from([(
        "east".to_owned(),
        bridge(Arc::default(), 1),
    )]));
    let execute = |request: Authorization| {
        let registry = &registry;
        async move {
            registry
                .execute_once(
                    BeginAuthorizationCommand::new("east".into(), request),
                    CommandContext::new(),
                )
                .await
        }
    };
    let all_wrong = Authorization {
        response_type: "token".into(),
        scope: "openid admin".into(),
        code_challenge_method: "plain".into(),
        ..request()
    };
    assert!(matches!(
        execute(all_wrong).await,
        Ok(BeginOutcome::Redirect(ref url))
            if url.as_str() == "https://app.example.org/callback?state=opaque%3D1%26extra&error=unsupported_response_type"
    ));
    let scope_and_pkce_wrong = Authorization {
        scope: "openid admin".into(),
        code_challenge_method: "plain".into(),
        ..request()
    };
    assert!(matches!(
        execute(scope_and_pkce_wrong).await,
        Ok(BeginOutcome::Redirect(ref url))
            if url.as_str() == "https://app.example.org/callback?state=opaque%3D1%26extra&error=invalid_scope"
    ));
    let malformed_only = Authorization {
        nonce: "bad".into(),
        code_challenge_method: "plain".into(),
        ..request()
    };
    assert!(matches!(
        execute(malformed_only).await,
        Ok(BeginOutcome::Redirect(ref url))
            if url.as_str() == "https://app.example.org/callback?state=opaque%3D1%26extra&error=invalid_request"
    ));
    Ok(())
}
