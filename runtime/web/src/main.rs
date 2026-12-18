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
    if let Some(id) = path.strip_prefix("/projects/").or_else(|| {
        path.strip_prefix("/work-connections/")
            .filter(|tail| *tail != "test/complete")
    }) {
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
    let shell = Router::new()
        .route("/", get_service(ServeFile::new(dist.join("index.html"))))
        .route(
            "/status",
            get_service(ServeFile::new(dist.join("index.html"))),
        )
        .route(
            "/status/",
            get_service(ServeFile::new(dist.join("index.html"))),
        )
        .route(
            "/projects/{id}",
            get_service(ServeFile::new(dist.join("index.html"))),
        )
        .route(
            "/login",
            get_service(ServeFile::new(dist.join("index.html"))),
        )
        .route(
            "/login/complete",
            get_service(ServeFile::new(dist.join("index.html"))),
        )
        .route(
            "/account/settings",
            get_service(ServeFile::new(dist.join("index.html"))),
        )
        .route(
            "/work-connections",
            get_service(ServeFile::new(dist.join("index.html"))),
        )
        .route(
            "/work-connections/{id}",
            get_service(ServeFile::new(dist.join("index.html"))),
        )
        .route(
            "/work-connections/test/complete",
            get_service(ServeFile::new(dist.join("index.html"))),
        )
        .route(
            "/signup",
            get_service(ServeFile::new(dist.join("index.html"))),
        )
        .route(
            "/signup/complete",
            get_service(ServeFile::new(dist.join("index.html"))),
        )
        .route(
            "/verify-email",
            get_service(ServeFile::new(dist.join("index.html"))),
        )
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ))
        .merge(
            Router::new()
                .route(
                    "/reset-password",
                    get_service(ServeFile::new(dist.join("index.html"))),
                )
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
            ("/verify-email", StatusCode::OK, Some("no-cache")),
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
            if matches!(cache, Some("no-cache" | "no-store")) {
                let csp = response.headers()[header::CONTENT_SECURITY_POLICY]
                    .to_str()
                    .unwrap();
                assert!(csp.split("; ").any(|rule| rule == "script-src 'self'"));
                assert!(csp.split("; ").any(|rule| rule == "default-src 'self'"));
                assert!(csp.split("; ").any(|rule| rule == "img-src 'self' https:"));
                assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
            } else {
                assert!(
                    !response
                        .headers()
                        .contains_key(header::CONTENT_SECURITY_POLICY)
                );
                assert!(!response.headers().contains_key(header::REFERRER_POLICY));
            }
        }
    }
}
