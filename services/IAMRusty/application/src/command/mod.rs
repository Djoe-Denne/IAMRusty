pub mod directory_enrollment;
pub mod factory;
pub mod password_reset;
pub mod provider;
pub mod registration;
pub mod resend_verification_email;
pub mod token;
pub mod user;
pub mod verify_email;
pub mod work_connection;

// Re-export everything from rustycog-command
pub use rustycog::command::*;

// Re-export our factory for building the command registry
pub use factory::{CommandRegistryFactory, IamRegistryUseCases};

// Convenience alias for the new service
pub type ExtensibleCommandService = GenericCommandService;
