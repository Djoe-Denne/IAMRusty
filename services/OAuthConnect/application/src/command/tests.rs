use super::{AuthorizeAuthenticationCommand, CommandRegistryFactory, CompleteAuthorizationCommand};
use idp_connect_contract::{AuthorizeAuthenticationRequest, CompleteAuthorizationRequest};
use rustycog::{
    command::{Command, CommandContext, CommandError, GenericCommandService},
    config::CommandConfig,
};
use std::{collections::BTreeMap, sync::Arc};

const NONCE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn authorization() -> AuthorizeAuthenticationRequest {
    AuthorizeAuthenticationRequest {
        redirect_uri: "https://private.example/callback".into(),
        state: "private-state".into(),
        code_challenge: None,
        code_challenge_method: None,
        nonce: NONCE.into(),
    }
}

fn completion() -> CompleteAuthorizationRequest {
    CompleteAuthorizationRequest {
        redirect_uri: "https://private.example/callback".into(),
        code: "private-code".into(),
        code_verifier: Some("private-verifier".repeat(4)),
        expected_nonce: NONCE.into(),
    }
}

#[tokio::test]
async fn malformed_context_is_rejected_before_provider_selection() {
    let registry =
        CommandRegistryFactory::create_oauth_registry(BTreeMap::new(), &CommandConfig::default());
    let service = GenericCommandService::new(Arc::new(registry));
    let invalid = AuthorizeAuthenticationRequest {
        code_challenge_method: Some("S256".into()),
        ..authorization()
    };
    let start = AuthorizeAuthenticationCommand::new("missing".into(), invalid);
    assert!(matches!(
        service.execute_once(start, CommandContext::new()).await,
        Err(CommandError::Validation { .. })
    ));
    let invalid = CompleteAuthorizationRequest {
        expected_nonce: String::new(),
        ..completion()
    };
    let end = CompleteAuthorizationCommand::new("missing".into(), invalid);
    assert!(matches!(
        service.execute_once(end, CommandContext::new()).await,
        Err(CommandError::Validation { .. })
    ));
    let end = CompleteAuthorizationCommand::new("missing".into(), completion());
    assert!(
        matches!(service.execute_once(end, CommandContext::new()).await,
        Err(CommandError::Infrastructure { code, .. }) if code == "unknown_instance")
    );
}

#[test]
fn diagnostics_contain_only_distinct_command_ids() {
    let start = AuthorizeAuthenticationCommand::new("private-provider".into(), authorization());
    let end = CompleteAuthorizationCommand::new("private-provider".into(), completion());
    assert_ne!(start.command_id(), end.command_id());
    let rendered = format!("{start:?} {end:?}");
    assert!(rendered.contains(&start.command_id().to_string()));
    assert!(rendered.contains(&end.command_id().to_string()));
    assert!(!rendered.contains("private"));
    assert!(!rendered.contains(NONCE));
}
