use super::{
    password_reset::{
        PasswordResetErrorMapper, RequestPasswordResetCommand, RequestPasswordResetCommandHandler,
        ResetPasswordAuthenticatedCommand, ResetPasswordAuthenticatedCommandHandler,
        ResetPasswordUnauthenticatedCommand, ResetPasswordUnauthenticatedCommandHandler,
        ValidateResetTokenCommand, ValidateResetTokenCommandHandler,
    },
    provider::{
        GetProviderTokenCommand, GetProviderTokenCommandHandler, ProviderErrorMapper,
        RevokeProviderTokenCommand, RevokeProviderTokenCommandHandler,
    },
    registration::{CheckUsernameCommand, CheckUsernameCommandHandler, RegistrationErrorMapper},
    resend_verification_email::{
        ResendVerificationEmailCommand, ResendVerificationEmailCommandHandler,
    },
    token::{GetJwksCommand, GetJwksCommandHandler, TokenErrorMapper},
    user::{
        GetUserCommand, GetUserCommandHandler, PatchProfileCommand, PatchProfileCommandHandler,
        UserErrorMapper,
    },
    verify_email::{
        AuthErrorMapper as VerifyEmailAuthErrorMapper, VerifyEmailCommand,
        VerifyEmailCommandHandler,
    },
    work_connection::{
        ApplyWorkConnection, DiscoverEntryConnections, GetWorkConnection, ListWorkConnections,
        ManageEntryReference, ReadWorkConnectionReceipt, WorkConnectionErrorMapper,
        WorkConnectionHandler,
    },
};
use crate::usecase::{
    login::LoginUseCase, oauth::OAuthUseCase, password_reset::PasswordResetUseCase,
    provider::ProviderUseCase, registration::RegistrationUseCase, token::TokenUseCase,
    user::UserUseCase, work_connection::WorkConnectionUseCase,
};
use iam_configuration::CommandConfig;
use rustycog::command::{CommandRegistry, CommandRegistryBuilder};
use std::sync::Arc;

/// Factory for creating a command registry with all standard commands registered
pub struct CommandRegistryFactory;

pub struct IamRegistryUseCases {
    pub directory:
        Option<Arc<dyn iam_domain::port::directory_enrollment::DirectoryEnrollmentFence>>,
    pub oauth: Arc<dyn OAuthUseCase>,
    pub provider: Arc<dyn ProviderUseCase>,
    pub token: Arc<dyn TokenUseCase>,
    pub user: Arc<dyn UserUseCase>,
    pub login_auth: Arc<dyn LoginUseCase>,
    pub registration: Arc<dyn RegistrationUseCase>,
    pub password_reset: Arc<dyn PasswordResetUseCase>,
    pub work_connections: Arc<dyn WorkConnectionUseCase>,
}

impl CommandRegistryFactory {
    /// Create a command registry with all standard IAM commands registered
    #[must_use]
    pub fn create_iam_registry(
        usecases: IamRegistryUseCases,
        command_config: &CommandConfig,
    ) -> CommandRegistry {
        // Create registry config from the loaded configuration
        let registry_config =
            rustycog::command::registry::RegistryConfig::from_retry_config(&command_config.retry);

        let builder = CommandRegistryBuilder::with_config(registry_config);
        let builder = Self::register_provider_commands(builder, usecases.provider);
        let builder = Self::register_token_commands(builder, usecases.token);
        let builder = Self::register_user_commands(builder, usecases.user);
        let builder = Self::register_auth_commands(builder, usecases.login_auth);
        let builder = Self::register_registration_commands(builder, usecases.registration);
        let builder = Self::register_password_reset_commands(builder, usecases.password_reset);
        let builder = Self::register_work_connections(builder, usecases.work_connections);
        match usecases.directory {
            Some(writer) => super::directory_enrollment::register(builder, writer).build(),
            None => builder.build(),
        }
    }

