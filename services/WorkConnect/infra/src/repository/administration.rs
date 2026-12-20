//! Private writer operations for an organization whose admission is fenced in Hive.
mod approval;
mod view;

use super::{claims, publication, RunOutcome, Store};
use crate::{OpenLdapExport, RegistrationSecrets, SealedExport};
use async_trait::async_trait;
use serde::Deserialize;
use sqlx::{PgConnection, Row};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use uuid::Uuid;
use work_connect_configuration::{DirectoryExport, LoginBinding};
use work_connect_domain::{
    is_digest,
    provisioning::{
        administration::{matches_profile, Action, DirectoryOperations, Intent, Reply, Request},
        claim, Admin, AdminPrincipal, Authority, Binding, Claim, ConfigRevision, Epoch, Position,
        Reason, Scope, SourceKind, MAX_RECORDS,
    },
};
use zeroize::Zeroizing;

use claims::unavailable;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    binding: Binding,
    export_id: Uuid,
    position: Position,
    projection: [u8; 32],
}

struct Pull {
    reader: OpenLdapExport,
    manifest: PathBuf,
    last: Mutex<Option<Instant>>,
}

fn file(path: &Path, max: u64) -> Result<Vec<u8>, Reason> {
    let file = File::open(path).map_err(unavailable)?;
    if !file.metadata().map_err(unavailable)?.is_file() {
        return Err(Reason::Denied);
    }
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(unavailable)?;
    if bytes.is_empty() || bytes.len() as u64 > max {
        return Err(Reason::Denied);
    }
    Ok(bytes)
}

impl Pull {
    fn admit(&self) -> Result<(), Reason> {
        let mut last = self.last.lock().map_err(unavailable)?;
        if last.is_some_and(|at| at.elapsed() < Duration::from_secs(2)) {
            return Err(Reason::Unavailable);
        }
        *last = Some(Instant::now());
        drop(last);
        Ok(())
    }

    async fn manifest(&self, binding: Binding) -> Result<SealedExport, Reason> {
        let path = self.manifest.clone();
        let data = tokio::task::spawn_blocking(move || file(&path, 8192))
            .await
            .map_err(unavailable)??;
        let manifest: Manifest = serde_json::from_slice(&data).map_err(unavailable)?;
        if manifest.binding != binding || manifest.projection == [0; 32] {
            return Err(Reason::Denied);
        }
        Ok(SealedExport {
            binding,
            export_id: manifest.export_id,
            position: manifest.position,
            projection: manifest.projection,
        })
    }
}

struct Source {
    binding: Binding,
    login: Option<LoginBinding>,
    reader: Option<Pull>,
}

impl Source {
    fn reply(&self) -> Reply {
        Reply {
            binding: self.binding,
            connection: self.login.as_ref().map(|login| login.connection),
            login_issuer: self.login.as_ref().map(|login| login.issuer.clone()),
            enrollment: None,
            cursor: 0,
            revision: 0,
            report: None,
            groups: Vec::new(),
            person: None,
            preview: None,
            permit: None,
            applied: None,
            state: "configured".into(),
        }
    }

    fn validate(&self) -> Result<(), Reason> {
        if let Some(login) = &self.login {
            let issuer = url::Url::parse(&login.issuer).map_err(|_| Reason::Denied)?;
            if issuer.scheme() != "https"
                || !issuer.has_host()
                || issuer.password().is_some()
                || !issuer.username().is_empty()
                || issuer.query().is_some()
                || issuer.fragment().is_some()
                || login.issuer.len() > 1024
                || login.connection.is_nil()
                || (self.binding.kind != SourceKind::Scim && !login.correlations.is_empty())
                || login.correlations.len() > MAX_RECORDS
            {
                return Err(Reason::Denied);
            }
            let mut ids = HashSet::new();
            let mut subjects = HashSet::new();
            for item in &login.correlations {
                if item.key.is_nil()
                    || !is_digest(&item.subject_digest)
                    || !ids.insert(item.key)
                    || !subjects.insert(&item.subject_digest)
                {
                    return Err(Reason::Conflict);
                }
            }
        }
        Ok(())
    }
}

/// One startup catalogue with a process-wide limit on expensive source reads.
pub struct DirectoryWriter {
    store: Arc<Store>,
    sources: HashMap<Uuid, Source>,
    capacity: Semaphore,
}

