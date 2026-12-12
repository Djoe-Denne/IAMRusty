//! The authenticated route selects the instance. Neither command can be replayed.

mod factory;
#[cfg(test)]
mod tests;

pub use factory::CommandRegistryFactory;

use async_trait::async_trait;
use idp_connect_contract::{
    AuthorizeAuthenticationRequest, AuthorizeResponse, CompleteAuthorizationRequest,
    FederatedOAuthClient, ProviderAuthentication,
};
use rustycog::command::{Command, CommandError, CommandErrorMapper, CommandHandler};
use std::{collections::BTreeMap, fmt, sync::Arc};
use uuid::Uuid;

type Clients = Arc<BTreeMap<String, Arc<dyn FederatedOAuthClient>>>;

struct ProviderErrorMapper;

impl CommandErrorMapper for ProviderErrorMapper {
    fn map_error(&self, _: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        CommandError::infrastructure("provider_failed", "Provider operation failed")
    }
}

fn client<'a>(
    clients: &'a Clients,
    instance: &str,
) -> Result<&'a dyn FederatedOAuthClient, CommandError> {
    clients.get(instance).map(AsRef::as_ref).ok_or_else(|| {
        CommandError::infrastructure("unknown_instance", "Provider instance unavailable")
    })
}

/// Prepare the authorization URL for one authenticated instance.
pub struct AuthorizeAuthenticationCommand {
    id: Uuid,
    instance: String,
    request: AuthorizeAuthenticationRequest,
}

impl AuthorizeAuthenticationCommand {
    const KEY: &'static str = "authorize_authentication";

    /// Move the validated wire request into the command.
    #[must_use]
    pub fn new(instance: String, request: AuthorizeAuthenticationRequest) -> Self {
        Self {
            id: Uuid::new_v4(),
            instance,
            request,
        }
    }
}

impl fmt::Debug for AuthorizeAuthenticationCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthorizeAuthenticationCommand")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Command for AuthorizeAuthenticationCommand {
    type Result = AuthorizeResponse;

    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.instance.is_empty() || !self.request.valid_context() {
            return Err(CommandError::validation(
                "invalid_authorization",
                "Invalid authorization",
            ));
        }
        Ok(())
    }
}

struct AuthorizeAuthenticationCommandHandler(Clients);

#[async_trait]
impl CommandHandler<AuthorizeAuthenticationCommand> for AuthorizeAuthenticationCommandHandler {
    async fn handle(
        &self,
        command: AuthorizeAuthenticationCommand,
    ) -> Result<AuthorizeResponse, CommandError> {
        client(&self.0, &command.instance)?
            .authorize_authentication(&command.request)
            .await
            .map_err(|error| ProviderErrorMapper.map_error(Box::new(error)))
    }
}

/// Complete exactly one exchange of an authorization code.
pub struct CompleteAuthorizationCommand {
    id: Uuid,
    instance: String,
    request: CompleteAuthorizationRequest,
}

impl CompleteAuthorizationCommand {
    const KEY: &'static str = "complete_authorization";

    /// Move the code and its verification context without cloning them.
    #[must_use]
    pub fn new(instance: String, request: CompleteAuthorizationRequest) -> Self {
        Self {
            id: Uuid::new_v4(),
            instance,
            request,
        }
    }
}

impl fmt::Debug for CompleteAuthorizationCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompleteAuthorizationCommand")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Command for CompleteAuthorizationCommand {
    type Result = ProviderAuthentication;

    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.instance.is_empty() || !self.request.valid_context() {
            return Err(CommandError::validation(
                "invalid_completion",
                "Invalid completion",
            ));
        }
        Ok(())
    }
}

struct CompleteAuthorizationCommandHandler(Clients);

#[async_trait]
impl CommandHandler<CompleteAuthorizationCommand> for CompleteAuthorizationCommandHandler {
    async fn handle(
        &self,
        command: CompleteAuthorizationCommand,
    ) -> Result<ProviderAuthentication, CommandError> {
        client(&self.0, &command.instance)?
            .complete_authorization(&command.request)
            .await
            .map_err(|error| ProviderErrorMapper.map_error(Box::new(error)))
    }
}
