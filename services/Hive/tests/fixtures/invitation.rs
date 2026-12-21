//! Synthetic IAM decisions and the test receiver for the real Hive writer.

use delivery_envelope::{open_fixture, Purpose};
use hive_domain::port::invitation::{VerificationUnavailable, VerifiedAddress};
use rustycog::permission::PrincipalRef;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};
use tokio::sync::{Barrier, Notify};
use uuid::Uuid;

#[derive(Clone)]
enum Gate {
    Pause(Arc<Pause>),
    #[allow(dead_code)]
    Barrier(Arc<Barrier>),
}

type Grants = HashMap<Uuid, (String, Option<Gate>)>;
static GRANTS: LazyLock<Mutex<Grants>> = LazyLock::new(Mutex::default);

#[derive(Default)]
pub struct Pause {
    pub entered: Notify,
    pub resume: Notify,
}

pub struct Addresses;

/// Register a synthetic verified-address grant with an optional pause gate.
///
/// # Panics
///
/// Panics if the fixture grant registry lock is poisoned.
pub fn grant(subject: Uuid, email: &str, pause: Option<Arc<Pause>>) {
    GRANTS
        .lock()
        .unwrap()
        .insert(subject, (email.to_owned(), pause.map(Gate::Pause)));
}

/// Register a synthetic verified-address grant synchronized on a barrier.
///
/// # Panics
///
/// Panics if the fixture grant registry lock is poisoned.
#[allow(dead_code)]
pub fn grant_barrier(subject: Uuid, email: &str, barrier: Arc<Barrier>) {
    GRANTS
        .lock()
        .unwrap()
        .insert(subject, (email.to_owned(), Some(Gate::Barrier(barrier))));
}

pub fn submit(client: &reqwest::Client, base: &str, proof: &str) -> reqwest::RequestBuilder {
    client
        .post(format!("{base}/api/invitations/accept"))
        .json(&serde_json::json!({ "token": proof }))
}

#[async_trait::async_trait]
impl VerifiedAddress for Addresses {
    async fn owns(
        &self,
        principal: &PrincipalRef,
        address: &str,
    ) -> Result<bool, VerificationUnavailable> {
        let grant = GRANTS.lock().unwrap().get(&principal.subject).cloned();
        let Some((expected, gate)) = grant else {
            return Ok(false);
        };
        match gate {
            Some(Gate::Pause(pause)) => {
                pause.entered.notify_one();
                pause.resume.notified().await;
            }
            Some(Gate::Barrier(barrier)) => {
                barrier.wait().await;
            }
            None => {}
        }
        Ok(principal.issuer == super::PLATFORM_ISSUER && expected == address)
    }
}

/// Open and assert the sealed invitation delivery envelope persisted in outbox.
///
/// # Panics
///
/// Panics if the outbox row, digest, or sealed envelope assertions fail.
pub async fn delivered(fixture: &super::HiveTestFixture, body: &Value) -> String {
    assert!(body.get("token").is_none() && body.get("token_digest").is_none());
    let id = Uuid::parse_str(body["id"].as_str().unwrap()).unwrap();
    let rows = fixture
        .db()
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT i.token_digest, o.payload_json::text AS payload
           FROM organization_invitations i JOIN rustycog_outbox_events o
             ON o.aggregate_id = i.organization_id
            AND o.payload_json #>> '{data,invitation_id}' = i.id::text
          WHERE i.id = $1 AND o.event_type = 'invitation_created' AND o.version = 2",
            [id.into()],
        ))
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    let wire: String = rows[0].try_get("", "payload").unwrap();
    let digest: String = rows[0].try_get("", "token_digest").unwrap();
    let payload: Value = serde_json::from_str(&wire).unwrap();
    assert_eq!(payload["data"]["email"], body["email"]);
    let proof = open_fixture(&payload, Purpose::Invitation).unwrap();
    assert_eq!(proof.len(), 64);
    assert!(!wire.contains(proof.as_str()) && !wire.contains("invitation_token"));
    assert!(!body.to_string().contains(proof.as_str()));
    assert_eq!(digest, hive_domain::OrganizationInvitation::digest(&proof));
    proof.to_string()
}
