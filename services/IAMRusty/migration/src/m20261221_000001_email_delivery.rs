use delivery_envelope::migration::{seal_outbox, Producer};
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        if manager
            .has_column("user_email_verification", "verification_token")
            .await?
        {
            db.execute_unprepared(
                r#"ALTER TABLE user_email_verification RENAME COLUMN verification_token TO token_digest;
                   ALTER TABLE user_email_verification
                     ADD COLUMN address_id uuid,
                     ADD COLUMN user_id uuid,
                     ADD COLUMN consumed_at timestamptz;
                   UPDATE user_email_verification
                      SET token_digest = encode(sha256(convert_to(token_digest, 'UTF8')), 'hex');
                   UPDATE user_email_verification v
                      SET address_id = e.id, user_id = e.user_id
                     FROM user_emails e WHERE e.email = v.email COLLATE "C";
                   ALTER TABLE user_email_verification ADD CONSTRAINT iam_email_digest
                     CHECK (token_digest ~ '^[0-9a-f]{64}$');
                   CREATE OR REPLACE FUNCTION iam_retire_replaced_email_proof()
                     RETURNS trigger LANGUAGE plpgsql AS $$
                   BEGIN
                     UPDATE user_email_verification SET consumed_at = clock_timestamp()
                       WHERE address_id = OLD.id AND consumed_at IS NULL;
                     RETURN NULL;
                   END $$;
                   CREATE TRIGGER iam_retire_replaced_email_proof
                     AFTER UPDATE OF email, user_id ON user_emails FOR EACH ROW
                     WHEN (OLD.user_id IS DISTINCT FROM NEW.user_id
                        OR OLD.email COLLATE "C" IS DISTINCT FROM NEW.email COLLATE "C")
                     EXECUTE FUNCTION iam_retire_replaced_email_proof();"#,
            ).await?;
        }
        // Recovery and profile records already contain digests. Never hash them again.
        seal_outbox(db, Producer::Iam).await?;
        db.execute_unprepared(
            "DO $$ BEGIN
               IF NOT EXISTS (SELECT 1 FROM pg_constraint
                  WHERE conrelid='rustycog_outbox_events'::regclass
                    AND conname='iam_private_delivery_v2') THEN
                  ALTER TABLE rustycog_outbox_events ADD CONSTRAINT iam_private_delivery_v2
                  CHECK (event_type NOT IN ('user_signed_up','password_reset_requested',
                                            'profile_email_verification_requested')
                      OR (version >= 2
                          AND NOT (payload_json ?| ARRAY['reset_token','verification_token','verification_url'])
                          AND NOT (COALESCE(payload_json->'data','{}'::jsonb)
                                   ?| ARRAY['reset_token','verification_token','verification_url'])));
               END IF;
             END $$;",
        ).await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        // Keep the verifier and the address binding across metadata rollback.
        Ok(())
    }
}
