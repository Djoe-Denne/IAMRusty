use std::{env, path::Path};

use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, get_service},
};
use tower_http::{
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
};

// Client-side navigation preserves the policy from the original entry document.
const WEB_CSP: &str = concat!(
    "default-src 'self'; script-src 'self'; ",
    "style-src 'self' 'unsafe-inline'; ",
    "img-src 'self' https:; ",
    "object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"
);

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
                .route("/verify-email", get_service(index))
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
            header::HeaderName::from_static("reporting-endpoints"),
            HeaderValue::from_static(r#"oodhive-integrity="/.well-known/integrity-reports""#),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::HeaderName::from_static("integrity-policy-report-only"),
            HeaderValue::from_static(
                "blocked-destinations=(script), endpoints=(oodhive-integrity)",
            ),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::HeaderName::from_static("cross-origin-opener-policy"),
            HeaderValue::from_static("same-origin"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::HeaderName::from_static("cross-origin-resource-policy"),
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
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dist = env::var("AIFORALL_WEB_DIST").unwrap_or_else(|_| "web/dist".into());
    let dist = Path::new(&dist);
    tokio::fs::File::open(dist.join("index.html")).await?;
    let address = env::var("AIFORALL_WEB_BIND").unwrap_or_else(|_| "127.0.0.1:8085".into());
    let listener = tokio::net::TcpListener::bind(address).await?;
    axum::serve(listener, routes(dist)).await?;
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
        if shell {
            let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
            assert!(csp.split("; ").any(|rule| rule == "script-src 'self'"));
            assert!(csp.split("; ").any(|rule| rule == "default-src 'self'"));
            assert!(csp.split("; ").any(|rule| rule == "img-src 'self' https:"));
            assert!(csp.split("; ").any(|rule| rule == "frame-ancestors 'none'"));
            assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
            assert_eq!(
                headers["permissions-policy"],
                "camera=(), microphone=(), geolocation=()"
            );
            assert_eq!(
                headers["reporting-endpoints"],
                r#"oodhive-integrity="/.well-known/integrity-reports""#
            );
            assert!(
                headers["integrity-policy-report-only"]
                    .to_str()
                    .unwrap()
                    .contains("blocked-destinations=(script)")
            );
            assert!(
                headers["integrity-policy-report-only"]
                    .to_str()
                    .unwrap()
                    .contains("endpoints=(oodhive-integrity)")
            );
            assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY");
            assert_eq!(headers["cross-origin-opener-policy"], "same-origin");
            assert_eq!(headers["cross-origin-resource-policy"], "same-origin");
        } else {
            assert!(!headers.contains_key(header::CONTENT_SECURITY_POLICY));
            assert!(!headers.contains_key(header::REFERRER_POLICY));
            assert!(!headers.contains_key("permissions-policy"));
            assert!(!headers.contains_key("reporting-endpoints"));
            assert!(!headers.contains_key("integrity-policy-report-only"));
            assert!(!headers.contains_key(header::X_FRAME_OPTIONS));
            assert!(!headers.contains_key("cross-origin-opener-policy"));
            assert!(!headers.contains_key("cross-origin-resource-policy"));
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
}
