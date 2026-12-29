//! Integration tests for Telegraph account lifecycle delivery, idempotent succession invites, and STORY-016 erasure (ADR 0425).

mod common;

use chrono::{Duration, Utc};
use common::fixtures::db::NotificationFixtureBuilder;
use common::fixtures::sqs_scenario::SqsEventScenario;
use hive_events::{
    HiveDomainEvent, OrganizationSuccessionTransferInvitedEvent, SuccessionTransferInvitedInput,
};
use iam_events::{AccountLifecycleChallengeRequestedEvent, IamDomainEvent, UserErasedEvent};
use rustycog::outbox::entity::{Column as OutboxColumn, OutboxEvents};
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use serial_test::serial;
use telegraph_infra::repository::entity::notifications;
use uuid::Uuid;

async fn assert_challenge_delivered(scenario: &SqsEventScenario) {
    let user_id = Uuid::new_v4();
    let code = "482917";
    let challenge = AccountLifecycleChallengeRequestedEvent::new(
        user_id,
        "lifecycle.challenge@example.test".to_owned(),
        "follow_up".to_owned(),
        code,
        Utc::now() + Duration::minutes(10),
        &delivery_envelope::fixture_key().public_key(),
    )
    .expect("seal lifecycle code");
    scenario
        .fixture
        .sqs()
        .send_event(&IamDomainEvent::AccountLifecycleChallengeRequested(
            challenge,
        ))
        .await
        .expect("publish challenge event");

    let mut delivered = false;
    for _ in 0..25 {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        if let Ok(emails) = scenario.fixture.smtp().get_emails().await {
            if emails.iter().any(|m| m.text.contains(code)) {
                delivered = true;
                break;
            }
        }
    }
    assert!(
        delivered,
        "decrypted 6-digit lifecycle code must be delivered via SMTP"
    );
}

async fn assert_duplicate_transfer_deduped(scenario: &SqsEventScenario) {
    let db = scenario.fixture.db();
    let nominee_id = Uuid::new_v4();
    let invite = OrganizationSuccessionTransferInvitedEvent::new(SuccessionTransferInvitedInput {
        transfer_id: Uuid::new_v4(),
        organization_id: Uuid::new_v4(),
        organization_name: "Atelier Commun".to_owned(),
        nominee_user_id: nominee_id,
        nominee_issuer: "https://platform.oodhive.test/iam".to_owned(),
        nominee_email: Some("nominee.dedup@example.test".to_owned()),
        target_role: "owner".to_owned(),
        expires_at: Utc::now() + Duration::days(14),
    });
    let sqs = scenario.fixture.sqs();
    sqs.send_event(&HiveDomainEvent::OrganizationSuccessionTransferInvited(
        invite.clone(),
    ))
    .await
    .expect("publish first invite");
    sqs.send_event(&HiveDomainEvent::OrganizationSuccessionTransferInvited(
        invite,
    ))
    .await
    .expect("publish duplicate invite");

    for _ in 0..20 {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let count = notifications::Entity::find()
            .filter(notifications::Column::UserId.eq(nominee_id))
            .count(db.as_ref())
            .await
            .expect("count nominee notifications");
        if count >= 1 {
            break;
        }
    }
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let final_count = notifications::Entity::find()
        .filter(notifications::Column::UserId.eq(nominee_id))
        .count(db.as_ref())
        .await
        .expect("recount nominee notifications");
    assert_eq!(
        final_count, 1,
        "duplicate transfer_id deliveries must be idempotent"
    );
}

async fn assert_user_erasure_purges_notifications(scenario: &SqsEventScenario) {
    let db = scenario.fixture.db();
    let erased_user = Uuid::new_v4();
    let unaffected_user = Uuid::new_v4();
    NotificationFixtureBuilder::new()
        .user_id(erased_user)
        .title("Personal notice to purge".to_owned())
        .commit(&db)
        .await
        .expect("seed notification");
    NotificationFixtureBuilder::new()
        .user_id(unaffected_user)
        .title("Other user notice must remain".to_owned())
        .commit(&db)
        .await
        .expect("seed unaffected notification");
    let erased = UserErasedEvent::new(
        erased_user,
        "https://platform.oodhive.test/iam".to_owned(),
        Utc::now(),
    );
    scenario
        .fixture
        .sqs()
        .send_event(&IamDomainEvent::UserErased(erased))
        .await
        .expect("publish UserErased");

    let mut purged = false;
    for _ in 0..25 {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let remaining = notifications::Entity::find()
            .filter(notifications::Column::UserId.eq(erased_user))
            .count(db.as_ref())
            .await
            .expect("count remaining");
        let outbox = OutboxEvents::find()
            .filter(OutboxColumn::EventType.eq("notifications_erased"))
            .filter(OutboxColumn::AggregateId.eq(erased_user))
            .count(db.as_ref())
            .await
            .expect("count notifications_erased outbox");
        if remaining == 0 && outbox >= 1 {
            purged = true;
            break;
        }
    }
    assert!(
        purged,
        "UserErased must delete user notifications and emit NotificationsErased"
    );
    let unaffected_remaining = notifications::Entity::find()
        .filter(notifications::Column::UserId.eq(unaffected_user))
        .count(db.as_ref())
        .await
        .expect("count unaffected");
    assert_eq!(
        unaffected_remaining, 1,
        "UserErased must never delete another user's notifications"
    );
}

#[tokio::test]
#[serial]
async fn lifecycle_challenge_decrypts_code_transfer_dedupes_and_user_erasure_purges_notifications()
{
    let scenario = SqsEventScenario::start()
        .await
        .expect("start Telegraph SQS scenario");
    assert_challenge_delivered(&scenario).await;
    assert_duplicate_transfer_deduped(&scenario).await;
    assert_user_erasure_purges_notifications(&scenario).await;
    scenario.stop().await.expect("stop Telegraph SQS scenario");
}
