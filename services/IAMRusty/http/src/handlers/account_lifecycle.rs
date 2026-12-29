//! HTTP handlers for IAM account lifecycle, suspension, deletion, follow-up, and erasure (ADR 0425).

use crate::browser_session::BrowserHttpContext;
use crate::error::{require_step_up, step_up_response};
use crate::platform_user::{PlatformIssuer, PlatformUser};
use axum::{
    body::to_bytes,
    extract::Request,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use browser_session_proof::step_up::HighBlastRadiusAction;
use chrono::Utc;
use iam_application::usecase::account_lifecycle::{AccountLifecycleError, AccountLifecycleUseCase};
use iam_domain::port::account_lifecycle::{
    LifecycleChallengePurpose, LifecycleProof, TransferScope,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

pub const FOLLOWUP_TOKEN_HEADER: &str = "x-account-followup-token";
const MAX_BODY_BYTES: usize = 4096;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeletionRequestBody {
    pub acknowledge_irreversible_effects: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChallengeCodeBody {
    email: String,
    purpose: LifecycleChallengePurpose,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CredentialProofBody {
    email: String,
    password: Option<String>,
    verification_code: Option<String>,
    totp_code: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelTransferBody {
    scope: TransferScope,
    resource_id: Uuid,
    transfer_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyObject {}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

fn json_error(status: StatusCode, code: &'static str, message: &'static str) -> Response {
    no_store(
        (
            status,
            Json(json!({ "error": { "code": code, "message": message } })),
        )
            .into_response(),
    )
}

fn map_error(error: AccountLifecycleError) -> Response {
    match error {
        AccountLifecycleError::AcknowledgementRequired => json_error(
            StatusCode::BAD_REQUEST,
            "acknowledgement_required",
            "Explicit acknowledgement of irreversible deletion effects is required.",
        ),
        AccountLifecycleError::UnresolvedResponsibilities(report) => no_store(
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": {
                        "code": "unresolved_responsibilities",
                        "message": "Resolve all blocking responsibilities before continuing."
                    },
                    "responsibilities": report,
                })),
            )
                .into_response(),
        ),
        AccountLifecycleError::ResponsibilityCheckUnavailable(report) => no_store(
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "error": {
                        "code": "responsibility_check_unavailable",
                        "message": "Could not verify all responsibilities. No response is not a completed check."
                    },
                    "responsibilities": report,
                })),
            )
                .into_response(),
        ),
        AccountLifecycleError::InvalidState => json_error(
            StatusCode::CONFLICT,
            "invalid_lifecycle_state",
            "Account is not in the required lifecycle state.",
        ),
        AccountLifecycleError::InvalidCredentials => json_error(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "The email address, proof, or account state is invalid.",
        ),
        AccountLifecycleError::InvalidFollowUpToken => json_error(
            StatusCode::UNAUTHORIZED,
            "invalid_followup_token",
            "The follow-up token is invalid or expired.",
        ),
        AccountLifecycleError::TransferAlreadyEffective => json_error(
            StatusCode::CONFLICT,
            "transfer_already_effective",
            "Transfer is already effective and cannot be cancelled.",
        ),
        AccountLifecycleError::NotFound => json_error(
            StatusCode::NOT_FOUND,
            "not_found",
            "Requested resource or transfer was not found.",
        ),
        AccountLifecycleError::Unavailable => json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "lifecycle_unavailable",
            "Account lifecycle service is temporarily unavailable.",
        ),
    }
}

fn require_usecase(
    usecase: Option<Arc<AccountLifecycleUseCase>>,
) -> Result<Arc<AccountLifecycleUseCase>, Box<Response>> {
    usecase.ok_or_else(|| Box::new(map_error(AccountLifecycleError::Unavailable)))
}

/// `GET /api/me/lifecycle`
pub async fn get_summary(
    Extension(lifecycle): Extension<Option<Arc<AccountLifecycleUseCase>>>,
    user: PlatformUser,
) -> Response {
    let uc = match require_usecase(lifecycle) {
        Ok(uc) => uc,
        Err(resp) => return *resp,
    };
    match uc.summary(user.user_id).await {
        Ok(summary) => no_store(Json(summary).into_response()),
        Err(err) => map_error(err),
    }
}

