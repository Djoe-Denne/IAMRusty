use super::{ACCOUNT_PATH, DENIED};
use axum::http::{uri::PathAndQuery, Method, StatusCode, Uri};
use browser_session_proof::challenge::SessionBinding;
use serde::Deserialize;

const API_PREFIXES: [&str; 4] = [
    "/iam/api/",
    "/hive/api/",
    "/manifesto/api/",
    "/telegraph/api/",
];
const MAX_TARGET_BYTES: usize = 1800;

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum ChallengeRequest {
    Account {},
    Renew {},
    Logout {},
    Request { method: String, target: String },
}

pub(super) struct Target<'a> {
    pub operation: &'static str,
    pub method: &'a str,
    pub path_and_query: &'a str,
}

impl ChallengeRequest {
    pub(super) fn target(&self) -> Result<Target<'_>, StatusCode> {
        Ok(match self {
            Self::Account {} => Target::account(),
            Self::Renew {} => Target {
                operation: "renew",
                method: "POST",
                path_and_query: "/iam/api/browser/renew",
            },
            Self::Logout {} => Target {
                operation: "logout",
                method: "POST",
                path_and_query: "/iam/api/browser/logout",
            },
            Self::Request { method, target } => Target::api(method, target)?,
        })
    }
}

impl<'a> Target<'a> {
    const fn account() -> Self {
        Self {
            operation: "account",
            method: "GET",
            path_and_query: ACCOUNT_PATH,
        }
    }

    pub(super) fn from_check(method: &'a Method, uri: &'a Uri) -> Result<Self, StatusCode> {
        if uri.path() == ACCOUNT_PATH {
            return if *method == Method::GET && uri.query().is_none() {
                Ok(Self::account())
            } else {
                Err(DENIED)
            };
        }
        let target = uri.path_and_query().ok_or(DENIED)?;
        Self::api(method.as_str(), target.as_str())
    }

    fn api(method: &'a str, raw: &'a str) -> Result<Self, StatusCode> {
        if !matches!(method, "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE")
            || raw.len() > MAX_TARGET_BYTES
        {
            return Err(DENIED);
        }
        let target = raw.parse::<PathAndQuery>().map_err(|_| DENIED)?;
        let path = target.path();
        if raw != target.as_str()
            || !API_PREFIXES.iter().any(|prefix| path.starts_with(prefix))
            || path.starts_with("/iam/api/browser/")
            || path.contains("//")
            || path.contains('\\')
            || path.split('/').any(|segment| matches!(segment, "." | ".."))
        {
            return Err(DENIED);
        }
        Ok(Self {
            operation: "request",
            method,
            path_and_query: raw,
        })
    }

    pub(super) fn is_read(&self) -> bool {
        matches!(self.method, "GET" | "HEAD")
    }

    pub(super) const fn binding<'b>(
        &'b self,
        digest: &'b [u8; 32],
        auth_epoch: u64,
        thumbprint: &'b [u8; 32],
        uri: &'b str,
    ) -> SessionBinding<'b> {
        SessionBinding {
            session_digest: digest,
            auth_epoch,
            key_thumbprint: thumbprint,
            operation: self.operation,
            method: self.method,
            uri,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ChallengeRequest, Target};
    use axum::http::{Method, Uri};

    #[test]
    fn challenge_and_actual_request_bind_the_same_exact_target_across_services() {
        for path in [
            "/iam/api/me",
            "/hive/api/organizations",
            "/manifesto/api/projects?limit=20&sort=recent",
            "/telegraph/api/notifications",
        ] {
            let request = ChallengeRequest::Request {
                method: "GET".into(),
                target: path.into(),
            };
            let issued = request.target().expect("allowed target");
            let actual: Uri = path.parse().expect("relative URI");
            let checked = Target::from_check(&Method::GET, &actual).expect("bound target");
            assert_eq!(issued.operation, checked.operation);
            assert_eq!(issued.method, checked.method);
            assert_eq!(issued.path_and_query, checked.path_and_query);
        }
    }

    #[test]
    fn resource_challenges_cannot_name_another_origin_or_a_session_or_private_endpoint() {
        for path in [
            "https://foreign.example.invalid/iam/api/me",
            "//foreign.example.invalid/iam/api/me",
            "/iam/internal/auth/browser-session/fallback",
            "/iam/api/browser/logout",
            "/iam/api/me#fragment",
            "/iam/api/../internal/auth/browser-session/fallback",
        ] {
            assert!(Target::api("GET", path).is_err());
        }
        let account: Uri = "/iam/api/browser/account?unexpected=true".parse().unwrap();
        assert!(Target::from_check(&Method::GET, &account).is_err());
        assert!(Target::api("CONNECT", "/iam/api/me").is_err());
    }

    #[test]
    fn service_challenge_requires_both_target_pieces_without_extra_fields() {
        let valid = r#"{"operation":"request","method":"POST","target":"/hive/api/organizations"}"#;
        let request: ChallengeRequest = serde_json::from_str(valid).unwrap();
        assert_eq!(request.target().unwrap().method, "POST");
        for invalid in [
            r#"{"operation":"request","method":"GET"}"#,
            r#"{"operation":"request","target":"/iam/api/me"}"#,
            r#"{"operation":"request","method":"GET","target":"/iam/api/me","extra":true}"#,
            r#"{"operation":"account","target":"/iam/api/me"}"#,
        ] {
            assert!(serde_json::from_str::<ChallengeRequest>(invalid).is_err());
        }
    }
}
