//! Decrypt only for the email renderer. No fallback to a raw token or a URL supplied
//! as a template variable by the publisher.

use super::JsonEventExtractor;
use delivery_envelope::{Binding, Envelope, Purpose};
use iam_events::{
    ACCOUNT_LIFECYCLE_CHALLENGE_REQUESTED, PASSWORD_RESET_REQUESTED,
    PROFILE_EMAIL_VERIFICATION_REQUESTED,
};
use reqwest::Url;
use rustycog::events::DomainEvent;
use serde_json::Value;
use std::collections::HashMap;
use telegraph_domain::DomainError;
use uuid::Uuid;

fn invalid() -> DomainError {
    DomainError::InvalidMessage("Invalid or expired private delivery".into())
}

fn unavailable() -> DomainError {
    DomainError::InfrastructureError("Private delivery is unavailable".into())
}

pub(super) fn landing_page(input: &str) -> Result<Url, DomainError> {
    let authority = input
        .strip_prefix("https://")
        .and_then(|tail| tail.split('/').next())
        .ok_or_else(invalid)?;
    let url = Url::parse(input).map_err(|_| invalid())?;
    if authority.is_empty()
        || authority.contains('@')
        || input.contains('\\')
        || input.chars().any(|c| c.is_whitespace() || c.is_control())
        || url.scheme() != "https"
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    Ok(url)
}

fn id(value: &Value) -> Result<Uuid, DomainError> {
    Uuid::parse_str(value.as_str().ok_or_else(invalid)?).map_err(|_| invalid())
}

fn context<'a>(
    event: &dyn DomainEvent,
    data: &'a Value,
    recipient: &'a str,
) -> Result<Binding<'a>, DomainError> {
    let (purpose, aggregate_id, invitation_id) = match event.event_type() {
        "invitation_created" => (
            Purpose::Invitation,
            id(&data["organization_id"])?,
            Some(id(&data["invitation_id"])?),
        ),
        "user_signed_up" => (Purpose::SignUp, id(&data["user_id"])?, None),
        PASSWORD_RESET_REQUESTED => (Purpose::PasswordReset, id(&data["user_id"])?, None),
        PROFILE_EMAIL_VERIFICATION_REQUESTED => {
            (Purpose::ProfileVerification, id(&data["user_id"])?, None)
        }
        ACCOUNT_LIFECYCLE_CHALLENGE_REQUESTED => (
            Purpose::AccountLifecycleChallenge,
            id(&data["user_id"])?,
            None,
        ),
        _ => return Err(invalid()),
    };
    if event.aggregate_id() != aggregate_id || event.event_id() != id(&data["event_id"])? {
        return Err(invalid());
    }
    Ok(Binding {
        purpose,
        event_id: event.event_id(),
        aggregate_id,
        invitation_id,
        recipient,
        expires_at: serde_json::from_value(data["expires_at"].clone()).map_err(|_| invalid())?,
    })
}

impl JsonEventExtractor {
    pub(super) fn private_variables(
        &self,
        event: &dyn DomainEvent,
        json: &Value,
    ) -> Result<HashMap<String, String>, DomainError> {
        let data = json.get("data").unwrap_or(json);
        if event.version() != 2
            || data["version"] != 2
            || data["event_type"].as_str() != Some(event.event_type())
            || id(&data["aggregate_id"])? != event.aggregate_id()
            || id(&data["event_id"])? != event.event_id()
            || [
                "reset_token",
                "verification_token",
                "verification_url",
                "invitation_token",
                "code",
            ]
            .iter()
            .any(|field| data.get(*field).is_some())
        {
            return Err(invalid());
        }
        let email = data["email"].as_str().ok_or_else(invalid)?;
        let mut variables = HashMap::from([("email".to_owned(), email.to_owned())]);
        if event.event_type() == "user_signed_up" {
            if id(&data["user_id"])? != event.aggregate_id() {
                return Err(invalid());
            }
            let verified = data["email_verified"].as_bool().ok_or_else(invalid)?;
            variables.insert("user_id".into(), event.aggregate_id().to_string());
            variables.insert("email_verified".into(), verified.to_string());
            variables.insert(
                "username".into(),
                data["username"].as_str().ok_or_else(invalid)?.into(),
            );
            if verified {
                if data.get("delivery").is_some() || data.get("expires_at").is_some() {
                    return Err(invalid());
                }
                return Ok(variables);
            }
        }
        let binding = context(event, data, email)?;
        let envelope: Envelope =
            serde_json::from_value(data["delivery"].clone()).map_err(|_| invalid())?;
        if self.keys.is_empty() {
            return Err(unavailable());
        }
        let proof = self
            .keys
            .iter()
            .find_map(|key| key.open(&binding, &envelope).ok())
            .ok_or_else(invalid)?;
        variables.insert("expires_at".into(), binding.expires_at.to_rfc3339());
        match binding.purpose {
            Purpose::Invitation => {
                if proof.len() != 64 || !proof.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return Err(invalid());
                }
                let mut url = self.invitation_page.clone().ok_or_else(unavailable)?;
                url.set_fragment(Some(&format!("token={}", proof.as_str())));
                variables.insert("invitation_url".into(), url.into());
            }
            Purpose::PasswordReset => {
                variables.insert("reset_token".into(), proof.to_string());
            }
            Purpose::SignUp => {
                variables.insert("verification_token".into(), proof.to_string());
                variables.insert("verification_url".into(), "/verify-email".into());
            }
            Purpose::ProfileVerification => {
                let (base, fragment) = proof.split_once('#').ok_or_else(invalid)?;
                landing_page(base)?;
                if fragment.is_empty() || fragment.contains('#') {
                    return Err(invalid());
                }
                variables.insert("verification_url".into(), proof.to_string());
            }
            Purpose::AccountLifecycleChallenge => {
                if proof.len() != 6 || !proof.bytes().all(|c| c.is_ascii_digit()) {
                    return Err(invalid());
                }
                variables.insert("code".into(), proof.to_string());
            }
        }
        Ok(variables)
    }
}