/// `GET /api/me/lifecycle/responsibilities`
pub async fn assess_responsibilities(
    Extension(lifecycle): Extension<Option<Arc<AccountLifecycleUseCase>>>,
    Extension(issuer): Extension<PlatformIssuer>,
    user: PlatformUser,
) -> Response {
    let uc = match require_usecase(lifecycle) {
        Ok(uc) => uc,
        Err(resp) => return *resp,
    };
    let report = uc
        .assess_responsibilities(user.user_id, issuer.as_str())
        .await;
    no_store(Json(report).into_response())
}

/// `POST /api/me/lifecycle/suspend`
pub async fn suspend_account(
    Extension(lifecycle): Extension<Option<Arc<AccountLifecycleUseCase>>>,
    Extension(issuer): Extension<PlatformIssuer>,
    headers: HeaderMap,
    user: PlatformUser,
) -> Response {
    if let Err(err) = require_step_up(&headers, HighBlastRadiusAction::SuspendOrDeleteAccount) {
        return no_store(step_up_response(err));
    }
    let uc = match require_usecase(lifecycle) {
        Ok(uc) => uc,
        Err(resp) => return *resp,
    };
    match uc.suspend(user.user_id, issuer.as_str()).await {
        Ok(summary) => no_store(Json(summary).into_response()),
        Err(err) => map_error(err),
    }
}

/// `POST /api/me/lifecycle/deletion`
pub async fn request_deletion(
    Extension(lifecycle): Extension<Option<Arc<AccountLifecycleUseCase>>>,
    Extension(issuer): Extension<PlatformIssuer>,
    headers: HeaderMap,
    user: PlatformUser,
    Json(body): Json<DeletionRequestBody>,
) -> Response {
    if let Err(err) = require_step_up(&headers, HighBlastRadiusAction::SuspendOrDeleteAccount) {
        return no_store(step_up_response(err));
    }
    let uc = match require_usecase(lifecycle) {
        Ok(uc) => uc,
        Err(resp) => return *resp,
    };
    match uc
        .request_deletion(
            user.user_id,
            issuer.as_str(),
            body.acknowledge_irreversible_effects,
        )
        .await
    {
        Ok(summary) => no_store(Json(summary).into_response()),
        Err(err) => map_error(err),
    }
}

/// `POST /internal/account-lifecycle/v1/erasure/run-due`
pub async fn internal_run_due_erasures(
    Extension(lifecycle): Extension<Option<Arc<AccountLifecycleUseCase>>>,
) -> Response {
    let uc = match require_usecase(lifecycle) {
        Ok(uc) => uc,
        Err(resp) => return *resp,
    };
    match uc.run_due_erasures(Utc::now()).await {
        Ok(report) => no_store(Json(report).into_response()),
        Err(err) => map_error(err),
    }
}

fn reject_session_headers(headers: &HeaderMap) -> Result<(), Box<Response>> {
    if headers.contains_key(header::COOKIE)
        || headers.contains_key(header::AUTHORIZATION)
        || headers.contains_key("dpop")
    {
        return Err(Box::new(json_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Ordinary session credentials are forbidden on lifecycle follow-up routes.",
        )));
    }
    Ok(())
}

fn extract_followup_token(headers: &HeaderMap) -> Result<String, Box<Response>> {
    let mut values = headers.get_all(FOLLOWUP_TOKEN_HEADER).iter();
    let Some(first) = values.next() else {
        return Err(Box::new(map_error(
            AccountLifecycleError::InvalidFollowUpToken,
        )));
    };
    if values.next().is_some() {
        return Err(Box::new(map_error(
            AccountLifecycleError::InvalidFollowUpToken,
        )));
    }
    first
        .to_str()
        .ok()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| Box::new(map_error(AccountLifecycleError::InvalidFollowUpToken)))
}

