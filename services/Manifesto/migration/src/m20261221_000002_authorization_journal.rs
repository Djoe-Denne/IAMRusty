//! Ordered evidence lives on the Manifesto writer and survives project deletion.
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
                "INSERT INTO authorization_stream (writer) VALUES ('manifesto');"
            ))
            .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Authorization history and projection floors require an explicit retention decision"
                .into(),
        ))
    }
}
