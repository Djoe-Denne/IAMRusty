use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    extract::{Extension, FromRequest, Request},
    http::{HeaderMap, StatusCode},
    Json,
};
use iam_domain::port::session_fallback::{
    BrowserSessionView, ReservedCompletion, ReservedSessionChecker,
};
use rustycog::http::{
    PeerClientCertificate, SessionLivenessDecision, SessionLivenessError, SessionLivenessOutcome,
};
use serde::Deserialize;
use std::future::Future;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{timeout_at, Instant as ResponseClock},
};

use super::session_liveness::{liveness_reply, parse_query, SessionLivenessResponse};
use crate::{rate_limit::constant_time_token_eq, PlatformIssuer};

const CAPABILITY_HEADER: &str = "x-iam-session-fallback-token";
const WORKER_UPSTREAM_BUDGET: Duration = Duration::from_millis(600);

/// Explicit limits for one reserved IAM HTTP lane. There are no defaults.
pub struct SessionFallbackLimits {
    pub concurrency: usize,
    pub spacing: Duration,
    pub response_budget: Duration,
    pub response_margin: Duration,
}

/// One shared reserved lane for an authoritative IAM application.
pub struct SessionFallback {
    token: String,
    limits: SessionFallbackLimits,
    checker: Arc<dyn ReservedSessionChecker>,
    capacity: Arc<Semaphore>,
    last_start: Mutex<Option<Instant>>,
    #[cfg(test)]
    clock: Arc<dyn Fn() -> Instant + Send + Sync>,
}

impl SessionFallback {
    /// The supplied tokens must be the credentials configured for this IAM
    /// application. The reserved checker must use the dedicated fenced-writer
    /// pool. Its future must retain ownership through checkout, query and
    /// terminal database/protocol cleanup, even after the HTTP waiter leaves.
    /// Returning early while that work can continue would release a slot too
    /// soon. The checker must enforce its own bounded checkout and DB-side
    /// deadline and return only after completing or confirming cancellation.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid or reused capability or invalid limits.
    pub fn new(
        token: String,
        internal_token: &str,
        checkpoint_token: Option<&str>,
        limits: SessionFallbackLimits,
        checker: Arc<dyn ReservedSessionChecker>,
    ) -> Result<Self, &'static str> {
        if token == internal_token || checkpoint_token == Some(token.as_str()) {
            return Err("fallback capability must be dedicated");
        }
        if token.len() < 32
            || !token
                .bytes()
                .all(|byte| byte.is_ascii_graphic() && byte != b',')
        {
            return Err("invalid fallback capability");
        }
        if !(1..=Semaphore::MAX_PERMITS).contains(&limits.concurrency)
            || limits.spacing.is_zero()
            || limits.response_budget.is_zero()
            || limits.response_margin.is_zero()
            || limits.response_margin >= limits.response_budget
            || limits.response_budget >= WORKER_UPSTREAM_BUDGET
        {
            return Err("invalid fallback limits");
        }
        Ok(Self {
            token,
            capacity: Arc::new(Semaphore::new(limits.concurrency)),
            checker,
            limits,
            last_start: Mutex::new(None),
            #[cfg(test)]
            clock: Arc::new(Instant::now),
        })
    }

    #[cfg(test)]
    pub(crate) fn with_test_clock(mut self, clock: Arc<dyn Fn() -> Instant + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }

    fn authenticate(&self, headers: &HeaderMap) -> Result<(), StatusCode> {
        let values = headers.get_all(CAPABILITY_HEADER);
        let mut tokens = values.iter();
        match (tokens.next(), tokens.next()) {
            (Some(token), None)
                if constant_time_token_eq(token.as_bytes(), self.token.as_bytes()) =>
            {
                Ok(())
            }
            _ => Err(StatusCode::FORBIDDEN),
        }
    }

    fn admit(&self) -> Result<OwnedSemaphorePermit, StatusCode> {
        let unavailable = StatusCode::SERVICE_UNAVAILABLE;
        let mut last_start = self.last_start.lock().map_err(|_| unavailable)?;
        #[cfg(test)]
        let now = (self.clock)();
        #[cfg(not(test))]
        let now = Instant::now();
        if last_start.is_some_and(|last| now.saturating_duration_since(last) < self.limits.spacing)
        {
            return Err(unavailable);
        }
        let permit = Arc::clone(&self.capacity)
            .try_acquire_owned()
            .map_err(|_| unavailable)?;
        *last_start = Some(now);
        Ok(permit)
    }

    fn deadlines(&self) -> Result<(ResponseClock, ResponseClock), StatusCode> {
        let deadline = ResponseClock::now()
            .checked_add(self.limits.response_budget)
            .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        let work_deadline = deadline
            .checked_sub(self.limits.response_margin)
            .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        Ok((deadline, work_deadline))
    }

    async fn run<T, F>(
        self: Arc<Self>,
        work_deadline: ResponseClock,
        start: impl FnOnce(Arc<dyn ReservedSessionChecker>, Instant) -> F + Send + 'static,
    ) -> Result<Result<T, SessionLivenessError>, StatusCode>
    where
        T: Send + 'static,
        F: Future<Output = ReservedCompletion<T>> + Send + 'static,
    {
        let unavailable = StatusCode::SERVICE_UNAVAILABLE;
        if ResponseClock::now() >= work_deadline {
            return Err(unavailable);
        }
        let permit = self.admit()?;
        // The detached job owns the slot even when the response waiter leaves.
        // An unconfirmed or panicking read cannot certify that work has drained.
        tokio::spawn(async move {
            if ResponseClock::now() >= work_deadline {
                return Err(unavailable);
            }
            permit.forget();
            match start(self.checker.clone(), work_deadline.into_std()).await {
                ReservedCompletion::Drained(outcome) => {
                    self.capacity.add_permits(1);
                    Ok(outcome)
                }
                ReservedCompletion::NotDispatched => {
                    self.capacity.add_permits(1);
                    Err(unavailable)
                }
                ReservedCompletion::Unconfirmed => Err(unavailable),
            }
        })
        .await
        .map_err(|_| unavailable)?
    }
}

