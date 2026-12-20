//! One-shot commands for the sign-in bridge and independent provisioning writer.

mod directory;
mod factory;
mod provisioning;

pub use directory::DirectoryControl;
pub use factory::{CommandRegistryFactory, WorkConnectMetrics};
pub use provisioning::{
    ApplyProvisioningCommand, ClaimSourceCommand, DrainNextCommand, ScimCommand,
    StageSnapshotCommand,
};

use crate::{BeginFailure, BeginOutcome, Bridge, Tokens};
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
    const KEY: &str = "begin_authorization";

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
    type Result = BeginOutcome;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        // The connection's own policy validates the callback, state and PKCE in the
        // handler; an empty state is classified there as an authorization error.
        if self.instance.is_empty() {
            return Err(invalid_request());
        }
        Ok(())
    }
}

struct BeginAuthorizationCommandHandler(Connections);

#[async_trait]
impl CommandHandler<BeginAuthorizationCommand> for BeginAuthorizationCommandHandler {
    async fn handle(
        &self,
        command: BeginAuthorizationCommand,
    ) -> Result<BeginOutcome, CommandError> {
        let bridge = self.0.get(&command.instance).ok_or_else(invalid_request)?;
        match bridge.begin(command.request).await {
            Ok(start) => Ok(BeginOutcome::Started(start)),
            Err(BeginFailure::Redirect(url)) => Ok(BeginOutcome::Redirect(url)),
            Err(BeginFailure::Denied) => Err(invalid_request()),
            Err(BeginFailure::Unavailable) => Err(CommandError::infrastructure(
                "work_connect_unavailable",
                "Service unavailable",
            )),
        }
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
    const KEY: &str = "complete_authentication";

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
    const KEY: &str = "redeem_authorization_code";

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
        // Check the grant only after client authentication, and PKCE only after consumption.
        if self.instance.is_empty() || self.code.is_empty() || self.callback.is_empty() {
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
            .map_err(redemption_error)
    }
}

fn redemption_error(error: Failure) -> CommandError {
    match error {
        Failure::InvalidClient => CommandError::validation("invalid_client", "Invalid client"),
        Failure::Denied => CommandError::validation("invalid_grant", "Invalid grant"),
        Failure::Unavailable => map_failure(error),
    }
}

#[cfg(test)]
mod tests {
    use super::{redemption_error, CommandError, Failure};

    #[test]
    fn redemption_preserves_client_grant_and_dependency_boundaries() {
        for (error, expected) in [
            (Failure::InvalidClient, "invalid_client"),
            (Failure::Denied, "invalid_grant"),
        ] {
            assert!(matches!(
                redemption_error(error),
                CommandError::Validation { code, .. } if code == expected
            ));
        }
        assert!(matches!(
            redemption_error(Failure::Unavailable),
            CommandError::Infrastructure { .. }
        ));
    }
}
