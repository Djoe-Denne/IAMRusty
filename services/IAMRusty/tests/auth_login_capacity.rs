//! Fixed, opt-in performance test. Only a test-owned TLS listener, disposable
//! PostgreSQL, synthetic verified users and a fresh local OpenBao instance.
#[path = "support/browser_session_client.rs"]
mod browser_session_client;
#[path = "support/browser_tls.rs"]
mod browser_tls;
#[path = "support/capacity_observations.rs"]
mod capacity_observations;
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
mod fixtures;
#[path = "support/password_authority.rs"]
mod password_authority;

use anyhow::{ensure, Context as _};
use browser_session_client::{no_authenticated_cookie, no_store, safe_json, BrowserSession};
use capacity_observations::{Logins, Outcome, Reads, Traffic};
use fixtures::DbFixtures;
use futures::future::join_all;
use iam_configuration::{password::PasswordVerifier, security::AuthRateLimitConfig, SecurityMode};
use iam_infra::auth::PasswordService;
use password_authority::Authority;
use reqwest::{Client, Method, RequestBuilder, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::task::{block_in_place, JoinSet};
use uuid::Uuid;

const WIDTHS: [usize; 7] = [1, 4, 8, 16, 32, 64, 128];
const USERS: usize = 16;
const LOGIN_SECONDS: u32 = 10;
const MIXED_SECONDS: u32 = 5;

struct Account {
    id: Uuid,
    email: String,
    password: String,
}

struct Lab {
    client: Client,
    base: String,
    users: Vec<Account>,
    traffic: Arc<Traffic>,
}

struct Reader {
    client: BrowserSession,
    owner: Uuid,
}

async fn accounts(
    db: &Arc<DatabaseConnection>,
    profile: &PasswordVerifier,
) -> anyhow::Result<Vec<Account>> {
    let service = PasswordService::configured(profile, SecurityMode::Verified).await?;
    let mut users = vec![];
    for i in 0..USERS {
        let id = Uuid::new_v4();
        let email = format!("capacity-{i}@example.invalid");
        let password = format!("A9!{}", Uuid::new_v4().simple());
        let record = service.hash_password(id, &password).await?;
        DbFixtures::user()
            .id(id)
            .username(format!("capacity{i}"))
            .password_hash(record)
            .commit(db.clone())
            .await?;
        DbFixtures::user_email()
            .user_id(id)
            .email(&email)
            .with_verified(true)
            .with_primary(true)
            .commit(db.clone())
            .await?;
        users.push(Account {
            id,
            email,
            password,
        });
    }
    Ok(users)
}

async fn sessions(db: &DatabaseConnection) -> anyhow::Result<i64> {
    let count = db.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT COUNT(*) AS total FROM iam_browser_states WHERE kind='session' AND NOT terminated".to_owned()
    )).await?.context("writer unavailable")?;
    Ok(count.try_get("", "total")?)
}

impl Reader {
    async fn prepare(&mut self) -> anyhow::Result<RequestBuilder> {
        self.client.signed(Method::GET, "account").await
    }

    async fn send(request: RequestBuilder, subject: Uuid) -> anyhow::Result<()> {
        let response = request.send().await?;
        no_store(&response)?;
        ensure!(
            response.status() == StatusCode::OK,
            "account read unavailable"
        );
        let saved = safe_json(response).await?;
        ensure!(
            saved["id"] == subject.to_string() && saved["github_linked"] == false,
            "account read returned an unexpected identity"
        );
        Ok(())
    }

    async fn read(&mut self) -> anyhow::Result<()> {
        let request = self.prepare().await?;
        Self::send(request, self.owner).await
    }
}

impl Lab {
    async fn login(&self, ticket: usize) -> anyhow::Result<Option<Reader>> {
        let user = &self.users[ticket % USERS];
        let mut client = BrowserSession::new(self.client.clone(), &self.base)?;
        let response = client
            .signed(Method::POST, "password")
            .await?
            .json(&json!({"email":user.email,"password":user.password}))
            .send()
            .await?;
        no_store(&response)?;
        let status = response.status();
        if matches!(
            status,
            StatusCode::SERVICE_UNAVAILABLE | StatusCode::TOO_MANY_REQUESTS
        ) {
            no_authenticated_cookie(&response)?;
            let code = if status == StatusCode::TOO_MANY_REQUESTS {
                "too_many_attempts"
            } else {
                "authentication_unavailable"
            };
            ensure!(
                safe_json(response).await?["error"]["code"] == code,
                "unexpected refusal"
            );
            return Ok(None);
        }
        ensure!(status == StatusCode::OK, "unexpected login response");
        client.remember_cookies(&response)?;
        let body = safe_json(response).await?;
        ensure!(
            client.has_session()
                && body["state"] == "authenticated"
                && body["user"]["id"] == user.id.to_string()
                && body["user"]["email"] == user.email,
            "unconfirmed login"
        );
        Ok(Some(Reader {
            client,
            owner: user.id,
        }))
    }

