//! TLS listener: client certificates are required. Cleartext is not served.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum_server::tls_rustls::RustlsConfig;
use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::WebPkiClientVerifier;
use rustls::{
    client::danger::HandshakeSignatureValid, CertificateError, DigitallySignedStruct,
    DistinguishedName, Error, RootCertStore, SignatureScheme,
};
use sha2::{Digest, Sha256};

/// Serve Check over mTLS. Missing certificate material refuses to start.
///
/// # Errors
///
/// Returns an error when TLS files are missing or the handshake config is rejected.
pub async fn serve(app: Router, port: u16, browser_enabled: bool) -> Result<(), String> {
    let cert_path = required_env("EXT_AUTHZ_TLS_CERT")?;
    let key_path = required_env("EXT_AUTHZ_TLS_KEY")?;
    let ca_path = required_env("EXT_AUTHZ_TLS_CA")?;
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let certs = load_certs(&cert_path)?;
    let key = load_key(&key_path)?;
    let roots = load_ca(&ca_path)?;
    let mut verifier = WebPkiClientVerifier::builder(Arc::new(roots))
        .build()
        .map_err(|err| err.to_string())?;
    if browser_enabled {
        let configured = required_env("EXT_AUTHZ_BROWSER_GATEWAY_CERT_SHA256")?;
        verifier = Arc::new(GatewayVerifier {
            chain: verifier,
            fingerprint: gateway_fingerprint(&configured)?,
        });
    }
    let mut server = rustls::ServerConfig::builder()
        .with_client_cert_verifier(verifier)
        .with_single_cert(certs, key)
        .map_err(|err| err.to_string())?;
    server.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];

    let tls = RustlsConfig::from_config(Arc::new(server));
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    axum_server::bind(addr)
        .acceptor(axum_server::tls_rustls::RustlsAcceptor::new(tls))
        .serve(app.into_make_service())
        .await
        .map_err(|err| err.to_string())
}

fn gateway_fingerprint(configured: &str) -> Result<[u8; 32], &'static str> {
    let mut fingerprint = [0; 32];
    hex::decode_to_slice(configured, &mut fingerprint)
        .map_err(|_| "invalid browser gateway certificate fingerprint")?;
    Ok(fingerprint)
}

#[derive(Debug)]
struct GatewayVerifier {
    chain: Arc<dyn ClientCertVerifier>,
    fingerprint: [u8; 32],
}

impl ClientCertVerifier for GatewayVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        self.chain.root_hint_subjects()
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        let fingerprint: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
        if fingerprint != self.fingerprint {
            return Err(Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ));
        }
        self.chain
            .verify_client_cert(end_entity, intermediates, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.chain.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.chain.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.chain.supported_verify_schemes()
    }
}

fn required_env(name: &str) -> Result<String, String> {
    let value = std::env::var(name).unwrap_or_default();
    if value.trim().is_empty() {
        return Err(format!("{name} is required (fail-closed)"));
    }
    Ok(value)
}

fn load_certs(path: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    CertificateDer::pem_file_iter(path)
        .map_err(|err| format!("read cert {path}: {err}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| format!("parse cert {path}: {err}"))
}

fn load_key(path: &str) -> Result<PrivateKeyDer<'static>, String> {
    PrivateKeyDer::from_pem_file(path).map_err(|err| format!("read key {path}: {err}"))
}

fn load_ca(path: &str) -> Result<RootCertStore, String> {
    let mut roots = RootCertStore::empty();
    let certs = CertificateDer::pem_file_iter(path)
        .map_err(|err| format!("read CA {path}: {err}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| format!("parse CA {path}: {err}"))?;
    if certs.is_empty() {
        return Err(format!("no certificates in {path}"));
    }
    for cert in certs {
        roots
            .add(cert)
            .map_err(|err| format!("invalid CA certificate: {err}"))?;
    }
    Ok(roots)
}

#[cfg(test)]
mod tests {
    use super::{gateway_fingerprint, GatewayVerifier};
    use rcgen::{
        BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    };
    use rustls::{
        pki_types::UnixTime,
        server::{danger::ClientCertVerifier as _, WebPkiClientVerifier},
        CertificateError, Error, RootCertStore,
    };
    use sha2::{Digest, Sha256};
    use std::sync::Arc;

    fn client_certificate(name: &str, ca: &Certificate, ca_key: &KeyPair) -> Certificate {
        let mut params = CertificateParams::new(vec![name.to_owned()]).expect("test client SAN");
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let key = KeyPair::generate().expect("test client key");
        params
            .signed_by(&key, ca, ca_key)
            .expect("sign test client certificate")
    }

    #[test]
    fn browser_listener_requires_the_pinned_gateway_in_addition_to_the_trusted_chain() {
        let mut ca_params = CertificateParams::default();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca_key = KeyPair::generate().expect("test CA key");
        let ca = ca_params.self_signed(&ca_key).expect("test CA");
        let gateway = client_certificate("envoy-mesh", &ca, &ca_key);
        let other_mesh_peer = client_certificate("other-workload", &ca, &ca_key);
        let mut roots = RootCertStore::empty();
        roots.add(ca.der().clone()).expect("test root");
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let chain = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .expect("trusted test chain");
        let now = UnixTime::now();
        chain
            .verify_client_cert(other_mesh_peer.der(), &[], now)
            .expect("same CA is trusted");
        let configured = hex::encode(Sha256::digest(gateway.der().as_ref()));
        let pinned = GatewayVerifier {
            chain,
            fingerprint: gateway_fingerprint(&configured).expect("valid fingerprint"),
        };
        assert!(pinned.verify_client_cert(gateway.der(), &[], now).is_ok());
        assert!(matches!(
            pinned.verify_client_cert(other_mesh_peer.der(), &[], now),
            Err(Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure
            ))
        ));
        assert!(gateway_fingerprint(&configured[..62]).is_err());
        assert!(gateway_fingerprint(&"gg".repeat(32)).is_err());
    }
}
