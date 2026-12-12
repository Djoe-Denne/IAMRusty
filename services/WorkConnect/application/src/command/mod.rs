//! One-shot commands for browser correlation, upstream proof and code redemption.

mod factory;

pub use factory::CommandRegistryFactory;

use crate::{Begin, Bridge, Tokens};
use async_trait::async_trait;
use rustycog::command::{Command, CommandError, CommandErrorMapper, CommandHandler};
use std::{collections::BTreeMap, fmt, sync::Arc};
use url::Url;
use uuid::Uuid;
use work_connect_domain::{is_digest, port::Evidence, Authorization, Failure};

type Connections = Arc<BTreeMap<String, Bridge>>;

struct BridgeErrorMapper;

impl CommandErrorMapper for BridgeErrorMapper {
    fn map_error(&self, error: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        if matches!(error.downcast_ref::<Failure>(), Some(Failure::Denied)) {
            invalid_request()
        } else {
            CommandError::infrastructure("work_connect_unavailable", "Service unavailable")
        }
    }
}

fn invalid_request() -> CommandError {
    CommandError::validation("invalid_request", "Invalid request")
}

fn map_failure(error: Failure) -> CommandError {
    BridgeErrorMapper.map_error(Box::new(error))
}

/// Open a short-lived browser transaction for the selected connection.
pub struct BeginAuthorizationCommand {
    id: Uuid,
    instance: String,
    request: Authorization,
}

impl BeginAuthorizationCommand {
    const KEY: &'static str = "begin_authorization";

    /// The instance comes from the registered route, not a query parameter.
    #[must_use]
    pub fn new(instance: String, request: Authorization) -> Self {
        Self {
            id: Uuid::new_v4(),
            instance,
            request,
        }
    }
}

impl fmt::Debug for BeginAuthorizationCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BeginAuthorizationCommand")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Command for BeginAuthorizationCommand {
    type Result = Begin;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        // The connection's own policy validates the registered callback and PKCE.
        if self.instance.is_empty() || self.request.state.is_empty() {
            return Err(invalid_request());
        }
        Ok(())
    }
}

struct BeginAuthorizationCommandHandler(Connections);

#[async_trait]
impl CommandHandler<BeginAuthorizationCommand> for BeginAuthorizationCommandHandler {
    async fn handle(&self, command: BeginAuthorizationCommand) -> Result<Begin, CommandError> {
        self.0
            .get(&command.instance)
            .ok_or_else(invalid_request)?
            .begin(command.request)
            .await
            .map_err(map_failure)
    }
}

/// Consume the browser transaction with a directory proof, assertion or cancellation.
pub struct CompleteAuthenticationCommand {
    id: Uuid,
    instance: String,
    handle: String,
    evidence: Option<Evidence>,
}

impl CompleteAuthenticationCommand {
    const KEY: &'static str = "complete_authentication";

    /// Credentials and assertions are moved, never cloned for a retry.
    #[must_use]
    pub fn new(instance: String, handle: String, evidence: Option<Evidence>) -> Self {
        Self {
            id: Uuid::new_v4(),
            instance,
            handle,
            evidence,
        }
    }
}

impl fmt::Debug for CompleteAuthenticationCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompleteAuthenticationCommand")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Command for CompleteAuthenticationCommand {
    type Result = Url;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.instance.is_empty() || !is_digest(&self.handle) {
            return Err(invalid_request());
        }
        Ok(())
    }
}

struct CompleteAuthenticationCommandHandler(Connections);

#[async_trait]
impl CommandHandler<CompleteAuthenticationCommand> for CompleteAuthenticationCommandHandler {
    async fn handle(&self, command: CompleteAuthenticationCommand) -> Result<Url, CommandError> {
        self.0
            .get(&command.instance)
            .ok_or_else(invalid_request)?
            .finish(&command.handle, command.evidence)
            .await
            .map_err(map_failure)
    }
}

/// Redeem a single code for its authenticated client.
pub struct RedeemAuthorizationCodeCommand {
    id: Uuid,
    instance: String,
    client: String,
    secret: String,
    callback: String,
    code: String,
    verifier: String,
}

impl RedeemAuthorizationCodeCommand {
    const KEY: &'static str = "redeem_authorization_code";

    /// Bind one exchange to the instance from the route.
    #[must_use]
    pub fn new(
        instance: String,
        client: String,
        secret: String,
        callback: String,
        code: String,
        verifier: String,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            instance,
            client,
            secret,
            callback,
            code,
            verifier,
        }
    }
}

impl fmt::Debug for RedeemAuthorizationCodeCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedeemAuthorizationCodeCommand")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Command for RedeemAuthorizationCodeCommand {
    type Result = Tokens;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        // The verifier belongs to the single-use exchange, after atomic consumption.
        if self.instance.is_empty() || !is_digest(&self.code) {
            return Err(invalid_request());
        }
        Ok(())
    }
}

struct RedeemAuthorizationCodeCommandHandler(Connections);

#[async_trait]
impl CommandHandler<RedeemAuthorizationCodeCommand> for RedeemAuthorizationCodeCommandHandler {
    async fn handle(
        &self,
        command: RedeemAuthorizationCodeCommand,
    ) -> Result<Tokens, CommandError> {
        self.0
            .get(&command.instance)
            .ok_or_else(invalid_request)?
            .redeem(
                &command.client,
                &command.secret,
                &command.callback,
                &command.code,
                &command.verifier,
            )
            .await
            .map_err(map_failure)
    }
}
