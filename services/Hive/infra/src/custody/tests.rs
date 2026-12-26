use super::{
    envelope::{Binding, Record},
    transit::Registry,
};
use hive_configuration::custody::TransitProfile;
use hive_domain::port::custody::{Fault, Mode, Purpose, Scope};
use uuid::Uuid;

#[path = "../../../tests/fixtures/transit.rs"]
mod fixture;
mod scoped;

#[tokio::test]
async fn dedicated_records_require_the_registered_owner_before_provider_io() {
    let owner = Uuid::new_v4();
    let reference = Uuid::new_v4();
    let profile = TransitProfile {
        reference: reference.to_string(),
        organization: Some(owner.to_string()),
        mode: "dedicated".into(),
        origin: "https://transit.invalid".into(),
        tls_group: "X25519MLKEM768".into(),
        key: "scoped".into(),
        ca_file: "not-mounted.crt".into(),
        token_file: "not-mounted.token".into(),
    };
    let registry = Registry::new(&[profile]).unwrap();
    let provider = registry
        .select(owner, Mode::Dedicated, Some(reference))
        .unwrap();
    let mut record = Record {
        registered_owner: owner,
        scope: Scope {
            organization: owner,
            object: Uuid::new_v4(),
            revision: 1,
            purpose: Purpose::Project,
        },
        id: Uuid::new_v4(),
        reference,
        version: 1,
        wrapped: format!("vault:v1:{}", "A".repeat(80)),
        nonce: vec![0; 12],
        ciphertext: vec![0; 17],
    };
    // Control: this well-formed record reaches the intentionally absent client.
    assert!(matches!(
        record.open(provider).await,
        Err(Fault::Unavailable)
    ));
    record.scope.organization = Uuid::new_v4();
    assert!(matches!(record.open(provider).await, Err(Fault::Integrity)));
    assert!(matches!(
        record.rewrap(provider, 2).await,
        Err(Fault::Integrity)
    ));
}

#[tokio::test(start_paused = true)]
async fn delayed_provider_is_cancelled_before_the_peer_deadline() {
    use tokio::time::{Duration, Instant};

    let (release, stalled) = tokio::sync::oneshot::channel();
    let start = Instant::now();
    let work = async move {
        stalled.await.map_err(|_| Fault::Refused)?;
        Ok(Vec::new())
    };
    let result = tokio::time::timeout(Duration::from_secs(8), super::bounded_seal(work)).await;
    assert!(matches!(result, Ok(Err(Fault::Unavailable))));
    assert_eq!(start.elapsed(), Duration::from_secs(5));
    assert!(release.send(()).is_err(), "late completion must be dropped");
    assert!(matches!(
        super::bounded_seal(async { Err(Fault::Refused) }).await,
        Err(Fault::Refused)
    ));
}

#[test]
fn choices_bind_one_explicit_key_and_never_adopt_another_organization() {
    let organization = Uuid::new_v4();
    let reference = Uuid::new_v4();
    let mut profile = TransitProfile {
        reference: reference.to_string(),
        organization: Some(organization.to_string()),
        mode: "enterprise".into(),
        origin: "https://transit.invalid".into(),
        tls_group: "X25519MLKEM768".into(),
        key: "scoped".into(),
        ca_file: "not-mounted.crt".into(),
        token_file: "not-mounted.token".into(),
    };
    let registry = Registry::new(std::slice::from_ref(&profile)).unwrap();
    let mut unsupported = profile.clone();
    unsupported.tls_group = "SecP384r1MLKEM1024".into();
    assert!(Registry::new(&[unsupported]).is_err());
    assert!(registry
        .select(organization, Mode::Enterprise, Some(reference))
        .is_ok());
    assert!(registry
        .select(organization, Mode::Enterprise, None)
        .is_err());
    assert!(registry
        .select(organization, Mode::Dedicated, Some(reference))
        .is_err());
    assert!(registry
        .select(Uuid::new_v4(), Mode::Enterprise, Some(reference))
        .is_err());
    let mut copy = profile.clone();
    copy.reference = Uuid::new_v4().to_string();
    copy.token_file = "distinct.token".into();
    assert!(Registry::new(&[profile.clone(), copy]).is_err());
    for origin in [
        "http://localhost",
        "https://a@host",
        "https://host/path",
        "https://host?q=1",
    ] {
        profile.origin = origin.into();
        assert!(Registry::new(std::slice::from_ref(&profile)).is_err());
    }
    profile.origin = "https://transit.invalid".into();
    profile.organization = None;
    assert!(Registry::new(std::slice::from_ref(&profile)).is_err());
    assert_eq!(format!("{profile:?}"), "TransitProfile([redacted])");
}

