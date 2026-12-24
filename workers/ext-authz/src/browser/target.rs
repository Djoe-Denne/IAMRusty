use super::{ACCOUNT_PATH, CHALLENGE_BODY_LIMIT, DENIED};
use axum::http::{uri::PathAndQuery, Method, StatusCode, Uri};
use browser_session_proof::challenge::SessionBinding;
use serde::{Deserialize, Deserializer};

const API_PREFIXES: [&str; 4] = [
    "/iam/api/",
    "/hive/api/",
    "/manifesto/api/",
    "/telegraph/api/",
];
const MAX_TARGET_BYTES: usize = 1800;
const LINK_START: &str = "/iam/api/browser/github/link/start";
const LINK_COMPLETE: &str = "/iam/api/browser/github/link/complete";
const LINK_CONFIRM: &str = "/iam/api/browser/github/link/confirm";
const WORK_START: &str = "/iam/api/browser/enterprise/link/start";
const WORK_COMPLETE: &str = "/iam/api/browser/enterprise/link/complete";
const WORK_CONFIRM: &str = "/iam/api/browser/enterprise/link/confirm";
const WORK_CANCEL: &str = "/iam/api/browser/enterprise/link/cancel";
const WORK_TEST: &str = "/iam/api/browser/enterprise/test/start";

