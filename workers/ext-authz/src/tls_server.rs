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
        let mut fingerprint = [0; 32];
        hex::decode_to_slice(configured, &mut fingerprint)
            .map_err(|_| "invalid browser gateway certificate fingerprint")?;
        verifier = Arc::new(GatewayVerifier {
            chain: verifier,
            fingerprint,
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
