//! Host-only component screen. No API target, input credentials, database,
//! browser, or permission to issue a session. The provider is disposable.
#[path = "support/password_authority.rs"]
mod password_authority;

use anyhow::{ensure, Context as _};
use iam_configuration::{password::PasswordVerifier, SecurityMode};
use iam_infra::auth::PasswordService;
use password_authority::Authority;
use serde_json::{json, Value};
use std::{
    io::{Read as _, Write as _},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::Semaphore,
    task::{block_in_place, JoinSet},
    time::{timeout, Instant},
};
use uuid::Uuid;

const INPUT: &str = "oodhive-022-v1:synthetic-component";
const DEADLINE: Duration = Duration::from_secs(30);

// Pace only the producer. Coarse asynchronous timer ticks on the Windows
// pilot host exceeded the interval between consecutive overload tickets.
fn dispatch_at(target: Instant) {
    block_in_place(|| std::thread::sleep(target.saturating_duration_since(Instant::now())));
}

struct Component {
    service: PasswordService,
    subject: Uuid,
    record: String,
    slots: Arc<Semaphore>,
    workers: usize,
}

enum Outcome {
    Confirmed,
    Refused,
    Timeout,
    Mismatch,
}

struct Observation {
    result: Outcome,
    elapsed: Duration,
    finished: Instant,
}

#[derive(Default)]
struct Window {
    completed: Vec<u128>,
    dispatch: Vec<u128>,
    shed: usize,
    missed: usize,
    unavailable: usize,
    timeout: usize,
    mismatch: usize,
    late: usize,
    peak: usize,
}

fn quantiles(values: &mut [u128]) -> Option<[u128; 3]> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    Some([50, 95, 99].map(|p| values[(p * values.len()).div_ceil(100) - 1]))
}

impl Window {
    fn observe(&mut self, observation: &Observation, end: Instant) {
        match observation.result {
            Outcome::Confirmed => {
                self.completed.push(observation.elapsed.as_nanos());
                self.late += usize::from(observation.finished >= end);
            }
            Outcome::Timeout => self.timeout += 1,
            Outcome::Refused => self.unavailable += 1,
            Outcome::Mismatch => self.mismatch += 1,
        }
    }

    fn report(mut self, seconds: usize, rate: usize, elapsed: Duration) -> anyhow::Result<Value> {
        let offered = rate * seconds;
        let completed = self.completed.len();
        ensure!(
            offered == self.dispatch.len()
                && offered
                    == completed
                        + self.shed
                        + self.missed
                        + self.unavailable
                        + self.timeout
                        + self.mismatch,
            "incomplete accounting"
        );
        Ok(json!({
            "seconds": seconds, "offered": offered, "rate": rate, "completed": completed,
            "within_window": completed - self.late, "shed": self.shed, "scheduler_missed": self.missed,
            "unavailable": self.unavailable, "timeout": self.timeout, "mismatch": self.mismatch,
            "peak_in_flight": self.peak, "through_drain_ns": elapsed.as_nanos(),
            "completion_p50_p95_p99_ns": quantiles(&mut self.completed),
            "dispatch_lag_p50_p95_p99_ns": quantiles(&mut self.dispatch),
        }))
    }
}

impl Component {
    async fn attempt(&self, scheduled: Instant) -> Observation {
        let result = match timeout(
            DEADLINE,
            self.service
                .verify_password(self.subject, INPUT, &self.record),
        )
        .await
        {
            Err(_) => Outcome::Timeout,
            Ok(Err(_)) => Outcome::Refused,
            Ok(Ok(false)) => Outcome::Mismatch,
            Ok(Ok(true)) => Outcome::Confirmed,
        };
        let finished = Instant::now();
        Observation {
            result,
            elapsed: finished.duration_since(scheduled),
            finished,
        }
    }

