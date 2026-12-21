use async_trait::async_trait;
use hive_domain::port::invitation::{VerificationUnavailable, VerifiedAddress};
use iam_domain::port::verified_address::VerifiedAddressAuthority;
use rustycog::permission::PrincipalRef;
use std::sync::Arc;

pub struct InProcessVerifiedAddress(pub Arc<dyn VerifiedAddressAuthority>);

#[async_trait]
impl VerifiedAddress for InProcessVerifiedAddress {
    async fn owns(
        &self,
        principal: &PrincipalRef,
        address: &str,
    ) -> Result<bool, VerificationUnavailable> {
        self.0
            .owns(principal, address)
            .await
            .map_err(|_| VerificationUnavailable)
    }
}
