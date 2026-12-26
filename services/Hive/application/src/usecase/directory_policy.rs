//! Effective access is decided at use time outside the `OpenFGA` cache.
use super::directory_enrollment::DirectoryEnrollmentCoordinator;
use crate::organization_admission::{Operation, Refusal, SharedBudget};
use async_trait::async_trait;
use hive_domain::port::{
    directory::{
        decide, project_reads, Action, DirectoryClient, LinkLookup, Managed, Management, Person,
        Preview, ProjectReads, Proposal, RecoveryTarget, Reply, Request, Reviewer, Rule,
        RuleChange, Scope, TargetEvidence, Verdict,
    },
    repository::directory_enrollment::{
        DirectoryPolicyRepository, EnrollmentError as Error, EnrollmentPhase, EnrollmentRequest,
    },
};
use rustycog::{
    core::error::DomainError,
    permission::{
        Permission, PermissionChecker, PrincipalPolicy, PrincipalRef, ResourceRef, Subject,
        SubjectKind,
    },
};
use std::sync::Arc;
use uuid::Uuid;

/// Both independent capabilities are required for an active enrollment.
pub struct Peers {
    pub coordinator: Arc<DirectoryEnrollmentCoordinator>,
    pub directory: Arc<dyn DirectoryClient>,
}

/// Used by browser administration and by the permission decorator.
pub struct DirectoryPolicy {
    pub budget: SharedBudget,
    pub writer: Arc<dyn DirectoryPolicyRepository>,
    pub peers: Option<Peers>,
    pub uncached: Arc<dyn PermissionChecker>,
    pub policy: Arc<PrincipalPolicy>,
}