impl DirectoryWriter {
    /// # Errors
    /// Rejects overlapping sources, duplicate secrets and incomplete registrations.
    pub fn new(
        store: Arc<Store>,
        pushes: Vec<(Binding, Option<LoginBinding>)>,
        exports: Vec<DirectoryExport>,
        secrets: &mut RegistrationSecrets,
    ) -> Result<Self, Reason> {
        let mut sources = HashMap::new();
        for (binding, login) in pushes {
            let source = Source {
                binding,
                login,
                reader: None,
            };
            source.validate()?;
            if sources.insert(binding.scope.organization, source).is_some() {
                return Err(Reason::Conflict);
            }
        }
        for item in exports {
            let binding = Binding {
                scope: Scope {
                    organization: item.organization,
                    source: item.source,
                    population: item.population,
                },
                kind: if item.active_directory {
                    SourceKind::Ad
                } else {
                    SourceKind::Ldap
                },
                fingerprint: item.fingerprint,
                epoch: Epoch(1),
                config: ConfigRevision(1),
                enabled: true,
            };
            let raw = Zeroizing::new(
                String::from_utf8(file(&item.password_file, 4098)?).map_err(unavailable)?,
            );
            let password = raw.trim_end_matches(['\r', '\n']);
            secrets.reserve(password).map_err(|_| Reason::Denied)?;
            let reader = OpenLdapExport::new(
                binding,
                url::Url::parse(&item.endpoint).map_err(unavailable)?,
                item.suffix,
                item.reader_dn,
                Zeroizing::new(password.into()),
                &file(&item.ca_file, 65536)?,
            )
            .map_err(|_| Reason::Denied)?;
            let source = Source {
                binding,
                login: item.login,
                reader: Some(Pull {
                    reader,
                    manifest: item.manifest_file,
                    last: Mutex::new(None),
                }),
            };
            source.validate()?;
            if sources.insert(item.organization, source).is_some() {
                return Err(Reason::Conflict);
            }
        }
        Ok(Self {
            store,
            sources,
            capacity: Semaphore::new(2),
        })
    }

    async fn claim(
        &self,
        profile: &Source,
        intent: Intent,
        actor: AdminPrincipal,
    ) -> Result<(), Reason> {
        let binding = profile.binding;
        let org = binding.scope.organization;
        if intent.enrollment_id.is_nil()
            || intent.intent_fingerprint == [0; 32]
            || binding.epoch != Epoch(1)
            || binding.config != ConfigRevision(1)
        {
            return Err(Reason::Denied);
        }
        let mut tx = self.store.0.begin().await.map_err(unavailable)?;
        claims::lock_organization(&mut tx, org).await?;
        let admin = Admin {
            organization: org,
            principal: actor,
            fence: 1,
        };
        let facts = claims::selection(&mut tx, admin, binding.scope.population).await?;
        if let Some(current) = facts.current {
            let (prior, reviewer) = enrollment(&mut tx, profile).await?;
            if prior != intent || reviewer != actor.as_bytes() || current.binding != binding {
                return Err(Reason::Conflict);
            }
        } else {
            let head = claim(
                &facts,
                Claim {
                    admin,
                    expected: ConfigRevision(0),
                    reviewed: None,
                    scope: binding.scope,
                    kind: binding.kind,
                    fingerprint: binding.fingerprint,
                },
            )?;
            if head.binding != binding {
                return Err(Reason::Denied);
            }
            claims::record_binding(&mut tx, &binding, admin).await?;
            claims::advance_head(&mut tx, &head).await?;
            sqlx::query("INSERT INTO work_connect_enrollments
                (organization_id,enrollment_id,intent_fingerprint,reviewer,login_connection,login_issuer)
                VALUES ($1,$2,$3,$4,$5,$6)")
                .bind(org).bind(intent.enrollment_id).bind(intent.intent_fingerprint.as_slice())
                .bind(actor.as_bytes()).bind(profile.login.as_ref().map(|s| s.connection))
                .bind(profile.login.as_ref().map(|s| s.issuer.as_str()))
                .execute(&mut *tx).await.map_err(unavailable)?;
        }
        tx.commit().await.map_err(unavailable)
    }

    async fn pull(&self, source: &Source, run: bool) -> Result<Option<&'static str>, Reason> {
        let Some(pull) = &source.reader else {
            return Ok(None);
        };
        let _slot = self.capacity.try_acquire().map_err(unavailable)?;
        let manifest = pull.manifest(source.binding).await?;
        let authority = Authority::Workload(source.binding);
        let status = if run {
            pull.admit()?;
            Some(
                self.store
                    .process_openldap_run(authority, &manifest, &pull.reader)
                    .await?,
            )
        } else {
            self.store
                .read_openldap_report(authority, &manifest)
                .await?
        };
        Ok(Some(match status.map(|value| value.outcome) {
            None | Some(RunOutcome::Ready) => "ready",
            Some(RunOutcome::Reading) => "reading",
            Some(RunOutcome::Incomplete(_)) => "incomplete",
            Some(RunOutcome::PendingReview(_)) => "review",
            Some(RunOutcome::Superseded | RunOutcome::Stale) => "stale",
            Some(RunOutcome::Published(_)) => "complete",
        }))
    }
}

