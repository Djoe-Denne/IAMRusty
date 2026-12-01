use std::{env, path::Path};

use axum::{
    Router,
    http::{HeaderValue, header},
    routing::{get, get_service},
};
use tower_http::{
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
};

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
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ));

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
            (
                "/assets/app-fingerprint.js",
                StatusCode::OK,
                Some("public, max-age=31536000, immutable"),
            ),
            ("/assets/missing.js", StatusCode::NOT_FOUND, None),
            ("/iam/api/me", StatusCode::NOT_FOUND, None),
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
        }
    }
}
