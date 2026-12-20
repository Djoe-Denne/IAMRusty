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
        match self.0.execute(command.request).await {
            Err(Reason::Unavailable) => Err(super::map_failure(
                work_connect_domain::Failure::Unavailable,
            )),
            outcome => Ok(outcome),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use work_connect_domain::provisioning::administration::Action;

    struct Closed(Reason);

    #[async_trait]
    impl DirectoryOperations for Closed {
        async fn execute(&self, _: Request) -> Result<Reply, Reason> {
            Err(self.0)
        }
    }

    #[tokio::test]
    async fn an_unavailable_writer_fails_the_command_but_a_business_refusal_is_preserved() {
        let command = || DirectoryCommand {
            id: Uuid::new_v4(),
            request: Request {
                organization: Uuid::new_v4(),
                profile: Uuid::new_v4(),
                population: Uuid::new_v4(),
                action: Action::Report,
            },
        };
        let handler = |reason| DirectoryHandler(Arc::new(Closed(reason)));
        assert!(
            matches!(handler(Reason::Unavailable).handle(command()).await,
            Err(CommandError::Infrastructure { code, .. }) if code == "work_connect_unavailable")
        );
        assert!(matches!(
            handler(Reason::Conflict).handle(command()).await,
            Ok(Err(Reason::Conflict))
        ));
    }
}
