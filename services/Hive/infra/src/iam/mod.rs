//! IAM s2s adapters for Hive.

pub mod directory_enrollment;
pub mod organization_signer_client;
pub mod static_credential;
pub mod verified_address;
pub mod wif;
pub mod work_connection;

pub use organization_signer_client::HttpIamOrganizationSignerClient;
pub use static_credential::StaticCredential;
pub use wif::{compose_workload_identity, AwsWif, AzureWif, GcpWif};
