//! Project-owned content never enters a project row, a notification or an outbox.
//! Only the server chooses the organization, project, revision and record purposes.
mod attachment;
mod extract;

use super::{
    ApplicationError, OwnerType, PrincipalRef, ProjectStatus, ProjectUseCaseImpl, Visibility,
};
use crate::{Attachment, MaterialAction, MaterialReference, MaterialResponse};
use extract::{Embedding, Index};
use manifesto_domain::port::repository::account_lifecycle::{
    PrivateMaterialAuthorEntry, ProjectLifecycleRepository, DELETED_MESSAGE_LABEL,
};
use manifesto_domain::{MaterialPart, MaterialPurpose as Kind, ProjectCustody, ProjectScope};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use uuid::Uuid;
use zeroize::{Zeroize as _, Zeroizing};

const fn unavailable() -> ApplicationError {
    ApplicationError::ProtectedContentUnavailable
}

fn invalid() -> ApplicationError {
    ApplicationError::Validation("Invalid private project content".into())
}

fn check_text(text: &str, limit: usize) -> Result<(), ApplicationError> {
    if text.len() > limit
        || text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(invalid());
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    text: String,
    index: Uuid,
    embedding: Uuid,
    attachment: Option<Uuid>,
}

impl Drop for Message {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Personal {
    owner: PrincipalRef,
    text: String,
}

impl Drop for Personal {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

impl Personal {
    fn admit(&self, actor: &PrincipalRef) -> Result<(), ApplicationError> {
        if self.owner != *actor {
            return Err(ProjectUseCaseImpl::permission_denied("Author required"));
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    prompt: Personal,
    source: MaterialReference,
}

#[derive(Default)]
struct Batch(Vec<(Uuid, Kind, Zeroizing<String>)>);

impl Batch {
    fn push(&mut self, kind: Kind, data: &impl Serialize) -> Result<Uuid, ApplicationError> {
        let id = Uuid::new_v4();
        let value = Zeroizing::new(serde_json::to_string(data).map_err(|_| unavailable())?);
        self.0.push((id, kind, value));
        Ok(id)
    }
}

pub(super) struct Materials<'a> {
    custody: &'a dyn ProjectCustody,
    lifecycle_repo: Option<&'a dyn ProjectLifecycleRepository>,
    scope: ProjectScope<'a>,
}

impl ProjectUseCaseImpl {
    pub(super) async fn materials<'a>(
        &'a self,
        project_id: Uuid,
        actor: &'a PrincipalRef,
    ) -> Result<Materials<'a>, ApplicationError> {
        let project = self.project_service.get_project(&project_id).await?;
        if project.owner_type != OwnerType::Organization
            || project.visibility == Visibility::Public
            || !matches!(project.status, ProjectStatus::Draft | ProjectStatus::Active)
        {
            return Err(Self::permission_denied(
                "Private organization project required",
            ));
        }
        self.read_project(&project, Some(actor)).await?;
        self.require_edit(&project, actor).await?;
        // A reservation that the writer has not published is never an anchor
        // for materials. Revalidate the parent even for an already queued job.
        drop(
            self.private_text(&project, Some(actor))
                .await?
                .ok_or_else(unavailable)?,
        );
        let revision = project.protected.ok_or_else(unavailable)?.revision;
        if !(0..=9_007_199_254_740_991).contains(&revision) {
            return Err(unavailable());
        }
        Ok(Materials {
            custody: self.custody.as_deref().ok_or_else(unavailable)?,
            lifecycle_repo: self.lifecycle_repo.as_deref(),
            scope: ProjectScope {
                organization: project.owner_id,
                project: project.id,
                revision,
                actor,
            },
        })
    }
}

impl Materials<'_> {
    fn personal(&self, text: String) -> Personal {
        Personal {
            owner: self.scope.actor.clone(),
            text,
        }
    }

    async fn save(&self, batch: Batch) -> Result<MaterialResponse, ApplicationError> {
        let parts: Vec<_> = batch
            .0
            .iter()
            .map(|(record, purpose, payload)| MaterialPart {
                record: *record,
                purpose: *purpose,
                payload,
            })
            .collect();
        let record = parts.last().ok_or_else(unavailable)?.record;
        self.custody
            .append(self.scope, &parts)
            .await
            .map_err(|_| unavailable())?;
        if let Some(repo) = self.lifecycle_repo {
            let entries: Vec<PrivateMaterialAuthorEntry> = parts
                .iter()
                .map(|part| PrivateMaterialAuthorEntry {
                    record_id: part.record,
                    organization_id: self.scope.organization,
                    project_id: self.scope.project,
                    revision: self.scope.revision,
                    kind: part.purpose.as_str().to_owned(),
                    parent_record_id: (part.record != record).then_some(record),
                    author_user_id: self.scope.actor.subject,
                    author_issuer: self.scope.actor.issuer.clone(),
                })
                .collect();
            repo.record_private_material_authors(&entries)
                .await
                .map_err(|_| unavailable())?;
        }
        Ok(MaterialResponse::Saved {
            reference: MaterialReference {
                record,
                revision: self.scope.revision,
            },
        })
    }

    async fn single(
        &self,
        kind: Kind,
        value: &(impl Serialize + Sync),
    ) -> Result<MaterialResponse, ApplicationError> {
        let mut batch = Batch::default();
        batch.push(kind, value)?;
        self.save(batch).await
    }

