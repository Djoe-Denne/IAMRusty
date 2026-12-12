//! Native `RustyCog` HTTP, shared PostgreSQL, `OpenLDAP` and `SimpleSAMLphp`.

mod fixtures;

use anyhow::{anyhow, ensure, Context, Result};
use fixtures::Lab;
use idp_connect_contract::{
    AuthorizeAuthenticationRequest, CompleteAuthorizationRequest, FederatedOAuthClient,
};
use oauth_connect_configuration::{
    OidcProfile, ProviderConfig, ProviderProfile, SecretsMode, TokenAuthMethod,
    VendorTransportSecurity,
};
use oauth_connect_infra::OidcClient;
use reqwest::{header, Client, Response, StatusCode};
use rustycog::http::HttpShutdownBudget;
use std::{fs, path::Path, time::Duration};
use tokio::time::Instant;
use url::Url;
use uuid::Uuid;
use work_connect_configuration::{Config, Provider};
use work_connect_domain::{
    digest, port::repository::TransactionRepository, Authorization, Failure, Transaction,
};
use work_connect_infra::repository::Store;
use work_connect_setup::AppBuilder;

const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

#[tokio::test]
#[serial_test::serial]
async fn real_peers_issue_only_correlated_single_use_codes() -> Result<()> {
    let mut lab = Lab::new();
    let result = exercise(&mut lab).await;
    lab.close().await?;
    result
}

#[tokio::test]
#[serial_test::serial]
async fn enterprise_oidc_discovery_and_authorization_bypass_the_bridge() -> Result<()> {
    let mut lab = Lab::new();
    let result = fixtures::oidc::control(&mut lab).await;
    lab.close().await?;
    result
}

fn write(dir: &Path, name: &str, data: &str) -> Result<std::path::PathBuf> {
    let path = dir.join(name);
    fs::write(&path, data)?;
    Ok(path)
}

async fn expired_code_is_not_redeemable(writer: &str) -> Result<()> {
    let store = Store::connect(writer).await?;
    let key = digest("expired-fixture");
    let grant = Transaction::Approved {
        request: Authorization {
            client_id: "northwind".into(),
            redirect_uri: "https://work.example.org/callback".into(),
            response_type: "code".into(),
            scope: "openid".into(),
            state: "pending".into(),
            nonce: digest("fixture"),
            code_challenge: digest(VERIFIER),
            code_challenge_method: "S256".into(),
        },
        subject: digest("alex"),
    };
    store.insert(&key, grant).await?;
    // Advance just the disposable fixture's expiration, not either host clock.
    let pool = sqlx::PgPool::connect(writer).await?;
    let changed = sqlx::query(
        "UPDATE work_connect_proofs SET expires_at = now() - interval '1 second'
         WHERE id = $1 AND expires_at > now() AND expires_at <= now() + interval '60 seconds'",
    )
    .bind(&key)
    .execute(&pool)
    .await?;
    ensure!(changed.rows_affected() == 1, "code lifetime");
    ensure!(
        matches!(store.take(&key).await, Err(Failure::Denied)),
        "expired grant accepted"
    );
    pool.close().await;
    Ok(())
}

