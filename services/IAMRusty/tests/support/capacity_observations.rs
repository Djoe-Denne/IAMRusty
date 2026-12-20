//! Aggregate-only observations. Count server requests from entry until
//! the router produces a response, including time spent waiting for I/O.
use axum::{
    extract::Request,
    middleware::{from_fn, Next},
    Router,
};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicUsize, Ordering::SeqCst},
    Arc,
};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Lane {
    entered: AtomicUsize,
    current: AtomicUsize,
    peak: AtomicUsize,
    ok: AtomicUsize,
    throttled: AtomicUsize,
    unavailable: AtomicUsize,
    other: AtomicUsize,
}

struct Running<'a>(&'a Lane);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.current.fetch_sub(1, SeqCst);
    }
}

impl Lane {
    fn start(&self) -> Running<'_> {
        self.entered.fetch_add(1, SeqCst);
        let current = self.current.fetch_add(1, SeqCst) + 1;
        self.peak.fetch_max(current, SeqCst);
        Running(self)
    }

    fn finish(&self, status: u16) {
        match status {
            200 => &self.ok,
            429 => &self.throttled,
            503 => &self.unavailable,
            _ => &self.other,
        }
        .fetch_add(1, SeqCst);
    }

    fn take(&self) -> Value {
        json!({
            "entered": self.entered.swap(0, SeqCst), "peak": self.peak.swap(0, SeqCst),
            "outstanding": self.current.load(SeqCst), "ok": self.ok.swap(0, SeqCst),
            "throttled": self.throttled.swap(0, SeqCst), "unavailable": self.unavailable.swap(0, SeqCst),
            "other": self.other.swap(0, SeqCst)
        })
    }
}

#[derive(Default)]
pub struct Traffic {
    challenge: Lane,
    password: Lane,
    account: Lane,
    reads_during_password: AtomicUsize,
}

impl Traffic {
    pub fn instrument(self: &Arc<Self>, router: Router) -> Router {
        let owner = self.clone();
        router.layer(from_fn(move |request: Request, next: Next| {
            let owner = owner.clone();
            async move {
                let lane = match request.uri().path().rsplit('/').next() {
                    Some("challenge") => &owner.challenge,
                    Some("password") => &owner.password,
                    Some("account") => &owner.account,
                    _ => return next.run(request).await,
                };
                let running = lane.start();
                if std::ptr::eq(lane, &owner.account) && owner.password.current.load(SeqCst) != 0 {
                    owner.reads_during_password.fetch_add(1, SeqCst);
                }
                let response = next.run(request).await;
                lane.finish(response.status().as_u16());
                drop(running);
                response
            }
        }))
    }

    pub fn take(&self) -> Value {
        json!({
            "challenge": self.challenge.take(), "password": self.password.take(),
            "account": self.account.take(),
            "account_entered_during_password": self.reads_during_password.swap(0, SeqCst)
        })
    }
}

#[derive(Default)]
pub struct Reads {
    pub samples: Vec<Duration>,
    pub failed: usize,
    pub elapsed: Duration,
}

impl Reads {
    pub fn add(&mut self, time: Option<Duration>) {
        if let Some(time) = time {
            self.samples.push(time);
        } else {
            self.failed += 1;
        }
    }

    pub fn report(mut self) -> Value {
        json!({
            "success":self.samples.len(), "failed":self.failed,
            "p50_p95_p99_us":quantiles(&mut self.samples), "elapsed_us":self.elapsed.as_micros()
        })
    }
}

pub fn quantiles(samples: &mut [Duration]) -> Option<[u128; 3]> {
    if samples.is_empty() {
        return None;
    }
    samples.sort_unstable();
    Some([50, 95, 99].map(|p| samples[(p * samples.len()).div_ceil(100) - 1].as_micros()))
}

#[derive(Default)]
pub struct Logins {
    pub complete: Vec<Duration>,
    pub ready: Vec<Duration>,
    login_within: usize,
    ready_within: usize,
    pub missed: usize,
    pub rejected: usize,
    pub invalid: usize,
    pub lag: Vec<Duration>,
}

impl Logins {
    pub fn add(&mut self, outcome: Outcome, cutoff: Instant) {
        match outcome {
            Outcome::Confirmed {
                scheduled,
                issued,
                finished,
            } => {
                self.login_within += usize::from(issued < cutoff);
                self.ready_within += usize::from(finished < cutoff);
                self.complete.push(issued.duration_since(scheduled));
                self.ready.push(finished.duration_since(scheduled));
            }
            Outcome::Refused => self.rejected += 1,
            Outcome::Invalid => self.invalid += 1,
        }
    }

    pub fn report(mut self, seconds: u32) -> Value {
        json!({
            "seconds": seconds, "offered":seconds*60, "completed":self.complete.len(),
            "issued_within_window":self.login_within, "ready_within_window":self.ready_within,
            "refused":self.rejected,"missed":self.missed,"invalid":self.invalid,
            "login_p50_p95_p99_us":quantiles(&mut self.complete),
            "ready_p50_p95_p99_us":quantiles(&mut self.ready),
            "lag_p50_p95_p99_us":quantiles(&mut self.lag)
        })
    }
}

pub enum Outcome {
    Confirmed {
        scheduled: Instant,
        issued: Instant,
        finished: Instant,
    },
    Refused,
    Invalid,
}