    async fn attempt(&self, ticket: usize, scheduled: Instant) -> Outcome {
        let mut reader = match self.login(ticket).await {
            Ok(Some(reader)) => reader,
            Ok(None) => return Outcome::Refused,
            Err(_) => return Outcome::Invalid,
        };
        let issued = Instant::now();
        if reader.read().await.is_err() {
            return Outcome::Invalid;
        }
        Outcome::Confirmed {
            scheduled,
            issued,
            finished: Instant::now(),
        }
    }

    async fn prepare_readers(&self) -> anyhow::Result<Vec<Reader>> {
        let mut readers = Vec::new();
        for ticket in (0..128).step_by(2) {
            let (left, right) = tokio::join!(self.login(ticket), self.login(ticket + 1));
            for entry in [left, right] {
                let mut reader = entry?.context("fixture sign-in refused")?;
                reader.read().await?;
                readers.push(reader);
            }
        }
        Ok(readers)
    }

    async fn offer(self: &Arc<Self>, seconds: u32, start: Instant) -> anyhow::Result<Logins> {
        let mut results = Logins::default();
        let mut jobs = JoinSet::new();
        let cutoff = start + Duration::from_secs(u64::from(seconds));
        let interval = Duration::from_secs(1) / 60;
        for ticket in 0..seconds * 60 {
            let scheduled = start + interval * ticket;
            wait_for_ticket(scheduled);
            while let Some(done) = jobs.try_join_next() {
                results.add(done?, cutoff);
            }
            let lag = scheduled.elapsed();
            results.lag.push(lag);
            if lag >= interval || jobs.len() >= 128 {
                results.missed += 1;
                continue;
            }
            let lab = self.clone();
            jobs.spawn(async move { lab.attempt(ticket as usize, scheduled).await });
        }
        wait_for_ticket(cutoff);
        while let Some(done) = jobs.join_next().await {
            results.add(done?, cutoff);
        }
        Ok(results)
    }
}

fn wait_for_ticket(target: Instant) {
    block_in_place(|| std::thread::sleep(target.saturating_duration_since(Instant::now())));
}

async fn wave(readers: &mut [Reader], synchronized_get: bool, result: &mut Reads) {
    if synchronized_get {
        // All the proofs are acquired first. The GET latency starts only
        // when each valid, independent request is ready to be sent.
        let requests = join_all(readers.iter_mut().map(Reader::prepare)).await;
        let start = Instant::now();
        let replies = join_all(requests.into_iter().zip(readers.iter()).map(
            |(request, reader)| async move {
                let request = request.ok()?;
                Reader::send(request, reader.owner).await.ok()?;
                Some(start.elapsed())
            },
        ))
        .await;
        result.elapsed += start.elapsed();
        replies.into_iter().for_each(|reply| result.add(reply));
    } else {
        let start = Instant::now();
        let replies = join_all(readers.iter_mut().map(|reader| async move {
            reader.read().await.ok()?;
            Some(start.elapsed())
        }))
        .await;
        result.elapsed += start.elapsed();
        replies.into_iter().for_each(|reply| result.add(reply));
    }
}

async fn sweep(lab: &Lab, readers: &mut [Reader]) -> anyhow::Result<()> {
    for get_only in [false, true] {
        for width in WIDTHS {
            let rounds = 128usize.div_ceil(width).max(10);
            let mut observed = Reads::default();
            lab.traffic.take();
            for _ in 0..rounds {
                wave(&mut readers[..width], get_only, &mut observed).await;
            }
            let network = lab.traffic.take();
            let success = observed.samples.len();
            let count = success + observed.failed;
            let row = observed.report();
            println!(
                "\nIAM_PERF={}",
                json!({
                    "case": if get_only {"prepared_get"} else {"authenticated_read"},
                    "clients":width, "rounds":rounds, "reads": row, "http": network
                })
            );
            ensure!(
                network["challenge"]["entered"] == width * rounds,
                "missing proof work"
            );
            ensure!(count == width * rounds, "incomplete read accounting");
            ensure!(
                success > 0 && network["account"]["ok"] == success,
                "read identity and HTTP observations differ"
            );
        }
    }
    Ok(())
}