pub(super) enum ChallengeRequest {
    Account,
    Renew,
    Logout,
    StepUp,
    Authenticator,
    GithubLinkStart,
    GithubLinkComplete,
    GithubLinkConfirm,
    EnterpriseLinkStart,
    EnterpriseLinkComplete,
    EnterpriseLinkConfirm,
    EnterpriseLinkCancel,
    EnterpriseTestStart,
    Request { method: String, target: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChallengeFields {
    operation: String,
    #[serde(default, deserialize_with = "present_string")]
    method: Option<String>,
    #[serde(default, deserialize_with = "present_string")]
    target: Option<String>,
}

fn present_string<'de, D: Deserializer<'de>>(parser: D) -> Result<Option<String>, D::Error> {
    String::deserialize(parser).map(Some)
}

pub(super) struct Target<'a> {
    pub operation: &'static str,
    pub method: &'a str,
    pub path_and_query: &'a str,
}

impl ChallengeRequest {
    pub(super) fn parse(body: &[u8]) -> Result<Self, StatusCode> {
        if body.len() > CHALLENGE_BODY_LIMIT {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        // Serde also accepts positional arrays for structs; this protocol is object-only.
        if body.trim_ascii_start().first() != Some(&b'{') {
            return Err(StatusCode::BAD_REQUEST);
        }
        // Decode only the three string fields, without buffering a tagged enum's contents.
        let mut parser = serde_json::Deserializer::from_slice(body);
        let fields =
            ChallengeFields::deserialize(&mut parser).map_err(|_| StatusCode::BAD_REQUEST)?;
        parser.end().map_err(|_| StatusCode::BAD_REQUEST)?;
        match (fields.operation.as_str(), fields.method, fields.target) {
            ("account", None, None) => Ok(Self::Account),
            ("renew", None, None) => Ok(Self::Renew),
            ("logout", None, None) => Ok(Self::Logout),
            ("step_up", None, None) => Ok(Self::StepUp),
            ("authenticator", None, None) => Ok(Self::Authenticator),
            ("github_link_start", None, None) => Ok(Self::GithubLinkStart),
            ("github_link_complete", None, None) => Ok(Self::GithubLinkComplete),
            ("github_link_confirm", None, None) => Ok(Self::GithubLinkConfirm),
            ("enterprise_link_start", None, None) => Ok(Self::EnterpriseLinkStart),
            ("enterprise_link_complete", None, None) => Ok(Self::EnterpriseLinkComplete),
            ("enterprise_link_confirm", None, None) => Ok(Self::EnterpriseLinkConfirm),
            ("enterprise_link_cancel", None, None) => Ok(Self::EnterpriseLinkCancel),
            ("enterprise_test_start", None, None) => Ok(Self::EnterpriseTestStart),
            ("request", Some(method), Some(target)) => Ok(Self::Request { method, target }),
            _ => Err(StatusCode::BAD_REQUEST),
        }
    }

    pub(super) fn target(&self) -> Result<Target<'_>, StatusCode> {
        Ok(match self {
            Self::Account => Target::account(),
            Self::Renew => Target {
                operation: "renew",
                method: "POST",
                path_and_query: "/iam/api/browser/renew",
            },
            Self::Logout => Target {
                operation: "logout",
                method: "POST",
                path_and_query: "/iam/api/browser/logout",
            },
            Self::StepUp => Target {
                operation: "step_up",
                method: "POST",
                path_and_query: "/iam/api/browser/step-up",
            },
            Self::Authenticator => Target {
                operation: "authenticator",
                method: "POST",
                path_and_query: "/iam/api/browser/authenticator",
            },
            Self::Request { method, target } => Target::api(method, target)?,
            Self::GithubLinkStart => Target::link(LINK_START).ok_or(DENIED)?,
            Self::GithubLinkComplete => Target::link(LINK_COMPLETE).ok_or(DENIED)?,
            Self::GithubLinkConfirm => Target::link(LINK_CONFIRM).ok_or(DENIED)?,
            Self::EnterpriseLinkStart => Target::link(WORK_START).ok_or(DENIED)?,
            Self::EnterpriseLinkComplete => Target::link(WORK_COMPLETE).ok_or(DENIED)?,
            Self::EnterpriseLinkConfirm => Target::link(WORK_CONFIRM).ok_or(DENIED)?,
            Self::EnterpriseLinkCancel => Target::link(WORK_CANCEL).ok_or(DENIED)?,
            Self::EnterpriseTestStart => Target::link(WORK_TEST).ok_or(DENIED)?,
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
        if let Some(target) = Self::link(uri.path()) {
            return if *method == Method::POST && uri.query().is_none() {
                Ok(target)
            } else {
                Err(DENIED)
            };
        }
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
            || legacy_provider_start(path)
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

    fn link(path: &str) -> Option<Target<'static>> {
        let (operation, path_and_query) = match path {
            LINK_START => ("github_link_start", LINK_START),
            LINK_COMPLETE => ("github_link_complete", LINK_COMPLETE),
            LINK_CONFIRM => ("github_link_confirm", LINK_CONFIRM),
            WORK_START => ("enterprise_link_start", WORK_START),
            WORK_COMPLETE => ("enterprise_link_complete", WORK_COMPLETE),
            WORK_CONFIRM => ("enterprise_link_confirm", WORK_CONFIRM),
            WORK_CANCEL => ("enterprise_link_cancel", WORK_CANCEL),
            WORK_TEST => ("enterprise_test_start", WORK_TEST),
            _ => return None,
        };
        Some(Target {
            operation,
            method: "POST",
            path_and_query,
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

fn legacy_provider_start(path: &str) -> bool {
    path.strip_prefix("/iam/api/auth/").is_some_and(|suffix| {
        suffix.split_once('/').is_some_and(|(provider, action)| {
            !provider.is_empty() && matches!(action, "link" | "relink-start")
        })
    })
}

#[cfg(test)]
mod tests {
    use super::{ChallengeRequest, Target, CHALLENGE_BODY_LIMIT};
    use axum::http::{Method, StatusCode, Uri};

    #[test]
    fn s1_browser_policy_denies_legacy_link_and_relink_start_targets() {
        for provider in ["github", "gitlab"] {
            for action in ["link", "relink-start"] {
                let path = format!("/iam/api/auth/{provider}/{action}");
                let request = ChallengeRequest::Request {
                    method: "GET".to_owned(),
                    target: path.clone(),
                };
                assert!(
                    matches!(request.target(), Err(StatusCode::FORBIDDEN)),
                    "browser resource challenges must deny legacy {action} START"
                );
                let uri: Uri = path
                    .parse()
                    .unwrap_or_else(|_| panic!("fixed legacy START fixture URI"));
                assert!(
                    matches!(
                        Target::from_check(&Method::GET, &uri),
                        Err(StatusCode::FORBIDDEN)
                    ),
                    "Check must deny legacy {action} START for browser admission"
                );
            }
        }
    }

    #[test]
    fn s1_browser_policy_keeps_ordinary_resources_and_staged_link_available() {
        let ordinary: Uri = "/iam/api/me"
            .parse()
            .unwrap_or_else(|_| panic!("fixed ordinary resource fixture URI"));
        let target = Target::from_check(&Method::GET, &ordinary)
            .unwrap_or_else(|_| panic!("ordinary browser account resources must remain allowed"));
        assert_eq!(target.operation, "request");
        assert_eq!(target.path_and_query, "/iam/api/me");
        let staged: Uri = "/iam/api/browser/github/link/start"
            .parse()
            .unwrap_or_else(|_| panic!("fixed staged Link fixture URI"));
        let target = Target::from_check(&Method::POST, &staged)
            .unwrap_or_else(|_| panic!("the explicit staged Link START must remain allowed"));
        assert_eq!(target.operation, "github_link_start");
        assert_eq!(target.method, "POST");
    }

    #[test]
    fn authenticator_challenge_selects_only_the_fixed_writer_operation() {
        let request = ChallengeRequest::parse(br#"{"operation":"authenticator"}"#)
            .expect("authenticated replacement challenge");
        let target = request.target().expect("fixed replacement route");
        assert_eq!(target.method, "POST");
        assert_eq!(target.path_and_query, "/iam/api/browser/authenticator");
        assert_eq!(target.operation, "authenticator");
        assert!(ChallengeRequest::parse(
            br#"{"operation":"authenticator","target":"/iam/api/me"}"#
        )
        .is_err());
    }

    #[test]
    fn github_link_challenge_operations_bind_exact_post_targets() {
        // STORY-005: the session supplies account identity; these names select
        // exact Link operations, not a caller-provided resource or account.
        for (operation, path) in [
            ("github_link_start", "/iam/api/browser/github/link/start"),
            (
                "enterprise_test_start",
                "/iam/api/browser/enterprise/test/start",
            ),
            (
                "enterprise_link_start",
                "/iam/api/browser/enterprise/link/start",
            ),
            (
                "enterprise_link_complete",
                "/iam/api/browser/enterprise/link/complete",
            ),
            (
                "enterprise_link_confirm",
                "/iam/api/browser/enterprise/link/confirm",
            ),
            (
                "enterprise_link_cancel",
                "/iam/api/browser/enterprise/link/cancel",
            ),
            (
                "github_link_complete",
                "/iam/api/browser/github/link/complete",
            ),
            (
                "github_link_confirm",
                "/iam/api/browser/github/link/confirm",
            ),
        ] {
            let body = serde_json::json!({"operation": operation}).to_string();
            let request = ChallengeRequest::parse(body.as_bytes()).unwrap_or_else(|_| {
                panic!("the exact {operation} challenge operation must deserialize")
            });
            let issued = request
                .target()
                .unwrap_or_else(|_| panic!("{operation} must select its established Link target"));
            assert_eq!(issued.operation, operation, "Link operation binding");
            assert_eq!(issued.method, "POST", "Link method binding");
            assert_eq!(issued.path_and_query, path, "Link exact path binding");
            let actual: Uri = path.parse().expect("fixed Link fixture URI");
            let checked = Target::from_check(&Method::POST, &actual)
                .expect("the corresponding exact Link POST must be admitted");
            assert_eq!(checked.operation, issued.operation);
            assert_eq!(checked.method, issued.method);
            assert_eq!(checked.path_and_query, issued.path_and_query);
        }
    }

    #[test]
    fn github_link_challenges_reject_account_selectors_and_target_overrides() {
        for operation in [
            "github_link_start",
            "github_link_complete",
            "github_link_confirm",
            "enterprise_link_start",
            "enterprise_link_complete",
            "enterprise_link_confirm",
            "enterprise_link_cancel",
            "enterprise_test_start",
        ] {
            for injected in [
                serde_json::json!({
                    "operation": operation,
                    "user_id": "6f31cf47-09e7-4321-9998-f97423cb57bc",
                }),
                serde_json::json!({
                    "operation": operation,
                    "target": "/iam/api/me",
                }),
            ] {
                assert!(
                    ChallengeRequest::parse(injected.to_string().as_bytes()).is_err(),
                    "{operation} must reject extra account or target selectors"
                );
            }
        }
    }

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
        let request = ChallengeRequest::parse(valid.as_bytes()).unwrap();
        assert_eq!(request.target().unwrap().method, "POST");
        for invalid in [
            r#"{"operation":"request","method":"GET"}"#,
            r#"{"operation":"request","target":"/iam/api/me"}"#,
            r#"{"operation":"request","method":"GET","target":"/iam/api/me","extra":true}"#,
            r#"{"operation":"account","target":"/iam/api/me"}"#,
        ] {
            assert_eq!(
                ChallengeRequest::parse(invalid.as_bytes()).err(),
                Some(StatusCode::BAD_REQUEST)
            );
        }
    }

    #[test]
    fn challenge_parser_accepts_only_one_bounded_object_with_unique_string_fields() {
        let valid = br#" {"target":"/iam/api/me","operation":"request","method":"GET"} "#;
        let request = ChallengeRequest::parse(valid).expect("field order is immaterial");
        assert_eq!(request.target().unwrap().path_and_query, "/iam/api/me");

        for invalid in [
            r#"["account"]"#,
            r#"{"operation":"account"}{}"#,
            r#"{"operation":"account","operation":"renew"}"#,
            r#"{"operation":"logout","method":null}"#,
            r#"{"operation":"request","method":"GET","target":{"path":"/iam/api/me"}}"#,
            r#"{"operation":"request","method":"GET","target":"/iam/api/me","target":"/hive/api/projects"}"#,
        ] {
            assert_eq!(
                ChallengeRequest::parse(invalid.as_bytes()).err(),
                Some(StatusCode::BAD_REQUEST)
            );
        }

        let mut oversized = br#"{"operation":"account"}"#.to_vec();
        oversized.resize(CHALLENGE_BODY_LIMIT + 1, b' ');
        assert_eq!(
            ChallengeRequest::parse(&oversized).err(),
            Some(StatusCode::PAYLOAD_TOO_LARGE)
        );
    }
}
