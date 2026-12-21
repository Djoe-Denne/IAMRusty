use chrono::{Duration, Utc};
use delivery_envelope::fixture_key;
use iam_events::{
    DomainEvent, IamDomainEvent, PasswordResetRequestedEvent, ProfileEmailVerificationRequested,
    UserSignedUpEvent,
};
use uuid::Uuid;

#[test]
fn each_private_email_variant_omits_plaintext_and_uses_the_new_wire_version() {
    let key = fixture_key().public_key();
    let user = Uuid::new_v4();
    let recipient = "recipient@example.test";
    let raw = "private-transient-test-capability";
    let expires = Utc::now() + Duration::hours(24);
    let signup = IamDomainEvent::UserSignedUp(
        UserSignedUpEvent::verification(
            user,
            recipient.into(),
            "reader".into(),
            raw,
            expires,
            &key,
        )
        .unwrap(),
    );
    let reset = IamDomainEvent::PasswordResetRequested(
        PasswordResetRequestedEvent::new(user, recipient.into(), raw, expires, &key).unwrap(),
    );
    let profile = ProfileEmailVerificationRequested::new(
        user,
        recipient.into(),
        &format!("https://example.test/account/settings#{raw}"),
        expires,
        &key,
    )
    .unwrap();
    for event in [&signup as &dyn DomainEvent, &reset, &profile] {
        let payload = event.to_json().unwrap();
        assert_eq!(event.version(), 2);
        assert!(!payload.contains(raw));
        assert!(!payload.contains("verification_url"));
        assert!(!payload.contains("reset_token"));
        assert!(!payload.contains("verification_token"));
        assert!(payload.contains("\"delivery\":"));
        assert!(!format!("{event:?}").contains(raw));
    }
}
