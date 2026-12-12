//! Registry construction is independent of HTTP and concrete providers.

use super::{
    AuthorizeAuthenticationCommand, AuthorizeAuthenticationCommandHandler,
    CompleteAuthorizationCommand, CompleteAuthorizationCommandHandler, ProviderErrorMapper,
};
use idp_connect_contract::FederatedOAuthClient;
use rustycog::{
    command::{CommandRegistry, CommandRegistryBuilder, RegistryConfig},
    config::CommandConfig,
};
use std::{collections::BTreeMap, sync::Arc};

/// Build one immutable registry shared by all authenticated routes.
pub struct CommandRegistryFactory;

impl CommandRegistryFactory {
    /// Register the two v2 operations against the same boot catalogue.
    #[must_use]
    pub fn create_oauth_registry(
        clients: BTreeMap<String, Arc<dyn FederatedOAuthClient>>,
        config: &CommandConfig,
    ) -> CommandRegistry {
        let clients = Arc::new(clients);
        let mapper = Arc::new(ProviderErrorMapper);
        CommandRegistryBuilder::with_config(RegistryConfig::from_retry_config(&config.retry))
            .register::<AuthorizeAuthenticationCommand, _>(
                AuthorizeAuthenticationCommand::KEY.into(),
                Arc::new(AuthorizeAuthenticationCommandHandler(clients.clone())),
                mapper.clone(),
            )
            .register::<CompleteAuthorizationCommand, _>(
                CompleteAuthorizationCommand::KEY.into(),
                Arc::new(CompleteAuthorizationCommandHandler(clients)),
                mapper,
            )
            .build()
    }
}
