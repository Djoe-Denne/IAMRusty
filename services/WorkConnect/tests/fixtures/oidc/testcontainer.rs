//! Native enterprise OIDC uses `OAuthConnect` directly, never `WorkConnect`.

use super::super::{certificates, free_port, GenericImage, ImageExt, Lab};
use crate::RelyingParty;
use anyhow::{anyhow, ensure, Result};
use idp_connect_contract::{AuthorizeAuthenticationRequest, FederatedOAuthClient};
use reqwest::{Certificate, Client};
use std::time::Duration;
use uuid::Uuid;
use work_connect_domain::digest;

pub async fn control(lab: &mut Lab) -> Result<()> {
    let port = free_port()?;
    let tls = certificates(105)?;
    let origin = format!("https://127.0.0.1:{port}");
    let issuer = format!("{origin}/dex");
    let secret = Uuid::new_v4().simple().to_string();
    let config = include_str!("resources/dex.yaml")
        .replace("{{issuer}}", &issuer)
        .replace("{{secret}}", &secret);
    let image = GenericImage::new(
        "dexidp/dex",
        "v2.46.1@sha256:65b72ca0f4b0bf6d4ada84ec21da8851782563404ac7b8f926923d27ceced9ab",
    )
    .with_cmd(["dex", "serve", "/etc/dex/fixture.yaml"])
    .with_copy_to("/etc/dex/fixture.yaml", config.into_bytes())
    .with_copy_to("/etc/dex/tls.crt", tls.leaf.into_bytes())
    .with_copy_to("/etc/dex/tls.key", tls.key.into_bytes());
    lab.start("oidc", port, image, 5554).await?;
    let client = Client::builder()
        .no_proxy()
        .use_rustls_tls()
        .redirect(reqwest::redirect::Policy::none())
        .add_root_certificate(Certificate::from_pem(tls.ca.as_bytes())?)
        .timeout(Duration::from_secs(8))
        .build()?;
    let rp = RelyingParty {
        origin,
        slug: "control".into(),
        secret,
        client,
        redirect: "https://work.example.org/callback".into(),
    };
    let connector = tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            if let Ok(oidc) = rp.relying_party(issuer.clone()).await {
                break oidc;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    })
    .await
    .map_err(|_| anyhow!("Dex discovery and JWKS readiness timeout"))?;
    lab.ready()?;
    let start = connector
        .authorize_authentication(&AuthorizeAuthenticationRequest {
            redirect_uri: rp.redirect,
            state: "control".into(),
            nonce: digest("control-nonce"),
            code_challenge_method: Some("S256".into()),
            code_challenge: Some(digest(crate::VERIFIER)),
        })
        .await
        .map_err(|_| anyhow!("Dex authorization"))?;
    ensure!(
        start
            .authorization_url
            .starts_with(&format!("{issuer}/auth?")),
        "control was routed elsewhere"
    );
    Ok(())
}
