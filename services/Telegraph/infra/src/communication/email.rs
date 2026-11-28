//! Email communication adapter

use async_trait::async_trait;
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::transport::smtp::{AsyncSmtpTransportBuilder, PoolConfig};
use lettre::{
    message::header::ContentType, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};
use telegraph_domain::{
    entity::communication::EmailCommunication,
    port::communication::{EmailProvider, ResetEmailOutcome},
    DomainError,
};
use tracing::{debug, error, info};

/// Email adapter configuration
#[derive(Debug, Clone)]
pub struct EmailConfig {
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_username: String,
    pub smtp_password: String,
    pub from_email: String,
    pub from_name: String,
    pub use_tls: bool,
}

impl Default for EmailConfig {
    fn default() -> Self {
        Self {
            smtp_host: "localhost".to_string(),
            smtp_port: 587,
            smtp_username: String::new(),
            smtp_password: String::new(),
            from_email: "noreply@example.com".to_string(),
            from_name: "Telegraph".to_string(),
            use_tls: true,
        }
    }
}

/// Email adapter using SMTP
pub struct EmailAdapter {
    mailer: AsyncSmtpTransport<Tokio1Executor>,
    reset_mailer: AsyncSmtpTransport<Tokio1Executor>,
    config: EmailConfig,
}

impl EmailAdapter {
    /// Create a new email adapter with configuration.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the SMTP relay or TLS parameters cannot be created.
    pub fn new(config: EmailConfig) -> Result<Self, DomainError> {
        let builder = Self::mailer_builder(&config)?;
        let mailer = builder.clone().build();
        // A timed-out SMTP exchange may leave unread protocol replies.
        // Never return a reset connection to a pool for another submission.
        let reset_mailer = builder.pool_config(PoolConfig::new().max_size(0)).build();
        Ok(Self {
            mailer,
            reset_mailer,
            config,
        })
    }

    /// Create a new email adapter with default configuration (for testing)
    #[must_use]
    pub fn new_default() -> Self {
        let config = EmailConfig::default();
        Self {
            mailer: AsyncSmtpTransport::<Tokio1Executor>::unencrypted_localhost(),
            reset_mailer: AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous("localhost")
                .pool_config(PoolConfig::new().max_size(0))
                .build(),
            config,
        }
    }

    /// Create SMTP mailer from configuration
    fn mailer_builder(config: &EmailConfig) -> Result<AsyncSmtpTransportBuilder, DomainError> {
        let mut mailer_builder = AsyncSmtpTransport::<Tokio1Executor>::relay(&config.smtp_host)
            .map_err(|e| {
                DomainError::InfrastructureError(format!("Failed to create SMTP relay: {e}"))
            })?;

        // Set port
        mailer_builder = mailer_builder.port(config.smtp_port);

        // Set authentication if credentials are provided
        if !config.smtp_username.is_empty() {
            let creds =
                Credentials::new(config.smtp_username.clone(), config.smtp_password.clone());
            mailer_builder = mailer_builder.credentials(creds);
        }

        // Set TLS configuration
        if config.use_tls {
            let tls_params = TlsParameters::new(config.smtp_host.clone()).map_err(|e| {
                DomainError::InfrastructureError(format!("Failed to create TLS parameters: {e}"))
            })?;
            mailer_builder = mailer_builder.tls(Tls::Required(tls_params));
        } else {
            mailer_builder = mailer_builder.tls(Tls::None);
        }

        Ok(mailer_builder)
    }

    fn build_message(&self, email: &EmailCommunication) -> Result<Message, DomainError> {
        let recipient_email = email
            .recipient
            .email
            .as_ref()
            .ok_or_else(|| DomainError::invalid_email("recipient email missing"))?;
        // Build the email message
        let from_address = format!("{} <{}>", self.config.from_name, self.config.from_email);
        let message_builder = Message::builder()
            .from(from_address.parse().map_err(|e| {
                DomainError::InfrastructureError(format!("Invalid from address: {e}"))
            })?)
            .to(recipient_email
                .parse()
                .map_err(|e| DomainError::invalid_email(format!("Invalid to address: {e}")))?)
            .subject(email.subject.clone());

        // Set message body
        if let Some(html) = email.html_body.clone() {
            // Send both text and HTML
            let body = lettre::message::MultiPart::alternative()
                .singlepart(
                    lettre::message::SinglePart::builder()
                        .header(ContentType::TEXT_PLAIN)
                        .body(email.text_body.clone()),
                )
                .singlepart(
                    lettre::message::SinglePart::builder()
                        .header(ContentType::TEXT_HTML)
                        .body(html),
                );

            message_builder.multipart(body)
        } else {
            // Send only text
            message_builder.body(email.text_body.clone())
        }
        .map_err(|e| {
            DomainError::InfrastructureError(format!("Failed to build email message: {e}"))
        })
    }
}

#[async_trait]
impl EmailProvider for EmailAdapter {
    async fn send_email(&self, email: &EmailCommunication) -> Result<String, DomainError> {
        let recipient_email = email.recipient.email.as_deref().unwrap_or_default();
        let message = self.build_message(email)?;
        info!(
            to = recipient_email,
            subject = email.subject,
            has_html = email.html_body.is_some(),
            "Sending email via SMTP"
        );

        // Send the email
        match self.mailer.send(message).await {
            Ok(response) => {
                let delivery_id = response.first_line().unwrap_or("unknown").to_string();
                info!(
                    delivery_id = %delivery_id,
                    to = recipient_email,
                    "Email sent successfully via SMTP"
                );
                Ok(delivery_id)
            }
            Err(e) => {
                error!(
                    error = %e,
                    to = recipient_email,
                    subject = email.subject,
                    "Failed to send email via SMTP"
                );
                Err(DomainError::InfrastructureError(format!(
                    "Failed to send email: {e}"
                )))
            }
        }
    }

    async fn submit_reset_email(&self, email: &EmailCommunication) -> ResetEmailOutcome {
        let Ok(message) = self.build_message(email) else {
            return ResetEmailOutcome::PermanentRejection;
        };
        match self.reset_mailer.send(message).await {
            Ok(_) => ResetEmailOutcome::Accepted,
            Err(error) if error.is_transient() => ResetEmailOutcome::RetryableRejection,
            Err(error) if error.is_permanent() => ResetEmailOutcome::PermanentRejection,
            Err(_) => ResetEmailOutcome::Unknown,
        }
    }

    fn validate_email(&self, email: &str) -> Result<(), DomainError> {
        if email.contains('@') && email.len() > 3 {
            Ok(())
        } else {
            Err(DomainError::invalid_email(email.to_string()))
        }
    }

    async fn health_check(&self) -> Result<(), DomainError> {
        debug!("Performing email service health check");

        // Test SMTP connection by checking if we can connect
        match self.mailer.test_connection().await {
            Ok(is_connected) => {
                if is_connected {
                    debug!("✅ Email service health check passed - SMTP connection successful");
                    Ok(())
                } else {
                    error!("❌ Email service health check failed - SMTP connection failed");
                    Err(DomainError::InfrastructureError(
                        "SMTP connection test failed".to_string(),
                    ))
                }
            }
            Err(e) => {
                error!(
                    error = %e,
                    "❌ Email service health check failed - SMTP connection error"
                );
                Err(DomainError::InfrastructureError(format!(
                    "SMTP health check error: {e}"
                )))
            }
        }
    }
}
