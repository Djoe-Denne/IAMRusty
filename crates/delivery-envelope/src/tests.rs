use super::*;
use chrono::Duration;

const CAPABILITY: &str = "synthetic-single-use-proof-never-in-the-outbox";

fn binding() -> Binding<'static> {
    Binding {
        purpose: Purpose::Invitation,
        event_id: Uuid::new_v4(),
        aggregate_id: Uuid::new_v4(),
        invitation_id: Some(Uuid::new_v4()),
        recipient: "recipient@example.test",
        expires_at: Utc::now() + Duration::days(7),
    }
}

fn receiver() -> OpeningKey {
    let (_, bytes) = test_pair();
    OpeningKey::from_base64(&bytes).unwrap()
}

fn test_pair() -> (SealingKey, String) {
    let (secret, public) = Suite::gen_keypair(&mut StdRng::try_from_os_rng().unwrap());
    (
        SealingKey::from_base64(&URL_SAFE_NO_PAD.encode(public.to_bytes())).unwrap(),
        URL_SAFE_NO_PAD.encode(secret.to_bytes()),
    )
}

#[test]
fn round_trip_is_randomized_and_neither_wire_nor_debug_contains_the_proof() {
    let (sender, encoded) = test_pair();
    let receiver = OpeningKey::from_base64(&encoded).unwrap();
    let context = binding();
    let envelope = sender.seal(&context, CAPABILITY).unwrap();
    let wire = serde_json::to_string(&envelope).unwrap();
    assert_ne!(
        wire,
        serde_json::to_string(&sender.seal(&context, CAPABILITY).unwrap()).unwrap()
    );
    assert!(!wire.contains(CAPABILITY));
    assert!(!wire.contains(&encoded));
    assert!(!format!("{envelope:?}").contains(CAPABILITY));
    let decoded = serde_json::from_str(&wire).unwrap();
    assert_eq!(
        receiver.open(&context, &decoded).unwrap().as_str(),
        CAPABILITY
    );
}

#[test]
fn exact_context_is_authenticated_including_case_expiry_and_event_identity() {
    let key = receiver();
    let context = binding();
    let envelope = key.public_key().seal(&context, CAPABILITY).unwrap();
    for changed in [
        Binding {
            recipient: "Recipient@example.test",
            ..context
        },
        Binding {
            aggregate_id: Uuid::new_v4(),
            ..context
        },
        Binding {
            invitation_id: Some(Uuid::new_v4()),
            ..context
        },
        Binding {
            event_id: Uuid::new_v4(),
            ..context
        },
        Binding {
            purpose: Purpose::PasswordReset,
            invitation_id: None,
            ..context
        },
        Binding {
            expires_at: context.expires_at + Duration::seconds(1),
            ..context
        },
    ] {
        assert!(key.open(&changed, &envelope).is_err());
    }
    assert!(receiver().open(&context, &envelope).is_err());
}

#[test]
fn refuse_unknown_versions_modified_ciphertext_and_extended_deadlines() {
    let key = receiver();
    let context = binding();
    let envelope = key.public_key().seal(&context, CAPABILITY).unwrap();
    let mut changed = envelope.clone();
    changed.version += 1;
    assert!(key.open(&context, &changed).is_err());
    let mut changed = envelope.clone();
    changed.not_after -= 1;
    assert!(key.open(&context, &changed).is_err());
    let mut changed = envelope;
    changed.ciphertext.push('A');
    assert!(key.open(&context, &changed).is_err());
    assert!(SealingKey::from_base64("malformed-key").is_err());
}

#[test]
fn short_delivery_window_cannot_outlive_the_link_or_restart_on_replay() {
    let key = receiver();
    let now = Utc::now();
    let context = binding();
    let envelope = key.public_key().seal_at(&context, CAPABILITY, now).unwrap();
    assert_eq!(envelope.not_after, now.timestamp() + DELIVERY_SECONDS);
    assert!(key
        .open_at(&context, &envelope, envelope.not_after)
        .is_err());
    let brief = Binding {
        expires_at: now + Duration::seconds(2),
        ..context
    };
    let envelope = key.public_key().seal_at(&brief, CAPABILITY, now).unwrap();
    assert_eq!(envelope.not_after, brief.expires_at.timestamp());
    assert!(key
        .open_at(&brief, &envelope, brief.expires_at.timestamp())
        .is_err());
    assert!(key
        .public_key()
        .seal(
            &Binding {
                expires_at: now,
                ..context
            },
            CAPABILITY
        )
        .is_err());
}
