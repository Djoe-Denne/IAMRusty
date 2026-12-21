use super::*;

#[test]
fn endpoints_are_verified_tls_only_and_do_not_supply_acl_identity() {
    for endpoint in [
        "redis://redis.example.invalid:6379",
        "rediss://redis.example.invalid:6379/#insecure",
        "rediss://redis.example.invalid:6379?insecure=true",
        "rediss://default@redis.example.invalid:6379",
        "rediss://redis.example.invalid:6379/1",
        "rediss://redis.example.invalid:0",
        "",
    ] {
        assert!(connection_info(endpoint, Service::Iam, "fixture".into()).is_err());
    }
    let endpoint = "rediss://redis.example.invalid:6379";
    let iam = connection_info(endpoint, Service::Iam, "fixture".into()).unwrap();
    let edge = connection_info(endpoint, Service::ExtAuthz, "fixture".into()).unwrap();
    assert!(matches!(
        iam.addr,
        redis::ConnectionAddr::TcpTls {
            insecure: false,
            ..
        }
    ));
    assert_eq!(iam.redis.username.as_deref(), Some("admission-iam"));
    assert_eq!(edge.redis.username.as_deref(), Some("admission-ext-authz"));
    assert_eq!(iam.redis.protocol, redis::ProtocolVersion::RESP3);
    assert_eq!(iam.redis.db, 0);
    assert_ne!(iam.redis.username, edge.redis.username);
    assert!(connection_info(endpoint, Service::Iam, String::new()).is_err());
    assert!(connection_info(endpoint, Service::Iam, " \n".into()).is_err());
}

#[test]
fn only_an_exact_integer_decision_can_admit_or_throttle() {
    use redis::Value;
    assert_eq!(decode(&Value::Int(0), 60), Ok(()));
    for (ms, retry) in [(1, 1), (1000, 1), (1001, 2), (60_000, 60)] {
        assert_eq!(decode(&Value::Int(ms), 60), Err(Refusal::Exhausted(retry)));
    }
    assert_eq!(
        decode(&Value::Int(3_600_000), 3600),
        Err(Refusal::Exhausted(60))
    );
    for reply in [
        Value::Int(-1),
        Value::Int(60_001),
        Value::Nil,
        Value::BulkString(b"0".to_vec()),
        Value::Okay,
    ] {
        assert_eq!(decode(&reply, 60), Err(Refusal::Unavailable));
    }
}

#[test]
fn malformed_material_never_boots_a_plaintext_or_default_trust_client() {
    assert!(validate_ca(&[]).is_err());
    assert!(validate_ca(b"not a PEM bundle").is_err());
    assert!(
        validate_ca(b"-----BEGIN CERTIFICATE-----\nMA==\n-----END CERTIFICATE-----\n").is_err()
    );
}

#[test]
fn command_sends_one_bounded_eval_with_all_keys_before_arguments() {
    let keys = [
        Counter {
            key: "key-a".into(),
            limit: 30,
        },
        Counter {
            key: "key-b".into(),
            limit: 300,
        },
        Counter {
            key: "key-c".into(),
            limit: 10,
        },
    ];
    let bytes = command(&keys, 60).get_packed_command();
    let body = std::str::from_utf8(&bytes).unwrap();
    assert!(body.starts_with("*10\r\n$4\r\nEVAL\r\n"));
    assert!(body.ends_with(concat!(
        "$1\r\n3\r\n$5\r\nkey-a\r\n$5\r\nkey-b\r\n$5\r\nkey-c\r\n",
        "$5\r\n60000\r\n$2\r\n30\r\n$3\r\n300\r\n$2\r\n10\r\n"
    )));
}

/// Run only under a coordinator lease with a fresh, synthetic TLS Redis
/// fixture. This test takes ordinary admissions and leaves only expiring keys.
#[tokio::test]
#[ignore = "requires an explicitly owned, empty loopback Redis TLS/ACL fixture"]
async fn shared_tls_admission_serializes_independent_clients_without_partial_debit() {
    use crate::{Admission, SourcePolicy};
    use std::net::IpAddr;

    assert!(Service::Iam
        .setting("TEST_FIXTURE")
        .is_ok_and(|s| s == "isolated-loopback"));
    let endpoint = Service::Iam
        .setting("REDIS_URL")
        .expect("missing fixture URL");
    let port = endpoint
        .strip_prefix("rediss://127.0.0.1:")
        .and_then(|value| value.parse::<u16>().ok());
    assert!(
        matches!(port, Some(1024..=65535)),
        "expected an isolated loopback port"
    );
    let a = Admission::from_env(Service::Iam).expect("fixture A");
    let b = Admission::from_env(Service::Iam).expect("fixture B");
    let policy = SourcePolicy {
        source_limit: 1,
        subnet_limit: 2,
        account_limit: 1,
        window_seconds: 30,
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
        (Ok(()), Err(Refusal::Exhausted(1..=30))) => two,
        (Err(Refusal::Exhausted(1..=30)), Ok(())) => one,
        _ => panic!("a shared account must admit exactly one client"),
    };
    b.anonymous(unused, policy, None).await.unwrap();
    assert!(matches!(
        a.anonymous(IpAddr::from([192, 0, 2, 3]), policy, None)
            .await,
        Err(Refusal::Exhausted(1..=30))
    ));
    b.anonymous(IpAddr::from([198, 51, 100, 1]), policy, None)
        .await
        .unwrap();
}
