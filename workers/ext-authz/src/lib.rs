//! Envoy HTTP `ext_authz` Check: browser proofs or organization JWTs emit `(iss, sub)`.
//!
//! No `OpenFGA`. No events. Not a fifth hexagon.

#![allow(missing_docs)]

mod admission;
mod browser;
pub mod check;
mod clock;
pub mod config;
mod iam_fallback;
pub mod jwks_cache;
mod postgres_replica;

#[cfg(test)]
mod jwks_fixtures;
mod replica_proof;

pub use check::{check_router, AuthzState};
pub use config::ExtAuthzConfig;
pub use jwks_cache::{JwksCache, KeyStatus};
