//! Repository implementations using `SeaORM`

// pub mod user; // Legacy - replaced by user_read and user_write
pub mod authentication_session;
pub mod browser_session;
pub mod entity;
pub mod oauth_transaction_write;
pub mod token;
pub mod totp;

pub mod combined_email_verification_repository;
pub mod combined_password_reset_token_repository;
pub mod combined_repository;
pub mod combined_user_email_repository;
pub mod email_verification_read;
pub mod email_verification_write;
pub mod identity_repository;
pub mod password_reset_token_read;
pub mod password_reset_token_write;
pub mod profile_email_verification;
mod provider_link_map;
pub mod refresh_token_read;
pub mod refresh_token_write;
pub mod session_liveness;
pub mod signing_key_registry;
pub mod signup_transaction;
pub mod token_read;
pub mod token_write;
pub mod user_email_read;
pub mod user_email_write;
pub mod user_read;
pub mod user_write;

pub use authentication_session::SeaOrmAuthenticationSessionWriter;
pub use identity_repository::SeaOrmIdentityRepository;
pub use oauth_transaction_write::SeaOrmOAuthTransactionWriteRepository;
pub use session_liveness::SeaOrmSessionLivenessChecker;
pub use signing_key_registry::{bootstrap_platform_signing_key, SeaOrmSigningKeyRegistry};