/// Browser administration can be refused independently of its authorization.
/// Internal directory decisions continue to return only enrollment errors.
#[derive(Debug, thiserror::Error)]
pub enum AdministrationError {
    #[error(transparent)]
    Enrollment(#[from] Error),
    #[error(transparent)]
    Admission(#[from] Refusal),
}

pub enum DirectoryStatus {
    Enrollment(Option<hive_domain::port::directory::Reservation>),
    Published(Box<Reply>, Vec<Rule>, bool),
}

impl DirectoryPolicy {
    pub(crate) async fn administrator(&self, actor: &PrincipalRef, org: Uuid) -> Result<(), Error> {
        let subject =
            Subject::from_principal(actor.clone(), &self.policy).map_err(|_| Error::Denied)?;
        if !self
            .uncached
            .check(
                subject,
                Permission::Admin,
                ResourceRef::new("organization", org),
            )
            .await
            .map_err(|_| Error::Unavailable)?
        {
            return Err(Error::Denied);
        }
        self.writer.admin(actor, org).await
    }

    /// Reserve, close IAM, recheck the grant and consume one approved claim.
    ///
    /// # Errors
    /// Unconfirmed transitions stay pending, including a lost reply.
    pub async fn enroll(
        &self,
        actor: &PrincipalRef,
        request: EnrollmentRequest,
    ) -> Result<Managed, AdministrationError> {
        let org = request.organization_id;
        let peers = self.peers.as_ref().ok_or(Error::Unavailable)?;
        self.administrator(actor, org).await?;
        let scope = Scope {
            organization: org,
            population: request.binding_id,
            source: request.profile_id,
        };
        if let Management::Managed(current) = self.writer.management(org).await? {
            if current.intent.enrollment_id != request.enrollment_id
                || current.binding.scope != scope
            {
                return Err(Error::Conflict.into());
            }
            self.allowed_admin(actor, &current).await?;
            self.budget.charge(org, Operation::Write).await?;
            return Ok(current);
        }
        self.budget.charge(org, Operation::Write).await?;
        let profile = peers
            .directory
            .execute(&Request::new(scope, Action::Inspect))
            .await?;
        if profile.binding.scope != scope
            || !profile.binding.enabled
            || profile.binding.config != 1
            || profile.binding.epoch != 1
            || profile.binding.fingerprint == [0; 32]
            || profile.connection.is_some() != profile.login_issuer.is_some()
        {
            return Err(Error::Conflict.into());
        }
        let reservation = peers
            .coordinator
            .writer
            .reserve_enrollment(actor, request)
            .await?;
        let closed = peers.coordinator.resume(reservation.fence).await?;
        if closed.phase != EnrollmentPhase::IamFenced || closed.fence != reservation.fence {
            return Err(Error::Unavailable.into());
        }
        let intent = hive_domain::port::directory::Intent {
            enrollment_id: closed.fence.enrollment_id,
            intent_fingerprint: closed.fence.intent_fingerprint,
        };
        let selected = Managed {
            binding: profile.binding,
            intent,
            connection: profile.connection,
            login_issuer: profile.login_issuer,
        };
        self.administrator(actor, org).await?;
        let action = Action::Enroll {
            intent,
            issuer: actor.issuer.clone(),
            subject: actor.subject,
        };
        let result = peers
            .directory
            .execute(&Request::new(scope, action))
            .await?;
        if !result.confirms(&selected) {
            return Err(Error::Conflict.into());
        }
        self.writer.finish(actor, request, &selected).await?;
        Ok(selected)
    }

    async fn source(&self, managed: &Managed, action: Action) -> Result<Reply, Error> {
        let peers = self.peers.as_ref().ok_or(Error::Unavailable)?;
        let request = Request::new(managed.binding.scope, action);
        let reply = peers.directory.execute(&request).await?;
        if !reply.confirms(managed) {
            return Err(Error::Unavailable);
        }
        Ok(reply)
    }

    async fn person(
        &self,
        actor: &PrincipalRef,
        managed: &Managed,
    ) -> Result<Option<Person>, Error> {
        Ok(self
            .observation(actor, managed)
            .await?
            .map(|(person, _)| person))
    }

    async fn observation(
        &self,
        actor: &PrincipalRef,
        managed: &Managed,
    ) -> Result<Option<(Person, TargetEvidence)>, Error> {
        Subject::from_principal(actor.clone(), &self.policy).map_err(|_| Error::Denied)?;
        let org = managed.binding.scope.organization;
        let evidence = match (managed.connection, &managed.login_issuer) {
            (None, None) => None,
            (Some(connection_id), Some(issuer)) => {
                let peers = self.peers.as_ref().ok_or(Error::Unavailable)?;
                peers
                    .coordinator
                    .iam
                    .confirmed_link(LinkLookup {
                        organization_id: org,
                        enrollment_id: managed.intent.enrollment_id,
                        connection_id,
                        provider_issuer: issuer.clone(),
                        issuer: actor.issuer.clone(),
                        subject: actor.subject,
                    })
                    .await?
            }
            _ => return Err(Error::Unavailable),
        };
        let association = self
            .writer
            .association(actor, org, evidence.as_ref().map(|link| link.revision))
            .await?;
        let prior = association.and_then(|a| a.person);
        let action = Action::Access {
            subject_digest: evidence.as_ref().map(|e| e.subject_digest.clone()),
            prior,
            target: association.map(|a| a.target),
        };
        let reply = self.source(managed, action).await?;
        let Some(person) = reply.person else {
            return if prior.is_none() {
                Ok(None)
            } else {
                Err(Error::Unavailable)
            };
        };
        if person.id.is_nil()
            || prior.is_some_and(|id| id != person.id)
            || (person.matched && evidence.is_none())
            || (!person.matched && prior.is_none())
        {
            return Err(Error::Denied);
        }
        if person.matched && prior.is_none() {
            let link = evidence.ok_or(Error::Unavailable)?;
            self.writer
                .remember(actor, org, person.id, link.revision)
                .await?;
        }
        Ok(Some((
            person,
            association.ok_or(Error::Unavailable)?.target,
        )))
    }

    async fn allowed_admin(&self, actor: &PrincipalRef, managed: &Managed) -> Result<(), Error> {
        if self
            .person(actor, managed)
            .await?
            .is_some_and(|p| p.blocked)
        {
            return Err(Error::Denied);
        }
        Ok(())
    }

    async fn manage(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
    ) -> Result<Managed, AdministrationError> {
        self.administrator(actor, org).await?;
        let Management::Managed(managed) = self.writer.management(org).await? else {
            return Err(Error::Conflict.into());
        };
        self.allowed_admin(actor, &managed).await?;
        self.budget.charge(org, Operation::Write).await?;
        Ok(managed)
    }

    /// # Errors
    /// Requires a live, issuer-qualified administrator and the exact enrollment.
    pub async fn report(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
        pull: bool,
        operation: Operation,
    ) -> Result<DirectoryStatus, AdministrationError> {
        self.administrator(actor, org).await?;
        if self.peers.is_none() {
            return Err(Error::Unavailable.into());
        }
        let management = self.writer.management(org).await?;
        if let Management::Managed(managed) = &management {
            self.allowed_admin(actor, managed).await?;
        }
        self.budget.charge(org, operation).await?;
        let managed = match management {
            Management::Local if !pull => return Ok(DirectoryStatus::Enrollment(None)),
            Management::Pending(intent) if !pull => {
                return Ok(DirectoryStatus::Enrollment(Some(intent)))
            }
            Management::Managed(grant) => grant,
            _ => return Err(Error::Conflict.into()),
        };
        let report = self
            .source(&managed, if pull { Action::Pull } else { Action::Report })
            .await?;
        self.allowed_admin(actor, &managed).await?;
        Ok(DirectoryStatus::Published(
            Box::new(report),
            self.writer.rules(org).await?,
            self.writer.outstanding_permit(org).await?.is_some(),
        ))
    }

    /// # Errors
    /// Rules must reference a live group and the preview's exact publication.
    pub async fn change(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
        change: RuleChange,
    ) -> Result<Rule, AdministrationError> {
        let managed = self.manage(actor, org).await?;
        let report = self.source(&managed, Action::Report).await?;
        if let RuleChange::Preview(mapping) = &change {
            if !report.groups.iter().any(|g| g.id == mapping.group_id) {
                return Err(Error::Conflict.into());
            }
        }
        self.allowed_admin(actor, &managed).await?;
        self.writer
            .change(actor, org, report.revision, change)
            .await
            .map_err(Into::into)
    }

    /// # Errors
    /// A failed evidence read cannot be reported as a completed withdrawal.
    pub async fn withdrawal(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
        target: &PrincipalRef,
    ) -> Result<Option<Person>, AdministrationError> {
        let managed = self.manage(actor, org).await?;
        self.person(target, &managed).await.map_err(Into::into)
    }

    async fn reviewer(&self, actor: &PrincipalRef, org: Uuid) -> Result<Reviewer, Error> {
        Ok(Reviewer {
            issuer: actor.issuer.clone(),
            subject: actor.subject,
            person: self
                .writer
                .association(actor, org, None)
                .await?
                .and_then(|a| a.person),
        })
    }

    async fn recovery_target(
        &self,
        actor: &PrincipalRef,
        managed: &Managed,
    ) -> Result<RecoveryTarget, Error> {
        let (person, association) = self
            .observation(actor, managed)
            .await?
            .filter(|(p, _)| p.active && p.blocked && p.matched)
            .ok_or(Error::Conflict)?;
        Ok(RecoveryTarget {
            person: person.id,
            association,
        })
    }

    /// # Errors
    /// Rejects an unknown, unlinked or ineligible recovery. Only the source
    /// writer can select a staged empty snapshot or newer active observation.
    pub async fn review(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
        target: Option<&PrincipalRef>,
    ) -> Result<Preview, AdministrationError> {
        let managed = self.manage(actor, org).await?;
        let recovery = if let Some(target) = target {
            Some(self.recovery_target(target, &managed).await?)
        } else {
            None
        };
        let proposal =
            recovery.map_or(Proposal::Empty, |t| Proposal::Recovery { person: t.person });
        let reviewer = self.reviewer(actor, org).await?;
        let reply = self
            .source(&managed, Action::Review { reviewer, proposal })
            .await?;
        let preview = reply
            .preview
            .filter(|p| {
                !p.id.is_nil()
                    && p.revision == reply.revision
                    && p.affected > 0
                    && (target.is_none() || p.affected == 1)
            })
            .ok_or(Error::Unavailable)?;
        self.writer
            .save_review(actor, org, preview.id, recovery)
            .await?;
        Ok(preview)
    }

    async fn retire(&self, managed: &Managed, permit: Uuid) -> Result<Option<u64>, Error> {
        let reply = self.source(managed, Action::Retire { permit }).await?;
        if reply.permit != Some(permit)
            || reply.applied.is_some_and(|n| n == 0 || n > reply.revision)
        {
            return Err(Error::Unavailable);
        }
        self.writer
            .release_permit(managed.binding.scope.organization, permit)
            .await?;
        Ok(reply.applied)
    }

    /// # Errors
    /// A lost reply leaves the grant pinned until the source confirms its
    /// exact outcome. A second administrator may retire an abandoned permit.
    pub async fn settle(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
    ) -> Result<Option<u64>, AdministrationError> {
        let managed = self.manage(actor, org).await?;
        let permit = self
            .writer
            .outstanding_permit(org)
            .await?
            .ok_or(Error::Conflict)?;
        self.retire(&managed, permit).await.map_err(Into::into)
    }

    /// # Errors
    /// Rejects stale reviews and mismatched receipts. The writer reserves
    /// the authenticated grant before the only call that can publish.
    pub async fn approve(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
        review_id: Uuid,
    ) -> Result<u64, AdministrationError> {
        let managed = self.manage(actor, org).await?;
        let reviewer = self.reviewer(actor, org).await?;
        if let Some((target, reviewed)) = self.writer.review_target(actor, org, review_id).await? {
            if self.recovery_target(&target, &managed).await? != reviewed {
                return Err(Error::Conflict.into());
            }
        }
        let permit = self.writer.reserve_permit(actor, org, review_id).await?;
        let action = Action::Approve {
            reviewer,
            review_id,
            permit,
        };
        let result = self.source(&managed, action).await;
        if let Ok(reply) = &result {
            if let Some(applied) = reply
                .applied
                .filter(|n| *n > 0 && *n == reply.revision && reply.permit == Some(permit))
            {
                self.writer.release_permit(org, permit).await?;
                return Ok(applied);
            }
        }
        // Resolve an uncertain commit or permanently invalidate the late
        // delivery before allowing the pinned grant to be changed.
        self.retire(&managed, permit)
            .await?
            .ok_or_else(|| result.err().unwrap_or(Error::Unavailable))
            .map_err(Into::into)
    }

    /// # Errors
    /// Unknown authority and unavailable evidence cannot result in an allow.
    pub async fn decision(
        &self,
        org: Uuid,
        actor: &PrincipalRef,
        project: Option<Uuid>,
        action: Permission,
    ) -> Result<Verdict, Error> {
        let Some((person, rules)) = self.current_access(org, actor).await? else {
            return Ok(Verdict::Denied);
        };
        Ok(decide(person.as_ref(), &rules, project, action))
    }

    /// # Errors
    /// An unavailable source cannot attest independent or mapped visibility.
    pub async fn project_reads(
        &self,
        org: Uuid,
        actor: &PrincipalRef,
    ) -> Result<ProjectReads, Error> {
        let Some((person, rules)) = self.current_access(org, actor).await? else {
            return Ok(None);
        };
        Ok(project_reads(person.as_ref(), &rules))
    }

    /// Resolve admitted project reads for a bounded batch of organizations in one call.
    ///
    /// Withdrawn or temporarily unavailable organizations are omitted fail-closed
    /// while unrelated owners stay available.
    ///
    /// # Errors
    /// Rejects an invalid actor principal.
    pub async fn project_reads_batch(
        &self,
        organizations: &[Uuid],
        actor: &PrincipalRef,
    ) -> Result<std::collections::BTreeMap<Uuid, std::collections::BTreeSet<Uuid>>, Error> {
        actor.validate().map_err(|_| Error::Denied)?;
        let unique: std::collections::BTreeSet<Uuid> = organizations
            .iter()
            .copied()
            .filter(|id| !id.is_nil())
            .collect();
        let mut scope = std::collections::BTreeMap::new();
        for org in unique {
            if let Ok(Some(projects)) = self.project_reads(org, actor).await {
                scope.insert(org, projects);
            }
        }
        Ok(scope)
    }

    async fn current_access(
        &self,
        org: Uuid,
        actor: &PrincipalRef,
    ) -> Result<Option<(Option<Person>, Vec<Rule>)>, Error> {
        actor.validate().map_err(|_| Error::Denied)?;
        let managed = match self.writer.management(org).await? {
            Management::Local => return Ok(Some((None, Vec::new()))),
            // Standalone Hive can preserve ordinary 404 and pending-deletion
            // responses while provisioning is disabled. Active peers cannot
            // authorize a missing project owner or a pending binding.
            Management::Missing | Management::Pending(_) if self.peers.is_none() => {
                return Ok(Some((None, Vec::new())));
            }
            Management::Missing | Management::Pending(_) => return Ok(None),
            Management::Managed(managed) => managed,
        };
        let person = self.person(actor, &managed).await?;
        let rules = if person
            .as_ref()
            .is_some_and(|p| p.matched && p.active && !p.blocked)
        {
            self.writer.rules(org).await?
        } else {
            Vec::new()
        };
        Ok(Some((person, rules)))
    }
}

#[async_trait]
impl hive_domain::port::directory::DirectoryAdmission for DirectoryPolicy {
    async fn admitted(&self, organization: Uuid, actor: &PrincipalRef) -> bool {
        matches!(
            self.decision(organization, actor, None, Permission::Read)
                .await,
            Ok(Verdict::Independent | Verdict::Mapped)
        )
    }
}

/// `OpenFGA` handles independent grants only after the current block check.
pub struct DirectoryChecker {
    pub policy: Arc<DirectoryPolicy>,
    pub independent: Arc<dyn PermissionChecker>,
}

#[async_trait]
impl PermissionChecker for DirectoryChecker {
    async fn check(
        &self,
        subject: Subject,
        action: Permission,
        resource: ResourceRef,
    ) -> Result<bool, DomainError> {
        if resource.object_type == "organization" {
            let SubjectKind::Principal(actor) = &subject.kind else {
                return Ok(false);
            };
            if actor.subject != subject.user_id {
                return Ok(false);
            }
            match self
                .policy
                .decision(resource.object_id, actor, None, action)
                .await
            {
                Ok(Verdict::Mapped) => return Ok(true),
                Ok(Verdict::Independent) => (),
                Ok(Verdict::Denied) | Err(_) => return Ok(false),
            }
        }
        self.independent.check(subject, action, resource).await
    }
}
