//! Native contract client: standard JOSE proofs, not browser capability evidence.
use anyhow::{ensure, Context as _};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::{header, Client, Method, RequestBuilder, Response, StatusCode};
use serde_json::{json, Value};
use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

const SESSION: &str = "__Host-oodhive_session";
const FLOW: &str = "__Host-oodhive_login";
const GENERATION: &str = "__Host-oodhive_work_generation";
const OAUTH_BROWSER: &str = "__Host-iam-oauth-browser";

pub struct SignedRequestBuilder {
    builder: RequestBuilder,
    method: Method,
    htu: String,
    nonce: String,
    header: Header,
    signing_key: EncodingKey,
}

impl SignedRequestBuilder {
    fn sign_for_body(&self, body: &[u8]) -> String {
        let mut claims = json!({
            "htm": self.method.as_str(),
            "htu": self.htu,
            "iat": SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            "jti": uuid::Uuid::new_v4().simple().to_string(),
            "nonce": self.nonce,
        });
        if browser_session_proof::is_mutating_method(self.method.as_str()) {
            claims["payload_hash"] = json!(browser_session_proof::sha256_body_claim(body));
        }
        jsonwebtoken::encode(&self.header, &claims, &self.signing_key)
            .expect("fixture proof signing failed")
    }

    pub fn header<K, V>(mut self, key: K, value: V) -> Self
    where
        header::HeaderName: TryFrom<K>,
        <header::HeaderName as TryFrom<K>>::Error: Into<axum::http::Error>,
        header::HeaderValue: TryFrom<V>,
        <header::HeaderValue as TryFrom<V>>::Error: Into<axum::http::Error>,
    {
        self.builder = self.builder.header(key, value);
        self
    }

    pub fn json<T: serde::Serialize + ?Sized>(self, body: &T) -> RequestBuilder {
        let bytes = serde_json::to_vec(body).expect("fixture JSON body serialization failed");
        let proof = self.sign_for_body(&bytes);
        self.builder
            .header(header::CONTENT_TYPE, "application/json")
            .header("DPoP", proof)
            .body(bytes)
    }

    pub fn into_request_builder(self) -> RequestBuilder {
        let proof = self.sign_for_body(&[]);
        self.builder.header("DPoP", proof)
    }

    pub async fn send(self) -> reqwest::Result<Response> {
        self.into_request_builder().send().await
    }
}

pub struct BrowserSession {
    client: Client,
    base: String,
    origin: String,
    public_jwk: Value,
    signing_key: EncodingKey,
    flow_cookie: Option<String>,
    generation_cookie: Option<String>,
    session_cookie: Option<String>,
    oauth_cookie: Option<String>,
}

impl BrowserSession {
    pub fn new(client: Client, base: &str) -> anyhow::Result<Self> {
        Self::at_listener(client, base, base)
    }

