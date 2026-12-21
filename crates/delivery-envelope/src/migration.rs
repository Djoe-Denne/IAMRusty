//! One-way v1 outbox conversion.
//!
//! Only service migrations enable this module. The migration transaction owns
//! the table lock. Never reset a dispatch lease, republish a completed event,
//! or restart the lifetime of an existing proof.

use super::{Binding, DateTime, DeliveryError, Purpose, SealingKey, Utc, Uuid, Zeroizing};
use sea_orm::{ConnectionTrait, DbBackend, DbErr, QueryResult, Statement};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy)]
pub enum Producer {
    Hive,
    Iam,
}

impl Producer {
    const fn public_key_env(self) -> &'static str {
        match self {
            Self::Hive => "HIVE_DELIVERY_PUBLIC_KEY",
            Self::Iam => "IAM_DELIVERY_PUBLIC_KEY",
        }
    }

    const fn page(self) -> &'static str {
        match self {
            Self::Hive => {
                r#"
                SELECT o.event_id, o.aggregate_id, o.event_type, o.occurred_at,
                       o.payload_json, o.status, i.expires_at AS active_until
                  FROM rustycog_outbox_events o
                  LEFT JOIN organization_invitations i
                    ON i.id::text = o.payload_json #>> '{data,invitation_id}'
                   AND i.organization_id = o.aggregate_id AND i.status = 'Pending'
                   AND i.aggregate_id COLLATE "C" = o.payload_json #>> '{data,email}'
                   AND i.token_digest = encode(sha256(convert_to(
                        o.payload_json #>> '{data,invitation_token}', 'UTF8')), 'hex')
                 WHERE o.version = 1 AND o.event_type IN ('invitation_created','member_invited')
                   AND ($1::uuid IS NULL OR o.event_id > $1)
                 ORDER BY o.event_id LIMIT 128 FOR UPDATE OF o"#
            }
            Self::Iam => {
                r#"
                SELECT o.event_id, o.aggregate_id, o.event_type, o.occurred_at,
                       o.payload_json, o.status,
                       CASE o.event_type
                         WHEN 'user_signed_up' THEN (
                           SELECT v.expires_at FROM user_email_verification v
                            WHERE v.user_id = o.aggregate_id AND v.consumed_at IS NULL
                              AND v.email COLLATE "C" = o.payload_json #>> '{data,email}'
                              AND v.token_digest = encode(sha256(convert_to(
                                  o.payload_json #>> '{data,verification_token}', 'UTF8')), 'hex'))
                         WHEN 'profile_email_verification_requested' THEN (
                           SELECT p.expires_at FROM profile_email_verifications p
                            WHERE p.user_id = o.aggregate_id AND p.confirmed_at IS NULL
                              AND p.email COLLATE "C" = o.payload_json ->> 'email'
                              AND p.token_digest = sha256(convert_to(split_part(
                                  o.payload_json ->> 'verification_url', '#', 2), 'UTF8')))
                         WHEN 'password_reset_requested' THEN (
                           SELECT t.expires_at FROM password_reset_tokens t
                            WHERE t.user_id = o.aggregate_id AND t.used_at IS NULL
                              AND t.token_hash = encode(sha256(convert_to(
                                  o.payload_json #>> '{data,reset_token}', 'UTF8')), 'hex'))
                       END AS active_until
                  FROM rustycog_outbox_events o
                 WHERE o.version = 1 AND o.event_type IN ('user_signed_up',
                       'password_reset_requested','profile_email_verification_requested')
                   AND ($1::uuid IS NULL OR o.event_id > $1)
                 ORDER BY o.event_id LIMIT 128 FOR UPDATE OF o"#
            }
        }
    }
}

struct Legacy {
    event_id: Uuid,
    aggregate_id: Uuid,
    kind: String,
    occurred_at: DateTime<Utc>,
    active_until: Option<DateTime<Utc>>,
    published: bool,
}

impl Legacy {
    fn read(row: &QueryResult) -> Result<Self, DbErr> {
        let status: String = row.try_get("", "status")?;
        if !matches!(status.as_str(), "pending" | "failed" | "published") {
            return Err(DbErr::Custom(
                "Drain in-flight delivery leases before migration".into(),
            ));
        }
        Ok(Self {
            event_id: row.try_get("", "event_id")?,
            aggregate_id: row.try_get("", "aggregate_id")?,
            kind: row.try_get("", "event_type")?,
            occurred_at: row.try_get("", "occurred_at")?,
            active_until: row.try_get("", "active_until")?,
            published: status == "published",
        })
    }

    fn convert(&self, payload: &mut Value, key: Option<&SealingKey>) -> Result<(), DeliveryError> {
        let data = if payload.get("data").is_some() {
            &mut payload["data"]
        } else {
            payload
        };
        let data = data.as_object_mut().ok_or(DeliveryError)?;
        if data.get("event_id") != Some(&json!(self.event_id))
            || data.get("aggregate_id") != Some(&json!(self.aggregate_id))
            || data.get("event_type") != Some(&json!(self.kind))
            || data.contains_key("delivery")
        {
            return Err(DeliveryError);
        }
        data.insert("version".into(), json!(2));
        let (field, purpose) = match self.kind.as_str() {
            "user_signed_up" => {
                // This was an optional path. The current renderer owns the path.
                data.remove("verification_url");
                ("verification_token", Purpose::SignUp)
            }
            "password_reset_requested" => ("reset_token", Purpose::PasswordReset),
            "profile_email_verification_requested" => {
                ("verification_url", Purpose::ProfileVerification)
            }
            "invitation_created" => ("invitation_token", Purpose::Invitation),
            "member_invited" => {
                // This informational event is never an alternate delivery channel.
                let Some(Value::String(proof)) = data.remove("invitation_token") else {
                    return Err(DeliveryError);
                };
                let proof = Zeroizing::new(proof);
                data.insert(
                    "token_digest".into(),
                    json!(format!("{:x}", Sha256::digest(proof.as_bytes()))),
                );
                return Ok(());
            }
            _ => return Err(DeliveryError),
        };
        let proof = match data.remove(field) {
            Some(Value::String(proof)) => Zeroizing::new(proof),
            Some(Value::Null) | None
                if purpose == Purpose::SignUp
                    && data.get("email_verified") == Some(&Value::Bool(true)) =>
            {
                return Ok(());
            }
            _ => return Err(DeliveryError),
        };
        let expires_at = match data.get("expires_at") {
            Some(value) => serde_json::from_value(value.clone()).map_err(|_| DeliveryError)?,
            None => self
                .active_until
                .unwrap_or(self.occurred_at + chrono::Duration::hours(24)),
        };
        let binding = Binding {
            purpose,
            event_id: self.event_id,
            aggregate_id: self.aggregate_id,
            invitation_id: data
                .get("invitation_id")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|_| DeliveryError)?,
            recipient: data
                .get("email")
                .and_then(Value::as_str)
                .ok_or(DeliveryError)?,
            expires_at,
        };
        let retired =
            self.published || self.active_until.is_none() || expires_at <= self.occurred_at;
        let delivery =
            key.ok_or(DeliveryError)?
                .seal_window(&binding, &proof, self.occurred_at, retired)?;
        data.insert("expires_at".into(), json!(expires_at));
        data.insert("delivery".into(), json!(delivery));
        Ok(())
    }
}

#[cfg(feature = "test-keys")]
static USE_FIXTURE_KEY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Run a migration test future with the deterministic test sealing key active
/// instead of mutating process-wide environment variables.
#[cfg(feature = "test-keys")]
pub async fn with_fixture_key<F: std::future::Future>(future: F) -> F::Output {
    use std::sync::atomic::Ordering;

    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            USE_FIXTURE_KEY.fetch_sub(1, Ordering::AcqRel);
        }
    }

    USE_FIXTURE_KEY.fetch_add(1, Ordering::AcqRel);
    let _reset = Reset;
    future.await
}

/// # Errors
/// Refuses a missing key for private rows, unrecognized records and active leases.
/// Run inside the same PostgreSQL transaction as the corresponding digest conversion.
pub async fn seal_outbox(db: &impl ConnectionTrait, producer: Producer) -> Result<(), DbErr> {
    db.execute_unprepared("LOCK TABLE rustycog_outbox_events IN SHARE ROW EXCLUSIVE MODE")
        .await?;
    let key = match std::env::var(producer.public_key_env()) {
        Ok(encoded) => Some(
            SealingKey::from_base64(&encoded)
                .map_err(|_| DbErr::Custom("Invalid delivery public key for migration".into()))?,
        ),
        Err(_) => {
            #[cfg(feature = "test-keys")]
            {
                if USE_FIXTURE_KEY.load(std::sync::atomic::Ordering::Acquire) > 0 {
                    Some(super::fixture_key().public_key())
                } else {
                    None
                }
            }
            #[cfg(not(feature = "test-keys"))]
            {
                None
            }
        }
    };
    let mut after: Option<Uuid> = None;
    loop {
        let rows = db
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                producer.page(),
                [after.into()],
            ))
            .await?;
        if rows.is_empty() {
            return Ok(());
        }
        for row in rows {
            let record = Legacy::read(&row)?;
            after = Some(record.event_id);
            let mut payload: Value = row.try_get("", "payload_json")?;
            record.convert(&mut payload, key.as_ref()).map_err(|_| {
                DbErr::Custom(format!(
                    "Cannot seal v1 delivery; verify {} and the historical event schema",
                    producer.public_key_env(),
                ))
            })?;
            let result = db
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "UPDATE rustycog_outbox_events SET version = 2, payload_json = $1
                  WHERE event_id = $2 AND version = 1",
                    [payload.into(), record.event_id.into()],
                ))
                .await?;
            if result.rows_affected() != 1 {
                return Err(DbErr::Custom("Concurrent delivery upgrade".into()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{fixture_key, open_fixture};

    fn legacy(kind: &str) -> Legacy {
        Legacy {
            event_id: Uuid::new_v4(),
            aggregate_id: Uuid::new_v4(),
            kind: kind.into(),
            occurred_at: Utc::now() - chrono::Duration::minutes(1),
            active_until: Some(Utc::now() + chrono::Duration::hours(12)),
            published: false,
        }
    }

    fn payload(row: &Legacy, field: &str) -> Value {
        let mut data = json!({
            "event_id": row.event_id,
            "aggregate_id": row.aggregate_id,
            "event_type": row.kind,
            "version": 1,
            "email": "recipient@example.test",
        });
        data[field] = json!("synthetic-production-format-proof");
        if row.kind == "user_signed_up" {
            data["email_verified"] = json!(false);
            data["user_id"] = json!(row.aggregate_id);
            data["username"] = json!("recipient");
            data["verification_url"] = json!("/verify-email");
        }
        if row.kind == "invitation_created" {
            data["invitation_id"] = json!(Uuid::new_v4());
            data["expires_at"] = json!(row.active_until);
        }
        if row.kind == "profile_email_verification_requested" {
            return data;
        }
        json!({ "event_type": row.kind, "data": data })
    }

    #[test]
    fn only_a_verified_signup_may_omit_its_proof() {
        let record = legacy("user_signed_up");
        for absent in [false, true] {
            let mut original = payload(&record, "verification_token");
            if absent {
                original["data"]
                    .as_object_mut()
                    .unwrap()
                    .remove("verification_token");
            } else {
                original["data"]["verification_token"] = Value::Null;
            }
            for invalid in [json!(false), Value::Null, json!("true")] {
                let mut value = original.clone();
                value["data"]["email_verified"] = invalid;
                assert!(record.convert(&mut value, None).is_err());
            }
            original["data"]["email_verified"] = json!(true);
            record.convert(&mut original, None).unwrap();
            let data = &original["data"];
            assert_eq!(data["email_verified"], true);
            assert_eq!(data["version"], 2);
            for key in [
                "delivery",
                "expires_at",
                "verification_url",
                "verification_token",
            ] {
                assert!(data.get(key).is_none());
            }
        }
    }

    #[test]
    fn converting_live_v1_records_preserves_the_original_capability_and_event_id() {
        let key = fixture_key().public_key();
        for (kind, field, purpose) in [
            ("user_signed_up", "verification_token", Purpose::SignUp),
            (
                "password_reset_requested",
                "reset_token",
                Purpose::PasswordReset,
            ),
            (
                "profile_email_verification_requested",
                "verification_url",
                Purpose::ProfileVerification,
            ),
            (
                "invitation_created",
                "invitation_token",
                Purpose::Invitation,
            ),
        ] {
            let record = legacy(kind);
            let mut value = payload(&record, field);
            assert!(record.convert(&mut value.clone(), None).is_err());
            record.convert(&mut value, Some(&key)).unwrap();
            let data = value.get("data").unwrap_or(&value);
            assert_eq!(data["event_id"], json!(record.event_id));
            assert_eq!(data["version"], 2);
            assert!(data.get(field).is_none());
            assert!(!value
                .to_string()
                .contains("synthetic-production-format-proof"));
            let opened = open_fixture(&value, purpose).unwrap();
            assert_eq!(opened.as_str(), "synthetic-production-format-proof");
        }
    }

    #[test]
    fn conversion_never_reopens_a_published_replaced_or_stale_delivery() {
        let key = fixture_key().public_key();
        for state in 0..3 {
            let mut record = legacy("user_signed_up");
            match state {
                0 => record.published = true,
                1 => record.active_until = None,
                _ => record.occurred_at -= chrono::Duration::hours(1),
            }
            let mut value = payload(&record, "verification_token");
            record.convert(&mut value, Some(&key)).unwrap();
            assert!(open_fixture(&value, Purpose::SignUp).is_err());
            assert!(!value
                .to_string()
                .contains("synthetic-production-format-proof"));
        }
    }
}
