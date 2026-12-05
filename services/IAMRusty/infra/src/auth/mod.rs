//! Federated `IdP` HTTP connector and password services

pub mod browser_proof;
mod http_connector;
mod password;
mod password_adapter;
mod password_reset_adapter;
pub(crate) mod totp;

pub use http_connector::HttpIdpConnector;
pub use password::*;
pub use password_adapter::*;
pub use password_reset_adapter::*;