pub async fn session_fallback(
    Extension(lane): Extension<Arc<SessionFallback>>,
    Extension(issuer): Extension<PlatformIssuer>,
    request: Request,
) -> Result<(HeaderMap, Json<SessionLivenessResponse>), StatusCode> {
    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    let (deadline, work_deadline) = lane.deadlines()?;
    let reply = timeout_at(deadline, async move {
        lane.authenticate(request.headers())?;
        let query = parse_query(Json::from_request(request, &()).await)?;
        if issuer.as_str() != query.issuer {
            return liveness_reply(
                false,
                Ok(SessionLivenessOutcome::new(
                    SessionLivenessDecision::NotApplicable,
                )),
            );
        }
        let outcome = lane
            .run(work_deadline, |checker, deadline| async move {
                checker.check_reserved(&query, deadline).await
            })
            .await?;
        liveness_reply(true, outcome)
    })
    .await
    .map_err(|_| unavailable)?;
    if ResponseClock::now() >= deadline {
        return Err(unavailable);
    }
    reply
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserQuery {
    digest: String,
    #[serde(default)]
    confirming_logout: bool,
}

pub(crate) async fn browser_fallback(
    Extension(lane): Extension<Arc<SessionFallback>>,
    Extension(issuer): Extension<PlatformIssuer>,
    request: Request,
) -> Result<(HeaderMap, Json<BrowserSessionView>), StatusCode> {
    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    let (deadline, work_deadline) = lane.deadlines()?;
    let result = timeout_at(deadline, async move {
        if request
            .extensions()
            .get::<PeerClientCertificate>()
            .is_none()
        {
            return Err(StatusCode::FORBIDDEN);
        }
        lane.authenticate(request.headers())?;
        let Json(query) = Json::<BrowserQuery>::from_request(request, &())
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        if query.digest.len() != 64
            || !query
                .digest
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        lane.run(work_deadline, move |checker, deadline| async move {
            checker
                .lookup_browser_reserved(
                    issuer.as_str(),
                    &query.digest,
                    query.confirming_logout,
                    deadline,
                )
                .await
        })
        .await
    })
    .await
    .map_err(|_| unavailable)??;
    if ResponseClock::now() >= deadline {
        return Err(unavailable);
    }
    let view = result.map_err(|error| match error {
        SessionLivenessError::Revoked => StatusCode::NOT_FOUND,
        SessionLivenessError::Unavailable { .. } => unavailable,
    })?;
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        "no-store".parse().expect("static header"),
    );
    Ok((headers, Json(view)))
}
