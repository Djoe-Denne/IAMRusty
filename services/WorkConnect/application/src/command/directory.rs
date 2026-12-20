//! One-shot private Hive operations. Only the transport and composition root
//! receive this capability.

use async_trait::async_trait;
use rustycog::command::{
    Command, CommandContext, CommandError, CommandHandler, GenericCommandService,
};
use std::{fmt, sync::Arc};
use uuid::Uuid;
use work_connect_domain::provisioning::{
    administration::{DirectoryOperations, Reply, Request},
    Reason,
};

/// Trusted in-process or authenticated private listener entry point.
#[derive(Clone)]
pub struct DirectoryControl(Arc<GenericCommandService>);

impl DirectoryControl {
    /// Bind to the single service command registry.
    #[must_use]
    pub const fn new(commands: Arc<GenericCommandService>) -> Self {
        Self(commands)
    }

    /// # Errors
    /// Returns only closed directory outcomes. Unknown delivery is unavailable.
    pub async fn execute(&self, request: Request) -> Result<Reply, Reason> {
        let command = DirectoryCommand {
            id: Uuid::new_v4(),
            request,
        };
        self.0
            .execute_once(command, CommandContext::new())
            .await
            .map_err(|_| Reason::Unavailable)?
    }
}

pub(super) struct DirectoryCommand {
    id: Uuid,
    request: Request,
}

impl fmt::Debug for DirectoryCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirectoryCommand")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl DirectoryCommand {
    pub(super) const KEY: &str = "directory_control";
}

impl Command for DirectoryCommand {
    type Result = Result<Reply, Reason>;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.request.organization.is_nil()
            || self.request.profile.is_nil()
            || self.request.population.is_nil()
        {
            return Err(super::invalid_request());
        }
        Ok(())
    }
}

pub(super) struct DirectoryHandler(pub(super) Arc<dyn DirectoryOperations>);

#[async_trait]
impl CommandHandler<DirectoryCommand> for DirectoryHandler {
    async fn handle(
        &self,
        command: DirectoryCommand,
    ) -> Result<Result<Reply, Reason>, CommandError> {
        Ok(self.0.execute(command.request).await)
    }
}
