//! Project ACLs are resolved before opening a record. The project writer and
//! event constructors see only the fixed label and immutable reference.
use super::{
    ApplicationError, OwnerType, PaginationResponse, PrincipalRef, Project, ProjectListFilters,
    ProjectListResponse, ProjectResponse, ProjectUseCaseImpl, Visibility,
};
use manifesto_domain::{
    entity::project::{ProtectedContent, PROTECTED_LABEL},
    ProjectCustody, ProjectScope,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use zeroize::Zeroizing;

const SEARCH_LIMIT: u32 = 256;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Text {
    name: String,
    description: Option<String>,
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

    pub(super) async fn protect(
        &self,
        project: &mut Project,
        actor: &PrincipalRef,
    ) -> Result<Option<Text>, ApplicationError> {
        if project.owner_type == OwnerType::Personal {
            return Ok(None);
        }
        if project.visibility == Visibility::Public {
            return Err(ApplicationError::Validation(
                "Organization content cannot be published publicly".into(),
            ));
        }
        let custody = self.custody.as_ref().ok_or_else(unavailable)?;
        let clear = Text {
            name: std::mem::replace(&mut project.name, PROTECTED_LABEL.to_owned()),
            description: project.description.take(),
        };
        let payload = Zeroizing::new(serde_json::to_string(&clear).map_err(|_| unavailable())?);
        let record = custody
            .store(scope(project, project.revision, actor), &payload)
            .await
            .map_err(|_| unavailable())?;
        if record.is_nil() {
            return Err(unavailable());
        }
        project.protected = Some(ProtectedContent {
            record,
            revision: project.revision,
        });
        Ok(Some(clear))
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
        if let Some(text) = self.private_text(project, Some(actor)).await? {
            project.name = text.name;
            project.description = text.description;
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
        if let Some(text) = content {
            response.name = text.name;
            response.description = text.description;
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

    pub(super) async fn visible_page(
        &self,
        projects: &[Project],
        actor: Option<&PrincipalRef>,
        scoped: bool,
    ) -> Result<Vec<ProjectResponse>, ApplicationError> {
        let mut data = Vec::with_capacity(projects.len());
        for project in projects {
            if project.owner_type == OwnerType::Personal {
                data.push(Self::project_to_response(project));
                continue;
            }
            match self.readable(project, actor).await {
                Ok(response) => data.push(response),
                Err(ApplicationError::ProtectedContentUnavailable) if scoped => {
                    return Err(unavailable())
                }
                // A denied or unavailable organization must not disclose a hit
                // or hide results belonging to a different authority.
                Err(_) => (),
            }
        }
        Ok(data)
    }

    pub(super) async fn search_authorized(
        &self,
        mut filters: ProjectListFilters,
        actor: Option<&PrincipalRef>,
        term: &str,
    ) -> Result<ProjectListResponse, ApplicationError> {
        if term.len() > 255 {
            return Err(ApplicationError::Validation(
                "Search term is too long".into(),
            ));
        }
        let page = filters.page;
        let start = filters.page.saturating_mul(filters.page_size) as usize;
        let limit = filters.page_size as usize;
        let scoped = filters.owner_id.is_some();
        filters.page = 0;
        filters.page_size = SEARCH_LIMIT + 1;
        let projects = self.project_service.list_projects(filters).await?;
        if projects.len() > SEARCH_LIMIT as usize {
            return Err(ApplicationError::Validation(
                "Narrow your project search".into(),
            ));
        }
        let matches: Vec<_> = self
            .visible_page(&projects, actor, scoped)
            .await?
            .into_iter()
            .filter(|item| item.name.contains(term))
            .collect();
        let count = i64::try_from(matches.len()).map_err(|_| unavailable())?;
        let more = start.saturating_add(limit) < matches.len();
        let cursor = more.then(|| page.saturating_add(1).to_string());
        Ok(ProjectListResponse {
            data: matches.into_iter().skip(start).take(limit).collect(),
            pagination: PaginationResponse::new(cursor, more, Some(count)),
        })
    }
}