    /// Send directly to a fixture replica while keeping the shared public origin.
    pub fn at_listener(client: Client, base: &str, public_base: &str) -> anyhow::Result<Self> {
        let pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
        let public = pair.public_key_raw();
        ensure!(
            public.len() == 65 && public[0] == 4,
            "expected uncompressed P-256 point"
        );
        let public_jwk = json!({
            "kty": "EC", "crv": "P-256",
            "x": URL_SAFE_NO_PAD.encode(&public[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&public[33..65]),
        });
        let signing_key = EncodingKey::from_ec_pem(pair.serialize_pem().as_bytes())
            .map_err(|_| anyhow::anyhow!("could not initialize fixture proof signer"))?;
        let origin = public_base
            .strip_suffix("/iam")
            .context("expected prefixed IAM base")?
            .to_owned();
        Ok(Self {
            client,
            base: base.to_owned(),
            origin,
            public_jwk,
            signing_key,
            flow_cookie: None,
            generation_cookie: None,
            session_cookie: None,
            oauth_cookie: None,
        })
    }

    pub fn request(&self, method: Method, operation: &str) -> RequestBuilder {
        let mut request = self
            .client
            .request(method, format!("{}/api/browser/{operation}", self.base))
            .header(header::ORIGIN, &self.origin)
            .header("Sec-Fetch-Site", "same-origin");
        let oauth = match operation {
            "github/signup/complete" | "github/signup/confirm" => self.oauth_cookie.as_deref(),
            _ => None,
        };
        let cookies: Vec<&str> = [
            self.flow_cookie.as_deref(),
            self.generation_cookie.as_deref(),
            self.session_cookie.as_deref(),
            oauth,
        ]
        .into_iter()
        .flatten()
        .collect();
        if !cookies.is_empty() {
            request = request.header(header::COOKIE, cookies.join("; "));
        }
        request
    }

    pub fn bootstrap(&self, origin: &str, site: &str) -> RequestBuilder {
        self.client
            .post(format!("{}/api/browser/challenge", self.base))
            .header(header::ORIGIN, origin)
            .header("Sec-Fetch-Site", site)
            .json(&json!({"operation": "password", "public_jwk": self.public_jwk}))
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn github_callback(&self, query: &[(&str, &str)]) -> anyhow::Result<RequestBuilder> {
        self.github_callback_for("callback", query)
    }

    pub fn github_signup_callback(&self, query: &[(&str, &str)]) -> anyhow::Result<RequestBuilder> {
        self.github_callback_for("signup-callback", query)
    }

    fn github_callback_for(
        &self,
        callback: &str,
        query: &[(&str, &str)],
    ) -> anyhow::Result<RequestBuilder> {
        let flow = self
            .flow_cookie
            .as_deref()
            .context("missing pending flow cookie")?;
        let oauth = self
            .oauth_cookie
            .as_deref()
            .context("missing OAuth browser cookie")?;
        let mut cookies = format!("{flow}; {oauth}");
        if let Some(generation) = &self.generation_cookie {
            cookies.push_str("; ");
            cookies.push_str(generation);
        }
        Ok(self
            .client
            .get(format!("{}/api/auth/github/{callback}", self.base))
            .header(header::COOKIE, cookies)
            .query(query))
    }

    pub async fn signed(
        &mut self,
        method: Method,
        operation: &str,
    ) -> anyhow::Result<SignedRequestBuilder> {
        self.signed_request(method, operation, false).await
    }

    pub async fn signed_guided(
        &mut self,
        method: Method,
        operation: &str,
    ) -> anyhow::Result<SignedRequestBuilder> {
        self.signed_request(method, operation, true).await
    }

    async fn signed_request(
        &mut self,
        method: Method,
        operation: &str,
        guided_existing: bool,
    ) -> anyhow::Result<SignedRequestBuilder> {
        let operation_name = match operation {
            "github/start" => "github_start",
            "github/signup/start" => "github_signup_start",
            "github/signup/complete" => "github_signup_complete",
            "github/signup/confirm" => "github_signup_confirm",
            "signup/complete" => "signup_complete",
            "step-up" => "step_up",
            other => other,
        };
        let mut body = json!({"operation": operation_name});
        let starts_flow = matches!(
            operation_name,
            "password" | "github_start" | "signup" | "github_signup_start"
        );
        if starts_flow {
            body["public_jwk"] = self.public_jwk.clone();
        }
        if guided_existing {
            ensure!(
                matches!(operation_name, "password" | "github_start"),
                "guided evidence fixture applies only to a sign-in bootstrap"
            );
            body["guided_existing"] = json!(true);
        }
        let response = self
            .request(Method::POST, "challenge")
            .json(&body)
            .send()
            .await?;
        check_status(
            &response,
            StatusCode::OK,
            &format!("bound challenge for {operation_name}"),
        )?;
        no_store(&response)?;
        if starts_flow {
            no_authenticated_cookie(&response)?;
        }
        self.remember_cookies(&response)?;
        let challenge = safe_json(response).await?;
        ensure!(
            challenge
                .as_object()
                .is_some_and(|object| object.len() == 4),
            "challenge must expose only nonce, key id, server time and lifetime"
        );
        ensure!(
            challenge["expires_in"] == 60
                && challenge["server_time"].is_number()
                && challenge["key_id"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty()),
            "challenge must describe a bounded server-time context"
        );
        let nonce = challenge["nonce"]
            .as_str()
            .context("challenge nonce absent")?;
        ensure!(
            URL_SAFE_NO_PAD
                .decode(nonce)
                .is_ok_and(|bytes| bytes.len() == 32),
            "challenge nonce must be 32 random bytes"
        );
        let mut header = Header::new(Algorithm::ES256);
        header.typ = Some("dpop+jwt".into());
        header.jwk = Some(
            serde_json::from_value(self.public_jwk.clone())
                .map_err(|_| anyhow::anyhow!("invalid fixture public JWK"))?,
        );
        let htu = format!("{}/iam/api/browser/{operation}", self.origin);
        let builder = self.request(method.clone(), operation);
        Ok(SignedRequestBuilder {
            builder,
            method,
            htu,
            nonce: nonce.to_owned(),
            header,
            signing_key: self.signing_key.clone(),
        })
    }

    pub fn remember_cookies(&mut self, response: &Response) -> anyhow::Result<()> {
        for value in response.headers().get_all(header::SET_COOKIE) {
            let value = value
                .to_str()
                .map_err(|_| anyhow::anyhow!("invalid cookie encoding"))?;
            let pair = value.split(';').next().context("cookie pair absent")?;
            let Some((name, reference)) = pair.split_once('=') else {
                continue;
            };
            if !matches!(name, SESSION | FLOW | OAUTH_BROWSER | GENERATION) {
                continue;
            }
            let attributes: Vec<_> = value.split(';').skip(1).map(str::trim).collect();
            let max_age = attributes.iter().find_map(|attribute| {
                attribute
                    .strip_prefix("Max-Age=")
                    .and_then(|age| age.parse::<i64>().ok())
            });
            let slot = match name {
                SESSION => &mut self.session_cookie,
                FLOW => &mut self.flow_cookie,
                GENERATION => &mut self.generation_cookie,
                _ => &mut self.oauth_cookie,
            };
            ensure!(
                attributes.contains(&"Secure")
                    && attributes.contains(&"HttpOnly")
                    && attributes.contains(&"SameSite=Lax")
                    && attributes.contains(&"Path=/")
                    && !attributes
                        .iter()
                        .any(|attribute| attribute.to_ascii_lowercase().starts_with("domain=")),
                "browser references must use the exact host-only secure scope"
            );
            if max_age == Some(0) {
                ensure!(
                    reference.is_empty(),
                    "expired cookie must clear its reference"
                );
                *slot = None;
                continue;
            }
            let limit = if name == SESSION { 43_200 } else { 600 };
            ensure!(
                max_age.is_some_and(|age| age > 0 && age <= limit),
                "browser reference lifetime must be bounded"
            );
            ensure!(
                URL_SAFE_NO_PAD
                    .decode(reference)
                    .is_ok_and(|bytes| bytes.len() == 32),
                "opaque reference must decode to 32 bytes"
            );
            *slot = Some(pair.to_owned());
        }
        Ok(())
    }

    pub const fn has_session(&self) -> bool {
        self.session_cookie.is_some()
    }

    pub fn session_digest(&self) -> anyhow::Result<String> {
        let reference = self
            .session_cookie
            .as_deref()
            .and_then(|cookie| cookie.strip_prefix("__Host-oodhive_session="))
            .context("missing authenticated browser reference")?;
        let digest = browser_session_proof::reference::session_digest(reference)
            .map_err(|_| anyhow::anyhow!("invalid authenticated browser reference"))?;
        let mut encoded = String::with_capacity(digest.len() * 2);
        for byte in digest {
            write!(&mut encoded, "{byte:02x}")?;
        }
        Ok(encoded)
    }

    pub fn copy_session_from(&mut self, other: &Self) {
        self.session_cookie.clone_from(&other.session_cookie);
    }
}

pub fn check_status(response: &Response, expected: StatusCode, stage: &str) -> anyhow::Result<()> {
    ensure!(
        response.status() == expected,
        "{stage}: expected HTTP {expected}, got {}",
        response.status()
    );
    Ok(())
}

pub fn no_store(response: &Response) -> anyhow::Result<()> {
    ensure!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.split(',').any(|part| part.trim() == "no-store")),
        "every browser API response must forbid caching"
    );
    Ok(())
}

