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

    let script = Script::new(SCRIPT);
    let sha_bytes = evalsha_command(script.get_hash(), &keys, 60).get_packed_command();
    let sha_body = std::str::from_utf8(&sha_bytes).unwrap();
    assert!(sha_body.starts_with("*10\r\n$7\r\nEVALSHA\r\n$40\r\n"));
    assert!(sha_body.contains(script.get_hash()));
    assert!(sha_body.ends_with(concat!(
        "$1\r\n3\r\n$5\r\nkey-a\r\n$5\r\nkey-b\r\n$5\r\nkey-c\r\n",
        "$5\r\n60000\r\n$2\r\n30\r\n$3\r\n300\r\n$2\r\n10\r\n"
    )));
    assert_eq!(parse_max_in_flight(None), Ok(DEFAULT_MAX_IN_FLIGHT));
    assert_eq!(parse_max_in_flight(Some("256")), Ok(256));
    assert!(parse_max_in_flight(Some("0")).is_err());
    assert!(parse_max_in_flight(Some("2049")).is_err());
    assert!(parse_max_in_flight(Some("nan")).is_err());

    let now = Instant::now();
    let future = now + Duration::from_millis(50);
    let noscript = redis::RedisError::from((ErrorKind::NoScriptError, "NOSCRIPT"));
    let other = redis::RedisError::from((ErrorKind::ResponseError, "ERR"));
    assert!(should_fallback_to_eval(&noscript, now, future));
    assert!(!should_fallback_to_eval(&noscript, future, now));
    assert!(!should_fallback_to_eval(&other, now, future));
}

#[tokio::test]
async fn charge_fails_closed_when_slots_are_exhausted_or_redis_is_unreachable() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let info = connection_info(
        &format!("rediss://127.0.0.1:{port}"),
        Service::Iam,
        "fixture".into(),
    )
    .expect("connection info");
    let client = Client::open(info).expect("client");
    let store = RedisStore {
        client,
        script: Script::new(SCRIPT),
        connection: RwLock::new(None),
        reconnect: Mutex::new(()),
        slots: Semaphore::new(1),
    };
    let counters = [Counter {
        key: "k".into(),
        limit: 10,
    }];
    let held = store.slots.try_acquire().expect("take only slot");
    assert_eq!(store.charge(&counters, 60).await, Err(Refusal::Unavailable));
    drop(held);
    assert_eq!(store.charge(&counters, 60).await, Err(Refusal::Unavailable));
}
