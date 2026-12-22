use super::*;
use std::net::IpAddr;

const ISSUER: &str = "https://iam.example.invalid";
const OTHER: &str = "https://other.example.invalid";
const LIMITS: SourcePolicy = SourcePolicy {
    source_limit: 2,
    subnet_limit: 3,
    account_limit: 1,
    window_seconds: 60,
};

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn fixture(service: Service) -> Admission {
    Admission::fixture(
        service,
        OperationPolicy {
            read_limit: 1,
            write_limit: 1,
            challenge_limit: 1,
            ..Default::default()
        },
    )
}

fn exhausted(result: Result<(), Refusal>) {
    assert!(matches!(result, Err(Refusal::Exhausted(1..=60))));
}

#[tokio::test]
async fn normalized_networks_isolate_prefixes_and_apply_both_limits() {
    for (first, alias, neighbor, other) in [
        ("192.0.2.1", "::ffff:192.0.2.1", "192.0.2.254", "192.0.3.1"),
        (
            "2001:db8:0:1::1",
            "2001:db8:0:1::1",
            "2001:db8:0:1:ffff::1",
            "2001:db8:0:2::1",
        ),
    ] {
        let a = fixture(Service::Iam);
        let b = a.clone();
        a.anonymous(ip(first), LIMITS, None).await.unwrap();
        b.anonymous(ip(alias), LIMITS, None).await.unwrap();
        exhausted(a.anonymous(ip(first), LIMITS, None).await);
        b.anonymous(ip(neighbor), LIMITS, None).await.unwrap();
        exhausted(a.anonymous(ip(neighbor), LIMITS, None).await);
        a.anonymous(ip(other), LIMITS, None).await.unwrap();
        a.anonymous_challenge(ip(first), LIMITS).await.unwrap();
        b.anonymous_challenge(ip(alias), LIMITS).await.unwrap();
        exhausted(a.anonymous_challenge(ip(first), LIMITS).await);
        a.anonymous_challenge(ip(neighbor), LIMITS).await.unwrap();
        exhausted(b.anonymous_challenge(ip(neighbor), LIMITS).await);
    }
}

#[tokio::test]
async fn a_denied_batch_cannot_debit_the_other_dimensions() {
    let a = fixture(Service::Iam);
    let b = a.clone();
    let account = a.account_digest("email:", "one@example.invalid");
    let other = a.account_digest("email:", "two@example.invalid");
    let first = ip("192.0.2.1");
    let second = ip("198.51.100.1");
    a.anonymous(first, LIMITS, Some(account)).await.unwrap();
    exhausted(b.anonymous(second, LIMITS, Some(account)).await);
    b.anonymous(second, LIMITS, None).await.unwrap();
    a.anonymous(second, LIMITS, None).await.unwrap();
    exhausted(b.anonymous(second, LIMITS, Some(other)).await);
    a.anonymous(first, LIMITS, Some(other)).await.unwrap();
}

#[tokio::test]
async fn replicas_compete_for_one_remaining_permit() {
    let first = fixture(Service::Iam);
    let second = first.clone();
    let account = Some(first.account_digest("email:", "one@example.invalid"));
    let (a, b) = tokio::join!(
        first.anonymous(ip("192.0.2.1"), LIMITS, account),
        second.anonymous(ip("198.51.100.1"), LIMITS, account),
    );
    assert_ne!(a.is_ok(), b.is_ok());
    exhausted(if a.is_err() { a } else { b });
}

#[tokio::test]
async fn issuer_subject_operation_and_unverified_challenge_are_independent() {
    let a = fixture(Service::ExtAuthz);
    let b = a.clone();
    let user = Uuid::from_u128(1);
    let other = Uuid::from_u128(2);
    a.session_challenge(&[1; 32]).await.unwrap();
    exhausted(b.session_challenge(&[1; 32]).await);
    b.session_challenge(&[2; 32]).await.unwrap();
    a.principal(ISSUER, user, Operation::Read).await.unwrap();
    exhausted(b.principal(ISSUER, user, Operation::Read).await);
    b.principal(OTHER, user, Operation::Read).await.unwrap();
    b.principal(ISSUER, other, Operation::Read).await.unwrap();
    b.principal(ISSUER, user, Operation::Write).await.unwrap();
    exhausted(a.principal(ISSUER, user, Operation::Write).await);
    assert_eq!(
        a.principal("", user, Operation::Read).await,
        Err(Refusal::Unavailable)
    );
}

