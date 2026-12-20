//! Resolve the project's current owner on the local writer, then consult Hive
//! outside every permission cache. A caller never supplies the owning organization.
use async_trait::async_trait;
use manifesto_domain::{
    DirectoryVerdict, DomainError, OrganizationDirectory, ProjectCustody, ProjectScope,
};
use reqwest::{header::HeaderValue, redirect::Policy, Client, Identity, StatusCode, Url};
use rustycog::permission::{
    Permission, PermissionChecker, PrincipalRef, ResourceRef, Subject, SubjectKind,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use std::{fs::File, io::Read, sync::Arc, time::Duration};
use uuid::Uuid;
use zeroize::Zeroizing;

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

fn credential(path: &str) -> Result<HeaderValue, DomainError> {
    let raw = Zeroizing::new(file(path, 258)?);
    let token = std::str::from_utf8(&raw)
        .map_err(unavailable)?
        .trim_end_matches(['\r', '\n']);
    if !(43..=256).contains(&token.len()) || !token.bytes().all(|v| v.is_ascii_graphic()) {
        return Err(unavailable(()));
    }
    let mut header = HeaderValue::from_str(token).map_err(unavailable)?;
    header.set_sensitive(true);
    Ok(header)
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
        let token = credential(token_file)?;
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

    /// # Errors
    /// Rejects missing or reused action credentials on the verified transport.
    pub fn custody(&self, path: &str) -> Result<HttpProjectCustody, DomainError> {
        let token = credential(path)?;
        if token == self.token {
            return Err(unavailable(()));
        }
        let mut endpoint = self.endpoint.clone();
        endpoint.set_path("/hive/internal/directory/v1/project-content");
        Ok(HttpProjectCustody {
            client: self.client.clone(),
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

/// Private action capability. No user cookie or principal credential is forwarded.
pub struct HttpProjectCustody {
    client: Client,
    endpoint: Url,
    token: HeaderValue,
}

#[derive(serde::Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Operation<'a> {
    Store { payload: &'a str },
    Recover { record: Uuid },
}

#[derive(serde::Serialize)]
struct Request<'a> {
    #[serde(flatten)]
    scope: ProjectScope<'a>,
    operation: Operation<'a>,
}

#[derive(serde::Deserialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
    Stored { record: Uuid },
    Recovered { payload: String },
}

impl HttpProjectCustody {
    async fn execute(
        &self,
        scope: ProjectScope<'_>,
        operation: Operation<'_>,
    ) -> Result<Reply, DomainError> {
        scope.actor.validate().map_err(unavailable)?;
        let mut response = self
            .client
            .post(self.endpoint.clone())
            .header("x-hive-project-custody", self.token.clone())
            .json(&Request { scope, operation })
            .send()
            .await
            .map_err(unavailable)?;
        if response.status() != StatusCode::OK
            || response
                .headers()
                .get("cache-control")
                .is_none_or(|header| header != "no-store")
        {
            return Err(unavailable(()));
        }
        let mut bytes = Zeroizing::new(Vec::new());
        while let Some(part) = response.chunk().await.map_err(unavailable)? {
            if part.len() > 16384 - bytes.len() {
                return Err(unavailable(()));
            }
            bytes.extend_from_slice(&part);
        }
        serde_json::from_slice(&bytes).map_err(unavailable)
    }
}

#[async_trait]
impl ProjectCustody for HttpProjectCustody {
    async fn store(&self, scope: ProjectScope<'_>, payload: &str) -> Result<Uuid, DomainError> {
        match self.execute(scope, Operation::Store { payload }).await? {
            Reply::Stored { record } if !record.is_nil() => Ok(record),
            _ => Err(unavailable(())),
        }
    }
    async fn recover(&self, scope: ProjectScope<'_>, record: Uuid) -> Result<String, DomainError> {
        match self.execute(scope, Operation::Recover { record }).await? {
            Reply::Recovered { payload } => Ok(payload),
            Reply::Stored { .. } => Err(unavailable(())),
        }
    }
}
