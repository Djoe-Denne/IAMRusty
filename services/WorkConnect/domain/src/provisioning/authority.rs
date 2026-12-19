use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{Position, Reason};

/// Stable namespace; neither revision nor epoch changes a resource's identity.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Scope {
    /// Owning organization.
    pub organization: Uuid,
    /// Managed population, independent of the source.
    pub population: Uuid,
    /// Immutable source identity, not its URL or filter.
    pub source: Uuid,
}

/// Scheme accepted for the source's stable keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SourceKind {
    /// Directory entry UUID.
    Ldap,
    /// Active Directory object GUID.
    Ad,
    /// Provider-issued resource ID.
    Scim,
}

/// Source order is comparable only within one binding epoch.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Epoch(pub u64);

/// Writer's compare-and-set version for source selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ConfigRevision(pub u64);

/// Monotone publication version, independent of source order and cutovers.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct DirectoryRevision(pub u64);

/// Exact approved configuration against which a producer ran.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    /// Resource namespace.
    pub scope: Scope,
    /// Source-specific key scheme.
    pub kind: SourceKind,
    /// Approved population definition.
    pub fingerprint: [u8; 32],
    /// Order and receipt namespace.
    pub epoch: Epoch,
    /// Configuration in effect.
    pub config: ConfigRevision,
    /// Provisioning switch, independent of sign-in.
    pub enabled: bool,
}

/// Publication fence read under the population writer lock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Head {
    /// Selected source.
    pub binding: Binding,
    /// Last confirmed source position in this epoch.
    pub cursor: Position,
    /// Last directory publication, including administrator recovery.
    pub revision: DirectoryRevision,
    /// A reviewed replacement requires a complete cut before deltas.
    pub needs_cut: bool,
}

/// Opaque index of a verified principal. The issuer is part of the identity.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct AdminPrincipal([u8; 32]);

impl AdminPrincipal {
    /// Use the exact issuer from the authenticated principal, never a request field.
    #[must_use]
    pub fn from_verified(issuer: &str, subject: Uuid) -> Option<Self> {
        if issuer.trim().is_empty() || subject.is_nil() {
            return None;
        }
        // The fixed-width UUID keeps the two inputs unambiguous.
        let digest = Sha256::new()
            .chain_update(b"work-connect/admin/v1\0")
            .chain_update(subject.as_bytes())
            .chain_update(issuer.as_bytes())
            .finalize();
        Some(Self(digest.into()))
    }

    /// Database equality key, not an authorization credential.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for AdminPrincipal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("AdminPrincipal([redacted])")
    }
}

/// Reference to a writer-verified administrator decision, never a request claim.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Admin {
    /// Organization in which this authority is valid.
    pub organization: Uuid,
    /// Opaque reference to the fully qualified principal.
    pub principal: AdminPrincipal,
    /// Current serialized permission evidence.
    pub fence: u64,
}

/// Authority rechecked by the writer for this operation at commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Authority {
    /// Includes a missing or unverifiable permission fence.
    Denied,
    /// Trusted workload context, resolved independently of input.
    Workload(Binding),
    /// Current organization administrator context.
    Administrator(Admin),
}

/// Other active populations considered under the organization claim lock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Overlap {
    /// First or only population.
    None,
    /// Proven disjoint from every other population.
    Disjoint,
    /// Overlap or insufficient evidence.
    Unproven,
}

/// Organization-serialized facts for one prospective selection.
pub struct Selection {
    /// Organization locked even when the population has no binding.
    pub organization: Uuid,
    /// Current writer version, including for a first claim.
    pub config: ConfigRevision,
    /// Existing head for the requested population.
    pub current: Option<Head>,
    /// Currently verified administrator, if any.
    pub administrator: Option<Admin>,
    /// Evidence for the proposed scope.
    pub overlap: Overlap,
    /// Replacing the epoch must not discard unresolved withdrawals.
    pub pending_gap: bool,
}

/// Authorized first claim or explicitly reviewed replacement.
#[derive(Clone, Copy)]
pub struct Claim {
    /// Administrator who approved this exact selection.
    pub admin: Admin,
    /// Revision at review.
    pub expected: ConfigRevision,
    /// Exact prior binding for a cutover; absent only on first claim.
    pub reviewed: Option<Binding>,
    /// Proposed resource namespace.
    pub scope: Scope,
    /// Proposed key scheme.
    pub kind: SourceKind,
    /// Approved population definition.
    pub fingerprint: [u8; 32],
}

/// Plan a binding change without replacing directory data or withdrawal history.
///
/// # Errors
/// Refuses unauthorized, overlapping, obsolete or unsafe changes and exhausted counters.
pub fn claim(selection: &Selection, request: Claim) -> Result<Head, Reason> {
    if selection.administrator != Some(request.admin)
        || request.admin.organization != selection.organization
        || request.scope.organization != selection.organization
    {
        return Err(Reason::Denied);
    }
    if request.expected != selection.config
        || request.reviewed != selection.current.map(|head| head.binding)
        || selection.overlap == Overlap::Unproven
        || selection.pending_gap
        || request.scope.organization.is_nil()
        || request.scope.population.is_nil()
        || request.scope.source.is_nil()
    {
        return Err(Reason::Conflict);
    }
    let (epoch, revision) = if let Some(head) = selection.current {
        let prior = head.binding;
        if prior.scope.organization != selection.organization
            || prior.scope.population != request.scope.population
            || prior.config != selection.config
            || (prior.scope.source == request.scope.source
                && (prior.kind != request.kind || prior.fingerprint != request.fingerprint))
        {
            return Err(Reason::Conflict);
        }
        (prior.epoch.0, head.revision)
    } else {
        (0, DirectoryRevision(0))
    };
    let config = selection
        .config
        .0
        .checked_add(1)
        .ok_or(Reason::Unavailable)?;
    Ok(Head {
        binding: Binding {
            scope: request.scope,
            kind: request.kind,
            fingerprint: request.fingerprint,
            epoch: Epoch(epoch.checked_add(1).ok_or(Reason::Unavailable)?),
            config: ConfigRevision(config),
            enabled: true,
        },
        cursor: Position(0),
        revision,
        needs_cut: selection.current.is_some(),
    })
}
