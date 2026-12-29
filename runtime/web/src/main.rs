use std::{env, net::SocketAddr, path::Path, sync::Arc, time::Duration};

use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, get_service},
};
use axum_server::tls_rustls::RustlsConfig;
use rustls::{
    RootCertStore, ServerConfig as RustlsServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject as _},
    server::WebPkiClientVerifier,
};
use tower_http::{
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
    timeout::TimeoutLayer,
};

// Client-side navigation preserves the policy from the original entry document.
// `img-src` forbids arbitrary third-party HTTPS image beacons; `style-src` retains
// `'unsafe-inline'` solely for Emotion/MUI runtime style tags.
const WEB_CSP: &str = concat!(
    "default-src 'self'; script-src 'self'; ",
    "style-src 'self' 'unsafe-inline'; ",
    "img-src 'self' data:; ",
    "object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"
);

struct WebTlsPolicy;

impl WebTlsPolicy {
    /// Require an explicit non-empty `RUN_ENV` before binding the Web listener.
    fn require_run_env(run_env: Option<&str>) -> Result<&str, &'static str> {
        run_env
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or("RUN_ENV must be explicitly set before starting aiforall-web (refusing implicit startup)")
    }

    /// Fail-closed runtime environment classification matching
    /// `crates/security-invariants::is_hardened_runtime`.
    fn requires_mtls(run_env: Option<&str>) -> bool {
        let Some(env) = run_env.map(str::trim).filter(|v| !v.is_empty()) else {
            return true;
        };
        !(env.eq_ignore_ascii_case("development")
            || env.eq_ignore_ascii_case("dev")
            || env.eq_ignore_ascii_case("test")
            || env.eq_ignore_ascii_case("local"))
    }
}

fn load_mtls_config(
    cert_path: &str,
    key_path: &str,
    client_ca_path: &str,
) -> Result<RustlsConfig, Box<dyn std::error::Error>> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let certs: Vec<_> = CertificateDer::pem_file_iter(cert_path)?.collect::<Result<_, _>>()?;
    let key = PrivateKeyDer::from_pem_file(key_path)?;
    let mut roots = RootCertStore::empty();
    for ca in CertificateDer::pem_file_iter(client_ca_path)? {
        roots.add(ca?)?;
    }
    if roots.is_empty() {
        return Err("empty client CA bundle in WEB_TLS_CLIENT_CA_PATH".into());
    }
    let verifier = WebPkiClientVerifier::builder(Arc::new(roots)).build()?;
    let tls = RustlsServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
        .with_client_cert_verifier(verifier)
        .with_single_cert(certs, key)?;
    Ok(RustlsConfig::from_config(Arc::new(tls)))
}

async fn require_canonical_resource_path(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if let Some(id) = path
        .strip_prefix("/projects/")
        .or_else(|| path.strip_prefix("/organizations/"))
        .or_else(|| {
            path.strip_prefix("/work-connections/")
                .filter(|tail| *tail != "test/complete")
        })
    {
        let is_canonical = id.len() == 36
            && id.bytes().enumerate().all(|(index, byte)| match index {
                8 | 13 | 18 | 23 => byte == b'-',
                _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte),
            });
        if !is_canonical {
            return StatusCode::NOT_FOUND.into_response();
        }
    }
    next.run(request).await
}

