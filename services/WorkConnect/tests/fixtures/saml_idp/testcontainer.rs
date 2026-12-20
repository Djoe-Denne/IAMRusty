use super::super::{certificates, free_port, GenericImage, ImageExt, Lab};
use anyhow::{anyhow, Result};
use reqwest::{Certificate, Client};
use std::time::Duration;
use uuid::Uuid;

pub async fn start(lab: &mut Lab, origin: &str) -> Result<(String, String, Client)> {
    edition(lab, origin, Uuid::new_v4(), Edition::Initial).await
}

pub enum Edition {
    Initial,
    Rotated,
}

pub async fn edition(
    lab: &mut Lab,
    origin: &str,
    namespace: Uuid,
    edition: Edition,
) -> Result<(String, String, Client)> {
    let port = free_port()?;
    let base = format!("https://127.0.0.1:{port}/simplesaml/");
    let tls = certificates(102)?;
    let (seed, mail) = match edition {
        Edition::Initial => (103, "alex@example.invalid"),
        Edition::Rotated => (108, "renamed@example.invalid"),
    };
    let signing = certificates(seed)?;
    let image = GenericImage::new("cirrusid/simplesamlphp",
        "v2.5.3.1.20261023T014150@sha256:ae33d1faa5ce1ca0171ffb30916261bdb90bc4e734154db254c9735de8696240")
        .with_env_var("WORK_TEST_BASE", &base)
        .with_env_var("WORK_TEST_ORIGIN", origin)
        .with_env_var("SSP_ENABLE_IDP", "true")
        .with_env_var("APACHE_CERT_NAME", "local")
        .with_env_var("SSP_SECRET_SALT", namespace.to_string())
        .with_env_var("WORK_TEST_MAIL", mail)
        .with_env_var("SSP_ADMIN_PASSWORD", Uuid::new_v4().to_string())
        .with_copy_to("/etc/ssl/certs/local.pem", tls.leaf.into_bytes())
        .with_copy_to("/etc/ssl/private/local.key", tls.key.into_bytes())
        .with_copy_to("/var/simplesamlphp/cert/idp.key", signing.key.into_bytes())
        .with_copy_to("/var/simplesamlphp/cert/idp.crt", signing.leaf.as_bytes().to_vec())
        .with_copy_to("/var/simplesamlphp/config/authsources.php", include_bytes!("resources/authsources.php").to_vec())
        .with_copy_to("/var/simplesamlphp/config/config-override.php", include_bytes!("resources/config-override.php").to_vec())
        .with_copy_to("/var/simplesamlphp/metadata/saml20-idp-hosted.php", include_bytes!("resources/saml20-idp-hosted.php").to_vec())
        .with_copy_to("/var/simplesamlphp/metadata/saml20-sp-remote.php", include_bytes!("resources/saml20-sp-remote.php").to_vec());
    lab.start("saml-idp", port, image, 443).await?;
    let client = Client::builder()
        .no_proxy()
        .use_rustls_tls()
        .cookie_store(true)
        .add_root_certificate(Certificate::from_pem(tls.ca.as_bytes())?)
        .timeout(Duration::from_secs(10))
        .build()?;
    let metadata = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if let Ok(response) = client
                .get(format!("{base}module.php/saml/idp/metadata"))
                .send()
                .await
            {
                if response.status().is_success() {
                    if let Ok(xml) = response.text().await {
                        if xml.contains("IDPSSODescriptor") {
                            break xml;
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    })
    .await
    .map_err(|_| anyhow!("SAML metadata readiness timeout"))?;
    lab.ready()?;
    Ok((metadata, signing.leaf, client))
}
