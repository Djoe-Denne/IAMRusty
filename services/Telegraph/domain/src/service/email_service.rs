use crate::entity::communication::EmailCommunication;
use crate::error::DomainError;
use crate::port::communication::{EmailProvider, ResetEmailOutcome};
use std::sync::Arc;

pub struct EmailService {
    email_provider: Arc<dyn EmailProvider>,
}

impl EmailService {
    pub fn new(email_provider: Arc<dyn EmailProvider>) -> Self {
        Self { email_provider }
    }

    /// Send an email through the configured provider.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] when the email provider fails to send the message.
    pub async fn send_email(&self, email: &EmailCommunication) -> Result<String, DomainError> {
        self.email_provider.send_email(email).await
    }

    pub async fn submit_reset_email(&self, email: &EmailCommunication) -> ResetEmailOutcome {
        self.email_provider.submit_reset_email(email).await
    }
}