#[tokio::test]
#[ignore = "requires the verified OODHIVE_TEST_BAO 2.6.2 executable and OpenSSL"]
async fn real_transit_authority() {
    let mut authority = fixture::Authority::start();
    let org = Uuid::new_v4();
    let profile = authority.profile("enterprise", Some(org));
    let reference = Uuid::parse_str(&profile.reference).unwrap();
    let registry = Registry::new(&[profile]).unwrap();
    let provider = registry
        .select(org, Mode::Enterprise, Some(reference))
        .unwrap();
    let scope = Scope {
        organization: org,
        object: Uuid::new_v4(),
        revision: 1,
        purpose: Purpose::Project,
    };
    let meta = provider.metadata().await.unwrap();
    assert_eq!(meta.latest_version, 1);
    let binding = Binding::verify(org, provider, 1).await.unwrap();
    binding.continuity(org, provider).await.unwrap();
    assert!(binding.continuity(Uuid::new_v4(), provider).await.is_err());
    let clear = b"private project field";
    let mut record = Record::seal(scope, clear, provider, &binding)
        .await
        .unwrap();
    let other = Record::seal(scope, clear, provider, &binding)
        .await
        .unwrap();
    assert!(
        record.id != other.id
            && record.wrapped != other.wrapped
            && record.ciphertext != other.ciphertext
    );
    assert!(matches!(record.open(provider).await, Ok(data) if data.as_slice() == clear));
    for altered in [
        Scope {
            organization: Uuid::new_v4(),
            ..scope
        },
        Scope {
            object: Uuid::new_v4(),
            ..scope
        },
        Scope {
            revision: 2,
            ..scope
        },
        Scope {
            purpose: Purpose::Generated,
            ..scope
        },
    ] {
        record.scope = altered;
        assert!(record.open(provider).await.is_err());
    }
    record.scope = scope;
    record.ciphertext[0] ^= 1;
    assert!(matches!(record.open(provider).await, Err(Fault::Integrity)));
    record.ciphertext[0] ^= 1;
    authority.apply("refuse:enterprise");
    assert!(matches!(record.open(provider).await, Err(Fault::Refused)));
    assert!(matches!(
        Record::seal(scope, clear, provider, &binding).await,
        Err(Fault::Refused)
    ));
    authority.apply("allow:enterprise");
    authority.apply("rotate:enterprise");
    let next = provider.metadata().await.unwrap();
    assert_eq!(next.latest_version, 2);
    record.wrapped = record.rewrap(provider, 2).await.unwrap();
    record.version = 2;
    assert!(matches!(record.open(provider).await, Ok(data) if data.as_slice() == clear));
    assert!(matches!(other.open(provider).await, Ok(data) if data.as_slice() == clear));
    authority.apply("trim-first:enterprise");
    assert_eq!(
        provider.metadata().await.unwrap().require(1, false),
        Err(Fault::Lost)
    );
    assert!(other.open(provider).await.is_err());
    assert!(matches!(record.open(provider).await, Ok(data) if data.as_slice() == clear));
}

#[test]
fn eviction_bus_dispatches_on_protected_store_emit_eviction() {
    use super::ProtectedStore;
    use hive_domain::service::custody_policy::Work;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tenant_vault::{DekEvictionBus, InvalidationReason};

    let org = Uuid::new_v4();
    let other_org = Uuid::new_v4();
    let bus = Arc::new(DekEvictionBus::new());
    let hits = Arc::new(AtomicUsize::new(0));
    let other_hits = Arc::new(AtomicUsize::new(0));
    let hits_cb = Arc::clone(&hits);
    let other_cb = Arc::clone(&other_hits);
    let cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        hits_cb.fetch_add(1, Ordering::SeqCst);
    });
    let other_listener: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        other_cb.fetch_add(1, Ordering::SeqCst);
    });
    bus.register(org, &cb);
    bus.register(other_org, &other_listener);

    let store = ProtectedStore::new(Arc::new(sea_orm::DatabaseConnection::default()), &[])
        .unwrap()
        .with_eviction_bus(Arc::clone(&bus));
    assert!(Arc::ptr_eq(&store.eviction_bus(), &bus));

    store.emit_eviction(org, InvalidationReason::Withdrawal, 7);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert_eq!(other_hits.load(Ordering::SeqCst), 0);

    assert_eq!(
        super::eviction_reason_for(Work::Withdraw, None),
        Some(InvalidationReason::Withdrawal)
    );
    assert_eq!(
        super::eviction_reason_for(Work::Rotate { version: 2 }, None),
        Some(InvalidationReason::KeyRotation)
    );
    assert_eq!(
        super::eviction_reason_for(Work::Verify { reference: None }, Some(Fault::Refused)),
        Some(InvalidationReason::ProviderRevoked)
    );
    assert_eq!(
        super::eviction_reason_for(Work::Verify { reference: None }, Some(Fault::Lost)),
        Some(InvalidationReason::ProviderRevoked)
    );
    assert_eq!(
        super::eviction_reason_for(Work::Verify { reference: None }, None),
        None
    );
}
