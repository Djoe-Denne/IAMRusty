//! Native enterprise OIDC uses `OAuthConnect` directly, never `WorkConnect`.

use super::super::{certificates, free_port, GenericImage, ImageExt, Lab};
use crate::RelyingParty;
use anyhow::{anyhow, ensure, Context, Result};
use idp_connect_contract::{
    AuthorizeAuthenticationRequest, CompleteAuthorizationRequest, FederatedOAuthClient,
};
use reqwest::{header, Certificate, Client, Url};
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
    let browser = Client::builder()
        .no_proxy()
        .use_rustls_tls()
        .cookie_store(true)
        .redirect(reqwest::redirect::Policy::none())
        .add_root_certificate(Certificate::from_pem(tls.ca.as_bytes())?)
        .timeout(Duration::from_secs(8))
        .build()?;
    let first = identity(&rp, &browser, &connector, &issuer).await?;
    let second = identity(&rp, &browser, &connector, &issuer).await?;
    ensure!(!first.is_empty() && first == second, "Dex subject changed");
    Ok(())
}

async fn identity(
    rp: &RelyingParty,
    browser: &Client,
    connector: &dyn FederatedOAuthClient,
    issuer: &str,
) -> Result<String> {
    let state = Uuid::new_v4().simple().to_string();
    let nonce = digest(&Uuid::new_v4().to_string());
    let verifier = digest(&Uuid::new_v4().to_string());
    let start = connector
        .authorize_authentication(&AuthorizeAuthenticationRequest {
            redirect_uri: rp.redirect.clone(),
            state: state.clone(),
            nonce: nonce.clone(),
            code_challenge_method: Some("S256".into()),
            code_challenge: Some(digest(&verifier)),
        })
        .await
        .map_err(|_| anyhow!("Dex authorization"))?;
    ensure!(
        start
            .authorization_url
            .starts_with(&format!("{issuer}/auth?")),
        "control was routed elsewhere"
    );
    let mut next = Url::parse(&start.authorization_url)?;
    let expected = Url::parse(&rp.redirect)?;
    let provider = Url::parse(issuer)?;
    for _ in 0..10 {
        ensure!(
            next.origin() == provider.origin() && next.path().starts_with("/dex/"),
            "unexpected Dex redirect"
        );
        let response = browser
            .get(next.clone())
            .send()
            .await
            .map_err(|_| anyhow!("Dex navigation"))?;
        ensure!(
            response.status().is_redirection(),
            "Dex expected a redirect, got {}",
            response.status()
        );
        next = next.join(
            response
                .headers()
                .get(header::LOCATION)
                .context("Dex location")?
                .to_str()?,
        )?;
        if next.origin() == expected.origin() {
            break;
        }
    }
    let mut callback = next.clone();
    callback.set_query(None);
    ensure!(callback == expected, "Dex callback mismatch");
    let mut codes = next.query_pairs().filter(|(k, _)| k == "code");
    let code = codes
        .next()
        .context("missing Dex authorization code")?
        .1
        .into_owned();
    let mut states = next.query_pairs().filter(|(k, _)| k == "state");
    ensure!(
        codes.next().is_none()
            && states.next().is_some_and(|(_, v)| v == state)
            && states.next().is_none(),
        "Dex response correlation"
    );
    let completion = CompleteAuthorizationRequest {
        code,
        code_verifier: Some(verifier),
        expected_nonce: nonce,
        redirect_uri: rp.redirect.clone(),
    };
    let result = connector
        .complete_authorization(&completion)
        .await
        .map_err(|_| anyhow!("Dex completion"))?;
    ensure!(
        connector.complete_authorization(&completion).await.is_err(),
        "Dex code reused"
    );
    Ok(result.profile.id)
}
