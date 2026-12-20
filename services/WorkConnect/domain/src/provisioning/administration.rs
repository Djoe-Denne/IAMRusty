//! Private provisioning capability. The peer authenticates the caller; the
//! writer owns the authoritative binding, observations and withdrawal history.

use super::{Binding, Report, Scope, SourceKind};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The immutable enrollment identity echoed by IAM after fencing administration.
#[derive(Clone, Copy, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    /// Hive operation identity.
    pub enrollment_id: Uuid,
    /// Digest of the reservation, actor and selected references.
    pub intent_fingerprint: [u8; 32],
}

/// Administrator authenticated and rechecked by Hive. A prior association
/// remains relevant even after removal of the login link.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reviewer {
    /// Full authority of the authenticated principal.
    pub issuer: String,
    /// Platform account at that authority.
    pub subject: Uuid,
    /// Current or previously established directory resource.
    pub person: Option<Uuid>,
}

/// References selected from a writer observation, never from imported names.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Proposal {
    /// Review the exact operator-mounted, complete empty generation.
    Empty,
    /// Review one withdrawn person with newer positive evidence.
    Recovery {
        /// Permanent, organization-scoped resource reference.
        person: Uuid,
    },
}

/// Short-lived review bound to the approver and exact published revision.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    /// Opaque confirmation reference.
    pub id: Uuid,
    /// Revision at which the administrator saw the effects.
    pub revision: u64,
    /// Number of affected people.
    pub affected: u64,
}

/// Operation on a single operator-declared profile.
#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Validate the profile before reserving enrollment.
    Inspect,
    /// Consume the immutable, administrator-approved enrollment.
    Enroll {
        /// Verified IAM latch.
        intent: Intent,
        /// Exact issuer of the authenticated administrator.
        issuer: String,
        /// Authenticated administrator subject.
        subject: Uuid,
    },
    /// Read the last published revision and independent pull status.
    Report,
    /// Read the sealed export declared by the operator.
    Pull,
    /// Prepare a review without authorizing a publication.
    Review {
        /// Verified administrator.
        reviewer: Reviewer,
        /// Closed set of supported actions.
        proposal: Proposal,
    },
    /// Consume a single-use Hive permit in the publication transaction.
    Approve {
        /// Current administrator and block evidence.
        reviewer: Reviewer,
        /// Reference returned by the review action.
        review_id: Uuid,
        /// Durable Hive reservation.
        permit: Uuid,
    },
    /// Fence a lost or cancelled delivery before Hive releases the grant.
    Retire {
        /// Durable Hive reservation.
        permit: Uuid,
    },
    /// Resolve an IAM-confirmed link or consult a prior person for withdrawals.
    Access {
        /// Digest of the opaque provider subject from the trusted IAM writer.
        subject_digest: Option<String>,
        /// Previously associated stable resource, independent of current links.
        prior: Option<Uuid>,
        /// Opaque Hive reference and the exact observed IAM link revision.
        target: Option<super::TargetEvidence>,
    },
}

/// No request field carries directory data, provider URLs or source credentials.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Hive's authorized organization.
    pub organization: Uuid,
    /// Approved source.
    pub profile: Uuid,
    /// Approved population.
    pub population: Uuid,
    /// Independently authorized operation.
    pub action: Action,
}

/// Public label for an administrator's mapping preview.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    /// Stable group registry ID.
    pub id: Uuid,
    /// Mutable label with no authorization meaning.
    pub label: String,
}

/// Source state at the returned revision. A positive import never clears a block.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    /// Stable registry ID.
    pub id: Uuid,
    /// A current provider association resolved to this person.
    pub matched: bool,
    /// Positive activity evidence at the current binding.
    pub active: bool,
    /// A durable withdrawal exists, including for a removed person.
    pub blocked: bool,
    /// Current direct group IDs.
    pub groups: Vec<Uuid>,
}

/// Reply visible to the trusted Hive capability only.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    /// Authorized binding.
    pub binding: Binding,
    /// Optional work connection for IAM correlation.
    pub connection: Option<Uuid>,
    /// Exact issuer expected by IAM for that connection.
    pub login_issuer: Option<String>,
    /// Exact committed claim.
    pub enrollment: Option<Intent>,
    /// Published source cursor.
    pub cursor: u64,
    /// Confirmed directory publication revision.
    pub revision: u64,
    /// Last publication, separate from a pending or failed attempt.
    pub report: Option<Report>,
    /// Pull outcome or push status.
    pub state: String,
    /// Administrative group catalogue.
    pub groups: Vec<Group>,
    /// Only returned to the authorization path.
    pub person: Option<Person>,
    /// Offered only for an explicitly requested review.
    pub preview: Option<Preview>,
    /// Exact permit, echoed only after consumption or retirement.
    pub permit: Option<Uuid>,
    /// Committed revision for this permit, absent for retirement before use.
    pub applied: Option<u64>,
}

/// Exact profile matching happens before the caller can reserve a new enrollment.
#[must_use]
pub fn matches_profile(binding: Binding, input: &Request) -> bool {
    let scope = binding.scope;
    let requested = Scope {
        organization: input.organization,
        population: input.population,
        source: input.profile,
    };
    binding.enabled
        && scope == requested
        && !scope.organization.is_nil()
        && !scope.source.is_nil()
        && !scope.population.is_nil()
        && (!matches!(input.action, Action::Pull) || binding.kind != SourceKind::Scim)
}

/// Private source service supplied by the composition root.
#[async_trait]
pub trait DirectoryOperations: Send + Sync {
    /// # Errors
    /// A missing binding, lost authority or unconfirmed write is never success.
    async fn execute(&self, request: Request) -> Result<Reply, super::Reason>;
}