    async fn window(self: &Arc<Self>, seconds: usize, rate: usize) -> anyhow::Result<Value> {
        let mut stats = Window::default();
        let mut jobs = JoinSet::new();
        let start = Instant::now();
        let end = start + Duration::from_secs(u64::try_from(seconds)?);
        let interval = Duration::from_secs(1) / u32::try_from(rate)?;
        for ticket in 0..rate * seconds {
            let scheduled = start + interval * u32::try_from(ticket)?;
            dispatch_at(scheduled);
            while let Some(done) = jobs.try_join_next() {
                stats.observe(&done?, end);
            }
            let lag = scheduled.elapsed();
            stats.dispatch.push(lag.as_nanos());
            if lag >= interval {
                stats.missed += 1;
                continue;
            }
            // The producer has the same number of slots as IAM. It never
            // builds an unbounded queue or retries rejected work.
            let Ok(slot) = self.slots.clone().try_acquire_owned() else {
                stats.shed += 1;
                continue;
            };
            stats.peak = stats
                .peak
                .max(self.workers - self.slots.available_permits());
            let service = self.clone();
            jobs.spawn(async move {
                let result = service.attempt(scheduled).await;
                drop(slot);
                result
            });
        }
        dispatch_at(end);
        while let Some(done) = jobs.join_next().await {
            stats.observe(&done?, end);
        }
        stats.report(seconds, rate, start.elapsed())
    }
}

async fn run(authority: &Authority, workers: usize, steady: bool) -> anyhow::Result<Value> {
    let mut profile = authority.profile(1);
    let PasswordVerifier::Standard(config) = &mut profile else {
        anyhow::bail!("wrong mode")
    };
    config.workers = workers;
    let service = PasswordService::configured(&profile, SecurityMode::Verified).await?;
    let subject = Uuid::new_v4();
    let start = Instant::now();
    let record = service.hash_password(subject, INPUT).await?;
    let first_write = start.elapsed();
    let component = Arc::new(Component {
        service,
        subject,
        record,
        slots: Arc::new(Semaphore::new(workers)),
        workers,
    });
    let first = component.attempt(Instant::now()).await;
    ensure!(
        matches!(first.result, Outcome::Confirmed),
        "cold verification"
    );
    let warmup = component.window(if steady { 120 } else { 3 }, 60).await?;
    let measured = component.window(if steady { 600 } else { 12 }, 60).await?;
    let overload = component.window(if steady { 10 } else { 2 }, 120).await?;
    let after = component.attempt(Instant::now()).await;
    ensure!(
        matches!(after.result, Outcome::Confirmed),
        "recovery verification"
    );
    Ok(json!({
        "kind":"iam-password-component", "workers":workers, "memory_kib":524_288,
        "scheduler":"native-deadline-v2",
        "cold_write_ns":first_write.as_nanos(), "cold_verify_ns":first.elapsed.as_nanos(),
        "warmup":warmup, "measured":measured, "overload":overload, "recovery_ns":after.elapsed.as_nanos()
    }))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "host-only, disposable provider; run through ops/crypto/capacity.py"]
async fn isolated_password_component() -> anyhow::Result<()> {
    let selection =
        std::env::var("OODHIVE_QUALIFY_PASSWORD").context("measurement controller required")?;
    let (workers, steady) = match selection.as_str() {
        "pilot-1" => (1, false),
        "pilot-2" => (2, false),
        "pilot-4" => (4, false),
        "pilot-8" => (8, false),
        "steady-2" => (2, true),
        _ => anyhow::bail!("unknown capacity experiment"),
    };
    let mut authority = Authority::start();
    let mut report = run(&authority, workers, steady).await?;
    authority.apply("refuse");
    let unavailable =
        PasswordService::configured(&authority.profile(1), SecurityMode::Verified).await?;
    ensure!(
        unavailable
            .hash_password(Uuid::new_v4(), INPUT)
            .await
            .is_err(),
        "MAC refusal"
    );
    report["provider_denied"] = json!(true);
    drop(authority);
    println!("\nOODHIVE_COMPONENT={report}");
    std::io::stdout().flush()?;
    let mut ack = [0];
    std::io::stdin().read_exact(&mut ack)?;
    ensure!(ack == [1], "observer receipt");
    Ok(())
}
