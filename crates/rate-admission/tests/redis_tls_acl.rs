//! Real Redis 7.2.7 TLS + per-service ACL integration tests for `rate-admission`.

use rate_admission::{Admission, Operation, Refusal, Service, SourcePolicy};
use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
use redis::{AsyncConnectionConfig, Client, ConnectionInfo, IntoConnectionInfo, ProtocolVersion};
use serial_test::serial;
use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempDir;
use testcontainers::{
    core::ContainerPort::Tcp, runners::AsyncRunner, ContainerAsync, GenericImage, ImageExt,
};
use uuid::Uuid;

const PROBE_USER: &str = "probe";
const PROBE_PASS: &str = "probe-fixture-pass-7e1a";
const IAM_PASS: &str = "iam-fixture-pass-2b9c";
const EXT_PASS: &str = "ext-fixture-pass-4d3e";
const HIVE_PASS: &str = "hive-fixture-pass-6f5a";
const MANIFESTO_PASS: &str = "manifesto-fixture-pass-8a7b";

struct RedisAclFixture {
    container: Option<ContainerAsync<GenericImage>>,
    dir: TempDir,
    tls_port: u16,
    ca_pem: Vec<u8>,
}

impl RedisAclFixture {
    async fn start() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let (ca_pem, server_pem, server_key) = generate_tls_bundle();
        std::fs::write(dir.path().join("ca.pem"), &ca_pem).expect("write CA");
        let acl = acl_contents();
        let conf = redis_conf();
        let image = GenericImage::new("redis", "7.2.7-alpine")
            .with_exposed_port(Tcp(6379))
            .with_copy_to("/tls/ca.crt", ca_pem.clone())
            .with_copy_to("/tls/server.crt", server_pem)
            .with_copy_to("/tls/server.key", server_key)
            .with_copy_to("/etc/redis/users.acl", acl.into_bytes())
            .with_copy_to("/etc/redis/redis.conf", conf.as_bytes().to_vec())
            .with_cmd(["redis-server", "/etc/redis/redis.conf"]);
        let container = image
            .start()
            .await
            .expect("start Redis 7.2.7 TLS container");
        let tls_port = container.get_host_port_ipv4(Tcp(6379)).await.expect("port");
        let fixture = Self {
            container: Some(container),
            dir,
            tls_port,
            ca_pem,
        };
        fixture.wait_ready().await;
        fixture
    }

    fn url(&self) -> String {
        format!("rediss://localhost:{}", self.tls_port)
    }

    fn ca_path(&self) -> PathBuf {
        self.dir.path().join("ca.pem")
    }

    fn write_file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, bytes).expect("write fixture file");
        path
    }

    async fn wait_ready(&self) {
        let client = tls_client(
            &self.url(),
            Some(PROBE_USER),
            Some(PROBE_PASS),
            &self.ca_pem,
        );
        for _ in 0..50 {
            let cfg = AsyncConnectionConfig::new()
                .set_connection_timeout(Duration::from_millis(500))
                .set_response_timeout(Duration::from_millis(500));
            if let Ok(mut conn) = client
                .get_multiplexed_async_connection_with_config(&cfg)
                .await
            {
                let pong: redis::RedisResult<String> =
                    redis::cmd("PING").query_async(&mut conn).await;
                if pong.as_deref() == Ok("PONG") {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("Redis 7.2.7 TLS+ACL container failed to become ready");
    }

    async fn stop_and_remove(&mut self) {
        if let Some(container) = self.container.take() {
            container
                .rm()
                .await
                .expect("remove Redis fixture container");
        }
    }
}

fn generate_tls_bundle() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    }
    let ca_key = KeyPair::generate().expect("CA key");
    let mut ca_params = CertificateParams::default();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).expect("self-signed CA");
    let server_key = KeyPair::generate().expect("server key");
    // DNS SAN `localhost` only (no IP SAN) so dialing 127.0.0.1 must fail hostname verification.
    let server = CertificateParams::new(vec!["localhost".into()])
        .expect("server params")
        .signed_by(&server_key, &ca, &ca_key)
        .expect("signed server cert");
    (
        ca.pem().into_bytes(),
        server.pem().into_bytes(),
        server_key.serialize_pem().into_bytes(),
    )
}

fn acl_contents() -> String {
    use std::fmt::Write as _;

    let mut out = format!(
        "user default off\n\
         user {PROBE_USER} on >{PROBE_PASS} resetkeys resetchannels -@all +hello +ping\n"
    );
    for (role, pass) in [
        ("iam", IAM_PASS),
        ("ext-authz", EXT_PASS),
        ("hive", HIVE_PASS),
        ("manifesto", MANIFESTO_PASS),
    ] {
        let _ = writeln!(
            out,
            "user admission-{role} on >{pass} resetkeys ~admission:v1:{{{role}}}:* \
             resetchannels -@all +hello +ping +eval +evalsha +get +pttl +set"
        );
    }
    out
}

