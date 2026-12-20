//! Resolve the project's current owner on the local writer, then consult Hive
//! outside every permission cache. A caller never supplies the owning organization.
use async_trait::async_trait;
use manifesto_domain::{DirectoryVerdict, DomainError, OrganizationDirectory};
use reqwest::{header::HeaderValue, redirect::Policy, Client, Identity, StatusCode, Url};
use rustycog::permission::{
    Permission, PermissionChecker, PrincipalRef, ResourceRef, Subject, SubjectKind,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use std::{fs::File, io::Read, sync::Arc, time::Duration};
use uuid::Uuid;

fn unavailable<T>(_: T) -> DomainError {
    DomainError::internal_error("Organization directory decision unavailable")
}

/// Authoritative project owner lookup for the HTTP authorization path.
pub struct ProjectDirectoryChecker {
    /// Manifesto writer, independent of the permission projection.
    pub db: Arc<DatabaseConnection>,
    /// Private Hive client.
    pub directory: Arc<dyn OrganizationDirectory>,
    /// Existing direct, inherited and public grant decisions.
    pub independent: Arc<dyn PermissionChecker>,
}

impl ProjectDirectoryChecker {
    async fn owner(&self, project: Uuid) -> Result<Option<Uuid>, DomainError> {
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT owner_type,owner_id FROM projects WHERE id=$1",
                [project.into()],
            ))
            .await
            .map_err(unavailable)?;
        let Some(row) = row else { return Ok(None) };
        let kind: String = row.try_get("", "owner_type").map_err(unavailable)?;
        match kind.as_str() {
            "organization" => Ok(Some(row.try_get("", "owner_id").map_err(unavailable)?)),
            "personal" => Ok(None),
            _ => Err(unavailable(())),
        }
    }
}

#[async_trait]
impl PermissionChecker for ProjectDirectoryChecker {
    async fn check(
        &self,
        subject: Subject,
        action: Permission,
        resource: ResourceRef,
    ) -> Result<bool, DomainError> {
        if resource.object_type == "project" && !subject.is_wildcard() {
            let SubjectKind::Principal(actor) = &subject.kind else {
                return Ok(false);
            };
            if actor.subject != subject.user_id {
                return Ok(false);
            }
            if let Some(org) = self.owner(resource.object_id).await? {
                match self
                    .directory
                    .decision(org, actor, Some(resource.object_id), action)
                    .await
                {
                    Ok(DirectoryVerdict::Independent) => (),
                    Ok(DirectoryVerdict::Mapped) => {
                        return Ok(matches!(action, Permission::Read | Permission::Write))
                    }
                    Ok(DirectoryVerdict::Denied) | Err(_) => return Ok(false),
                }
            }
        }
        self.independent.check(subject, action, resource).await
    }
}

/// Private HTTPS client with a dedicated trust store and a client identity.
pub struct HttpOrganizationDirectory {
    client: Client,
    endpoint: Url,
    token: HeaderValue,
}

fn file(path: &str, max: u64) -> Result<Vec<u8>, DomainError> {
    let file = File::open(path).map_err(unavailable)?;
    if !file.metadata().map_err(unavailable)?.is_file() {
        return Err(unavailable(()));
    }
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(unavailable)?;
    if bytes.is_empty() || bytes.len() as u64 > max {
        return Err(unavailable(()));
    }
    Ok(bytes)
}

impl HttpOrganizationDirectory {
    /// # Errors
    /// Refuses untrusted destinations, invalid TLS inputs and weak credentials.
    pub fn new(
        origin: &str,
        ca_file: &str,
        identity_file: &str,
        token_file: &str,
    ) -> Result<Self, DomainError> {
        let mut endpoint = Url::parse(origin).map_err(unavailable)?;
        if endpoint.scheme() != "https"
            || !endpoint.has_host()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.path() != "/"
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err(unavailable(()));
        }
        endpoint.set_path("/hive/internal/directory/v1/project-access");
        let identity = Identity::from_pem(&file(identity_file, 65536)?).map_err(unavailable)?;
        let roots =
            reqwest::Certificate::from_pem_bundle(&file(ca_file, 65536)?).map_err(unavailable)?;
        if roots.is_empty() {
            return Err(unavailable(()));
        }
        let raw = String::from_utf8(file(token_file, 258)?).map_err(unavailable)?;
        let token = raw.trim_end_matches(['\r', '\n']);
        if !(43..=256).contains(&token.len()) || !token.bytes().all(|v| v.is_ascii_graphic()) {
            return Err(unavailable(()));
        }
        let mut token = HeaderValue::from_str(token).map_err(unavailable)?;
        token.set_sensitive(true);
        let mut builder = Client::builder()
            .use_rustls_tls()
            .https_only(true)
            .no_proxy()
            .tls_built_in_root_certs(false)
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(8))
            .identity(identity);
        for root in roots {
            builder = builder.add_root_certificate(root);
        }
        Ok(Self {
            client: builder.build().map_err(unavailable)?,
            endpoint,
            token,
        })
    }
}

#[async_trait]
impl OrganizationDirectory for HttpOrganizationDirectory {
    async fn decision(
        &self,
        organization: Uuid,
        actor: &PrincipalRef,
        project: Option<Uuid>,
        action: Permission,
    ) -> Result<DirectoryVerdict, DomainError> {
        actor.validate().map_err(unavailable)?;
        let mut response = self.client.post(self.endpoint.clone())
            .header("x-hive-directory-decision", self.token.clone())
            .json(&serde_json::json!({"organization":organization,"actor":actor,"project":project,"action":action}))
            .send().await.map_err(unavailable)?;
        if response.status() != StatusCode::OK {
            return Err(unavailable(()));
        }
        let mut bytes = Vec::new();
        while let Some(part) = response.chunk().await.map_err(unavailable)? {
            if part.len() > 64 - bytes.len() {
                return Err(unavailable(()));
            }
            bytes.extend_from_slice(&part);
        }
        serde_json::from_slice(&bytes).map_err(unavailable)
    }
}
