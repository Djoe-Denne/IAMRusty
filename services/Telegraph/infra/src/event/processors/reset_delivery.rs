//! Reset-specific SMTP orchestration.

use std::{sync::Arc, time::Duration};

use iam_events::reset_delivery::{
    ResetDeliveryClaim, ResetDeliveryCompletion, ResetDeliveryGrant, ResetDeliveryResult,
    RESET_DELIVERY_CLAIM_PATH, RESET_DELIVERY_COMPLETE_PATH, RESET_DELIVERY_TOKEN_HEADER,
};
use reqwest::{header::HeaderValue, Client, StatusCode, Url};
use telegraph_domain::{
    entity::communication::EmailCommunication,
    port::communication::{ResetDeliveryGate, ResetEmailOutcome},
    DomainError, EmailService,
};
use tokio::time::{timeout_at, Instant};
use uuid::Uuid;

const SUBMISSION_BUDGET: Duration = Duration::from_secs(30);
const AUTHORITY_BUDGET: Duration = Duration::from_secs(2);

/// Sends only after IAM grants a durable claim for the exact attempt.
pub struct ResetEmailDelivery {
    gate: Option<Arc<dyn ResetDeliveryGate>>,
}

impl ResetEmailDelivery {
    #[must_use]
    pub const fn new(gate: Option<Arc<dyn ResetDeliveryGate>>) -> Self {
        Self { gate }
    }

    /// Submit a reset email only after a durable claim.
    ///
    /// # Errors
    /// Returns a sanitized error when the authority is unavailable or a known
    /// temporary rejection can still be retried.
    pub async fn deliver(
        &self,
        event_id: Uuid,
        email: &EmailCommunication,
        email_service: &EmailService,
    ) -> Result<(), DomainError> {
        let gate = self.gate.as_ref().ok_or_else(authority_unavailable)?;
        let deadline = Instant::now() + SUBMISSION_BUDGET;
        let attempt_id = Uuid::new_v4();
        if !gate.claim(event_id, attempt_id).await? {
            return Ok(());
        }

        let outcome = if Instant::now() >= deadline {
            ResetEmailOutcome::RetryableRejection
        } else {
            timeout_at(deadline, email_service.submit_reset_email(email))
                .await
                .unwrap_or(ResetEmailOutcome::Unknown)
        };
        if matches!(outcome, ResetEmailOutcome::Unknown) {
            tracing::warn!(%event_id, "Reset email submission outcome is unknown; suppressing replay");
        }
        if gate.complete(event_id, attempt_id, outcome).await? {
            return Err(DomainError::infrastructure_error(
                "reset email temporarily rejected",
            ));
        }
        Ok(())
    }
}

/// Standalone client for IAM's authenticated reset-delivery endpoints.
pub struct HttpResetDeliveryGate {
    client: Client,
    claim_url: Url,
    complete_url: Url,
    token: Option<HeaderValue>,
}

impl HttpResetDeliveryGate {
    /// Build a client bound to the configured IAM origin and API prefix.
    ///
    /// When `token` is `None`, the caller must supply mTLS client identity and CA PEM.
    ///
    /// # Errors
    /// Returns an error for an invalid origin, capability, CA, identity or HTTP client.
    pub fn new(
        base_url: &str,
        token: Option<&str>,
        ca_pem: Option<&[u8]>,
        identity_pem: Option<&[u8]>,
    ) -> Result<Self, DomainError> {
        let mut base = Url::parse(base_url).map_err(|_| authority_unavailable())?;
        if base.scheme() != "https"
            || base.host().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(authority_unavailable());
        }
        let token = if let Some(raw) = token {
            if raw.len() < 32 || !raw.bytes().all(|byte| byte.is_ascii_graphic()) {
                return Err(authority_unavailable());
            }
            let mut hv = HeaderValue::from_str(raw).map_err(|_| authority_unavailable())?;
            hv.set_sensitive(true);
            Some(hv)
        } else {
            if ca_pem.is_none() || identity_pem.is_none() {
                return Err(authority_unavailable());
            }
            None
        };

