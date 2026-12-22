//! Ordered evidence lives on the Hive writer and survives organization deletion.
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(concat!(
                include_str!("../../../../crates/authorization-journal/schema.sql"),
                "INSERT INTO authorization_stream (writer) VALUES ('hive');"
            ))
            .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Authorization history and projection floors require explicit retention".into(),
        ))
    }
}
