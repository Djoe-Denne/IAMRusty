//! Assemble one registry for the connection catalogue and provisioning writer.

use super::{
    provisioning::ProvisioningHandler, ApplyProvisioningCommand, BeginAuthorizationCommand,
    BeginAuthorizationCommandHandler, ClaimSourceCommand, CompleteAuthenticationCommand,
    CompleteAuthenticationCommandHandler, DrainNextCommand, RedeemAuthorizationCodeCommand,
    RedeemAuthorizationCodeCommandHandler, StageSnapshotCommand, WorkConnectErrorMapper,
};
use crate::Bridge;
use rustycog::{
    command::{CommandRegistry, CommandRegistryBuilder, RegistryConfig},
    config::CommandConfig,
};
use std::{collections::BTreeMap, sync::Arc};
use work_connect_domain::port::repository::ProvisioningRepository;

/// Factory for the service's one-shot command handlers.
pub struct CommandRegistryFactory;

impl CommandRegistryFactory {
    /// Provisioning uses the writer directly, independently of the sign-in catalogue.
    #[must_use]
    pub fn create_work_connect_registry(
        connections: BTreeMap<String, Bridge>,
        writer: Arc<dyn ProvisioningRepository>,
        config: &CommandConfig,
    ) -> CommandRegistry {
        let connections = Arc::new(connections);
        let provisioning = Arc::new(ProvisioningHandler(writer));
        let mapper = Arc::new(WorkConnectErrorMapper);
        CommandRegistryBuilder::with_config(RegistryConfig::from_retry_config(&config.retry))
            .register::<BeginAuthorizationCommand, _>(
                BeginAuthorizationCommand::KEY.into(),
                Arc::new(BeginAuthorizationCommandHandler(connections.clone())),
                mapper.clone(),
            )
            .register::<CompleteAuthenticationCommand, _>(
                CompleteAuthenticationCommand::KEY.into(),
                Arc::new(CompleteAuthenticationCommandHandler(connections.clone())),
                mapper.clone(),
            )
            .register::<RedeemAuthorizationCodeCommand, _>(
                RedeemAuthorizationCodeCommand::KEY.into(),
                Arc::new(RedeemAuthorizationCodeCommandHandler(connections)),
                mapper.clone(),
            )
            .register::<ClaimSourceCommand, _>(
                ClaimSourceCommand::KEY.into(),
                provisioning.clone(),
                mapper.clone(),
            )
            .register::<StageSnapshotCommand, _>(
                StageSnapshotCommand::KEY.into(),
                provisioning.clone(),
                mapper.clone(),
            )
            .register::<ApplyProvisioningCommand, _>(
                ApplyProvisioningCommand::KEY.into(),
                provisioning.clone(),
                mapper.clone(),
            )
            .register::<DrainNextCommand, _>(DrainNextCommand::KEY.into(), provisioning, mapper)
            .build()
    }
}
