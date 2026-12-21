use async_trait::async_trait;
use iam_domain::port::verified_address::{AddressLookupUnavailable, VerifiedAddressAuthority};
use rustycog::permission::PrincipalRef;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use std::sync::Arc;

pub struct PostgresVerifiedAddress {
    writer: Arc<DatabaseConnection>,
    platform_issuer: String,
}

impl PostgresVerifiedAddress {
    #[must_use]
    pub const fn new(writer: Arc<DatabaseConnection>, platform_issuer: String) -> Self {
        Self {
            writer,
            platform_issuer,
        }
    }
}

#[async_trait]
impl VerifiedAddressAuthority for PostgresVerifiedAddress {
    async fn owns(
        &self,
        principal: &PrincipalRef,
        address: &str,
    ) -> Result<bool, AddressLookupUnavailable> {
        // Human account UUIDs have meaning only inside the exact platform authority.
        if principal.validate().is_err()
            || principal.issuer != self.platform_issuer
            || principal.subject.is_nil()
            || address.len() > 320
            || !address.contains('@')
            || address.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Ok(false);
        }
        let row = self
            .writer
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                r#"SELECT EXISTS (
                  SELECT 1 FROM user_emails e
                   WHERE e.user_id = $1 AND e.email COLLATE "C" = $2
                     AND (e.is_verified OR EXISTS (
                         SELECT 1 FROM profile_email_verifications p
                          WHERE p.address_id = e.id AND p.user_id = e.user_id
                            AND p.email = e.email COLLATE "C"
                            AND p.confirmed_at IS NOT NULL
                     ))
               ) AS verified"#,
                [principal.subject.into(), address.into()],
            ))
            .await
            .map_err(|_| AddressLookupUnavailable)?
            .ok_or(AddressLookupUnavailable)?;
        row.try_get("", "verified")
            .map_err(|_| AddressLookupUnavailable)
    }
}
