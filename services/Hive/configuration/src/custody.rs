//! A deployment supplies references and locations, never an inline credential.
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TransitProfile {
    pub reference: String,
    pub mode: String,
    pub organization: Option<String>,
    pub origin: String,
    pub tls_group: String,
    pub key: String,
    pub ca_file: String,
    pub token_file: String,
}

impl fmt::Debug for TransitProfile {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("TransitProfile([redacted])")
    }
}
