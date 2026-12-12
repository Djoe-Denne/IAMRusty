//! Assemble one registry for the immutable connection catalogue.

use super::{
    BeginAuthorizationCommand, BeginAuthorizationCommandHandler, BridgeErrorMapper,
    CompleteAuthenticationCommand, CompleteAuthenticationCommandHandler,
    RedeemAuthorizationCodeCommand, RedeemAuthorizationCodeCommandHandler,
};
use crate::Bridge;
use rustycog::{
    command::{CommandRegistry, CommandRegistryBuilder, RegistryConfig},
    config::CommandConfig,
};
use std::{collections::BTreeMap, sync::Arc};

/// Factory for the three state-changing operations.
pub struct CommandRegistryFactory;

impl CommandRegistryFactory {
    /// Each handler resolves its own connection from the same boot-time catalogue.
    #[must_use]
    pub fn create_work_connect_registry(
        connections: BTreeMap<String, Bridge>,
        config: &CommandConfig,
    ) -> CommandRegistry {
        let connections = Arc::new(connections);
        let mapper = Arc::new(BridgeErrorMapper);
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
                mapper,
            )
            .build()
    }
}