#[tokio::test]
async fn only_the_resource_service_can_charge_an_organization() {
    let id = Uuid::from_u128(7);
    for service in [Service::Iam, Service::ExtAuthz] {
        assert_eq!(
            fixture(service).organization(id, Operation::Write).await,
            Err(Refusal::Unavailable)
        );
    }
    let owner = fixture(Service::Hive);
    owner.organization(id, Operation::Write).await.unwrap();
    exhausted(owner.organization(id, Operation::Write).await);
    owner.organization(id, Operation::Read).await.unwrap();
    owner
        .organization(Uuid::from_u128(8), Operation::Write)
        .await
        .unwrap();
}

#[tokio::test]
async fn public_resource_preview_has_no_account_or_organization_authority() {
    let source = ip("192.0.2.1");
    let hive = fixture(Service::Hive);
    hive.anonymous(source, LIMITS, None).await.unwrap();
    hive.anonymous(source, LIMITS, None).await.unwrap();
    exhausted(hive.anonymous(source, LIMITS, None).await);
    assert_eq!(
        hive.anonymous(source, LIMITS, Some([1; 32])).await,
        Err(Refusal::Unavailable)
    );
    assert_eq!(
        hive.anonymous_challenge(source, LIMITS).await,
        Err(Refusal::Unavailable)
    );
    hive.organization(Uuid::from_u128(7), Operation::Read)
        .await
        .unwrap();
    let edge = fixture(Service::ExtAuthz);
    assert_eq!(
        edge.anonymous(source, LIMITS, None).await,
        Err(Refusal::Unavailable)
    );
}

#[tokio::test(start_paused = true)]
async fn expiry_is_anchored_to_the_first_debit_and_denial_does_not_extend_it() {
    use std::time::Duration;
    let a = fixture(Service::Iam);
    let source = ip("192.0.2.1");
    a.anonymous(source, LIMITS, None).await.unwrap();
    tokio::time::advance(Duration::from_secs(59)).await;
    a.anonymous(source, LIMITS, None).await.unwrap();
    assert_eq!(
        a.anonymous(source, LIMITS, None).await,
        Err(Refusal::Exhausted(1))
    );
    tokio::time::advance(Duration::from_secs(1)).await;
    a.anonymous(source, LIMITS, None).await.unwrap();
}

#[test]
fn counter_names_are_service_scoped_fixed_width_and_opaque() {
    let admission = fixture(Service::Iam);
    let id = admission.account_digest("email:", "one@example.invalid");
    let counters = admission.source_counters(ip("192.0.2.1"), LIMITS, Some(id), false);
    assert_eq!(counters.len(), 3);
    for counter in &counters {
        let hash = counter.key.strip_prefix("admission:v1:{iam}:").unwrap();
        assert_eq!(hash.len(), 64);
        assert!(hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
    assert_ne!(counters[0].key, counters[1].key);
    assert_ne!(counters[1].key, counters[2].key);
    assert_ne!(
        id,
        admission.account_digest("username:", "one@example.invalid")
    );
}

#[tokio::test]
async fn invalid_limits_and_unavailable_store_never_grant_a_slot() {
    let source = ip("192.0.2.1");
    let iam = fixture(Service::Iam);
    for policy in [
        SourcePolicy {
            source_limit: 0,
            ..LIMITS
        },
        SourcePolicy {
            subnet_limit: 0,
            ..LIMITS
        },
        SourcePolicy {
            account_limit: 0,
            ..LIMITS
        },
        SourcePolicy {
            window_seconds: 0,
            ..LIMITS
        },
        SourcePolicy {
            window_seconds: 3601,
            ..LIMITS
        },
    ] {
        assert_eq!(
            iam.anonymous(source, policy, None).await,
            Err(Refusal::Unavailable)
        );
    }
    let down = Admission::unavailable_fixture(Service::Iam);
    assert_eq!(
        down.anonymous(source, LIMITS, None).await,
        Err(Refusal::Unavailable)
    );
    assert_eq!(
        down.anonymous_challenge(source, LIMITS).await,
        Err(Refusal::Unavailable)
    );
}
