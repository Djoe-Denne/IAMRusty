//! Domain layer for Lazaret.

pub mod connectors;
pub mod grants;
pub mod identity;
pub mod kv;
pub mod runtime;
pub mod secrets;

pub use connectors::{ConnectorError, ConnectorProxy, ConnectorRegistry};
pub use grants::{
    evaluate_grant, BindingGrantSnapshot, BindingGrantSnapshotPort, CallOrigin, CapabilityConsent,
    GrantAuthorizationRequest, GrantDecision, GrantDenyReason, GrantFetchError,
    PrincipalMembership,
};
pub use identity::{
    authorization_from_session, fingerprint_sha256, AttestedWorkload, AuthorizationDecision,
    CertificateAuthority, EnrollmentAttestation, EnrollmentNonceRegistrar, EnrollmentStore,
    IdentityError, IssuedCertificate, SessionClaims, SessionProof, SessionTokenSigner,
    VerifiedClientCertificate, WorkloadAttestor, WorkloadIdentity, AUTHORIZATION_FROM_SESSION,
    DEFAULT_CA_TTL_HOURS, DEFAULT_CERT_TTL_HOURS, DEFAULT_SESSION_TTL_MINUTES,
    HARDENED_MAX_CERT_TTL_HOURS, MAX_CERT_TTL_HOURS, PLATFORM_INTERNAL_CA_PRODUCT,
    SESSION_AUDIENCE, SESSION_ISSUER,
};
pub use kv::AsyncKvStore;
pub use secrets::{parse_secret_reference, SecretError, SecretResolver};