    async fn read<T: DeserializeOwned>(
        &self,
        reference: MaterialReference,
        purpose: Kind,
    ) -> Result<T, ApplicationError> {
        if reference.record.is_nil() || !(0..=self.scope.revision).contains(&reference.revision) {
            return Err(invalid());
        }
        let scope = ProjectScope {
            revision: reference.revision,
            ..self.scope
        };
        let data = Zeroizing::new(
            self.custody
                .read_part(scope, reference.record, purpose)
                .await
                .map_err(|_| unavailable())?,
        );
        serde_json::from_str(&data).map_err(|_| unavailable())
    }

    async fn authored(
        &self,
        reference: MaterialReference,
        kind: Kind,
    ) -> Result<String, ApplicationError> {
        let mut value: Personal = self.read(reference, kind).await?;
        value.admit(self.scope.actor)?;
        Ok(std::mem::take(&mut value.text))
    }

    async fn post(
        &self,
        text: &str,
        attachment: Option<&Attachment>,
    ) -> Result<MaterialResponse, ApplicationError> {
        check_text(text, 1024)?;
        let (index, embedding) = extract::analyze(text)?;
        let mut batch = Batch::default();
        let attachment = attachment
            .map(|a| attachment::stage(&mut batch, a))
            .transpose()?;
        let message = Message {
            text: text.to_owned(),
            index: batch.push(Kind::SearchIndex, &index)?,
            embedding: batch.push(Kind::Embedding, &embedding)?,
            attachment,
        };
        batch.push(Kind::Message, &message)?;
        self.save(batch).await
    }

    async fn message(
        &self,
        reference: MaterialReference,
    ) -> Result<MaterialResponse, ApplicationError> {
        if let Some(repo) = self.lifecycle_repo {
            if repo
                .is_private_material_erased(self.scope.project, reference.record)
                .await
                .map_err(|_| unavailable())?
            {
                return Ok(MaterialResponse::Message {
                    text: DELETED_MESSAGE_LABEL.to_owned(),
                    attachment: None,
                });
            }
        }
        let mut message: Message = self.read(reference, Kind::Message).await?;
        let attachment = match message.attachment {
            Some(record) => Some(
                attachment::open(
                    self,
                    MaterialReference {
                        record,
                        ..reference
                    },
                )
                .await?,
            ),
            None => None,
        };
        Ok(MaterialResponse::Message {
            text: std::mem::take(&mut message.text),
            attachment,
        })
    }

    async fn indexed(
        &self,
        source: MaterialReference,
    ) -> Result<(Message, Index), ApplicationError> {
        let message: Message = self.read(source, Kind::Message).await?;
        let index = self
            .read(
                MaterialReference {
                    record: message.index,
                    ..source
                },
                Kind::SearchIndex,
            )
            .await?;
        Ok((message, index))
    }

    async fn run(
        &self,
        reference: MaterialReference,
    ) -> Result<MaterialResponse, ApplicationError> {
        let job: Job = self.read(reference, Kind::Prompt).await?;
        job.prompt.admit(self.scope.actor)?;
        let (message, index) = self.indexed(job.source).await?;
        let vectors: Embedding = self
            .read(
                MaterialReference {
                    record: message.embedding,
                    ..job.source
                },
                Kind::Embedding,
            )
            .await?;
        let answer = extract::summarize(&message.text, &index, &vectors, &job.prompt.text)?;
        self.single(Kind::Generated, &self.personal(answer)).await
    }

    pub(super) async fn execute(
        &self,
        action: &MaterialAction,
    ) -> Result<MaterialResponse, ApplicationError> {
        match action {
            MaterialAction::SaveDraft { text } => {
                check_text(text, 1024)?;
                self.single(Kind::Draft, &self.personal(text.clone())).await
            }
            MaterialAction::ReadDraft { reference } => Ok(MaterialResponse::Draft {
                text: self.authored(*reference, Kind::Draft).await?,
            }),
            MaterialAction::PostMessage { text, attachment } => {
                self.post(text, attachment.as_ref()).await
            }
            MaterialAction::ReadMessage { reference } => self.message(*reference).await,
            MaterialAction::Search { reference, query } => {
                check_text(query, 256)?;
                let (_, index) = self.indexed(*reference).await?;
                Ok(MaterialResponse::Search {
                    matched: index.matches(query)?,
                })
            }
            MaterialAction::PrepareSummary {
                reference,
                question,
            } => {
                check_text(question, 256)?;
                let _: Message = self.read(*reference, Kind::Message).await?;
                self.single(
                    Kind::Prompt,
                    &Job {
                        source: *reference,
                        prompt: self.personal(question.clone()),
                    },
                )
                .await
            }
            MaterialAction::RunSummary { reference } => self.run(*reference).await,
            MaterialAction::ReadSummary { reference } => Ok(MaterialResponse::Summary {
                text: self.authored(*reference, Kind::Generated).await?,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{check_text, Personal, PrincipalRef, Uuid};

    #[test]
    fn author_only_records_require_both_issuer_and_subject() {
        let id = Uuid::new_v4();
        let issuer = "https://issuer.example/iam";
        let record = Personal {
            owner: PrincipalRef::new(issuer, id).unwrap(),
            text: "private".into(),
        };
        assert!(record.admit(&record.owner).is_ok());
        assert!(record
            .admit(&PrincipalRef::new("https://other.example/iam", id).unwrap())
            .is_err());
        assert!(record
            .admit(&PrincipalRef::new(issuer, Uuid::new_v4()).unwrap())
            .is_err());
    }

    #[test]
    fn content_limits_are_measured_before_processing_and_use_utf8_bytes() {
        assert!(check_text("é", 2).is_ok());
        for text in ["éé", "  ", "a\0", ""] {
            assert!(check_text(text, 2).is_err());
        }
    }
}
