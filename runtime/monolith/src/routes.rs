use std::sync::Arc;

use axum::{routing::get, Router};
use readiness::{attach_ready, ReadinessProbe};

pub struct MonolithRouters {
    pub iam: Router,
    pub telegraph: Router,
    pub hive: Router,
    pub manifesto: Router,
    pub lazaret: Router,
    pub work_connect: Option<Router>,
}

pub fn compose_routes(routers: MonolithRouters, readiness: Arc<ReadinessProbe>) -> Router {
    let mut router = Router::new()
        .route("/health", get(monolith_health))
        .nest(iam_http_server::SERVICE_PREFIX, routers.iam)
        .nest(telegraph_http_server::SERVICE_PREFIX, routers.telegraph)
        .nest(hive_http::SERVICE_PREFIX, routers.hive)
        .nest(manifesto_http_server::SERVICE_PREFIX, routers.manifesto)
        .nest(lazaret_http::SERVICE_PREFIX, routers.lazaret);
    if let Some(work_connect) = routers.work_connect {
        router = router.nest(work_connect_http::SERVICE_PREFIX, work_connect);
    }
    attach_ready(router, readiness)
}

async fn monolith_health() -> &'static str {
    "OK"
}
