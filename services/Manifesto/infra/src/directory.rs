//! Resolve the project's current owner on the local writer, then consult Hive
//! outside every permission cache. A caller never supplies the owning organization.
use async_trait::async_trait;
use manifesto_domain::{
    DirectoryVerdict, DomainError, MaterialPart, MaterialPurpose, OrganizationDirectory,
    ProjectCustody, ProjectScope,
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

/// Bind every replica on this writer to the same directory policy before serving requests.
///
/// # Errors
/// Rejects a missing schema, writer failure or conflict with an established mode.
pub async fn bind_directory_mode(
    db: &DatabaseConnection,
    uses_hive: bool,
) -> Result<(), DomainError> {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO manifesto_directory_mode(singleton, uses_hive) VALUES (true, $1)
         ON CONFLICT (singleton) DO NOTHING",
        [uses_hive.into()],
    ))
    .await
    .map_err(unavailable)?;
    // A separate statement observes the winner even when another replica
    // initialized the row concurrently. No startup path changes its mode.
    let current = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT uses_hive FROM manifesto_directory_mode WHERE singleton",
        ))
        .await
        .map_err(unavailable)?
        .ok_or_else(|| unavailable(()))?;
    if current
        .try_get::<bool>("", "uses_hive")
        .map_err(unavailable)?
        != uses_hive
    {
        return Err(DomainError::invalid_input(
            "Conflicting Manifesto directory mode",
        ));
    }
    Ok(())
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

pub(crate) enum ProjectOwner {
    Missing,
    Personal,
    Organization { id: Uuid, suspended: bool },
}

