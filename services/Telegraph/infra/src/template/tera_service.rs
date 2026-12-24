//! Tera-based file template service implementation

use async_trait::async_trait;
use iam_events::{
    AUTHENTICATOR_CHANGED, PASSWORD_RESET_REQUESTED, PROFILE_EMAIL_VERIFICATION_REQUESTED,
};
use reqwest::Url;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tera::{Context, Tera};
use tokio::sync::RwLock;

use tracing::{debug, error, info, warn};

use crate::environment::template_env_service::TemplateEnvironmentService;
use telegraph_configuration::TemplateConfig;
use telegraph_domain::{CommunicationMode, DomainError, RenderedTemplate, TemplateService};

fn password_reset_destination(configured: Option<&str>) -> Result<String, DomainError> {
    let invalid =
        || DomainError::template_render_error("Invalid password reset destination".to_owned());
    let url = Url::parse(configured.unwrap_or("https://www.oodhive.org/reset-password"))
        .map_err(|_| invalid())?;
    if url.scheme() != "https"
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/reset-password"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    Ok(url.into())
}

fn validate_https_link(value: &str) -> Result<(), DomainError> {
    let invalid = || DomainError::template_render_error("Invalid template URL".to_owned());
    let authority = value
        .strip_prefix("https://")
        .and_then(|tail| tail.split(['/', '?', '#']).next())
        .ok_or_else(invalid)?;
    let url = Url::parse(value).map_err(|_| invalid())?;
    if authority.is_empty()
        || authority.contains('@')
        || value.contains('\\')
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
        || url.scheme() != "https"
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    Ok(())
}

fn validate_verification_url(value: &str) -> Result<(), DomainError> {
    if value.starts_with('/') && !value.starts_with("//") {
        let invalid = value.contains('\\')
            || value.contains('?')
            || value.contains('#')
            || value.chars().any(|c| c.is_whitespace() || c.is_control());
        return if invalid {
            Err(DomainError::template_render_error(
                "Invalid verification path".to_owned(),
            ))
        } else {
            Ok(())
        };
    }
    validate_https_link(value)
}

fn validate_template_links(variables: &HashMap<String, String>) -> Result<(), DomainError> {
    if let Some(url) = variables.get("invitation_url") {
        validate_https_link(url)?;
    }
    if let Some(url) = variables.get("verification_link") {
        validate_https_link(url)?;
    }
    if let Some(url) = variables.get("verification_url") {
        validate_verification_url(url)?;
    }
    Ok(())
}

/// File-based template service using Tera template engine
pub struct TeraTemplateService {
    /// Tera template engine instance
    tera: Arc<RwLock<Tera>>,
    /// Template configuration
    config: TemplateConfig,
    /// Template directory path
    template_dir: PathBuf,
    /// Environment variable service for template variables
    env_service: TemplateEnvironmentService,
}

impl TeraTemplateService {
    /// Create a new Tera template service.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the template directory cannot be created or Tera fails to initialize.
    pub fn new(config: TemplateConfig) -> Result<Self, DomainError> {
        let template_dir = PathBuf::from(&config.template_dir);

        // Create the template directory if it doesn't exist
        if !template_dir.exists() {
            std::fs::create_dir_all(&template_dir).map_err(|e| {
                DomainError::template_load_error(format!(
                    "Failed to create template directory '{}': {}",
                    config.template_dir, e
                ))
            })?;
            info!(
                directory = %config.template_dir,
                "Created template directory"
            );
        }

        // Initialize Tera with the template directory
        let tera = Self::initialize_tera(&template_dir)?;

        info!(
            directory = %config.template_dir,
            template_count = tera.get_template_names().count(),
            "Initialized Tera template service"
        );

        Ok(Self {
            tera: Arc::new(RwLock::new(tera)),
            config,
            template_dir,
            env_service: TemplateEnvironmentService::new(),
        })
    }

    /// Initialize Tera template engine
    fn initialize_tera(template_dir: &Path) -> Result<Tera, DomainError> {
        let pattern = template_dir.join("**/*").to_string_lossy().to_string();

        match Tera::new(&pattern) {
            Ok(tera) => {
                debug!(
                    pattern = %pattern,
                    template_count = tera.get_template_names().count(),
                    "Successfully initialized Tera template engine"
                );
                Ok(tera)
            }
            Err(e) => {
                error!(
                    pattern = %pattern,
                    error = %e,
                    "Failed to initialize Tera template engine"
                );
                Err(DomainError::template_load_error(format!(
                    "Failed to initialize Tera: {e}"
                )))
            }
        }
    }

