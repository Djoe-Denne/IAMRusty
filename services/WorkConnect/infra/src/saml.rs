//! Typed SP-initiated Redirect/POST flow. No unsolicited assertions.

use crate::{repository::Store, CpuBudget};
use async_trait::async_trait;
use saml_rs::{
    AcsEndpoint, BrowserInput, CertificatePem, EntityId, FormField, IdpDescriptor,
    InMemoryReplayCache, MessageId, MetadataTrustPolicy, NameIdFormat, PendingAuthnRequest,
    RelayStateParam, ReplayCache, ReplayKey, ReplayPolicy, Saml, SamlError, SamlValidationContext,
    Sp, SpConfig, SpValidationPolicy, SsoRequestBinding, SsoResponse, SsoResponseBinding, StartSso,
};
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use work_connect_domain::{
    digest,
    port::{Authenticator, Evidence, Redirect},
    Failure,
};

/// SAML peer pinned at boot. Request state is shared via PostgreSQL.
pub struct ServiceProvider {
    bindings: Arc<Bindings>,
    store: Store,
    cpu: CpuBudget,
}

struct Bindings {
    sp: Saml<Sp>,
    idp: IdpDescriptor,
    peer: EntityId,
    acs: AcsEndpoint,
}

impl ServiceProvider {
    /// # Errors
    /// Rejects inconsistent bindings or untrusted metadata before admission.
    pub fn new(
        issuer: &str,
        entity: &str,
        metadata: &str,
        certificate: String,
        store: Store,
        cpu: CpuBudget,
    ) -> Result<Self, Failure> {
        let bindings =
            Bindings::new(issuer, entity, metadata, certificate).map_err(|_| Failure::Denied)?;
        Ok(Self {
            bindings: Arc::new(bindings),
            store,
            cpu,
        })
    }
}

impl Bindings {
    fn new(issuer: &str, entity: &str, xml: &str, certificate: String) -> Result<Self, SamlError> {
        let acs = AcsEndpoint::post(format!("{issuer}/acs"))?;
        let config = SpConfig::builder(EntityId::try_new(issuer)?)
            .acs_endpoint(acs.clone())
            .name_id_format(NameIdFormat::Persistent)
            .validation(SpValidationPolicy::recommended())
            .build()?;
        let peer = EntityId::try_new(entity)?;
        let idp = IdpDescriptor::from_metadata_xml_for(
            peer.clone(),
            xml,
            MetadataTrustPolicy::RequireSignature {
                trusted_certificates: &[CertificatePem::new(certificate)],
            },
        )?;
        Ok(Self {
            sp: Saml::sp(config)?,
            idp,
            peer,
            acs,
        })
    }

    fn verify(
        &self,
        id: String,
        response: String,
        relay_state: String,
    ) -> Result<(String, Reservations), Failure> {
        let pending = PendingAuthnRequest::try_new(
            MessageId::try_new(id).map_err(|_| Failure::Denied)?,
            RelayStateParam::try_from_option(Some(relay_state.as_str()))
                .map_err(|_| Failure::Denied)?,
            self.acs.clone(),
            SsoResponseBinding::Post,
            self.peer.clone(),
        )
        .map_err(|_| Failure::Denied)?
        .with_request_binding(SsoRequestBinding::Redirect);
        let mut replay = Reservations {
            peer: self.peer.as_str().to_owned(),
            cache: InMemoryReplayCache::new(),
            keys: Vec::new(),
        };
        let context =
            SamlValidationContext::new(SystemTime::now(), ReplayPolicy::RequireCache(&mut replay))
                .with_replay_retention(Duration::from_secs(600));
        let fields = vec![
            FormField::new("SAMLResponse", response),
            FormField::new("RelayState", relay_state),
        ];
        let session = self
            .sp
            .finish_sso(
                &self.idp,
                &pending,
                BrowserInput::<SsoResponse>::post(fields),
                context,
            )
            .map_err(|_| Failure::Denied)?;
        let signatures = session.verified_xml_signatures();
        if signatures.is_empty()
            || signatures.iter().any(|s| {
                !matches!(
                    s.algorithm_uri(),
                    "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"
                        | "http://www.w3.org/2001/04/xmldsig-more#rsa-sha384"
                        | "http://www.w3.org/2001/04/xmldsig-more#rsa-sha512"
                )
            })
            || session.name_id().format() != Some(&NameIdFormat::Persistent)
        {
            return Err(Failure::Denied);
        }
        Ok((session.name_id().value().to_owned(), replay))
    }
}

// Synchronous library callback: reject duplicates within the response here,
// then require the shared writer to accept the entire set before returning.
struct Reservations {
    peer: String,
    cache: InMemoryReplayCache,
    keys: Vec<(String, i64)>,
}

impl ReplayCache for Reservations {
    fn check_and_store(&mut self, key: ReplayKey, expires: SystemTime) -> Result<(), SamlError> {
        let id = digest(&format!("saml:{}:{}", digest(&self.peer), key.cache_key()));
        self.cache.check_and_store(key, expires)?;
        let seconds = expires
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.keys.push((
            id,
            i64::try_from(seconds).unwrap_or(i64::MAX).saturating_add(1),
        ));
        Ok(())
    }
}

#[async_trait]
impl Authenticator for ServiceProvider {
    async fn start(&self, selector: &str) -> Result<Option<Redirect>, Failure> {
        let relay =
            RelayStateParam::try_from_option(Some(selector)).map_err(|_| Failure::Denied)?;
        let started = self
            .bindings
            .sp
            .start_sso(
                &self.bindings.idp,
                StartSso::redirect()
                    .relay_state(relay)
                    .response_binding(SsoResponseBinding::Post),
            )
            .map_err(|_| Failure::Unavailable)?;
        let location = started
            .outbound
            .redirect_url()
            .map_err(|_| Failure::Unavailable)?;
        if !location.starts_with("https://") {
            return Err(Failure::Denied);
        }
        Ok(Some(Redirect {
            location: location.to_owned(),
            pending: started.pending.id().as_str().to_owned(),
        }))
    }

    async fn authenticate(
        &self,
        pending: Option<String>,
        evidence: Evidence,
    ) -> Result<String, Failure> {
        let (
            Some(id),
            Evidence::Assertion {
                response,
                relay_state,
            },
        ) = (pending, evidence)
        else {
            return Err(Failure::Denied);
        };
        let bindings = self.bindings.clone();
        let (subject, reservations) = self
            .cpu
            .run(move || bindings.verify(id, response, relay_state))
            .await?;
        self.store.reserve(reservations.keys).await?;
        Ok(subject)
    }
}