const fn redis_conf() -> &'static str {
    "bind 0.0.0.0\n\
     protected-mode yes\n\
     port 0\n\
     tls-port 6379\n\
     tls-cert-file /tls/server.crt\n\
     tls-key-file /tls/server.key\n\
     tls-ca-cert-file /tls/ca.crt\n\
     tls-protocols \"TLSv1.2 TLSv1.3\"\n\
     tls-auth-clients no\n\
     maxmemory 128mb\n\
     maxmemory-policy noeviction\n\
     aclfile /etc/redis/users.acl\n"
}

fn tls_client(url: &str, user: Option<&str>, password: Option<&str>, ca_pem: &[u8]) -> Client {
    let mut info: ConnectionInfo = url.into_connection_info().expect("connection info");
    info.redis.protocol = ProtocolVersion::RESP3;
    info.redis.username = user.map(str::to_owned);
    info.redis.password = password.map(str::to_owned);
    Client::build_with_tls(
        info,
        redis::TlsCertificates {
            client_tls: None,
            root_cert: Some(ca_pem.to_vec()),
        },
    )
    .expect("build TLS client")
}

struct EnvGuard(Vec<(&'static str, Option<String>)>);

impl EnvGuard {
    fn new(vars: &[(&'static str, String)]) -> Self {
        let mut previous = Vec::with_capacity(vars.len());
        for (key, value) in vars {
            previous.push((*key, std::env::var(key).ok()));
            std::env::set_var(key, value);
        }
        Self(previous)
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in self.0.drain(..) {
            match value {
                Some(old) => std::env::set_var(key, old),
                None => std::env::remove_var(key),
            }
        }
    }
}

fn service_env(
    prefix: &'static str,
    url: &str,
    pass_path: &Path,
    key_path: &Path,
    ca_path: &Path,
    extra: &[(&'static str, &str)],
) -> EnvGuard {
    let keys = match prefix {
        "IAM" => [
            "IAM_ADMISSION_REDIS_URL",
            "IAM_ADMISSION_REDIS_PASSWORD_FILE",
            "IAM_ADMISSION_KEY_FILE",
            "IAM_ADMISSION_REDIS_CA_FILE",
        ],
        "EXT_AUTHZ" => [
            "EXT_AUTHZ_ADMISSION_REDIS_URL",
            "EXT_AUTHZ_ADMISSION_REDIS_PASSWORD_FILE",
            "EXT_AUTHZ_ADMISSION_KEY_FILE",
            "EXT_AUTHZ_ADMISSION_REDIS_CA_FILE",
        ],
        "HIVE" => [
            "HIVE_ADMISSION_REDIS_URL",
            "HIVE_ADMISSION_REDIS_PASSWORD_FILE",
            "HIVE_ADMISSION_KEY_FILE",
            "HIVE_ADMISSION_REDIS_CA_FILE",
        ],
        "MANIFESTO" => [
            "MANIFESTO_ADMISSION_REDIS_URL",
            "MANIFESTO_ADMISSION_REDIS_PASSWORD_FILE",
            "MANIFESTO_ADMISSION_KEY_FILE",
            "MANIFESTO_ADMISSION_REDIS_CA_FILE",
        ],
        _ => panic!("unexpected prefix"),
    };
    let mut vars = vec![
        (keys[0], url.to_owned()),
        (keys[1], pass_path.display().to_string()),
        (keys[2], key_path.display().to_string()),
        (keys[3], ca_path.display().to_string()),
    ];
    for &(k, v) in extra {
        vars.push((k, v.to_owned()));
    }
    EnvGuard::new(&vars)
}

async fn assert_tls_and_acl_boundaries(
    fixture: &RedisAclFixture,
    key_path: &Path,
    iam_pass: &Path,
) {
    // 1. Default user disabled -> connection rejected.
    let anon = tls_client(&fixture.url(), None, None, &fixture.ca_pem);
    assert!(anon.get_multiplexed_async_connection().await.is_err());

    // 2. Wrong password, wrong CA, wrong SAN (IP instead of DNS) all fail closed.
    let wrong_pass = fixture.write_file("wrong.pass", b"not-the-right-password\n");
    let other_ca_cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let wrong_ca = fixture.write_file("wrong-ca.pem", other_ca_cert.cert.pem().as_bytes());
    let policy = SourcePolicy {
        source_limit: 2,
        subnet_limit: 4,
        account_limit: 2,
        window_seconds: 5,
    };
    let ip = IpAddr::from([192, 0, 2, 99]);
    for (url, pass, ca) in [
        (fixture.url(), wrong_pass.as_path(), fixture.ca_path()),
        (fixture.url(), iam_pass, wrong_ca),
        (
            format!("rediss://127.0.0.1:{}", fixture.tls_port),
            iam_pass,
            fixture.ca_path(),
        ),
    ] {
        let client = {
            let _env = service_env("IAM", &url, pass, key_path, &ca, &[]);
            Admission::from_env(Service::Iam).expect("config parses")
        };
        assert_eq!(
            client.anonymous(ip, policy, None).await,
            Err(Refusal::Unavailable)
        );
    }

    // 3. Per-service ACL blocks cross-service keys and admin commands; probe cannot read keys.
    let iam_raw = tls_client(
        &fixture.url(),
        Some("admission-iam"),
        Some(IAM_PASS),
        &fixture.ca_pem,
    );
    let mut conn = iam_raw.get_multiplexed_async_connection().await.unwrap();
    let cross_key: redis::RedisResult<Option<String>> = redis::cmd("GET")
        .arg("admission:v1:{hive}:0000")
        .query_async(&mut conn)
        .await;
    assert!(cross_key.is_err(), "admission-iam must not read hive keys");
    let admin_cmd: redis::RedisResult<Vec<String>> =
        redis::cmd("KEYS").arg("*").query_async(&mut conn).await;
    assert!(admin_cmd.is_err(), "admission-iam must not run KEYS");

    let probe_raw = tls_client(
        &fixture.url(),
        Some(PROBE_USER),
        Some(PROBE_PASS),
        &fixture.ca_pem,
    );
    let mut pconn = probe_raw.get_multiplexed_async_connection().await.unwrap();
    let probe_get: redis::RedisResult<Option<String>> = redis::cmd("GET")
        .arg("admission:v1:{iam}:0000")
        .query_async(&mut pconn)
        .await;
    assert!(probe_get.is_err(), "probe must not read admission keys");
}

async fn assert_concurrent_iam_and_expiry(a: &Admission, b: &Admission) {
    let policy = SourcePolicy {
        source_limit: 1,
        subnet_limit: 2,
        account_limit: 1,
        window_seconds: 2,
    };
    let one = IpAddr::from([192, 0, 2, 1]);
    let two = IpAddr::from([192, 0, 2, 2]);
    let same_a = a.account_digest("email:", "budget@example.invalid");
    let same_b = b.account_digest("email:", "budget@example.invalid");
    let (left, right) = tokio::join!(
        a.anonymous(one, policy, Some(same_a)),
        b.anonymous(two, policy, Some(same_b)),
    );
    let unused = match (left, right) {
        (Ok(()), Err(Refusal::Exhausted(1..=2))) => two,
        (Err(Refusal::Exhausted(1..=2)), Ok(())) => one,
        other => panic!("expected exactly one winner without partial debit, got {other:?}"),
    };
    // Loser IP was never debited and consumes the second /24 subnet slot.
    b.anonymous(unused, policy, None).await.unwrap();
    // Third IP in same /24 is exhausted; different /24 succeeds.
    assert!(matches!(
        a.anonymous(IpAddr::from([192, 0, 2, 3]), policy, None)
            .await,
        Err(Refusal::Exhausted(1..=2))
    ));
    b.anonymous(IpAddr::from([198, 51, 100, 1]), policy, None)
        .await
        .unwrap();
    // Window expires after 2 seconds and counter resets.
    tokio::time::sleep(Duration::from_millis(2200)).await;
    a.anonymous(IpAddr::from([192, 0, 2, 3]), policy, None)
        .await
        .unwrap();
}

async fn assert_other_services_enforce_own_acls(fixture: &RedisAclFixture, key_path: &Path) {
    let ext_pass = fixture.write_file("ext.pass", format!("{EXT_PASS}\n").as_bytes());
    let ext = {
        let _env = service_env(
            "EXT_AUTHZ",
            &fixture.url(),
            &ext_pass,
            key_path,
            &fixture.ca_path(),
            &[
                ("EXT_AUTHZ_ADMISSION_READ_LIMIT", "1"),
                ("EXT_AUTHZ_ADMISSION_WRITE_LIMIT", "1"),
                ("EXT_AUTHZ_ADMISSION_CHALLENGE_LIMIT", "1"),
                ("EXT_AUTHZ_ADMISSION_WINDOW_SECONDS", "10"),
            ],
        );
        Admission::from_env(Service::ExtAuthz).expect("ext-authz client")
    };
    let user = Uuid::new_v4();
    ext.principal("https://platform.example/iam", user, Operation::Read)
        .await
        .unwrap();
    assert!(matches!(
        ext.principal("https://platform.example/iam", user, Operation::Read)
            .await,
        Err(Refusal::Exhausted(1..=10))
    ));
    ext.session_challenge(&[7; 32]).await.unwrap();
    assert!(matches!(
        ext.session_challenge(&[7; 32]).await,
        Err(Refusal::Exhausted(1..=10))
    ));

    for (prefix, service, pass) in [
        ("HIVE", Service::Hive, HIVE_PASS),
        ("MANIFESTO", Service::Manifesto, MANIFESTO_PASS),
    ] {
        let p = fixture.write_file(&format!("{prefix}.pass"), format!("{pass}\n").as_bytes());
        let lim = if prefix == "HIVE" {
            (
                "HIVE_ADMISSION_WRITE_LIMIT",
                "HIVE_ADMISSION_WINDOW_SECONDS",
            )
        } else {
            (
                "MANIFESTO_ADMISSION_WRITE_LIMIT",
                "MANIFESTO_ADMISSION_WINDOW_SECONDS",
            )
        };
        let client = {
            let _env = service_env(
                prefix,
                &fixture.url(),
                &p,
                key_path,
                &fixture.ca_path(),
                &[(lim.0, "1"), (lim.1, "10")],
            );
            Admission::from_env(service).expect("resource service client")
        };
        let org = Uuid::new_v4();
        client.organization(org, Operation::Write).await.unwrap();
        assert!(matches!(
            client.organization(org, Operation::Write).await,
            Err(Refusal::Exhausted(1..=10))
        ));
    }
}

#[test]
#[serial]
fn invalid_boot_material_is_rejected_before_connecting() {
    let dir = tempfile::tempdir().unwrap();
    let good_key = dir.path().join("key");
    std::fs::write(&good_key, [0xA5_u8; 32]).unwrap();
    let zero_key = dir.path().join("zero");
    std::fs::write(&zero_key, [0_u8; 32]).unwrap();
    let short_key = dir.path().join("short");
    std::fs::write(&short_key, [1_u8; 16]).unwrap();
    let pass = dir.path().join("pass");
    std::fs::write(&pass, b"secret\r\n").unwrap();
    let bad_utf8 = dir.path().join("bad-utf8");
    std::fs::write(&bad_utf8, [0xFF_u8, 0xFE]).unwrap();
    let ca = dir.path().join("ca.pem");
    let (ca_pem, _, _) = generate_tls_bundle();
    std::fs::write(&ca, ca_pem).unwrap();
    let missing = dir.path().join("does-not-exist");

    for (pass_p, key_p, ca_p) in [
        (&missing, &good_key, &ca),
        (&bad_utf8, &good_key, &ca),
        (&pass, &zero_key, &ca),
        (&pass, &short_key, &ca),
        (&pass, &good_key, &missing),
    ] {
        let _env = service_env("IAM", "rediss://localhost:6379", pass_p, key_p, ca_p, &[]);
        assert!(Admission::from_env(Service::Iam).is_err());
    }
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn shared_tls_acl_serializes_clients_isolates_services_and_fails_closed() {
    let mut fixture = RedisAclFixture::start().await;
    let key_path = fixture.write_file("hmac.key", &[0x5A_u8; 32]);
    let iam_pass = fixture.write_file("iam.pass", format!("{IAM_PASS}\n").as_bytes());

    assert_tls_and_acl_boundaries(&fixture, &key_path, &iam_pass).await;

    let (a, b) = {
        let _env = service_env(
            "IAM",
            &fixture.url(),
            &iam_pass,
            &key_path,
            &fixture.ca_path(),
            &[],
        );
        (
            Admission::from_env(Service::Iam).expect("client A"),
            Admission::from_env(Service::Iam).expect("client B"),
        )
    };
    assert_concurrent_iam_and_expiry(&a, &b).await;
    assert_other_services_enforce_own_acls(&fixture, &key_path).await;

    // Outage after successful operation must fail closed (Refusal::Unavailable).
    fixture.stop_and_remove().await;
    let policy = SourcePolicy {
        source_limit: 5,
        subnet_limit: 10,
        account_limit: 5,
        window_seconds: 10,
    };
    assert_eq!(
        a.anonymous(IpAddr::from([203, 0, 113, 1]), policy, None)
            .await,
        Err(Refusal::Unavailable)
    );
}
