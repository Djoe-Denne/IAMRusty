//! Shared TLS policy only. Provider credentials and key operations remain
//! in the owning adapters. No system roots, global provider or retry policy.
pub mod signing_authority;

use reqwest::{redirect, Client};
use rustls::{
    crypto::aws_lc_rs::{cipher_suite, default_provider, kx_group},
    pki_types::{pem::PemObject as _, CertificateDer},
    version::TLS13,
    ClientConfig, RootCertStore,
};
use std::{sync::Arc, time::Duration};

/// The only approved software-provider group. MAX is a different policy.
pub const BASELINE: &str = "X25519MLKEM768";

/// Construct the operator-selected client with the supplied trust anchors.
/// Missing roots, unsupported groups and unavailable providers fail closed.
#[must_use]
pub fn client(group: &str, pem: &[u8]) -> Option<Client> {
    if group != BASELINE || pem.len() > 65_536 {
        return None;
    }
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_slice_iter(pem) {
        if roots.len() == 8 {
            return None;
        }
        roots.add(certificate.ok()?).ok()?;
    }
    if roots.is_empty() {
        return None;
    }
    let mut provider = default_provider();
    provider.kx_groups = vec![kx_group::X25519MLKEM768];
    provider.cipher_suites = vec![cipher_suite::TLS13_AES_256_GCM_SHA384];
    let mut tls = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&TLS13])
        .ok()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.resumption = rustls::client::Resumption::disabled();
    Client::builder()
        .use_preconfigured_tls(tls)
        .https_only(true)
        .no_proxy()
        .redirect(redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(4))
        .build()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::{client, kx_group, Arc, Duration, BASELINE, TLS13};
    use rustls::{
        crypto::aws_lc_rs::default_provider, pki_types::PrivatePkcs8KeyDer, CipherSuite,
        NamedGroup, ProtocolVersion, ServerConfig,
    };
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::TcpListener,
    };
    use tokio_rustls::TlsAcceptor;

    #[test]
    fn never_substitute_the_software_profile_for_another_group() {
        let leaf = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
        let pem = leaf.cert.pem();
        assert!(client(BASELINE, pem.as_bytes()).is_some());
        for requested in ["", "X25519", "SecP384r1MLKEM1024", "X25519MLKEM768:X25519"] {
            assert!(client(requested, pem.as_bytes()).is_none());
        }
        assert!(client(BASELINE, &[]).is_none());
        assert!(client(BASELINE, pem.repeat(9).as_bytes()).is_none());
    }

    #[tokio::test]
    async fn observe_the_exact_group_and_reject_a_classical_only_peer_or_untrusted_ca() {
        for (hybrid, trusted) in [(true, true), (false, true), (true, false)] {
            tokio::time::timeout(Duration::from_secs(8), exchange(hybrid, trusted))
                .await
                .expect("TLS fixture deadline");
        }
    }

    async fn exchange(hybrid: bool, trusted: bool) {
        let leaf = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
        let root = if trusted {
            leaf.cert.pem()
        } else {
            rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])
                .unwrap()
                .cert
                .pem()
        };
        let mut provider = default_provider();
        provider.kx_groups = vec![if hybrid {
            kx_group::X25519MLKEM768
        } else {
            kx_group::X25519
        }];
        let tls = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![leaf.cert.der().clone()],
                PrivatePkcs8KeyDer::from(leaf.key_pair.serialize_der()).into(),
            )
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let http = client(BASELINE, root.as_bytes()).unwrap();
        let observe = async {
            let (socket, _) = listener.accept().await.unwrap();
            let Ok(mut stream) = TlsAcceptor::from(Arc::new(tls)).accept(socket).await else {
                return false;
            };
            {
                let (_, connection) = stream.get_ref();
                assert_eq!(
                    connection.protocol_version(),
                    Some(ProtocolVersion::TLSv1_3)
                );
                assert_eq!(
                    connection.negotiated_cipher_suite().unwrap().suite(),
                    CipherSuite::TLS13_AES_256_GCM_SHA384
                );
                assert_eq!(
                    connection.negotiated_key_exchange_group().unwrap().name(),
                    NamedGroup::X25519MLKEM768
                );
            }
            let mut request = [0; 1024];
            assert!(stream.read(&mut request).await.unwrap() > 0);
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            true
        };
        let (response, served) =
            tokio::join!(http.get(format!("https://{address}/")).send(), observe);
        assert_eq!(served, hybrid && trusted);
        if served {
            assert_eq!(response.unwrap().status(), reqwest::StatusCode::NO_CONTENT);
        } else {
            assert!(response.is_err());
        }
    }
}