fn routes(dist: &Path) -> Router {
    let index = ServeFile::new(dist.join("index.html"));
    let mut pages = Router::new();
    for path in [
        "/",
        "/status",
        "/status/",
        "/projects/{id}",
        "/login",
        "/login/complete",
        "/account/settings",
        "/organizations",
        "/organizations/{id}",
        "/work-connections",
        "/work-connections/{id}",
        "/work-connections/test/complete",
        "/signup",
        "/signup/complete",
    ] {
        pages = pages.route(path, get_service(index.clone()));
    }
    let shell = pages
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ))
        .merge(
            Router::new()
                .route("/reset-password", get_service(index.clone()))
                .route("/verify-email", get_service(index.clone()))
                .route("/account/lifecycle-followup", get_service(index))
                .layer(SetResponseHeaderLayer::overriding(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("no-store"),
                )),
        )
        .layer(SetResponseHeaderLayer::overriding(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(WEB_CSP),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::HeaderName::from_static("permissions-policy"),
            HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::HeaderName::from_static("cross-origin-opener-policy"),
            HeaderValue::from_static("same-origin"),
        ))
        .route_layer(middleware::from_fn(require_canonical_resource_path));

    let assets = Router::new()
        .nest_service(
            "/assets",
            ServeDir::new(dist.join("assets")).append_index_html_on_directories(false),
        )
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            |response: &axum::response::Response| {
                response
                    .status()
                    .is_success()
                    .then(|| HeaderValue::from_static("public, max-age=31536000, immutable"))
            },
        ));

    Router::new()
        .merge(shell)
        .merge(assets)
        .route("/_web/health", get(|| async { "ok" }))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(15),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::HeaderName::from_static("cross-origin-resource-policy"),
            HeaderValue::from_static("same-origin"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let run_env_raw = env::var("RUN_ENV").ok();
    let run_env = WebTlsPolicy::require_run_env(run_env_raw.as_deref())?;
    let dist = env::var("AIFORALL_WEB_DIST").unwrap_or_else(|_| "web/dist".into());
    let dist = Path::new(&dist);
    tokio::fs::File::open(dist.join("index.html")).await?;
    let address = env::var("AIFORALL_WEB_BIND").unwrap_or_else(|_| "127.0.0.1:8085".into());
    let app = routes(dist);
    let tls_cert = env::var("AIFORALL_WEB_TLS_CERT_PATH")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let tls_key = env::var("AIFORALL_WEB_TLS_KEY_PATH")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let tls_ca = env::var("AIFORALL_WEB_TLS_CLIENT_CA_PATH")
        .ok()
        .filter(|v| !v.trim().is_empty());
    match (tls_cert, tls_key, tls_ca) {
        (Some(cert), Some(key), Some(ca)) => {
            let addr: SocketAddr = address.parse()?;
            let tls = load_mtls_config(&cert, &key, &ca)?;
            axum_server::bind_rustls(addr, tls)
                .serve(app.into_make_service())
                .await?;
        }
        (None, None, None) if !WebTlsPolicy::requires_mtls(Some(run_env)) => {
            let listener = tokio::net::TcpListener::bind(address).await?;
            axum::serve(listener, app).await?;
        }
        _ => {
            return Err(
                "AIFORALL_WEB_TLS_CERT_PATH, AIFORALL_WEB_TLS_KEY_PATH, and AIFORALL_WEB_TLS_CLIENT_CA_PATH are required in hardened runtimes"
                    .into(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    use super::*;

    fn assert_shell_policy(response: &Response, shell: bool) {
        let headers = response.headers();
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(headers["cross-origin-resource-policy"], "same-origin");
        if shell {
            let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
            assert!(csp.split("; ").any(|rule| rule == "script-src 'self'"));
            assert!(csp.split("; ").any(|rule| rule == "default-src 'self'"));
            assert!(csp.split("; ").any(|rule| rule == "img-src 'self' data:"));
            assert!(csp.split("; ").any(|rule| rule == "frame-ancestors 'none'"));
            assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
            assert_eq!(
                headers["permissions-policy"],
                "camera=(), microphone=(), geolocation=()"
            );
            assert!(!headers.contains_key("reporting-endpoints"));
            assert!(!headers.contains_key("integrity-policy-report-only"));
            assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY");
            assert_eq!(headers["cross-origin-opener-policy"], "same-origin");
        } else {
            assert!(!headers.contains_key(header::CONTENT_SECURITY_POLICY));
            assert!(!headers.contains_key(header::REFERRER_POLICY));
            assert!(!headers.contains_key("permissions-policy"));
            assert!(!headers.contains_key("reporting-endpoints"));
            assert!(!headers.contains_key("integrity-policy-report-only"));
            assert!(!headers.contains_key(header::X_FRAME_OPTIONS));
            assert!(!headers.contains_key("cross-origin-opener-policy"));
        }
    }

    #[tokio::test]
    async fn only_html_routes_get_the_app_shell_and_only_assets_are_immutable() {
        let dist = tempfile::tempdir().unwrap();
        std::fs::write(dist.path().join("index.html"), "<html>AIForAll</html>").unwrap();
        std::fs::create_dir(dist.path().join("assets")).unwrap();
        std::fs::write(dist.path().join("assets/app-fingerprint.js"), "export {};").unwrap();
        let app = routes(dist.path());

        for (path, status, cache) in [
            ("/", StatusCode::OK, Some("no-cache")),
            ("/status", StatusCode::OK, Some("no-cache")),
            ("/login", StatusCode::OK, Some("no-cache")),
            ("/login/complete", StatusCode::OK, Some("no-cache")),
            ("/account/settings", StatusCode::OK, Some("no-cache")),
            ("/account/settings/other", StatusCode::NOT_FOUND, None),
            (
                "/account/lifecycle-followup",
                StatusCode::OK,
                Some("no-store"),
            ),
            (
                "/account/lifecycle-followup/other",
                StatusCode::NOT_FOUND,
                None,
            ),
            ("/organizations", StatusCode::OK, Some("no-cache")),
            (
                "/organizations/6f31cf47-09e7-4321-9998-f97423cb57bc",
                StatusCode::OK,
                Some("no-cache"),
            ),
            ("/organizations/invalid", StatusCode::NOT_FOUND, None),
            (
                "/organizations/6F31CF47-09E7-4321-9998-F97423CB57BC",
                StatusCode::NOT_FOUND,
                None,
            ),
            ("/work-connections", StatusCode::OK, Some("no-cache")),
            (
                "/work-connections/6f31cf47-09e7-4321-9998-f97423cb57bc",
                StatusCode::OK,
                Some("no-cache"),
            ),
            (
                "/work-connections/test/complete",
                StatusCode::OK,
                Some("no-cache"),
            ),
            ("/work-connections/invalid", StatusCode::NOT_FOUND, None),
            ("/work-connections/test/other", StatusCode::NOT_FOUND, None),
            ("/signup", StatusCode::OK, Some("no-cache")),
            ("/signup/complete", StatusCode::OK, Some("no-cache")),
            ("/verify-email", StatusCode::OK, Some("no-store")),
            (
                "/projects/6f31cf47-09e7-4321-9998-f97423cb57bc",
                StatusCode::OK,
                Some("no-cache"),
            ),
            ("/projects/not-a-project-id", StatusCode::NOT_FOUND, None),
            (
                "/projects/6f31cf47-09e7-4321-9998-f97423cb57bc/extra",
                StatusCode::NOT_FOUND,
                None,
            ),
            (
                "/projects/%36f31cf47-09e7-4321-9998-f97423cb57bc",
                StatusCode::NOT_FOUND,
                None,
            ),
            (
                "/reset-password?token=synthetic-fixture",
                StatusCode::OK,
                Some("no-store"),
            ),
            ("/reset-password/other", StatusCode::NOT_FOUND, None),
            (
                "/assets/app-fingerprint.js",
                StatusCode::OK,
                Some("public, max-age=31536000, immutable"),
            ),
            ("/assets/missing.js", StatusCode::NOT_FOUND, None),
            ("/iam/api/me", StatusCode::NOT_FOUND, None),
            ("/login/unrelated", StatusCode::NOT_FOUND, None),
            ("/unknown", StatusCode::NOT_FOUND, None),
        ] {
            let request = Request::builder().uri(path).body(Body::empty()).unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), status, "{path}");
            assert_eq!(
                response
                    .headers()
                    .get(header::CACHE_CONTROL)
                    .map(|value| value.to_str().unwrap()),
                cache,
                "{path}",
            );
            assert_shell_policy(&response, matches!(cache, Some("no-cache" | "no-store")));
        }
    }

    #[test]
    fn hardened_runtime_fails_closed_and_mtls_rejects_missing_files() {
        assert!(WebTlsPolicy::require_run_env(None).is_err());
        assert!(WebTlsPolicy::require_run_env(Some("")).is_err());
        assert!(WebTlsPolicy::require_run_env(Some("   ")).is_err());
        assert_eq!(
            WebTlsPolicy::require_run_env(Some(" production ")),
            Ok("production")
        );
        assert!(WebTlsPolicy::requires_mtls(None));
        assert!(WebTlsPolicy::requires_mtls(Some("")));
        assert!(WebTlsPolicy::requires_mtls(Some("production")));
        assert!(!WebTlsPolicy::requires_mtls(Some("development")));
        assert!(!WebTlsPolicy::requires_mtls(Some("test")));
        assert!(load_mtls_config("missing.crt", "missing.key", "missing.ca").is_err());
    }
}