pub fn no_authenticated_cookie(response: &Response) -> anyhow::Result<()> {
    for value in response.headers().get_all(header::SET_COOKIE) {
        let value = value
            .to_str()
            .map_err(|_| anyhow::anyhow!("invalid cookie encoding"))?;
        ensure!(
            !value.starts_with(&format!("{SESSION}="))
                || value
                    .split(';')
                    .skip(1)
                    .any(|attribute| attribute.trim() == "Max-Age=0"),
            "refusal/bootstrap must not establish an authenticated cookie"
        );
    }
    Ok(())
}

pub async fn safe_json(response: Response) -> anyhow::Result<Value> {
    response
        .json()
        .await
        .map_err(|_| anyhow::anyhow!("browser response must be JSON"))
}

pub async fn error(response: Response, status: StatusCode, code: &str) -> anyhow::Result<Value> {
    check_status(&response, status, "browser denial")?;
    no_store(&response)?;
    no_authenticated_cookie(&response)?;
    let body = safe_json(response).await?;
    ensure!(
        body.as_object().is_some_and(|object| object.len() == 1)
            && body["error"]
                .as_object()
                .is_some_and(|object| object.len() == 2)
            && body["error"]["code"] == code
            && body["error"]["message"].is_string(),
        "browser denial must use only the stable safe error envelope"
    );
    Ok(body)
}
