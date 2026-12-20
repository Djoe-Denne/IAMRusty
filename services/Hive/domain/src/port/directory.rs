//! Hive's directory evidence, policy and persistence boundaries (ADR 0420).

use super::repository::directory_enrollment::EnrollmentError;
use async_trait::async_trait;
use rustycog::permission::Permission;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Stable scope, independently resolved from the organization.
#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub organization: Uuid,
    pub population: Uuid,
    pub source: Uuid,
}

/// An exact confirmed source; never populated by a browser.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub scope: Scope,
    pub kind: SourceKind,
    pub fingerprint: [u8; 32],
    pub epoch: u64,
    pub config: u64,
    pub enabled: bool,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub enum SourceKind {
    Ldap,
    Ad,
    Scim,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub enrollment_id: Uuid,
    pub intent_fingerprint: [u8; 32],
}

/// Durable receipt binding the writer to the verified configuration.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Managed {
    pub binding: Binding,
    pub intent: Intent,
    pub connection: Option<Uuid>,
    pub login_issuer: Option<String>,
}

#[derive(Serialize)]
pub struct Reviewer {
    pub issuer: String,
    pub subject: Uuid,
    pub person: Option<Uuid>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Proposal {
    Empty,
    Recovery { person: Uuid },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    pub id: Uuid,
    pub revision: u64,
    pub affected: u64,
}

#[derive(Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Inspect,
    Enroll {
        intent: Intent,
        issuer: String,
        subject: Uuid,
    },
    Report,
    Pull,
    Review {
        reviewer: Reviewer,
        proposal: Proposal,
    },
    Approve {
        reviewer: Reviewer,
        review_id: Uuid,
        permit: Uuid,
    },
    Retire {
        permit: Uuid,
    },
    Access {
        subject_digest: Option<String>,
        prior: Option<Uuid>,
        target: Option<TargetEvidence>,
    },
}

/// Opaque reference to the precise Hive principal and last observed IAM revision.
#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
pub struct TargetEvidence {
    pub reference: Uuid,
    pub association_revision: u64,
}

/// Identity bound to a recovery preview. An empty snapshot has no such target.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct RecoveryTarget {
    pub person: Uuid,
    pub association: TargetEvidence,
}

#[derive(Clone, Copy)]
pub struct Association {
    pub target: TargetEvidence,
    pub person: Option<Uuid>,
}

#[derive(Serialize)]
pub struct Request {
    pub organization: Uuid,
    pub profile: Uuid,
    pub population: Uuid,
    pub action: Action,
}

impl Request {
    #[must_use]
    pub const fn new(scope: Scope, action: Action) -> Self {
        Self {
            organization: scope.organization,
            profile: scope.source,
            population: scope.population,
            action,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub id: Uuid,
    pub label: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub people: u64,
    pub groups: u64,
    pub edges: u64,
    pub withdrawals: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub revision: u64,
    pub counts: Counts,
    pub unresolved: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    pub id: Uuid,
    pub matched: bool,
    pub active: bool,
    pub blocked: bool,
    pub groups: std::collections::BTreeSet<Uuid>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub binding: Binding,
    pub connection: Option<Uuid>,
    pub login_issuer: Option<String>,
    pub enrollment: Option<Intent>,
    pub cursor: u64,
    pub revision: u64,
    pub report: Option<Report>,
    pub state: String,
    pub groups: Vec<Group>,
    pub person: Option<Person>,
    pub preview: Option<Preview>,
    pub permit: Option<Uuid>,
    pub applied: Option<u64>,
}

impl Reply {
    #[must_use]
    pub fn confirms(&self, current: &Managed) -> bool {
        self.binding.enabled
            && self.binding == current.binding
            && self.enrollment == Some(current.intent)
            && self.connection == current.connection
            && self.login_issuer == current.login_issuer
            && self
                .report
                .as_ref()
                .is_none_or(|r| r.revision == self.revision)
    }
}

/// Trusted, purpose-specific outbound port to `WorkConnect`.
#[async_trait]
pub trait DirectoryClient: Send + Sync {
    async fn execute(&self, request: &Request) -> Result<Reply, EnrollmentError>;
}

/// Check blocks for operations with independent authorization, such as a
/// membership listing or accepting an invitation token.
#[async_trait]
pub trait DirectoryAdmission: Send + Sync {
    async fn admitted(
        &self,
        organization: Uuid,
        actor: &rustycog::permission::PrincipalRef,
    ) -> bool;
}

/// IAM checks the exact enrollment and an explicitly linked person.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkLookup {
    pub organization_id: Uuid,
    pub enrollment_id: Uuid,
    pub connection_id: Uuid,
    pub provider_issuer: String,
    pub issuer: String,
    pub subject: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkEvidence {
    pub subject_digest: String,
    pub revision: i32,
}

/// Rules are additive and deliberately exclude membership administration.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    Write,
}

impl Access {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    pub group_id: Uuid,
    pub project_id: Option<Uuid>,
    pub access: Access,
}

#[derive(Serialize)]
pub struct Rule {
    pub id: Uuid,
    pub mapping: Mapping,
    pub revision: u64,
    pub confirmed: bool,
}

pub enum RuleChange {
    Preview(Mapping),
    Confirm(Uuid),
    Revoke(Uuid),
}

/// All group and direct reasons are evaluated against the current block.
#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Denied,
    Independent,
    Mapped,
}

