//! Check never accepts a source address, an organization or a principal header
//! as a budget identity. Both credential paths converge after verification.

use axum::{
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
};
use rate_admission::{Admission, Operation, Refusal};
use uuid::Uuid;

pub async fn admit_principal(
    admission: &Admission,
    method: &Method,
    issuer: &str,
    subject: Uuid,
) -> Result<(), Refusal> {
    let operation = if method == Method::GET || method == Method::HEAD {
        Operation::Read
    } else {
        Operation::Write
    };
    admission.principal(issuer, subject, operation).await
}

pub fn budget_refusal(refusal: Refusal) -> (StatusCode, HeaderMap) {
    let mut headers = HeaderMap::new();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    let status = match refusal {
        Refusal::Exhausted(seconds) => {
            headers.insert(header::RETRY_AFTER, HeaderValue::from(seconds.clamp(1, 60)));
            StatusCode::TOO_MANY_REQUESTS
        }
        Refusal::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    };
    (status, headers)
}

pub enum AdmissionError {
    Protocol(StatusCode),
    Budget(Refusal),
}

impl From<StatusCode> for AdmissionError {
    fn from(status: StatusCode) -> Self {
        Self::Protocol(status)
    }
}

impl From<Refusal> for AdmissionError {
    fn from(refusal: Refusal) -> Self {
        Self::Budget(refusal)
    }
}

impl IntoResponse for AdmissionError {
    fn into_response(self) -> Response {
        match self {
            Self::Protocol(status) => status.into_response(),
            Self::Budget(refusal) => budget_refusal(refusal).into_response(),
        }
    }
}
