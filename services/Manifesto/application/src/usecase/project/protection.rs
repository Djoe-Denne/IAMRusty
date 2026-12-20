//! Project ACLs are resolved before opening a record. The project writer and
//! event constructors see only the fixed label and immutable reference.
use super::{
    ApplicationError, OwnerType, PaginationResponse, PrincipalRef, Project, ProjectListFilters,
    ProjectListResponse, ProjectResponse, ProjectUseCaseImpl, Visibility,
};
use manifesto_domain::{
    entity::project::{ProtectedContent, PROTECTED_LABEL},
    ProjectCustody, ProjectPublication, ProjectScope,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

const SEARCH_LIMIT: u32 = 256;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Text {
    name: String,
    description: Option<String>,
}

pub(super) struct Prepared {
    write: ProjectPublication,
    clear: Text,
}

impl Drop for Text {
    fn drop(&mut self) {
        self.name.zeroize();
        self.description.zeroize();
    }
}

const fn unavailable() -> ApplicationError {
    ApplicationError::ProtectedContentUnavailable
}

const fn scope<'a>(project: &Project, revision: i64, actor: &'a PrincipalRef) -> ProjectScope<'a> {
    ProjectScope {
        organization: project.owner_id,
        project: project.id,
        revision,
        actor,
    }
}

impl ProjectUseCaseImpl {
    /// Only the composition root selects the authenticated record capability.
    #[must_use]
    pub fn with_custody(mut self, custody: Option<Arc<dyn ProjectCustody>>) -> Self {
        self.custody = custody;
        self
    }

    /// Share a single peer between reads, publication and crash recovery.
    #[must_use]
    pub fn with_publications(mut self, publications: Option<crate::ProjectPublications>) -> Self {
        self.custody = publications.as_ref().map(|p| p.custody.clone());
        self.publications = publications;
        self
    }

    pub(super) async fn protect(
        &self,
        project: &mut Project,
        actor: &PrincipalRef,
    ) -> Result<Option<Prepared>, ApplicationError> {
        if project.owner_type == OwnerType::Personal {
            return Ok(None);
        }
        if project.visibility == Visibility::Public {
            return Err(ApplicationError::Validation(
                "Organization content cannot be published publicly".into(),
            ));
        }
        let publications = self.publications.as_ref().ok_or_else(unavailable)?;
        if self.project_authorization_uow.is_none() {
            return Err(unavailable());
        }
        let clear = Text {
            name: std::mem::replace(&mut project.name, PROTECTED_LABEL.to_owned()),
            description: project.description.take(),
        };
        let payload = Zeroizing::new(serde_json::to_string(&clear).map_err(|_| unavailable())?);
        let write = ProjectPublication {
            organization: project.owner_id,
            project: project.id,
            revision: project.revision,
            actor: actor.clone(),
            record: Uuid::new_v4(),
        };
        publications.prepare(&write, &payload).await?;
        project.protected = Some(ProtectedContent {
            record: write.record,
            revision: project.revision,
        });
        Ok(Some(Prepared { write, clear }))
    }

    pub(super) async fn finish_protected_write(
        &self,
        saved: Result<Project, ApplicationError>,
        prepared: Option<Prepared>,
    ) -> Result<ProjectResponse, ApplicationError> {
        let Some(Prepared { write, clear }) = prepared else {
            return saved.map(|project| Self::project_to_response(&project));
        };
        let publications = self.publications.as_ref().ok_or_else(unavailable)?;
        let project = match saved {
            Ok(project) => project,
            Err(error) => {
                publications.cancel(&write).await;
                return Err(error);
            }
        };
        if project.id != write.project
            || project.owner_id != write.organization
            || project.revision != write.revision
            || project.protected
                != Some(ProtectedContent {
                    record: write.record,
                    revision: write.revision,
                })
        {
            return Err(unavailable());
        }
        publications.deliver(&write, true).await?;
        Ok(Self::response(&project, Some(clear)))
    }