/// The permission path and the budget adapter use the same writer semantics.
pub(crate) async fn project_owner(
    db: &DatabaseConnection,
    project: Uuid,
) -> Result<ProjectOwner, DomainError> {
    if project.is_nil() {
        return Ok(ProjectOwner::Missing);
    }
    let txn = crate::repository::project_repository::begin_project_read_txn(db, project).await?;
    let row = txn
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT owner_type,owner_id,status FROM projects WHERE id=$1",
            [project.into()],
        ))
        .await
        .map_err(unavailable);
    let row = match row {
        Ok(row) => {
            txn.commit().await.map_err(unavailable)?;
            row
        }
        Err(err) => {
            let _ = txn.rollback().await;
            return Err(err);
        }
    };
    let Some(row) = row else {
        return Ok(ProjectOwner::Missing);
    };
    let kind: String = row.try_get("", "owner_type").map_err(unavailable)?;
    let id: Uuid = row.try_get("", "owner_id").map_err(unavailable)?;
    if id.is_nil() {
        return Err(unavailable(()));
    }
    match kind.as_str() {
        "organization" => {
            let status: String = row.try_get("", "status").map_err(unavailable)?;
            Ok(ProjectOwner::Organization {
                id,
                suspended: status == "suspended",
            })
        }
        "personal" => Ok(ProjectOwner::Personal),
        _ => Err(unavailable(())),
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
            let owner = project_owner(&self.db, resource.object_id).await?;
            if matches!(owner, ProjectOwner::Missing) {
                return Ok(false);
            }
            if let ProjectOwner::Organization { id: org, suspended } = owner {
                match self
                    .directory
                    .decision(org, actor, Some(resource.object_id), action)
                    .await
                {
                    Ok(DirectoryVerdict::Mapped) if !suspended => {
                        return Ok(matches!(action, Permission::Read | Permission::Write))
                    }
                    Ok(DirectoryVerdict::Independent | DirectoryVerdict::Mapped) => (),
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
            .timeout(manifesto_domain::PROJECT_CUSTODY_TIMEOUT)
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

    async fn resolve<T: serde::de::DeserializeOwned>(
        &self,
        endpoint: Url,
        input: serde_json::Value,
        limit: usize,
    ) -> Result<T, DomainError> {
        let mut response = self
            .client
            .post(endpoint)
            .header("x-hive-directory-decision", self.token.clone())
            .json(&input)
            .send()
            .await
            .map_err(unavailable)?;
        if response.status() != StatusCode::OK {
            return Err(unavailable(()));
        }
        let mut bytes = Vec::new();
        while let Some(part) = response.chunk().await.map_err(unavailable)? {
            if part.len() > limit - bytes.len() {
                return Err(unavailable(()));
            }
            bytes.extend_from_slice(&part);
        }
        serde_json::from_slice(&bytes).map_err(unavailable)
    }
}

#[async_trait]
impl OrganizationDirectory for HttpOrganizationDirectory {
    async fn project_reads(
        &self,
        organization: Uuid,
        actor: &PrincipalRef,
    ) -> Result<Option<std::collections::BTreeSet<Uuid>>, DomainError> {
        actor.validate().map_err(unavailable)?;
        let mut endpoint = self.endpoint.clone();
        endpoint.set_path("/hive/internal/directory/v1/project-reads");
        let input = serde_json::json!({"organization":organization, "actor":actor});
        // Hive permits at most 1024 confirmed rules per organization.
        let ids: Option<Vec<Uuid>> = self.resolve(endpoint, input, 40 * 1024).await?;
        ids.map(|ids| {
            if ids.len() > 1024 || ids.iter().any(Uuid::is_nil) {
                return Err(unavailable(()));
            }
            Ok(ids.into_iter().collect())
        })
        .transpose()
    }

    async fn project_reads_batch(
        &self,
        organizations: &[Uuid],
        actor: &PrincipalRef,
    ) -> Result<std::collections::BTreeMap<Uuid, std::collections::BTreeSet<Uuid>>, DomainError>
    {
        if organizations.is_empty() {
            return Ok(std::collections::BTreeMap::new());
        }
        actor.validate().map_err(unavailable)?;
        if organizations.len() > manifesto_domain::OWNER_BATCH
            || organizations.iter().any(Uuid::is_nil)
        {
            return Err(unavailable(()));
        }
        let requested: std::collections::BTreeSet<Uuid> = organizations.iter().copied().collect();
        let mut endpoint = self.endpoint.clone();
        endpoint.set_path("/hive/internal/directory/v1/project-reads-batch");
        let input = serde_json::json!({"organizations": organizations, "actor": actor});
        let raw: std::collections::BTreeMap<Uuid, Vec<Uuid>> =
            self.resolve(endpoint, input, 256 * 1024).await?;
        validate_batch_project_reads(&requested, raw)
    }

    async fn decision(
        &self,
        organization: Uuid,
        actor: &PrincipalRef,
        project: Option<Uuid>,
        action: Permission,
    ) -> Result<DirectoryVerdict, DomainError> {
        actor.validate().map_err(unavailable)?;
        let input = serde_json::json!({"organization":organization,"actor":actor,"project":project,"action":action});
        self.resolve(self.endpoint.clone(), input, 64).await
    }

    async fn is_organization_archived(&self, organization: Uuid) -> Result<bool, DomainError> {
        #[derive(serde::Deserialize)]
        struct Resp {
            archived: bool,
        }
        let mut endpoint = self.endpoint.clone();
        endpoint.set_path("/hive/internal/directory/v1/organization-status");
        let resp: Resp = self
            .resolve(
                endpoint,
                serde_json::json!({ "organization": organization }),
                256,
            )
            .await?;
        Ok(resp.archived)
    }

    async fn list_active_admins(
        &self,
        organization: Uuid,
    ) -> Result<Vec<manifesto_domain::OrgAdminCandidate>, DomainError> {
        #[derive(serde::Deserialize)]
        struct Resp {
            admins: Vec<manifesto_domain::OrgAdminCandidate>,
        }
        let mut endpoint = self.endpoint.clone();
        endpoint.set_path("/hive/internal/directory/v1/organization-admins");
        let resp: Resp = self
            .resolve(
                endpoint,
                serde_json::json!({ "organization": organization }),
                65_536,
            )
            .await?;
        Ok(resp.admins)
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
    Prepare {
        record: Uuid,
        payload: &'a str,
    },
    Settle {
        record: Uuid,
        committed: bool,
    },
    Recover {
        record: Uuid,
    },
    Append {
        parts: &'a [MaterialPart<'a>],
    },
    ReadPart {
        record: Uuid,
        purpose: MaterialPurpose,
    },
    EraseRecords {
        records: &'a [Uuid],
    },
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
    Prepared {
        record: Uuid,
    },
    Settled {
        record: Uuid,
        committed: bool,
    },
    Recovered {
        payload: String,
    },
    Appended {
        records: Vec<Uuid>,
    },
    Part {
        record: Uuid,
        purpose: MaterialPurpose,
        payload: String,
    },
    Erased {
        count: usize,
    },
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
    async fn prepare(
        &self,
        scope: ProjectScope<'_>,
        record: Uuid,
        payload: &str,
    ) -> Result<(), DomainError> {
        match self
            .execute(scope, Operation::Prepare { record, payload })
            .await?
        {
            Reply::Prepared { record: id } if !record.is_nil() && id == record => Ok(()),
            _ => Err(unavailable(())),
        }
    }
    async fn settle(
        &self,
        scope: ProjectScope<'_>,
        record: Uuid,
        committed: bool,
    ) -> Result<(), DomainError> {
        match self
            .execute(scope, Operation::Settle { record, committed })
            .await?
        {
            Reply::Settled {
                record: id,
                committed: decision,
            } if !record.is_nil() && id == record && decision == committed => Ok(()),
            _ => Err(unavailable(())),
        }
    }
    async fn recover(&self, scope: ProjectScope<'_>, record: Uuid) -> Result<String, DomainError> {
        match self.execute(scope, Operation::Recover { record }).await? {
            Reply::Recovered { payload } => Ok(payload),
            _ => Err(unavailable(())),
        }
    }

    async fn append(
        &self,
        scope: ProjectScope<'_>,
        parts: &[MaterialPart<'_>],
    ) -> Result<(), DomainError> {
        match self.execute(scope, Operation::Append { parts }).await? {
            Reply::Appended { records }
                if !records.is_empty()
                    && records.iter().all(|id| !id.is_nil())
                    && records.iter().copied().eq(parts.iter().map(|p| p.record)) =>
            {
                Ok(())
            }
            _ => Err(unavailable(())),
        }
    }

    async fn read_part(
        &self,
        scope: ProjectScope<'_>,
        record: Uuid,
        purpose: MaterialPurpose,
    ) -> Result<String, DomainError> {
        match self
            .execute(scope, Operation::ReadPart { record, purpose })
            .await?
        {
            Reply::Part {
                record: id,
                purpose: kind,
                payload,
            } if !record.is_nil() && id == record && kind == purpose => Ok(payload),
            _ => Err(unavailable(())),
        }
    }

    async fn erase_records(
        &self,
        scope: ProjectScope<'_>,
        records: &[Uuid],
    ) -> Result<usize, DomainError> {
        if records.is_empty() {
            return Ok(0);
        }
        let mut total = 0usize;
        for chunk in records.chunks(64) {
            match self
                .execute(scope, Operation::EraseRecords { records: chunk })
                .await?
            {
                Reply::Erased { count } => total = total.saturating_add(count),
                _ => return Err(unavailable(())),
            }
        }
        Ok(total)
    }
}

fn validate_batch_project_reads(
    requested: &std::collections::BTreeSet<Uuid>,
    raw: std::collections::BTreeMap<Uuid, Vec<Uuid>>,
) -> Result<std::collections::BTreeMap<Uuid, std::collections::BTreeSet<Uuid>>, DomainError> {
    let mut scope = std::collections::BTreeMap::new();
    for (org, ids) in raw {
        if !requested.contains(&org) || ids.len() > 1024 || ids.iter().any(Uuid::is_nil) {
            return Err(unavailable(()));
        }
        scope.insert(org, ids.into_iter().collect());
    }
    Ok(scope)
}

#[cfg(test)]
mod batch_validation_tests {
    use super::validate_batch_project_reads;
    use std::collections::{BTreeMap, BTreeSet};
    use uuid::Uuid;

    #[test]
    fn batch_response_validation_rejects_unrequested_orgs_nil_ids_and_overflows() {
        let org = Uuid::new_v4();
        let proj = Uuid::new_v4();
        let requested = BTreeSet::from([org]);

        let valid = validate_batch_project_reads(&requested, BTreeMap::from([(org, vec![proj])]))
            .expect("valid batch");
        assert_eq!(valid.get(&org), Some(&BTreeSet::from([proj])));

        assert!(validate_batch_project_reads(
            &requested,
            BTreeMap::from([(Uuid::new_v4(), vec![proj])])
        )
        .is_err());
        assert!(validate_batch_project_reads(
            &requested,
            BTreeMap::from([(org, vec![Uuid::nil()])])
        )
        .is_err());
        assert!(validate_batch_project_reads(
            &requested,
            BTreeMap::from([(org, (0..1025).map(|_| Uuid::new_v4()).collect())])
        )
        .is_err());
    }

    #[tokio::test]
    async fn project_owner_scopes_read_transaction_across_missing_personal_and_org(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use super::{project_owner, ProjectOwner};
        use sea_orm::{DbBackend, DbErr, MockDatabase};

        let proj = Uuid::new_v4();
        let org = Uuid::new_v4();
        let scope = vec![BTreeMap::from([(
            "project_scope".to_owned(),
            sea_orm::Value::from(proj.to_string()),
        )])];
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([scope.clone()])
            .append_query_results([Vec::<BTreeMap<String, sea_orm::Value>>::new()])
            .append_query_results([scope.clone()])
            .append_query_results([vec![BTreeMap::from([
                (
                    "owner_type".to_owned(),
                    sea_orm::Value::from("personal".to_owned()),
                ),
                ("owner_id".to_owned(), sea_orm::Value::from(org)),
                (
                    "status".to_owned(),
                    sea_orm::Value::from("active".to_owned()),
                ),
            ])]])
            .append_query_results([scope.clone()])
            .append_query_results([vec![BTreeMap::from([
                (
                    "owner_type".to_owned(),
                    sea_orm::Value::from("organization".to_owned()),
                ),
                ("owner_id".to_owned(), sea_orm::Value::from(org)),
                (
                    "status".to_owned(),
                    sea_orm::Value::from("suspended".to_owned()),
                ),
            ])]])
            .append_query_results([scope])
            .append_query_errors([DbErr::Custom("db down".into())])
            .into_connection();
        assert!(matches!(
            project_owner(&db, Uuid::nil()).await?,
            ProjectOwner::Missing
        ));
        assert!(matches!(
            project_owner(&db, proj).await?,
            ProjectOwner::Missing
        ));
        assert!(matches!(
            project_owner(&db, proj).await?,
            ProjectOwner::Personal
        ));
        assert!(matches!(
            project_owner(&db, proj).await?,
            ProjectOwner::Organization { id, suspended: true } if id == org
        ));
        assert!(project_owner(&db, proj).await.is_err());
        Ok(())
    }
}