    pub(super) fn register_work_connections(
        builder: CommandRegistryBuilder,
        use_case: Arc<dyn WorkConnectionUseCase>,
    ) -> CommandRegistryBuilder {
        let handler = Arc::new(WorkConnectionHandler(use_case));
        let mapper = Arc::new(WorkConnectionErrorMapper);
        builder
            .register::<DiscoverEntryConnections, _>(
                DiscoverEntryConnections::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<ManageEntryReference, _>(
                ManageEntryReference::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<ApplyWorkConnection, _>(
                ApplyWorkConnection::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<ReadWorkConnectionReceipt, _>(
                ReadWorkConnectionReceipt::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<ListWorkConnections, _>(
                ListWorkConnections::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<GetWorkConnection, _>(GetWorkConnection::KEY.to_owned(), handler, mapper)
    }

    fn register_provider_commands(
        builder: CommandRegistryBuilder,
        provider: Arc<dyn ProviderUseCase>,
    ) -> CommandRegistryBuilder {
        let get_provider_token_handler =
            Arc::new(GetProviderTokenCommandHandler::new(provider.clone()));
        let revoke_provider_token_handler =
            Arc::new(RevokeProviderTokenCommandHandler::new(provider));
        let provider_error_mapper = Arc::new(ProviderErrorMapper);
        builder
            .register::<GetProviderTokenCommand, _>(
                "get_provider_token".to_string(),
                get_provider_token_handler,
                provider_error_mapper.clone(),
            )
            .register::<RevokeProviderTokenCommand, _>(
                "revoke_provider_token".to_string(),
                revoke_provider_token_handler,
                provider_error_mapper,
            )
    }

    fn register_token_commands(
        builder: CommandRegistryBuilder,
        token: Arc<dyn TokenUseCase>,
    ) -> CommandRegistryBuilder {
        builder.register::<GetJwksCommand, _>(
            "get_jwks".to_string(),
            Arc::new(GetJwksCommandHandler::new(token)),
            Arc::new(TokenErrorMapper),
        )
    }

    fn register_user_commands(
        builder: CommandRegistryBuilder,
        user: Arc<dyn UserUseCase>,
    ) -> CommandRegistryBuilder {
        let get_user_handler = Arc::new(GetUserCommandHandler::new(user.clone()));
        let mapper = Arc::new(UserErrorMapper);
        builder
            .register::<GetUserCommand, _>("get_user".to_string(), get_user_handler, mapper.clone())
            .register::<PatchProfileCommand, _>(
                "patch_profile".to_string(),
                Arc::new(PatchProfileCommandHandler(user)),
                mapper,
            )
    }

    fn register_auth_commands(
        builder: CommandRegistryBuilder,
        login_auth: Arc<dyn LoginUseCase>,
    ) -> CommandRegistryBuilder {
        let verify_email_handler = Arc::new(VerifyEmailCommandHandler::new(login_auth.clone()));
        let verify_email_auth_error_mapper = Arc::new(VerifyEmailAuthErrorMapper);
        let resend_verification_email_handler =
            Arc::new(ResendVerificationEmailCommandHandler::new(login_auth));
        builder
            .register::<VerifyEmailCommand, _>(
                "verify_email".to_string(),
                verify_email_handler,
                verify_email_auth_error_mapper.clone(),
            )
            .register::<ResendVerificationEmailCommand, _>(
                "resend_verification_email".to_string(),
                resend_verification_email_handler,
                verify_email_auth_error_mapper,
            )
    }

    fn register_registration_commands(
        builder: CommandRegistryBuilder,
        registration: Arc<dyn RegistrationUseCase>,
    ) -> CommandRegistryBuilder {
        let check_username_handler = Arc::new(CheckUsernameCommandHandler::new(registration));
        builder.register::<CheckUsernameCommand, _>(
            "check_username".to_string(),
            check_username_handler,
            Arc::new(RegistrationErrorMapper),
        )
    }

    fn register_password_reset_commands(
        builder: CommandRegistryBuilder,
        password_reset: Arc<dyn PasswordResetUseCase>,
    ) -> CommandRegistryBuilder {
        let request_password_reset_handler = Arc::new(RequestPasswordResetCommandHandler::new(
            password_reset.clone(),
        ));
        let validate_reset_token_handler = Arc::new(ValidateResetTokenCommandHandler::new(
            password_reset.clone(),
        ));
        let reset_password_unauthenticated_handler = Arc::new(
            ResetPasswordUnauthenticatedCommandHandler::new(password_reset.clone()),
        );
        let reset_password_authenticated_handler = Arc::new(
            ResetPasswordAuthenticatedCommandHandler::new(password_reset),
        );
        let password_reset_error_mapper = Arc::new(PasswordResetErrorMapper);
        builder
            .register::<RequestPasswordResetCommand, _>(
                "request_password_reset".to_string(),
                request_password_reset_handler,
                password_reset_error_mapper.clone(),
            )
            .register::<ValidateResetTokenCommand, _>(
                "validate_reset_token".to_string(),
                validate_reset_token_handler,
                password_reset_error_mapper.clone(),
            )
            .register::<ResetPasswordUnauthenticatedCommand, _>(
                "reset_password_unauthenticated".to_string(),
                reset_password_unauthenticated_handler,
                password_reset_error_mapper.clone(),
            )
            .register::<ResetPasswordAuthenticatedCommand, _>(
                "reset_password_authenticated".to_string(),
                reset_password_authenticated_handler,
                password_reset_error_mapper,
            )
    }

    /// Create an empty registry builder for custom command registration
    #[must_use]
    pub fn create_empty_builder() -> CommandRegistryBuilder {
        CommandRegistryBuilder::new()
    }

    /// Create a registry builder with only user commands
    pub fn create_builder_with_user(user_usecase: &Arc<dyn UserUseCase>) -> CommandRegistryBuilder {
        Self::register_user_commands(CommandRegistryBuilder::new(), user_usecase.clone())
    }

    /// Create a registry builder with only provider token commands
    pub fn create_builder_with_provider(
        provider_usecase: Arc<dyn ProviderUseCase>,
    ) -> CommandRegistryBuilder {
        let get_provider_token_handler = Arc::new(GetProviderTokenCommandHandler::new(
            provider_usecase.clone(),
        ));
        let revoke_provider_token_handler =
            Arc::new(RevokeProviderTokenCommandHandler::new(provider_usecase));
        let provider_error_mapper = Arc::new(ProviderErrorMapper);

        CommandRegistryBuilder::new()
            .register::<GetProviderTokenCommand, _>(
                "get_provider_token".to_string(),
                get_provider_token_handler,
                provider_error_mapper.clone(),
            )
            .register::<RevokeProviderTokenCommand, _>(
                "revoke_provider_token".to_string(),
                revoke_provider_token_handler,
                provider_error_mapper,
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_empty_builder() {
        let builder = CommandRegistryFactory::create_empty_builder();
        let registry = builder.build();
        let command_types = registry.list_command_types();

        assert_eq!(command_types, [] as [String; 0]);
    }
}
