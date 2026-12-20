//! LDAPS authentication with a connection-local trust store.

mod ad_ds;
mod openldap_export;

pub use ad_ds::ActiveDirectory;
pub use openldap_export::VerifiedOpenLdapCut;
pub use openldap_export::{OpenLdapExport, SealedExport};

use async_trait::async_trait;
use ldap3::{dn_escape, LdapConnAsync, LdapConnSettings, Scope, SearchEntry};
use rustls::{
    pki_types::{pem::PemObject, CertificateDer},
    ClientConfig, RootCertStore,
};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;
use work_connect_domain::{
    port::{Authenticator, Evidence, Redirect},
    Failure,
};

/// Fixed people subtree and dedicated TLS policy.
pub struct Directory {
    endpoint: String,
    people_dn: String,
    tls: Arc<ClientConfig>,
}

impl Directory {
    /// # Errors
    /// Refuses plaintext LDAP and invalid or empty CA material.
    pub fn new(endpoint: String, people_dn: String, ca: &[u8]) -> Result<Self, Failure> {
        if !endpoint.starts_with("ldaps://") {
            return Err(Failure::Denied);
        }
        Ok(Self {
            endpoint,
            people_dn,
            tls: ldap_tls(ca)?,
        })
    }
}

fn ldap_tls(ca: &[u8]) -> Result<Arc<ClientConfig>, Failure> {
    let mut roots = RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(ca) {
        roots
            .add(cert.map_err(|_| Failure::Denied)?)
            .map_err(|_| Failure::Denied)?;
    }
    if roots.is_empty() {
        return Err(Failure::Denied);
    }
    let tls = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| Failure::Unavailable)?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(Arc::new(tls))
}

#[async_trait]
impl Authenticator for Directory {
    async fn start(&self, _: &str) -> Result<Option<Redirect>, Failure> {
        Ok(None)
    }

    async fn authenticate(
        &self,
        pending: Option<String>,
        evidence: Evidence,
    ) -> Result<String, Failure> {
        let Evidence::Directory(user, password) = evidence else {
            return Err(Failure::Denied);
        };
        if pending.is_some()
            || user.trim().is_empty()
            || user.len() > 256
            || user.chars().any(char::is_control)
            || password.is_empty()
            || password.len() > 4096
        {
            return Err(Failure::Denied);
        }
        let dn = format!("uid={},{}", dn_escape(user), self.people_dn);
        let settings = LdapConnSettings::new()
            .set_config(self.tls.clone())
            .set_conn_timeout(Duration::from_secs(3));
        let (driver, mut ldap) = LdapConnAsync::with_settings(settings, &self.endpoint)
            .await
            .map_err(|_| Failure::Unavailable)?;
        let bind = async {
            let result = ldap
                .simple_bind(&dn, &password)
                .await
                .map_err(|_| Failure::Unavailable)?;
            check_result(result.rc)?;
            let ldap3::SearchResult(mut entries, result) = ldap
                .search(&dn, Scope::Base, "(objectClass=*)", vec!["entryUUID"])
                .await
                .map_err(|_| Failure::Unavailable)?;
            check_result(result.rc)?;
            if entries.len() != 1 {
                return Err(Failure::Denied);
            }
            let entry = SearchEntry::construct(entries.remove(0));
            let ids = entry.attrs.get("entryUUID").ok_or(Failure::Denied)?;
            let [id] = ids.as_slice() else {
                return Err(Failure::Denied);
            };
            let id = Uuid::parse_str(id).map_err(|_| Failure::Denied)?;
            if id.is_nil() {
                return Err(Failure::Denied);
            }
            Ok(id.to_string())
        };
        // Poll both halves in the same scope so a timeout drops the socket.
        tokio::select! {
            result = bind => result,
            _ = driver.drive() => Err(Failure::Unavailable),
        }
    }
}

// RFC 4511, Appendix A.2: classify the status, never the diagnostic text.
const fn check_result(code: u32) -> Result<(), Failure> {
    match code {
        0 => Ok(()),
        51 | 52 => Err(Failure::Unavailable),
        _ => Err(Failure::Denied),
    }
}

#[cfg(test)]
mod tests {
    use super::{check_result, Failure};

    #[test]
    fn only_success_passes_and_busy_or_offline_is_not_a_user_denial() {
        assert_eq!(check_result(0), Ok(()));
        for code in [51, 52] {
            assert_eq!(check_result(code), Err(Failure::Unavailable));
        }
        for code in [10, 49, 50, 53] {
            assert_eq!(check_result(code), Err(Failure::Denied));
        }
    }
}
