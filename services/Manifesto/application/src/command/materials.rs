//! Project editor commands. Sensitive values never enter command diagnostics.
use crate::usecase::ProjectUseCase;
use async_trait::async_trait;
use rustycog::{
    command::{Command, CommandError, CommandHandler},
    permission::PrincipalRef,
};
use serde::{Deserialize, Serialize};
use std::{fmt, sync::Arc};
use uuid::Uuid;
use zeroize::Zeroize as _;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialReference {
    pub record: Uuid,
    pub revision: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    pub name: String,
    pub data: String,
}

impl Drop for Attachment {
    fn drop(&mut self) {
        self.name.zeroize();
        self.data.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum MaterialAction {
    SaveDraft {
        text: String,
    },
    ReadDraft {
        reference: MaterialReference,
    },
    PostMessage {
        text: String,
        attachment: Option<Attachment>,
    },
    ReadMessage {
        reference: MaterialReference,
    },
    Search {
        reference: MaterialReference,
        query: String,
    },
    PrepareSummary {
        reference: MaterialReference,
        question: String,
    },
    RunSummary {
        reference: MaterialReference,
    },
    ReadSummary {
        reference: MaterialReference,
    },
}

impl Drop for MaterialAction {
    fn drop(&mut self) {
        match self {
            Self::SaveDraft { text } | Self::PostMessage { text, .. } => text.zeroize(),
            Self::Search { query, .. } => query.zeroize(),
            Self::PrepareSummary { question, .. } => question.zeroize(),
            _ => (),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum MaterialResponse {
    Saved {
        reference: MaterialReference,
    },
    Message {
        text: String,
        attachment: Option<Attachment>,
    },
    Draft {
        text: String,
    },
    Summary {
        text: String,
    },
    Search {
        matched: bool,
    },
}

impl Drop for MaterialResponse {
    fn drop(&mut self) {
        match self {
            Self::Draft { text } | Self::Summary { text } | Self::Message { text, .. } => {
                text.zeroize();
            }
            _ => (),
        }
    }
}

pub struct MaterialCommand {
    id: Uuid,
    project: Uuid,
    actor: PrincipalRef,
    action: MaterialAction,
}

impl MaterialCommand {
    pub(super) const KEY: &str = "private_project_content";

    #[must_use]
    pub fn new(project: Uuid, actor: PrincipalRef, action: MaterialAction) -> Self {
        Self {
            id: Uuid::new_v4(),
            project,
            actor,
            action,
        }
    }
}

impl fmt::Debug for MaterialCommand {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("MaterialCommand([redacted])")
    }
}

impl Command for MaterialCommand {
    type Result = MaterialResponse;

    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.project.is_nil() || self.actor.validate().is_err() || self.actor.subject.is_nil() {
            return Err(CommandError::validation(
                "invalid_scope",
                "Invalid project scope",
            ));
        }
        Ok(())
    }
}

pub(super) struct MaterialHandler(pub Arc<dyn ProjectUseCase>);

#[async_trait]
impl CommandHandler<MaterialCommand> for MaterialHandler {
    async fn handle(&self, command: MaterialCommand) -> Result<MaterialResponse, CommandError> {
        self.0
            .private_content(command.project, &command.actor, &command.action)
            .await
            .map_err(CommandError::from)
    }
}