async fn exercise(lab: &mut Lab) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let mut config: Config = toml::from_str(include_str!("../config/example.toml"))?;
    config.server.host = "127.0.0.1".into();
    config.server.port = 0;
    let tls = fixtures::certificates(104)?;
    config.server.tls_port = fixtures::free_port()?;
    config.server.tls_cert_path = write(path, "listener.crt", &tls.leaf)?
        .to_string_lossy()
        .into_owned();
    config.server.tls_key_path = write(path, "listener.key", &tls.key)?
        .to_string_lossy()
        .into_owned();
    let origin = format!("https://127.0.0.1:{}", config.server.tls_port);
    config.origin.clone_from(&origin);
    let writer = lab.writer().await?;
    expired_code_is_not_redeemable(&writer).await?;
    config.database_url_file = write(path, "writer", &writer)?;
    let password = Uuid::new_v4().simple().to_string();
    let (endpoint, ca) = fixtures::openldap::start(lab, &password).await?;
    let (metadata, certificate, peer) = fixtures::saml_idp::start(lab, &origin).await?;
    let mut registrations = Vec::new();
    for (index, item) in config.connections.iter_mut().enumerate() {
        item.redirect_uri = item
            .redirect_uri
            .replace("https://work.example.org", &origin);
        let secret = Uuid::new_v4().simple().to_string();
        item.client_secret_file = write(path, &format!("client-{index}"), &secret)?;
        item.signing_key_file = write(
            path,
            &format!("sign-{index}"),
            &fixtures::synthetic_key(300 + u64::try_from(index)?)?,
        )?;
        match &mut item.provider {
            Provider::Ldap {
                endpoint: address,
                people_dn,
                ca_file,
            } => {
                address.clone_from(&endpoint);
                *people_dn = "dc=example,dc=org".into();
                *ca_file = write(path, "directory-ca", &ca)?;
            }
            Provider::Saml {
                metadata_file,
                certificate_file,
                ..
            } => {
                *metadata_file = write(path, "idp.xml", &metadata)?;
                *certificate_file = write(path, "metadata.crt", &certificate)?;
            }
        }
        registrations.push((item.slug.clone(), item.redirect_uri.clone(), secret));
    }
    let app = AppBuilder::new(config).build().await?;
    let mut server = app.start().await?;
    let result = async {
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .use_rustls_tls()
            .add_root_certificate(reqwest::Certificate::from_pem(tls.ca.as_bytes())?)
            .timeout(Duration::from_secs(12))
            .build()?;
        let mut subjects = Vec::new();
        for (slug, redirect, secret) in registrations {
            let rp = RelyingParty {
                origin: origin.clone(),
                client: client.clone(),
                slug,
                redirect,
                secret,
            };
            subjects.push(rp.login(&password, &peer).await?);
        }
        ensure!(
            subjects.len() == 2 && subjects[0] != subjects[1],
            "subject isolation"
        );
        Ok(())
    }
    .await;
    let now = Instant::now();
    server.request_shutdown(HttpShutdownBudget::new(
        now + Duration::from_secs(5),
        now + Duration::from_secs(6),
    )?);
    ensure!(!server.join().await?.forced, "forced HTTP shutdown");
    result
}

struct RelyingParty {
    origin: String,
    client: Client,
    slug: String,
    redirect: String,
    secret: String,
}

impl RelyingParty {
    async fn relying_party(&self, issuer: String) -> Result<OidcClient> {
        let provider = ProviderConfig {
            id: self.slug.clone(),
            client_id: self.slug.clone(),
            redirect_uris: vec![self.redirect.clone()],
            scopes: vec!["openid".into()],
            pkce_supported: true,
            secrets_mode: SecretsMode::Direct,
            client_secret: Some(self.secret.clone()),
            hmac_secret: Some(Uuid::new_v4().simple().to_string()),
            client_secret_ref: None,
            hmac_secret_ref: None,
            ca_cert_file: None,
            transport_security: VendorTransportSecurity::Verified,
            token_auth_method: TokenAuthMethod::ClientSecretBasic,
            profile: ProviderProfile::Oidc(OidcProfile {
                issuer,
                allowed_endpoint_origins: vec![self.origin.clone()],
            }),
        };
        let secret = rustycog::config::secrets::SecretValue::new(self.secret.clone())
            .map_err(|_| anyhow!("synthetic client configuration"))?;
        Ok(OidcClient::new(&provider, secret, self.client.clone()).await?)
    }

