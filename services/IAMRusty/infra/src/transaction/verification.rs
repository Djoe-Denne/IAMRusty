//! Email/password registration and resend share one digest and outbox writer.
use delivery_envelope::SealingKey;
use iam_domain::{
    entity::{
        email_verification::EmailVerification,
        events::{IamDomainEvent, UserEmailVerifiedEvent, UserSignedUpEvent},
    },
    error::DomainError,
    service::EmailConfirmation,
};
use rustycog::outbox::OutboxRecorder;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseTransaction, QueryResult, Statement, Value,
};
use uuid::Uuid;

pub(super) fn failure() -> DomainError {
    DomainError::RepositoryError("Email verification transaction unavailable".into())
}

fn sql<const N: usize>(text: &str, values: [Value; N]) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, text, values)
}

pub async fn registration(
    txn: &DatabaseTransaction,
    user_id: Uuid,
    key: Option<&SealingKey>,
) -> Result<(), DomainError> {
    let rows = txn
        .query_all_raw(sql(
            "SELECT e.id, e.user_id, e.email, e.is_verified, u.username
           FROM user_emails e JOIN users u ON e.user_id = u.id
          WHERE u.id = $1 AND e.is_primary LIMIT 2 FOR UPDATE OF e",
            [user_id.into()],
        ))
        .await
        .map_err(|_| failure())?;
    let [address] = rows.as_slice() else {
        return Err(failure());
    };
    issue(txn, address, key).await
}

pub(super) async fn resend(
    txn: &DatabaseTransaction,
    email: &str,
    key: Option<&SealingKey>,
) -> Result<(), DomainError> {
    let address = txn
        .query_one_raw(sql(
            r#"SELECT e.id, e.user_id, e.email, e.is_verified, u.username
             FROM user_emails e JOIN users u ON e.user_id = u.id
            WHERE e.email COLLATE "C" = $1 AND NOT e.is_verified
              AND u.username IS NOT NULL FOR UPDATE OF e"#,
            [email.into()],
        ))
        .await
        .map_err(|_| failure())?;
    if let Some(address) = address {
        issue(txn, &address, key).await?;
    }
    Ok(())
}

async fn issue(
    txn: &DatabaseTransaction,
    address: &QueryResult,
    key: Option<&SealingKey>,
) -> Result<(), DomainError> {
    let user_id: Uuid = address.try_get("", "user_id").map_err(|_| failure())?;
    let email: String = address.try_get("", "email").map_err(|_| failure())?;
    let username: String = address.try_get("", "username").map_err(|_| failure())?;
    let event = if address
        .try_get::<bool>("", "is_verified")
        .map_err(|_| failure())?
    {
        UserSignedUpEvent::verified(user_id, email, username)
    } else {
        let key = key.ok_or_else(failure)?;
        let address_id: Uuid = address.try_get("", "id").map_err(|_| failure())?;
        let (row, proof) = EmailVerification::issue(email.clone())?;
        let event =
            UserSignedUpEvent::verification(user_id, email, username, &proof, row.expires_at, key)
                .map_err(|_| failure())?;
        drop(proof);
        save_digest(txn, row, address_id, user_id).await?;
        event
    };
    OutboxRecorder
        .record(txn, &IamDomainEvent::UserSignedUp(event))
        .await
        .map_err(|_| failure())?;
    Ok(())
}

pub async fn save_digest(
    txn: &DatabaseTransaction,
    row: EmailVerification,
    address_id: Uuid,
    user_id: Uuid,
) -> Result<(), DomainError> {
    let changed = txn
        .execute_raw(sql(
            "INSERT INTO user_email_verification
            (id, email, token_digest, created_at, expires_at, address_id, user_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (email) DO UPDATE SET
            id = EXCLUDED.id, token_digest = EXCLUDED.token_digest,
            created_at = EXCLUDED.created_at, expires_at = EXCLUDED.expires_at,
            address_id = EXCLUDED.address_id, user_id = EXCLUDED.user_id,
            consumed_at = NULL",
            [
                row.id.into(),
                row.email.into(),
                row.token_digest.into(),
                row.created_at.into(),
                row.expires_at.into(),
                address_id.into(),
                user_id.into(),
            ],
        ))
        .await
        .map_err(|_| failure())?;
    if changed.rows_affected() != 1 {
        return Err(failure());
    }
    Ok(())
}

pub(super) async fn confirm(
    txn: &DatabaseTransaction,
    email: &str,
    digest: &str,
) -> Result<EmailConfirmation, DomainError> {
    let Some(address) = txn
        .query_one_raw(sql(
            r#"SELECT id, user_id, is_verified FROM user_emails
            WHERE email COLLATE "C" = $1 FOR UPDATE"#,
            [email.into()],
        ))
        .await
        .map_err(|_| failure())?
    else {
        return Ok(EmailConfirmation::EmailNotFound);
    };
    let address_id: Uuid = address.try_get("", "id").map_err(|_| failure())?;
    let user_id: Uuid = address.try_get("", "user_id").map_err(|_| failure())?;
    let Some(proof) = txn
        .query_one_raw(sql(
            r#"SELECT id, expires_at <= clock_timestamp() AS expired
             FROM user_email_verification
            WHERE email COLLATE "C" = $1 AND token_digest = $2 AND address_id = $3
              AND user_id = $4 AND consumed_at IS NULL FOR UPDATE"#,
            [
                email.into(),
                digest.into(),
                address_id.into(),
                user_id.into(),
            ],
        ))
        .await
        .map_err(|_| failure())?
    else {
        return Ok(EmailConfirmation::Invalid);
    };
    if proof
        .try_get::<bool>("", "expired")
        .map_err(|_| failure())?
    {
        return Ok(EmailConfirmation::Expired);
    }
    if address
        .try_get::<bool>("", "is_verified")
        .map_err(|_| failure())?
    {
        return Ok(EmailConfirmation::AlreadyVerified);
    }
    let proof_id: Uuid = proof.try_get("", "id").map_err(|_| failure())?;
    let consumed = txn
        .execute_raw(sql(
            "UPDATE user_email_verification SET consumed_at = clock_timestamp()
          WHERE id = $1 AND consumed_at IS NULL AND expires_at > clock_timestamp()",
            [proof_id.into()],
        ))
        .await
        .map_err(|_| failure())?;
    if consumed.rows_affected() != 1 {
        return Ok(EmailConfirmation::Expired);
    }
    let verified = txn
        .execute_raw(sql(
            "UPDATE user_emails SET is_verified = true, updated_at = clock_timestamp()
          WHERE id = $1 AND user_id = $2 AND NOT is_verified",
            [address_id.into(), user_id.into()],
        ))
        .await
        .map_err(|_| failure())?;
    if verified.rows_affected() != 1 {
        return Err(failure());
    }
    let event =
        IamDomainEvent::UserEmailVerified(UserEmailVerifiedEvent::new(user_id, email.into()));
    OutboxRecorder
        .record(txn, &event)
        .await
        .map_err(|_| failure())?;
    Ok(EmailConfirmation::Confirmed)
}