    /// Reload templates from disk.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if Tera fails to re-initialize from the template directory.
    pub async fn reload_templates(&self) -> Result<(), DomainError> {
        let new_tera = Self::initialize_tera(&self.template_dir)?;
        let mut tera = self.tera.write().await;
        *tera = new_tera;
        drop(tera);

        info!("Reloaded templates from disk");
        Ok(())
    }

    /// Build template filename for a given template name and mode
    fn build_template_filename(
        template_name: &str,
        mode: &CommunicationMode,
        extension: &str,
    ) -> String {
        format!("{template_name}_{mode}.{extension}")
    }

    /// Get template paths for a given template name and mode
    fn get_template_paths(
        &self,
        template_name: &str,
        mode: &CommunicationMode,
    ) -> (String, Option<String>) {
        if mode == &CommunicationMode::Email {
            let html_template =
                Self::build_template_filename(template_name, mode, &self.config.extensions.html);
            let text_template =
                Self::build_template_filename(template_name, mode, &self.config.extensions.text);
            (text_template, Some(html_template))
        } else {
            let template =
                Self::build_template_filename(template_name, mode, &self.config.extensions.text);
            (template, None)
        }
    }

    /// Check if template files exist
    async fn template_files_exist(&self, template_name: &str, mode: &CommunicationMode) -> bool {
        let tera = self.tera.read().await;
        let (text_template, _html_template) = self.get_template_paths(template_name, mode);

        tera.get_template(&text_template).is_ok()
    }

    /// Render template with Tera
    async fn render_tera_template(
        &self,
        template_name: &str,
        variables: &HashMap<String, String>,
    ) -> Result<String, DomainError> {
        let tera = self.tera.read().await;

        let mut context = Context::new();
        for (key, value) in variables {
            context.insert(key, value);
        }

        tera.render(template_name, &context).map_err(|e| {
            DomainError::template_render_error(format!(
                "Failed to render template '{template_name}': {e}"
            ))
        })
    }

    async fn render_email_text(
        &self,
        template: &str,
        variables: &HashMap<String, String>,
        private_link: bool,
    ) -> Result<String, DomainError> {
        let body = self
            .render_tera_template(template, variables)
            .await
            .map_err(|error| {
                if private_link {
                    DomainError::template_render_error(format!(
                        "Failed to render private text template '{template}'"
                    ))
                } else {
                    error
                }
            })?;
        Ok(body)
    }

    async fn render_optional_html(
        &self,
        template: Option<&str>,
        variables: &HashMap<String, String>,
        private_link: bool,
    ) -> Option<String> {
        let template = template?;
        match self.render_tera_template(template, variables).await {
            Ok(html) => Some(html),
            Err(_) if private_link => {
                warn!(%template, "Failed to render private HTML template, using text only");
                None
            }
            Err(error) => {
                warn!(%template, %error, "Failed to render HTML template, using text only");
                None
            }
        }
    }
}

#[async_trait]
impl TemplateService for TeraTemplateService {
    async fn find_template(
        &self,
        event_type: &str,
        mode: &CommunicationMode,
    ) -> Result<String, DomainError> {
        // Build the expected template name using the event type and mode
        let template_name = format!("{event_type}_{mode}");

        // Check if template files exist for this template name
        if self.template_files_exist(&template_name, mode).await {
            debug!(
                event_type = %event_type,
                mode = %mode.to_string(),
                template_name = %template_name,
                "Found template for event type"
            );
            Ok(template_name)
        } else {
            // If the full template name doesn't exist, try just the event type
            if self.template_files_exist(event_type, mode).await {
                debug!(
                    event_type = %event_type,
                    mode = %mode.to_string(),
                    template_name = %event_type,
                    "Found template using event type directly"
                );
                Ok(event_type.to_string())
            } else {
                error!(
                    event_type = %event_type,
                    mode = %mode.to_string(),
                    template_dir = %self.config.template_dir,
                    "No template found for event type"
                );
                Err(DomainError::template_not_found(format!(
                    "No template found for event type '{event_type}' and mode '{mode}'"
                )))
            }
        }
    }

