//! One-shot commands shared by the private Hive listener and the monolith.
use async_trait::async_trait;
use iam_domain::port::directory_enrollment::{
    CloseS01, CloseS01Error, DirectoryEnrollmentFence, LinkEvidence, LinkLookup,
};
use rustycog::command::{
    Command, CommandContext, CommandError, CommandErrorMapper, CommandHandler,
    CommandRegistryBuilder, GenericCommandService,
};
use std::{fmt, sync::Arc};
use uuid::Uuid;

const LOOKUP: &str = "read_confirmed_directory_link";
const CLOSE: &str = "close_work_administration";

/// The only enrollment capability supplied to transports by the composition root.
pub struct DirectoryCommands(Arc<GenericCommandService>);

impl DirectoryCommands {
    #[must_use]
    pub const fn new(commands: Arc<GenericCommandService>) -> Self {
        Self(commands)
    }
}

fn outcome(error: CommandError) -> CloseS01Error {
    match error {
        CommandError::Validation { code, .. } if code == "invalid_enrollment" => {
            CloseS01Error::Invalid
        }
        CommandError::Business { code, .. } if code == "enrollment_conflict" => {
            CloseS01Error::Conflict
        }
        _ => CloseS01Error::Unavailable,
    }
}

#[async_trait]
impl DirectoryEnrollmentFence for DirectoryCommands {
    async fn confirmed_link(
        &self,
        lookup: LinkLookup,
    ) -> Result<Option<LinkEvidence>, CloseS01Error> {
        self.0
            .execute_once(ConfirmedLink(Uuid::new_v4(), lookup), CommandContext::new())
            .await
            .map_err(outcome)
    }

    async fn close_s01(&self, intent: CloseS01) -> Result<CloseS01, CloseS01Error> {
        self.0
            .execute_once(Close(Uuid::new_v4(), intent), CommandContext::new())
            .await
            .map_err(outcome)
    }
}

struct ConfirmedLink(Uuid, LinkLookup);

impl fmt::Debug for ConfirmedLink {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ConfirmedLink([redacted])")
    }
}

impl Command for ConfirmedLink {
    type Result = Option<LinkEvidence>;
    fn command_id(&self) -> Uuid {
        self.0
    }
    fn command_type(&self) -> &'static str {
        LOOKUP
    }
    fn validate(&self) -> Result<(), CommandError> {
        if !self.1.is_valid() {
            return Err(failure(CloseS01Error::Invalid));
        }
        Ok(())
    }
}

struct Close(Uuid, CloseS01);

impl fmt::Debug for Close {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Close([redacted])")
    }
}

impl Command for Close {
    type Result = CloseS01;
    fn command_id(&self) -> Uuid {
        self.0
    }
    fn command_type(&self) -> &'static str {
        CLOSE
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.1.organization_id.is_nil() || self.1.enrollment_id.is_nil() {
            return Err(failure(CloseS01Error::Invalid));
        }
        Ok(())
    }
}

fn failure(error: CloseS01Error) -> CommandError {
    match error {
        CloseS01Error::Invalid => {
            CommandError::validation("invalid_enrollment", "Invalid enrollment scope")
        }
        CloseS01Error::Conflict => {
            CommandError::business("enrollment_conflict", "Enrollment changed")
        }
        CloseS01Error::Unavailable => {
            CommandError::infrastructure("enrollment_unavailable", "Enrollment unavailable")
        }
    }
}

struct Handler(Arc<dyn DirectoryEnrollmentFence>);

#[async_trait]
impl CommandHandler<ConfirmedLink> for Handler {
    async fn handle(&self, command: ConfirmedLink) -> Result<Option<LinkEvidence>, CommandError> {
        self.0.confirmed_link(command.1).await.map_err(failure)
    }
}

#[async_trait]
impl CommandHandler<Close> for Handler {
    async fn handle(&self, command: Close) -> Result<CloseS01, CommandError> {
        self.0.close_s01(command.1).await.map_err(failure)
    }
}

struct Mapper;

impl CommandErrorMapper for Mapper {
    fn map_error(&self, _: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        failure(CloseS01Error::Unavailable)
    }
}

pub(super) fn register(
    builder: CommandRegistryBuilder,
    writer: Arc<dyn DirectoryEnrollmentFence>,
) -> CommandRegistryBuilder {
    let handler = Arc::new(Handler(writer));
    builder
        .register::<ConfirmedLink, _>(LOOKUP.into(), handler.clone(), Arc::new(Mapper))
        .register::<Close, _>(CLOSE.into(), handler, Arc::new(Mapper))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Writer(AtomicUsize);

    #[async_trait]
    impl DirectoryEnrollmentFence for Writer {
        async fn confirmed_link(
            &self,
            _: LinkLookup,
        ) -> Result<Option<LinkEvidence>, CloseS01Error> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(CloseS01Error::Unavailable)
        }

        async fn close_s01(&self, _: CloseS01) -> Result<CloseS01, CloseS01Error> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(CloseS01Error::Conflict)
        }
    }

    #[tokio::test]
    async fn verified_scope_is_required_and_an_unavailable_link_is_never_retried() {
        let writer = Arc::new(Writer(AtomicUsize::new(0)));
        let registry = register(CommandRegistryBuilder::new(), writer.clone()).build();
        let commands =
            DirectoryCommands::new(Arc::new(GenericCommandService::new(Arc::new(registry))));
        let lookup = |subject| LinkLookup {
            organization_id: Uuid::new_v4(),
            enrollment_id: Uuid::new_v4(),
            connection_id: Uuid::new_v4(),
            issuer: "https://iam.example".into(),
            provider_issuer: "https://provider.example".into(),
            subject,
        };
        assert!(matches!(
            commands.confirmed_link(lookup(Uuid::nil())).await,
            Err(CloseS01Error::Invalid)
        ));
        assert_eq!(writer.0.load(Ordering::SeqCst), 0);
        assert!(matches!(
            commands.confirmed_link(lookup(Uuid::new_v4())).await,
            Err(CloseS01Error::Unavailable)
        ));
        assert_eq!(writer.0.load(Ordering::SeqCst), 1);
        let intent = CloseS01 {
            organization_id: Uuid::new_v4(),
            enrollment_id: Uuid::new_v4(),
            intent_fingerprint: [17; 32],
        };
        assert_eq!(
            commands.close_s01(intent).await,
            Err(CloseS01Error::Conflict)
        );
        assert_eq!(writer.0.load(Ordering::SeqCst), 2);
    }
}