async fn enrollment(db: &mut PgConnection, source: &Source) -> Result<(Intent, Vec<u8>), Reason> {
    let row = sqlx::query(
        "SELECT enrollment_id,intent_fingerprint,reviewer FROM work_connect_enrollments
        WHERE organization_id=$1 AND login_connection IS NOT DISTINCT FROM $2
        AND login_issuer IS NOT DISTINCT FROM $3",
    )
    .bind(source.binding.scope.organization)
    .bind(source.login.as_ref().map(|s| s.connection))
    .bind(source.login.as_ref().map(|s| s.issuer.as_str()))
    .fetch_optional(db)
    .await
    .map_err(unavailable)?
    .ok_or(Reason::Denied)?;
    let fingerprint: Vec<u8> = row.try_get("intent_fingerprint").map_err(unavailable)?;
    Ok((
        Intent {
            enrollment_id: row.try_get("enrollment_id").map_err(unavailable)?,
            intent_fingerprint: fingerprint.try_into().map_err(unavailable)?,
        },
        row.try_get("reviewer").map_err(unavailable)?,
    ))
}

#[async_trait]
impl DirectoryOperations for DirectoryWriter {
    async fn execute(&self, request: Request) -> Result<Reply, Reason> {
        let source = self
            .sources
            .get(&request.organization)
            .ok_or(Reason::Denied)?;
        if !matches_profile(source.binding, &request) {
            return Err(Reason::Denied);
        }
        let mut reply = source.reply();
        match &request.action {
            Action::Inspect => return Ok(reply),
            Action::Enroll {
                intent,
                issuer,
                subject,
            } => {
                if issuer.trim() != issuer || issuer.len() > 256 {
                    return Err(Reason::Denied);
                }
                let principal =
                    AdminPrincipal::from_verified(issuer, *subject).ok_or(Reason::Denied)?;
                self.claim(source, *intent, principal).await?;
            }
            Action::Pull | Action::Report => {
                if let Some(state) = self
                    .pull(source, matches!(request.action, Action::Pull))
                    .await?
                {
                    reply.state = state.into();
                }
            }
            Action::Review { .. } | Action::Approve { .. } | Action::Retire { .. } => {
                return approval::execute(&self.store, source, &request.action).await;
            }
            Action::Access { .. } => {}
        }
        let mut tx = self.store.0.begin().await.map_err(unavailable)?;
        let mut facts =
            publication::lock_pull(&mut tx, Authority::Workload(source.binding), source.binding)
                .await?;
        if facts.head.needs_cut || !facts.pending.is_empty() {
            return Err(Reason::Conflict);
        }
        reply.enrollment = Some(enrollment(&mut tx, source).await?.0);
        reply.revision = facts.head.revision.0;
        reply.cursor = facts.head.cursor.0;
        if source.reader.is_none() {
            reply.state = if reply.revision == 0 {
                "ready"
            } else {
                "complete"
            }
            .into();
        }
        if !matches!(request.action, Action::Enroll { .. }) {
            publication::read_view(&mut tx, &mut facts).await?;
            view::populate(&mut tx, source, &request.action, &facts, &mut reply).await?;
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(reply)
    }
}
