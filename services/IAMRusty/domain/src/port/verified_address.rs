use async_trait::async_trait;
use rustycog::permission::PrincipalRef;

#[derive(Debug, Clone, Copy)]
pub struct AddressLookupUnavailable;

/// Answer only a concrete ownership question; never enumerate account addresses.
#[async_trait]
pub trait VerifiedAddressAuthority: Send + Sync {
    async fn owns(
        &self,
        principal: &PrincipalRef,
        address: &str,
    ) -> Result<bool, AddressLookupUnavailable>;
}