    async fn login(&self, password: &str, peer: &Client) -> Result<String> {
        let nonce = digest("synthetic-nonce");
        let issuer = format!("{}/work-connect/{}", self.origin, self.slug);
        let connector = self.relying_party(issuer.clone()).await?;
        let authorization = connector
            .authorize_authentication(&AuthorizeAuthenticationRequest {
                state: "only-state".into(),
                nonce: nonce.clone(),
                redirect_uri: self.redirect.clone(),
                code_challenge: Some(digest(VERIFIER)),
                code_challenge_method: Some("S256".into()),
            })
            .await
            .map_err(|_| anyhow!("OAuthConnect authorization"))?;
        ensure!(
            authorization
                .authorization_url
                .starts_with(&format!("{issuer}/authorize?")),
            "wrong authority"
        );
        let start = self
            .client
            .get(authorization.authorization_url)
            .send()
            .await
            .map_err(|_| anyhow!("authorization transport"))?;
        let binding = start
            .headers()
            .get(header::SET_COOKIE)
            .context("correlation")?
            .to_str()?;
        ensure!(
            binding.contains("HttpOnly") && binding.contains("Secure"),
            "cookie attributes"
        );
        let cookie = binding.split(';').next().context("cookie")?.to_owned();
        let submitted = if self.slug == "northwind" {
            ensure!(
                start.status() == StatusCode::OK && start.text().await?.contains("Work username"),
                "LDAP form"
            );
            self.client
                .post(format!("{issuer}/ldap"))
                .header(header::ORIGIN, &self.origin)
                .form(&[
                    ("user", "alex"),
                    ("password", password),
                    ("action", "login"),
                ])
        } else {
            let response = saml_post(peer, &start).await?;
            self.client
                .post(format!("{issuer}/acs"))
                .form(&[("SAMLResponse", response)])
        };
        let submitted = submitted.header(header::COOKIE, cookie);
        let done = submitted.try_clone().context("form copy")?.send().await?;
        ensure!(
            done.status() == StatusCode::SEE_OTHER,
            "provider return failed"
        );
        ensure!(
            submitted.send().await?.status() == StatusCode::BAD_REQUEST,
            "duplicate provider return"
        );
        self.complete(&connector, nonce, done).await
    }

    async fn complete(
        &self,
        connector: &OidcClient,
        nonce: String,
        done: Response,
    ) -> Result<String> {
        let location = Url::parse(done.headers()[header::LOCATION].to_str()?)?;
        ensure!(
            location
                .as_str()
                .starts_with(&format!("{}?", self.redirect)),
            "callback mismatch"
        );
        let pairs = location
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        ensure!(
            pairs.get("state").is_some_and(|s| s == "only-state"),
            "state mismatch"
        );
        let code = pairs.get("code").context("code missing")?;
        let complete = CompleteAuthorizationRequest {
            redirect_uri: self.redirect.clone(),
            code: code.to_string(),
            code_verifier: Some(VERIFIER.into()),
            expected_nonce: nonce,
        };
        let (a, b) = tokio::join!(
            connector.complete_authorization(&complete),
            connector.complete_authorization(&complete)
        );
        ensure!(
            a.is_ok() != b.is_ok(),
            "expected one validated OAuthConnect result"
        );
        let auth = a.or(b).map_err(|_| anyhow!("no identity"))?;
        ensure!(
            auth.profile.email.is_none() && auth.tokens.refresh_token.is_none(),
            "unexpected authority"
        );
        ensure!(!auth.profile.id.is_empty(), "missing stable subject");
        Ok(auth.profile.id)
    }
}

async fn saml_post(client: &Client, response: &Response) -> Result<String> {
    let target = response.headers()[header::LOCATION].to_str()?;
    ensure!(
        target.starts_with("https://127.0.0.1:"),
        "unexpected fixture IdP"
    );
    let response = client
        .get(target)
        .send()
        .await
        .map_err(|_| anyhow!("SAML transport"))?;
    ensure!(
        response.status() == StatusCode::OK,
        "SAML IdP status {}",
        response.status()
    );
    let html = response
        .text()
        .await
        .map_err(|_| anyhow!("SAML form transport"))?;
    let input = html
        .split("<input")
        .find(|s| s.contains("name=\"SAMLResponse\""))
        .context("SAML form")?;
    let value = input
        .split_once("value=\"")
        .and_then(|(_, s)| s.split_once('"'))
        .context("SAML field")?
        .0;
    Ok(value
        .replace("&#x2B;", "+")
        .replace("&#x2F;", "/")
        .replace("&#x3D;", "="))
}