/// One organization's current read support. `None` withdraws independent
/// access, while an empty set preserves only independent reasons.
pub type ProjectReads = Option<std::collections::BTreeSet<Uuid>>;

fn supports(person: &Person, rule: &Rule, action: Permission) -> bool {
    person.matched
        && person.active
        && !person.blocked
        && rule.confirmed
        && person.groups.contains(&rule.mapping.group_id)
        && matches!(
            (rule.mapping.access, action),
            (Access::Read, Permission::Read) | (Access::Write, Permission::Write)
        )
}

#[must_use]
pub fn project_reads(person: Option<&Person>, rules: &[Rule]) -> ProjectReads {
    let Some(person) = person else {
        return Some(std::collections::BTreeSet::new());
    };
    if person.blocked {
        return None;
    }
    Some(
        rules
            .iter()
            .filter(|rule| supports(person, rule, Permission::Read))
            .filter_map(|rule| rule.mapping.project_id)
            .collect(),
    )
}

#[must_use]
pub fn decide(
    person: Option<&Person>,
    rules: &[Rule],
    project: Option<Uuid>,
    action: Permission,
) -> Verdict {
    let Some(person) = person else {
        return Verdict::Independent;
    };
    if person.blocked {
        return Verdict::Denied;
    }
    let grants = rules
        .iter()
        .any(|rule| rule.mapping.project_id == project && supports(person, rule, action));
    if grants {
        Verdict::Mapped
    } else {
        Verdict::Independent
    }
}

/// Safe references for retrying the original enrollment after an interrupted return.
#[derive(Clone, Copy, Serialize)]
pub struct Reservation {
    pub enrollment_id: Uuid,
    pub profile_id: Uuid,
    pub binding_id: Uuid,
}

/// Local and managed states are distinguished on the authoritative writer.
pub enum Management {
    Missing,
    Local,
    Pending(Reservation),
    Managed(Managed),
}

#[cfg(test)]
mod tests {
    use super::{decide, Access, Mapping, Person, Rule, Verdict};
    use rustycog::permission::Permission;
    use uuid::Uuid;

    #[test]
    fn preview_alone_grants_nothing_and_only_the_final_support_changes_the_decision() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let id = Uuid::new_v4();
        let project = Some(id);
        let mut person = Person {
            id: Uuid::new_v4(),
            active: true,
            matched: true,
            blocked: false,
            groups: [a, b].into(),
        };
        let mut rules = [a, b].map(|group_id| Rule {
            id: Uuid::new_v4(),
            revision: 1,
            confirmed: false,
            mapping: Mapping {
                group_id,
                project_id: project,
                access: Access::Read,
            },
        });
        let decision = |person: &Person, rules: &[Rule]| {
            let verdict = decide(Some(person), rules, project, Permission::Read);
            let reads = super::project_reads(Some(person), rules);
            assert_eq!(reads.is_none(), verdict == Verdict::Denied);
            assert_eq!(
                reads.is_some_and(|ids| ids.contains(&id)),
                verdict == Verdict::Mapped
            );
            verdict
        };
        assert!(decision(&person, &rules) == Verdict::Independent);
        for rule in &mut rules {
            rule.confirmed = true;
        }
        assert!(decision(&person, &rules) == Verdict::Mapped);
        assert!(decide(Some(&person), &rules, None, Permission::Read) == Verdict::Independent);
        assert!(decide(Some(&person), &rules, project, Permission::Admin) == Verdict::Independent);
        person.groups.remove(&a);
        assert!(decision(&person, &rules) == Verdict::Mapped);
        assert!(decision(&person, &rules[..1]) == Verdict::Independent);
        person.matched = false;
        assert!(decision(&person, &rules) == Verdict::Independent);
        person.blocked = true;
        assert!(decision(&person, &[]) == Verdict::Denied);
        person.matched = true;
        assert!(decision(&person, &rules) == Verdict::Denied);
    }
}
