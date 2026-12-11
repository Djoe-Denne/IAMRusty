//! Downstream route fixture: the real browser proves its account to IAM over
//! TLS. The stand-in then supplies the verified peer extension and principal
//! that a gateway would pass to the protected route. This covers the IAM
//! handler boundary; the hosted campaign exercises actual Envoy Check.

use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{header, HeaderMap, Method, Request},
    response::Response,
    Router,
};
use rustycog::http::PeerClientCertificate;
use serde_json::Value;
use tower::ServiceExt as _;
use uuid::Uuid;

pub const GATEWAY_SAN: &str = "native-fixture-gateway";

pub struct AdmittedAccount {
    issuer: String,
    subject: Uuid,
}

impl AdmittedAccount {
    pub fn from_browser_read(issuer: &str, body: &Value) -> Self {
        let subject = body["id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
            .expect("validated browser account UUID");
        Self {
            issuer: issuer.to_owned(),
            subject,
        }
    }

    pub const fn subject(&self) -> Uuid {
        self.subject
    }
}

pub struct BrowserGateway {
    router: Router,
    peer: PeerClientCertificate,
}

impl BrowserGateway {
    pub fn for_listener(base: &str) -> Self {
        let port = url::Url::parse(base)
            .expect("fixture listener URL")
            .port()
            .expect("explicit fixture port");
        let router = crate::common::listener_leases()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|lease| lease.config.server.port == port)
            .expect("fixture-owned listener")
            .app
            .router();
        let peer = rcgen::generate_simple_self_signed(vec![GATEWAY_SAN.into()])
            .expect("stand-in gateway certificate");
        Self {
            router,
            peer: PeerClientCertificate {
                der: peer.cert.der().to_vec(),
            },
        }
    }

    pub async fn request(
        &self,
        method: Method,
        path: &str,
        account: Option<&AdmittedAccount>,
        body: Option<Value>,
    ) -> Response {
        self.request_with_headers(method, path, account, body, HeaderMap::new())
            .await
    }

    pub async fn request_with_headers(
        &self,
        method: Method,
        path: &str,
        account: Option<&AdmittedAccount>,
        body: Option<Value>,
        headers: HeaderMap,
    ) -> Response {
        let peer = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .extension(ConnectInfo(peer));
        if let Some(account) = account {
            request = request
                .extension(self.peer.clone())
                .header("x-forwarded-for", "192.0.2.10")
                .header("x-principal-iss", &account.issuer)
                .header("x-principal-sub", account.subject.to_string());
        }
        let body = body.map_or_else(Body::empty, |json| Body::from(json.to_string()));
        let mut request = request
            .header(header::CONTENT_TYPE, "application/json")
            .body(body)
            .expect("fixture request");
        request.headers_mut().extend(headers);
        self.router
            .clone()
            .oneshot(request)
            .await
            .expect("in-process IAM response")
    }
}