async fn concurrent_reads(readers: &mut [Reader], start: Instant) -> Reads {
    let mut results = Reads::default();
    for round in 0..MIXED_SECONDS * 2 {
        let target = start + Duration::from_millis(u64::from(round) * 500);
        tokio::time::sleep_until(target.into()).await;
        wave(readers, false, &mut results).await;
    }
    results
}

async fn pressure(
    lab: &Arc<Lab>,
    db: &DatabaseConnection,
    readers: &mut [Reader],
    mixed: bool,
) -> anyhow::Result<()> {
    let seconds = if mixed { MIXED_SECONDS } else { LOGIN_SECONDS };
    let before = sessions(db).await?;
    lab.traffic.take();
    let start = Instant::now() + Duration::from_millis(50);
    let issuer = lab.clone();
    let workload = tokio::spawn(async move { issuer.offer(seconds, start).await });
    let parallel = if mixed {
        Some(concurrent_reads(&mut readers[..32], start).await.report())
    } else {
        None
    };
    let result = workload.await??;
    let after = sessions(db).await?;
    let http = lab.traffic.take();
    let verified = result.complete.len();
    let invalid = result.invalid;
    let accounted = verified + result.missed + result.rejected + result.invalid;
    println!(
        "\nIAM_PERF={}",
        json!({
            "case":if mixed {"login_with_reads"} else {"login"},
            "logins":result.report(seconds), "reads":parallel, "http":http,
            "writer_delta":after-before, "through_drain_us":start.elapsed().as_micros()
        })
    );
    ensure!(accounted == seconds as usize * 60, "missing login outcome");
    ensure!(
        verified > 0 && invalid == 0,
        "unexpected login or first read outcome"
    );
    ensure!(
        after - before == i64::try_from(verified)? && http["password"]["ok"] == verified,
        "writer and observed session count differ"
    );
    if let Some(reads) = parallel {
        let overlap = http["account_entered_during_password"]
            .as_u64()
            .context("missing overlap")?;
        // Even if every initial read for a new session overlapped a sign-in,
        // at least one established reader must also overlap a sign-in.
        ensure!(
            overlap > u64::try_from(verified)? && reads["failed"] == 0,
            "no successful mixed established-session measurement"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "opt-in release measurement with disposable local PostgreSQL and OpenBao only"]
async fn authenticated_read_and_login_capacity() -> anyhow::Result<()> {
    ensure!(!cfg!(debug_assertions), "use the optimized test target");
    let authority = Authority::start();
    let profile = authority.profile(1);
    let install = profile.clone();
    let traffic = Arc::new(Traffic::default());
    let meter = traffic.clone();
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls_options(
        Arc::new(common::MockEventPublisher::new()),
        move |config| {
            config.password_verifier = install;
            // A single synthetic origin emits all valid sessions here.
            // Keep the 8-request gate and the limiter enabled. No deployment
            // configuration or normal test fixture receives this policy.
            config.security.rate_limit = AuthRateLimitConfig {
                source_limit: 180,
                account_limit: 10,
                browser_challenge_limit: 4096,
                window_seconds: 1,
                ..AuthRateLimitConfig::default()
            };
        },
        move |router| meter.instrument(router),
    ))
    .await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let users = accounts(&db, &profile).await?;
            let lab = Arc::new(Lab {
                client,
                base,
                users,
                traffic,
            });
            let mut readers = lab.prepare_readers().await?;
            ensure!(sessions(&db).await? == 128, "reader sessions missing");
            println!(
                "\nIAM_PERF={}",
                json!({"case":"ready","sessions":128,"accounts":USERS,
            "argon_kib":524_288,"workers":2,"api_slots":8,"source_per_second":180,
            "challenge_per_second":4096,"account_per_second":10,"rate_limiter":true})
            );
            sweep(&lab, &mut readers).await?;
            pressure(&lab, &db, &mut readers, false).await?;
            pressure(&lab, &db, &mut readers, true).await?;
            let mut recovered = lab
                .login(0)
                .await?
                .context("login unavailable after pressure")?;
            recovered.read().await?;
            println!("\nIAM_PERF={}", json!({"case":"recovery","confirmed":true}));
            Ok(())
        }),
    )
    .await
}
