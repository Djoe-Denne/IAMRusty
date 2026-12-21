use delivery_envelope::migration::{seal_outbox, Producer};
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        // Legacy tokens are already 64 hex characters. Only the column name
        // distinguishes pre-migration data, including after a metadata rollback.
        if manager
            .has_column("organization_invitations", "token")
            .await?
        {
            db.execute_unprepared(
                "ALTER TABLE organization_invitations RENAME COLUMN token TO token_digest;
                 UPDATE organization_invitations
                    SET token_digest = encode(sha256(convert_to(token_digest, 'UTF8')), 'hex');
                 ALTER TABLE organization_invitations ADD CONSTRAINT hive_invitation_digest
                    CHECK (token_digest ~ '^[0-9a-f]{64}$');",
            )
            .await?;
        }
        db.execute_unprepared(
            "DROP INDEX IF EXISTS idx_organization_invitations_org_aggregate_id_status;
             CREATE UNIQUE INDEX IF NOT EXISTS idx_organization_invitations_org_aggregate_id_pending
                 ON organization_invitations (organization_id, aggregate_id)
                 WHERE status = 'Pending';",
        )
        .await?;
        seal_outbox(db, Producer::Hive).await?;
        db.execute_unprepared(
            "DO $$ BEGIN
                IF NOT EXISTS (SELECT 1 FROM pg_constraint
                   WHERE conrelid='rustycog_outbox_events'::regclass
                     AND conname='hive_private_delivery_v2') THEN
                   ALTER TABLE rustycog_outbox_events ADD CONSTRAINT hive_private_delivery_v2
                   CHECK (event_type NOT IN ('invitation_created','member_invited')
                       OR (version >= 2 AND NOT (payload_json ? 'invitation_token')
                           AND NOT (COALESCE(payload_json->'data', '{}'::jsonb) ? 'invitation_token')));
                END IF;
             END $$;",
        ).await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        // One-way conversion: metadata rollback must never restore raw proofs.
        Ok(())
    }
}