    pub(super) async fn private_text(
        &self,
        project: &Project,
        actor: Option<&PrincipalRef>,
    ) -> Result<Option<Text>, ApplicationError> {
        if project.owner_type == OwnerType::Personal {
            return Ok(None);
        }
        let actor = actor.ok_or_else(|| {
            Self::permission_denied("Authentication required for protected content")
        })?;
        let key = project.protected.ok_or_else(unavailable)?;
        if project.visibility == Visibility::Public
            || project.name != PROTECTED_LABEL
            || project.description.is_some()
            || key.record.is_nil()
            || !(0..=project.revision).contains(&key.revision)
        {
            return Err(unavailable());
        }
        let custody = self.custody.as_ref().ok_or_else(unavailable)?;
        let payload = Zeroizing::new(
            custody
                .recover(scope(project, key.revision, actor), key.record)
                .await
                .map_err(|_| unavailable())?,
        );
        let text: Text = serde_json::from_str(&payload).map_err(|_| unavailable())?;
        if text.name.trim().is_empty()
            || text.name.len() > 255
            || text.description.as_ref().is_some_and(|s| s.len() > 1000)
        {
            return Err(unavailable());
        }
        Ok(Some(text))
    }

    pub(super) async fn for_edit(
        &self,
        project: &mut Project,
        actor: &PrincipalRef,
    ) -> Result<(), ApplicationError> {
        self.require_edit(project, actor).await?;
        if let Some(mut text) = self.private_text(project, Some(actor)).await? {
            project.name = std::mem::take(&mut text.name);
            project.description = text.description.take();
        }
        Ok(())
    }

    pub(super) async fn lifecycle_text(
        &self,
        project: &Project,
        actor: &PrincipalRef,
    ) -> Result<Option<Text>, ApplicationError> {
        let subject = self.access.subject(actor)?;
        if self
            .decision(project, Some(actor), super::Permission::Write)
            .await?
            == super::DirectoryVerdict::Denied
        {
            return Err(Self::permission_denied("Organization access withdrawn"));
        }
        super::require_project_mutation_actor(
            project,
            &subject,
            &self.member_service,
            &self.access.checker,
        )
        .await?;
        self.private_text(project, Some(actor)).await
    }

    pub(super) fn response(project: &Project, content: Option<Text>) -> ProjectResponse {
        let mut response = Self::project_to_response(project);
        if let Some(mut text) = content {
            response.name = std::mem::take(&mut text.name);
            response.description = text.description.take();
        }
        response
    }

    pub(super) async fn readable(
        &self,
        project: &Project,
        actor: Option<&PrincipalRef>,
    ) -> Result<ProjectResponse, ApplicationError> {
        self.read_project(project, actor).await?;
        Ok(Self::response(
            project,
            self.private_text(project, actor).await?,
        ))
    }

    pub(super) async fn authorized_page(
        &self,
        mut filters: ProjectListFilters,
        actor: Option<&PrincipalRef>,
        term: Option<&str>,
    ) -> Result<ProjectListResponse, ApplicationError> {
        const BATCH: u32 = 64;
        let page = filters.page;
        let start = u64::from(page) * u64::from(filters.page_size);
        let end = start + u64::from(filters.page_size);
        let scoped = filters.owner_id.is_some();
        let mut data = Vec::new();
        let mut count = 0_u64;
        let mut candidates = 0_u64;
        filters.page = 0;
        filters.page_size = BATCH;
        loop {
            let rows = self.project_service.list_projects(filters.clone()).await?;
            let last = rows.len() < BATCH as usize;
            for project in rows {
                // SQL restricts independent and mapped candidates. Recheck
                // current authority before any limit, disclosure or count.
                if project.owner_type == OwnerType::Organization
                    && self.read_project(&project, actor).await.is_err()
                {
                    continue;
                }
                if term.is_some() && candidates >= u64::from(SEARCH_LIMIT) {
                    return Err(ApplicationError::Validation(
                        "Narrow your project search".into(),
                    ));
                }
                let text = match self.private_text(&project, actor).await {
                    Ok(text) => text,
                    Err(ApplicationError::ProtectedContentUnavailable) if scoped => {
                        return Err(unavailable())
                    }
                    Err(_) => continue,
                };
                candidates += 1;
                let name = text.as_ref().map_or(&project.name, |text| &text.name);
                if term.is_some_and(|term| !name.contains(term)) {
                    continue;
                }
                if (start..end).contains(&count) {
                    data.push(Self::response(&project, text));
                }
                count += 1;
            }
            if last {
                break;
            }
            filters.page = filters.page.checked_add(1).ok_or_else(unavailable)?;
        }
        let more = page < u32::MAX && count > end;
        let cursor = more.then(|| (page + 1).to_string());
        let total = i64::try_from(count).map_err(|_| unavailable())?;
        Ok(ProjectListResponse {
            data,
            pagination: PaginationResponse::new(cursor, more, Some(total)),
        })
    }
}
