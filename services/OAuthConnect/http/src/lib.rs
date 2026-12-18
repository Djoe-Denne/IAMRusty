//! Immutable instance routing at the existing v2 HMAC boundary.

use std::{collections::BTreeSet, sync::Arc};

use async_trait::async_trait;
use axum::Router;
use idp_connect_contract::{
    server::{router_v2_with, V2Receiver},
    AuthorizeAuthenticationRequest, AuthorizeResponse, CompleteAuthorizationRequest,
    FederatedOAuthError, HmacKey, ProviderAuthentication,
};
use oauth_connect_application::command::{
    AuthorizeAuthenticationCommand, CompleteAuthorizationCommand,
};
use readiness::attach_ready;
pub use readiness::ReadinessProbe;
use rustycog::command::{CommandContext, GenericCommandService};
pub use rustycog::core::error::DomainError;
pub use rustycog::http::AppState;
use rustycog::http::RouteBuilder;

/// Standalone service prefix, mounted exactly once by the prefixed router.
pub const SERVICE_PREFIX: &str = "/oauth-connect";

struct Instance {
    id: String,
    commands: Arc<GenericCommandService>,
}

#[async_trait]
impl V2Receiver for Instance {
    async fn authorize(
        &self,
        request: AuthorizeAuthenticationRequest,
    ) -> Result<AuthorizeResponse, FederatedOAuthError> {
        let command = AuthorizeAuthenticationCommand::new(self.id.clone(), request);
        self.commands
            .execute_once(command, CommandContext::new())
            .await
            .map_err(|_| FederatedOAuthError::Authorize)
    }

    async fn complete(
        &self,
        request: CompleteAuthorizationRequest,
    ) -> Result<ProviderAuthentication, FederatedOAuthError> {
        let command = CompleteAuthorizationCommand::new(self.id.clone(), request);
        self.commands
            .execute_once(command, CommandContext::new())
            .await
            .map_err(|_| FederatedOAuthError::ExchangeCode)
    }
}

/// Create the unprefixed health and per-instance v2 routes from a complete list.
///
/// Entries remain a vector so duplicates cannot disappear before validation.
/// Static instance paths reuse the existing receiver and its full original-URI
/// HMAC check; no decoded slug lookup, wildcard or legacy fallback is installed.
///
/// # Errors
/// Refuses empty catalogues, duplicate slugs and noncanonical slugs without
/// exposing configuration data or publishing a partial set of routes.
pub fn create_router(
    state: AppState,
    entries: Vec<(String, HmacKey)>,
) -> Result<Router, DomainError> {
    validate_entries(&entries)?;
    let commands = state.command_service.clone();
    let mut router = RouteBuilder::new(state).health_check().into_router();
    for (id, key) in entries {
        // Validation permits only lowercase ASCII letters, never route syntax.
        // Axum matches these static paths against the raw URI path, so encoded,
        // uppercase, repeated-slash and dot-segment aliases do not gain a route.
        let path = format!("/{id}");
        let receiver = Instance {
            id,
            commands: commands.clone(),
        };
        router = router.nest(&path, router_v2_with(key, receiver));
    }
    Ok(router)
}

/// Create standalone routes under the service prefix, including readiness.
///
/// # Errors
/// Returns the same sanitized catalogue errors as [`create_router`]. Readiness
/// uses only the supplied platform probe and performs no vendor operation.
pub fn create_prefixed_router(
    state: AppState,
    entries: Vec<(String, HmacKey)>,
    probe: Arc<ReadinessProbe>,
) -> Result<Router, DomainError> {
    let router = create_router(state, entries)?;
    Ok(Router::new().nest(SERVICE_PREFIX, attach_ready(router, probe)))
}

fn validate_entries(entries: &[(String, HmacKey)]) -> Result<(), DomainError> {
    let mut seen = BTreeSet::new();
    if entries.is_empty()
        || entries.iter().any(|(id, _)| {
            id.is_empty()
                || id.len() > 50
                || !id.bytes().all(|byte| byte.is_ascii_lowercase())
                || !seen.insert(id.as_str())
        })
    {
        return Err(DomainError::InvalidInput {
            message: "Invalid OAuthConnect HTTP registry".to_owned(),
        });
    }
    Ok(())
}