async fn parse_browser_lifecycle_request<T: serde::de::DeserializeOwned>(
    context: Option<&Arc<BrowserHttpContext>>,
    request: Request,
) -> Result<(HeaderMap, T), Box<Response>> {
    let Some(browser) = context else {
        return Err(Box::new(map_error(AccountLifecycleError::Unavailable)));
    };
    if let Err(rej) = browser.check_lifecycle(&request) {
        return Err(Box::new(rej.into_response()));
    }
    let (parts, body) = request.into_parts();
    reject_session_headers(&parts.headers)?;
    let bytes = tokio::time::timeout(Duration::from_secs(2), to_bytes(body, MAX_BODY_BYTES))
        .await
        .map_err(|_| {
            Box::new(json_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Body timed out.",
            ))
        })?
        .map_err(|_| {
            Box::new(json_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Invalid body.",
            ))
        })?;
    let parsed: T = serde_json::from_slice(&bytes).map_err(|_| {
        Box::new(json_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Malformed JSON.",
        ))
    })?;
    Ok((parts.headers, parsed))
}

fn build_proof(body: &CredentialProofBody) -> Result<LifecycleProof<'_>, Box<Response>> {
    let email = body.email.trim();
    if email.is_empty() || email.len() > 320 {
        return Err(Box::new(json_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Invalid email address.",
        )));
    }
    let totp_code = body
        .totp_code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (
        body.password.as_deref().filter(|s| !s.is_empty()),
        body.verification_code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    ) {
        (Some(password), None) if password.len() <= 4096 => Ok(LifecycleProof::Password {
            email,
            password,
            totp_code,
        }),
        (None, Some(code)) if code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) => {
            Ok(LifecycleProof::EmailCode {
                email,
                code,
                totp_code,
            })
        }
        _ => Err(Box::new(json_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Provide either password or a 6-digit verification code.",
        ))),
    }
}