        let prefix = base.path().trim_end_matches('/').to_owned();
        base.set_path(&format!("{prefix}{RESET_DELIVERY_CLAIM_PATH}"));
        let claim_url = base.clone();
        base.set_path(&format!("{prefix}{RESET_DELIVERY_COMPLETE_PATH}"));
        let mut client = Client::builder()
            .use_rustls_tls()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(AUTHORITY_BUDGET);
        if let Some(pem) = ca_pem {
            let ca = reqwest::Certificate::from_pem(pem).map_err(|_| authority_unavailable())?;
            client = client.add_root_certificate(ca);
        }
        if let Some(pem) = identity_pem {
            let identity = reqwest::Identity::from_pem(pem).map_err(|_| authority_unavailable())?;
            client = client.identity(identity);
        }
        Ok(Self {
            client: client.build().map_err(|_| authority_unavailable())?,
            claim_url,
            complete_url: base,
            token,
        })
    }

    async fn invoke<T: serde::Serialize + Sync, R: serde::de::DeserializeOwned>(
        &self,
        url: &Url,
        body: &T,
    ) -> Result<R, DomainError> {
        let mut req = self.client.post(url.clone());
        if let Some(token) = &self.token {
            req = req.header(RESET_DELIVERY_TOKEN_HEADER, token.clone());
        }
        let response = req
            .json(body)
            .send()
            .await
            .map_err(|_| authority_unavailable())?;
        if response.status() != StatusCode::OK {
            return Err(authority_unavailable());
        }
        response.json().await.map_err(|_| authority_unavailable())
    }
}

#[async_trait::async_trait]
impl ResetDeliveryGate for HttpResetDeliveryGate {
    async fn claim(&self, event_id: Uuid, attempt_id: Uuid) -> Result<bool, DomainError> {
        let result: ResetDeliveryGrant = self
            .invoke(
                &self.claim_url,
                &ResetDeliveryClaim {
                    event_id,
                    attempt_id,
                },
            )
            .await?;
        Ok(result.granted)
    }

    async fn complete(
        &self,
        event_id: Uuid,
        attempt_id: Uuid,
        outcome: ResetEmailOutcome,
    ) -> Result<bool, DomainError> {
        let result: ResetDeliveryResult = self
            .invoke(
                &self.complete_url,
                &ResetDeliveryCompletion {
                    event_id,
                    attempt_id,
                    outcome,
                },
            )
            .await?;
        Ok(result.retry)
    }
}

fn authority_unavailable() -> DomainError {
    DomainError::infrastructure_error("reset email delivery authority unavailable")
}

#[cfg(test)]
mod tests {
    use super::HttpResetDeliveryGate;

    const FIXTURE_CAPABILITY: &str = "isolated-reset-delivery-capability-for-tests";

    #[test]
    fn authority_client_rejects_insecure_configuration_before_connecting() {
        for url in [
            "http://127.0.0.1/iam",
            "https://user@iam.example.test/iam",
            "https://iam.example.test/iam?parameter=value",
            "not-a-url",
        ] {
            assert!(HttpResetDeliveryGate::new(url, Some(FIXTURE_CAPABILITY), None, None).is_err());
        }
        assert!(HttpResetDeliveryGate::new(
            "https://iam.example.test/iam",
            Some("too-short"),
            None,
            None
        )
        .is_err());
        assert!(
            HttpResetDeliveryGate::new("https://iam.example.test/iam", None, None, None).is_err()
        );
        assert!(HttpResetDeliveryGate::new(
            "https://iam.example.test/iam",
            Some(FIXTURE_CAPABILITY),
            None,
            Some(b"invalid fixture PEM"),
        )
        .is_err());
    }
}