    async fn render_template(
        &self,
        template_name: &str,
        mode: &CommunicationMode,
        variables: &HashMap<String, String>,
    ) -> Result<RenderedTemplate, DomainError> {
        if !self.template_files_exist(template_name, mode).await {
            return Err(DomainError::template_not_found(format!(
                "Template '{template_name}' for mode '{mode}' not found"
            )));
        }

        // Merge event variables with environment template variables
        let mut merged_variables = self.env_service.get_template_variables();
        let reset_destination =
            if matches!(mode, CommunicationMode::Email) && variables.contains_key("reset_token") {
                Some(password_reset_destination(
                    merged_variables
                        .get("reset_password_url")
                        .map(String::as_str),
                )?)
            } else {
                None
            };
        // Event variables override environment variables
        for (key, value) in variables {
            merged_variables.insert(key.clone(), value.clone());
        }
        if let Some(destination) = reset_destination {
            // Only deployment configuration may choose where a recovery token is delivered.
            merged_variables.insert("reset_password_url".to_owned(), destination);
        }
        validate_template_links(&merged_variables)?;

        let private_link = matches!(
            template_name,
            PASSWORD_RESET_REQUESTED | PROFILE_EMAIL_VERIFICATION_REQUESTED | AUTHENTICATOR_CHANGED
        ) || telegraph_domain::is_private_delivery(template_name)
            || [
                "reset_token",
                "verification_token",
                "verification_url",
                "invitation_url",
            ]
            .iter()
            .any(|key| variables.contains_key(*key));
        if private_link && !matches!(mode, CommunicationMode::Email) {
            return Err(DomainError::InvalidMessage("Email-only delivery".into()));
        }

        let (text_template, html_template) = self.get_template_paths(template_name, mode);

        match mode {
            CommunicationMode::Email => {
                info!("rendering email template");
                let text_body = self
                    .render_email_text(&text_template, &merged_variables, private_link)
                    .await?;
                let html_body = self
                    .render_optional_html(html_template.as_deref(), &merged_variables, private_link)
                    .await;

                // For email, we need a subject. In a real implementation, this could be:
                // 1. Read from a metadata file
                // 2. Extracted from the first line of the template
                // 3. Configured separately
                // For now, we'll use a simple approach
                let subject = merged_variables
                    .get("subject")
                    .cloned()
                    .unwrap_or_else(|| format!("{template_name} Email"));

                Ok(RenderedTemplate::Email {
                    subject,
                    html_body,
                    text_body,
                })
            }
            CommunicationMode::Notification => {
                let body = self
                    .render_tera_template(&text_template, &merged_variables)
                    .await?;
                let title = merged_variables
                    .get("title")
                    .cloned()
                    .unwrap_or_else(|| format!("{template_name} Notification"));

                Ok(RenderedTemplate::Notification {
                    title,
                    body,
                    data: HashMap::new(),
                })
            }
        }
    }

    async fn template_exists(
        &self,
        name: &str,
        mode: &CommunicationMode,
    ) -> Result<bool, DomainError> {
        Ok(self.template_files_exist(name, mode).await)
    }
}

#[cfg(test)]
mod tests {
    use super::{password_reset_destination, validate_https_link, validate_verification_url};

    #[test]
    fn reset_email_uses_only_a_bare_https_recovery_page() {
        assert_eq!(
            password_reset_destination(None).unwrap(),
            "https://www.oodhive.org/reset-password"
        );
        let local = "https://127.0.0.1:18443/reset-password";
        assert_eq!(password_reset_destination(Some(local)).unwrap(), local);
        for invalid in [
            "http://example.test/reset-password",
            "https://example.test/",
            "https://example.test/reset-password?mode=extra",
            "https://example.test/reset-password#extra",
            "https://user@example.test/reset-password",
            "https://user:example@example.test/reset-password",
            "/reset-password",
        ] {
            assert!(password_reset_destination(Some(invalid)).is_err());
        }
    }

    #[test]
    fn template_links_require_https_or_safe_relative_verification_path() {
        assert!(validate_https_link("https://www.oodhive.org/invitations#token=abc").is_ok());
        assert!(validate_verification_url("/verify-email").is_ok());
        assert!(validate_verification_url("https://www.oodhive.org/verify-profile#t=1").is_ok());
        for bad in [
            "javascript:alert(1)",
            "http://www.oodhive.org/invitations#token=abc",
            "https://user@www.oodhive.org/invitations",
            "https://www.oodhive.org/invitations\r\nBcc:evil@example.test",
            "https://www.oodhive.org\\evil",
        ] {
            assert!(validate_https_link(bad).is_err(), "rejected {bad}");
            assert!(validate_verification_url(bad).is_err(), "rejected {bad}");
        }
        for bad_rel in [
            "//evil.test/verify",
            "/verify?next=http://evil",
            "/verify#frag",
        ] {
            assert!(validate_verification_url(bad_rel).is_err());
        }
    }
}