/// `POST /api/browser/account-lifecycle/challenge-code`
pub async fn browser_challenge_code(
    Extension(lifecycle): Extension<Option<Arc<AccountLifecycleUseCase>>>,
    Extension(browser): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Response {
    let (_, body) =
        match parse_browser_lifecycle_request::<ChallengeCodeBody>(browser.as_ref(), request).await
        {
            Ok(pair) => pair,
            Err(resp) => return *resp,
        };
    let uc = match require_usecase(lifecycle) {
        Ok(uc) => uc,
        Err(resp) => return *resp,
    };
    let _ = uc.issue_challenge(&body.email, body.purpose).await;
    no_store((StatusCode::ACCEPTED, Json(json!({ "accepted": true }))).into_response())
}

/// `POST /api/browser/account-lifecycle/reactivate`
pub async fn browser_reactivate(
    Extension(lifecycle): Extension<Option<Arc<AccountLifecycleUseCase>>>,
    Extension(browser): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Response {
    let (_, body) =
        match parse_browser_lifecycle_request::<CredentialProofBody>(browser.as_ref(), request)
            .await
        {
            Ok(pair) => pair,
            Err(resp) => return *resp,
        };
    let proof = match build_proof(&body) {
        Ok(proof) => proof,
        Err(resp) => return *resp,
    };
    let uc = match require_usecase(lifecycle) {
        Ok(uc) => uc,
        Err(resp) => return *resp,
    };
    match uc.reactivate(proof).await {
        Ok(summary) => no_store(
            Json(json!({
                "status": summary.status,
                "organizations_unarchived": false,
                "projects_unarchived": false,
            }))
            .into_response(),
        ),
        Err(err) => map_error(err),
    }
}

/// `POST /api/browser/account-lifecycle/follow-up/authenticate`
pub async fn browser_followup_authenticate(
    Extension(lifecycle): Extension<Option<Arc<AccountLifecycleUseCase>>>,
    Extension(browser): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Response {
    let (_, body) =
        match parse_browser_lifecycle_request::<CredentialProofBody>(browser.as_ref(), request)
            .await
        {
            Ok(pair) => pair,
            Err(resp) => return *resp,
        };
    let proof = match build_proof(&body) {
        Ok(proof) => proof,
        Err(resp) => return *resp,
    };
    let uc = match require_usecase(lifecycle) {
        Ok(uc) => uc,
        Err(resp) => return *resp,
    };
    match uc.authenticate_followup(proof).await {
        Ok(resp) => no_store(Json(resp).into_response()),
        Err(err) => map_error(err),
    }
}

/// `GET /api/browser/account-lifecycle/follow-up/status`
pub async fn browser_followup_status(
    Extension(lifecycle): Extension<Option<Arc<AccountLifecycleUseCase>>>,
    Extension(browser): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Response {
    let Some(browser) = browser.as_ref() else {
        return map_error(AccountLifecycleError::Unavailable);
    };
    if let Err(rej) = browser.check_lifecycle(&request) {
        return rej.into_response();
    }
    if let Err(resp) = reject_session_headers(request.headers()) {
        return *resp;
    }
    let token = match extract_followup_token(request.headers()) {
        Ok(token) => token,
        Err(resp) => return *resp,
    };
    let uc = match require_usecase(lifecycle) {
        Ok(uc) => uc,
        Err(resp) => return *resp,
    };
    match uc.followup_status(&token).await {
        Ok(status) => no_store(Json(status).into_response()),
        Err(err) => map_error(err),
    }
}

/// `POST /api/browser/account-lifecycle/follow-up/cancel-deletion`
pub async fn browser_followup_cancel_deletion(
    Extension(lifecycle): Extension<Option<Arc<AccountLifecycleUseCase>>>,
    Extension(browser): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Response {
    let (headers, _): (HeaderMap, EmptyObject) =
        match parse_browser_lifecycle_request(browser.as_ref(), request).await {
            Ok(pair) => pair,
            Err(resp) => return *resp,
        };
    let token = match extract_followup_token(&headers) {
        Ok(token) => token,
        Err(resp) => return *resp,
    };
    let uc = match require_usecase(lifecycle) {
        Ok(uc) => uc,
        Err(resp) => return *resp,
    };
    match uc.cancel_deletion(&token).await {
        Ok(summary) => no_store(
            Json(json!({
                "status": summary.status,
                "completed_transfers_undone": false,
                "completed_archives_undone": false,
                "pending_transfers_auto_cancelled": false,
            }))
            .into_response(),
        ),
        Err(err) => map_error(err),
    }
}

/// `POST /api/browser/account-lifecycle/follow-up/cancel-transfer`
pub async fn browser_followup_cancel_transfer(
    Extension(lifecycle): Extension<Option<Arc<AccountLifecycleUseCase>>>,
    Extension(browser): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Response {
    let (headers, body) = match parse_browser_lifecycle_request::<CancelTransferBody>(
        browser.as_ref(),
        request,
    )
    .await
    {
        Ok(pair) => pair,
        Err(resp) => return *resp,
    };
    let token = match extract_followup_token(&headers) {
        Ok(token) => token,
        Err(resp) => return *resp,
    };
    let uc = match require_usecase(lifecycle) {
        Ok(uc) => uc,
        Err(resp) => return *resp,
    };
    match uc
        .cancel_pending_transfer(&token, body.scope, body.resource_id, body.transfer_id)
        .await
    {
        Ok(()) => no_store(
            Json(json!({
                "cancelled": true,
                "resource_unarchived": false,
            }))
            .into_response(),
        ),
        Err(err) => map_error(err),
    }
}

/// `POST /api/browser/account-lifecycle/follow-up/close` (`S-11.4`)
pub async fn browser_followup_close(
    Extension(lifecycle): Extension<Option<Arc<AccountLifecycleUseCase>>>,
    Extension(browser): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Response {
    let (headers, _): (HeaderMap, EmptyObject) =
        match parse_browser_lifecycle_request(browser.as_ref(), request).await {
            Ok(pair) => pair,
            Err(resp) => return *resp,
        };
    let token = match extract_followup_token(&headers) {
        Ok(token) => token,
        Err(resp) => return *resp,
    };
    let uc = match require_usecase(lifecycle) {
        Ok(uc) => uc,
        Err(resp) => return *resp,
    };
    match uc.close_followup(&token).await {
        Ok(()) => no_store(StatusCode::NO_CONTENT.into_response()),
        Err(err) => map_error(err),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_proof, extract_followup_token, internal_run_due_erasures, map_error,
        reject_session_headers, require_usecase, CredentialProofBody, FOLLOWUP_TOKEN_HEADER,
    };
    use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
    use axum::Extension;
    use iam_application::usecase::account_lifecycle::AccountLifecycleError;
    use iam_domain::port::account_lifecycle::{
        CombinedResponsibilityReport, LifecycleProof, ServiceResponsibilityReport,
    };

    fn empty_report() -> CombinedResponsibilityReport {
        CombinedResponsibilityReport {
            hive: ServiceResponsibilityReport::Unavailable,
            manifesto: ServiceResponsibilityReport::Ready {
                items: Vec::new(),
                blocking_count: 0,
            },
            all_clear: false,
        }
    }

    #[test]
    fn maps_all_account_lifecycle_errors() {
        assert_eq!(
            map_error(AccountLifecycleError::AcknowledgementRequired).status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            map_error(AccountLifecycleError::UnresolvedResponsibilities(Box::new(
                empty_report()
            )))
            .status(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            map_error(AccountLifecycleError::ResponsibilityCheckUnavailable(
                Box::new(empty_report())
            ))
            .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            map_error(AccountLifecycleError::InvalidState).status(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            map_error(AccountLifecycleError::InvalidCredentials).status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            map_error(AccountLifecycleError::InvalidFollowUpToken).status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            map_error(AccountLifecycleError::TransferAlreadyEffective).status(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            map_error(AccountLifecycleError::NotFound).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            map_error(AccountLifecycleError::Unavailable).status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            require_usecase(None).err().expect("err").status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[test]
    fn validates_followup_headers_tokens_and_proofs() {
        let mut h_cookie = HeaderMap::new();
        h_cookie.insert(header::COOKIE, HeaderValue::from_static("a=b"));
        assert_eq!(
            reject_session_headers(&h_cookie).unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
        let mut h_auth = HeaderMap::new();
        h_auth.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer x"));
        assert_eq!(
            reject_session_headers(&h_auth).unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
        let mut h_dpop = HeaderMap::new();
        h_dpop.insert("dpop", HeaderValue::from_static("jwt"));
        assert_eq!(
            reject_session_headers(&h_dpop).unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );

        assert_eq!(
            extract_followup_token(&HeaderMap::new())
                .unwrap_err()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let mut h_dup = HeaderMap::new();
        h_dup.append(FOLLOWUP_TOKEN_HEADER, HeaderValue::from_static("t1"));
        h_dup.append(FOLLOWUP_TOKEN_HEADER, HeaderValue::from_static("t2"));
        assert_eq!(
            extract_followup_token(&h_dup).unwrap_err().status(),
            StatusCode::UNAUTHORIZED
        );
        let mut h_blank = HeaderMap::new();
        h_blank.insert(FOLLOWUP_TOKEN_HEADER, HeaderValue::from_static("   "));
        assert_eq!(
            extract_followup_token(&h_blank).unwrap_err().status(),
            StatusCode::UNAUTHORIZED
        );
        let mut h_ok = HeaderMap::new();
        h_ok.insert(FOLLOWUP_TOKEN_HEADER, HeaderValue::from_static("tok123"));
        assert_eq!(extract_followup_token(&h_ok).expect("tok"), "tok123");

        let bad_email = CredentialProofBody {
            email: " ".into(),
            password: Some("p".into()),
            verification_code: None,
            totp_code: None,
        };
        assert_eq!(
            build_proof(&bad_email).err().expect("err").status(),
            StatusCode::BAD_REQUEST
        );
        let both = CredentialProofBody {
            email: "a@b.test".into(),
            password: Some("p".into()),
            verification_code: Some("123456".into()),
            totp_code: None,
        };
        assert_eq!(
            build_proof(&both).err().expect("err").status(),
            StatusCode::BAD_REQUEST
        );
        let bad_code = CredentialProofBody {
            email: "a@b.test".into(),
            password: None,
            verification_code: Some("12ab56".into()),
            totp_code: None,
        };
        assert_eq!(
            build_proof(&bad_code).err().expect("err").status(),
            StatusCode::BAD_REQUEST
        );
        let ok_code = CredentialProofBody {
            email: "a@b.test".into(),
            password: None,
            verification_code: Some("654321".into()),
            totp_code: Some("111222".into()),
        };
        let Ok(proof) = build_proof(&ok_code) else {
            panic!("expected valid email code proof");
        };
        assert!(matches!(
            proof,
            LifecycleProof::EmailCode {
                code: "654321",
                totp_code: Some("111222"),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn internal_run_due_erasures_fails_closed_when_usecase_missing() {
        let resp = internal_run_due_erasures(Extension(None)).await;
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
}
