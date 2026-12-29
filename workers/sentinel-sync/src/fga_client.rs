//! Minimal `OpenFGA` HTTP client used by sentinel-sync to write and delete
//! relation tuples. Keeps only the surface the sync worker needs.

use std::collections::HashSet;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};
use uuid::Uuid;

use crate::config::OpenFgaConfig;

/// One relation tuple, expressed in the `OpenFGA` wire format
/// `{object_type}:{object_id}#{relation}@{user_type}:{user_id}`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, Hash)]
pub struct Tuple {
    pub object_type: String,
    pub object_id: String,
    pub relation: String,
    pub user_type: String,
    pub user_id: String,
}

impl Tuple {
    /// Use the SDK's single canonical identity codec for writes and deletes.
    ///
    /// # Errors
    ///
    /// Returns an error if the SDK subject does not encode a `user:` identity.
    pub fn for_subject(
        object_type: impl Into<String>,
        object_id: Uuid,
        relation: impl Into<String>,
        subject: &rustycog::permission::Subject,
    ) -> Result<Self> {
        let wire = subject.to_string();
        let user_id = wire
            .strip_prefix("user:")
            .ok_or_else(|| anyhow!("SDK Subject does not have user type"))?;
        Ok(Self {
            object_type: object_type.into(),
            object_id: object_id.to_string(),
            relation: relation.into(),
            user_type: "user".into(),
            user_id: user_id.into(),
        })
    }

    /// Tuple with a `user:{uuid}` subject.
    pub fn user(
        object_type: impl Into<String>,
        object_id: Uuid,
        relation: impl Into<String>,
        user_id: Uuid,
    ) -> Self {
        Self {
            object_type: object_type.into(),
            object_id: object_id.to_string(),
            relation: relation.into(),
            user_type: "user".to_string(),
            user_id: user_id.to_string(),
        }
    }

    /// Public-read subject `user:*` (`OpenFGA` wildcard).
    pub fn wildcard_user(
        object_type: impl Into<String>,
        object_id: Uuid,
        relation: impl Into<String>,
    ) -> Self {
        Self {
            object_type: object_type.into(),
            object_id: object_id.to_string(),
            relation: relation.into(),
            user_type: "user".to_string(),
            user_id: "*".to_string(),
        }
    }

    /// Userset subject, e.g. `project:123#viewer@organization:456#viewer`.
    pub fn userset(
        object_type: impl Into<String>,
        object_id: Uuid,
        relation: impl Into<String>,
        user_type: impl Into<String>,
        user_id: Uuid,
        user_relation: impl AsRef<str>,
    ) -> Self {
        Self {
            object_type: object_type.into(),
            object_id: object_id.to_string(),
            relation: relation.into(),
            user_type: user_type.into(),
            user_id: format!("{}#{}", user_id, user_relation.as_ref()),
        }
    }

    /// Tuple pointing at another object (parent relation), e.g.
    /// `project:123#organization@organization:456`.
    pub fn object(
        object_type: impl Into<String>,
        object_id: Uuid,
        relation: impl Into<String>,
        parent_type: impl Into<String>,
        parent_id: Uuid,
    ) -> Self {
        Self {
            object_type: object_type.into(),
            object_id: object_id.to_string(),
            relation: relation.into(),
            user_type: parent_type.into(),
            user_id: parent_id.to_string(),
        }
    }
}

#[derive(Serialize)]
struct TupleKey<'a> {
    user: String,
    relation: &'a str,
    object: String,
}

impl<'a> From<&'a Tuple> for TupleKey<'a> {
    fn from(t: &'a Tuple) -> Self {
        TupleKey {
            user: format!("{}:{}", t.user_type, t.user_id),
            relation: &t.relation,
            object: format!("{}:{}", t.object_type, t.object_id),
        }
    }
}

#[derive(Serialize)]
struct WriteRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    writes: Option<TupleKeyList<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deletes: Option<TupleKeyList<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    authorization_model_id: Option<&'a str>,
}

#[derive(Serialize)]
struct TupleKeyList<'a> {
    tuple_keys: Vec<TupleKey<'a>>,
}

/// Thin HTTP client around `OpenFGA`'s `/stores/{id}/write` endpoint.
#[derive(Clone)]
pub struct OpenFgaWriteClient {
    config: OpenFgaConfig,
    http: reqwest::Client,
}

// Keep status/body attached to the actual Write response. Classifying the
// rendered anyhow string alone also accepted auth/availability failures which
// merely happened to mention a legacy marker.
#[derive(Debug, thiserror::Error)]
#[error("OpenFGA write returned {status}: {body}")]
struct OpenFgaWriteFailure {
    status: reqwest::StatusCode,
    body: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenFgaErrorBody {
    code: String,
    message: String,
}

impl OpenFgaWriteClient {
    /// Build an HTTP client for the configured `OpenFGA` store.
    ///
    /// # Errors
    ///
    /// Returns an error if the HTTP client cannot be built.
    pub fn new(config: OpenFgaConfig) -> Result<Self> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()
            .context("failed to build OpenFGA HTTP client")?;
        Ok(Self { config, http })
    }

    fn write_url(&self) -> String {
        format!(
            "{}/stores/{}/write",
            self.config.api_url().trim_end_matches('/'),
            self.config.store_id
        )
    }

    /// Write and/or delete a batch of tuples atomically.
    ///
    /// `OpenFGA`'s write endpoint is atomic per call, so the caller can fuse
    /// "remove old, add new" transitions into one request.
    ///
    /// # Errors
    ///
    /// Returns an error if the HTTP request fails or `OpenFGA` returns a
    /// non-success status.
    pub async fn write(&self, writes: &[Tuple], deletes: &[Tuple]) -> Result<()> {
        if writes.is_empty() && deletes.is_empty() {
            return Ok(());
        }

        let writes_payload = if writes.is_empty() {
            None
        } else {
            Some(TupleKeyList {
                tuple_keys: writes.iter().map(TupleKey::from).collect(),
            })
        };
        let deletes_payload = if deletes.is_empty() {
            None
        } else {
            Some(TupleKeyList {
                tuple_keys: deletes.iter().map(TupleKey::from).collect(),
            })
        };

        let body = WriteRequest {
            writes: writes_payload,
            deletes: deletes_payload,
            authorization_model_id: self.config.authorization_model_id.as_deref(),
        };

        let mut req = self.http.post(self.write_url()).json(&body);
        if let Some(token) = &self.config.api_token {
            req = req.bearer_auth(token);
        }

        let response = req.send().await.context("OpenFGA write request failed")?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            warn!(status = %status, "OpenFGA write returned non-success status");
            return Err(OpenFgaWriteFailure { status, body: text }.into());
        }

        debug!(
            writes = writes.len(),
            deletes = deletes.len(),
            "OpenFGA write succeeded"
        );
        Ok(())
    }

    /// Apply desired `viewer@user:*` presence for each project id.
    ///
    /// `true` writes the public wildcard; `false` deletes it. Both sides are
    /// idempotent (`already exists` / missing tuple are treated as success).
    ///
    /// # Errors
    ///
    /// Returns an error if `OpenFGA` rejects a write or delete for a reason
    /// other than an idempotent no-op.
    #[allow(dead_code)]
    pub async fn reconcile_wildcards(&self, desired: Vec<(Uuid, bool)>) -> Result<()> {
        let (writes, deletes) = wildcard_reconcile_ops(&desired);
        for tuple in writes {
            self.write_idempotent(&[tuple], &[]).await?;
        }
        for tuple in deletes {
            self.write_idempotent(&[], &[tuple]).await?;
        }
        Ok(())
    }

    /// Apply writes then deletes as a single grouped `OpenFGA` write when
    /// possible. Conflicting already-exists / missing-tuple responses fall
    /// back to per-tuple retries so `AuthZ` is idempotent.
    ///
    /// # Errors
    ///
    /// Returns an error if `OpenFGA` rejects a tuple for a non-idempotent reason.
    pub async fn write_idempotent(&self, writes: &[Tuple], deletes: &[Tuple]) -> Result<()> {
        const MAX_TUPLES_PER_WRITE: usize = 50;
        let (writes, deletes) = normalize_tuple_delta(writes, deletes);
        if writes.is_empty() && deletes.is_empty() {
            return Ok(());
        }
        if writes.len().saturating_add(deletes.len()) <= MAX_TUPLES_PER_WRITE {
            return self.write_chunk_idempotent(&writes, &deletes).await;
        }
        for chunk in deletes.chunks(MAX_TUPLES_PER_WRITE) {
            self.write_chunk_idempotent(&[], chunk).await?;
        }
        for chunk in writes.chunks(MAX_TUPLES_PER_WRITE) {
            self.write_chunk_idempotent(chunk, &[]).await?;
        }
        Ok(())
    }

    async fn write_chunk_idempotent(&self, writes: &[Tuple], deletes: &[Tuple]) -> Result<()> {
        match self.write(writes, deletes).await {
            Ok(()) => Ok(()),
            Err(error) if is_idempotent_tuple_error(&error, writes, deletes) => {
                self.write_per_tuple_idempotent(writes, deletes).await
            }
            Err(error) => Err(error),
        }
    }

    async fn write_per_tuple_idempotent(&self, writes: &[Tuple], deletes: &[Tuple]) -> Result<()> {
        for tuple in deletes {
            self.write_one_idempotent(&[], std::slice::from_ref(tuple))
                .await?;
        }
        for tuple in writes {
            self.write_one_idempotent(std::slice::from_ref(tuple), &[])
                .await?;
        }
        Ok(())
    }

    async fn write_one_idempotent(&self, writes: &[Tuple], deletes: &[Tuple]) -> Result<()> {
        match self.write(writes, deletes).await {
            Ok(()) => Ok(()),
            Err(error) if is_idempotent_tuple_error(&error, writes, deletes) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn read_url(&self) -> String {
        format!(
            "{}/stores/{}/read",
            self.config.api_url().trim_end_matches('/'),
            self.config.store_id
        )
    }

    async fn verify(&self, tuple: &Tuple, present: bool) -> Result<()> {
        let body = serde_json::json!({
            "tuple_key": TupleKey::from(tuple),
            "consistency": "HIGHER_CONSISTENCY",
            "page_size": 2
        });
        let mut request = self.http.post(self.read_url()).json(&body);
        if let Some(token) = &self.config.api_token {
            request = request.bearer_auth(token);
        }
        let mut response = request.send().await?;
        anyhow::ensure!(response.status().is_success(), "projection read failed");
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            anyhow::ensure!(
                bytes.len() + chunk.len() <= 16_384,
                "oversize tuple evidence"
            );
            bytes.extend_from_slice(&chunk);
        }
        let evidence = serde_json::from_slice(&bytes)?;
        anyhow::ensure!(
            confirms(tuple, present, &evidence),
            "unconfirmed projection"
        );
        Ok(())
    }

    /// List every tuple whose object type is `project` or `component`.
    ///
    /// # Errors
    ///
    /// Returns if `OpenFGA` rejects a read or the payload cannot be parsed.
    pub async fn read_manifesto_tuples(&self) -> Result<Vec<Tuple>> {
        Ok(self
            .read_all_tuples()
            .await?
            .into_iter()
            .filter(|tuple| tuple.object_type == "project" || tuple.object_type == "component")
            .collect())
    }

    async fn read_all_tuples(&self) -> Result<Vec<Tuple>> {
        let mut tuples = Vec::new();
        let mut continuation_token = String::new();
        loop {
            let mut body = serde_json::json!({ "page_size": 100 });
            if !continuation_token.is_empty() {
                body["continuation_token"] = serde_json::Value::String(continuation_token.clone());
            }
            let mut req = self.http.post(self.read_url()).json(&body);
            if let Some(token) = &self.config.api_token {
                req = req.bearer_auth(token);
            }
            let response = req.send().await.context("OpenFGA read request failed")?;
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(anyhow!("OpenFGA read returned {status}: {text}"));
            }
            let parsed: serde_json::Value =
                serde_json::from_str(&text).context("OpenFGA read JSON")?;
            if let Some(items) = parsed.get("tuples").and_then(serde_json::Value::as_array) {
                for item in items {
                    if let Some(tuple) = parse_read_tuple(item) {
                        tuples.push(tuple);
                    }
                }
            }
            continuation_token = parsed
                .get("continuation_token")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            if continuation_token.is_empty() {
                break;
            }
        }
        Ok(tuples)
    }
}

fn confirms(tuple: &Tuple, present: bool, value: &serde_json::Value) -> bool {
    if value
        .get("continuation_token")
        .is_some_and(|v| v.as_str() != Some(""))
    {
        return false;
    }
    let Some(tuples) = value.get("tuples").and_then(serde_json::Value::as_array) else {
        return false;
    };
    match (present, tuples.as_slice()) {
        (false, []) => true,
        (true, [only]) => only.get("key").is_some_and(|key| {
            key.get("condition").is_none_or(serde_json::Value::is_null)
                && parse_read_tuple(only).as_ref() == Some(tuple)
        }),
        _ => false,
    }
}

#[async_trait::async_trait]
impl crate::authorization::CheckedWriter for OpenFgaWriteClient {
    async fn apply(&self, delta: &crate::translator::TupleDelta) -> Result<()> {
        use futures::{stream, TryStreamExt};

        // Never acknowledge a partially completed large mutation. Every chunk
        // is idempotent and all direct edges must be visible before commit.
        for chunk in delta.deletes.chunks(50) {
            self.write_idempotent(&[], chunk).await?;
        }
        for chunk in delta.writes.chunks(50) {
            self.write_idempotent(chunk, &[]).await?;
        }
        let checks = delta
            .deletes
            .iter()
            .map(|t| (t, false))
            .chain(delta.writes.iter().map(|t| (t, true)));
        stream::iter(checks.map(Ok::<_, anyhow::Error>))
            .try_for_each_concurrent(8, |(tuple, present)| self.verify(tuple, present))
            .await
    }
}

fn is_idempotent_tuple_error(error: &anyhow::Error, writes: &[Tuple], deletes: &[Tuple]) -> bool {
    const DUPLICATE: &str = "cannot_write_tuple_which_already_exists";
    const MISSING: &str = "cannot_delete_tuple_which_does_not_exist";
    const UNKNOWN: &str = "cannot_delete_unknown_tuple";
    const INVALID: &str = "write_failed_due_to_invalid_input";

    let Some(failure) = error.downcast_ref::<OpenFgaWriteFailure>() else {
        return false;
    };
    if failure.status != reqwest::StatusCode::BAD_REQUEST {
        return false;
    }
    let body = if let Ok(body) = serde_json::from_str::<OpenFgaErrorBody>(&failure.body) {
        body
    } else {
        // Preserve a historical bare error marker, but never arbitrary
        // text, malformed JSON, or a composite response containing one.
        let marker = failure.body.trim();
        if ![DUPLICATE, MISSING, UNKNOWN].contains(&marker) {
            return false;
        }
        OpenFgaErrorBody {
            code: marker.into(),
            message: marker.into(),
        }
    };
    let write_effect = !writes.is_empty()
        && [INVALID, DUPLICATE].contains(&body.code.as_str())
        && (body.message == DUPLICATE
            || tuple_error_message_matches(&body.message, writes, &TupleEffect::Present));
    let delete_effect = !deletes.is_empty()
        && [INVALID, MISSING, UNKNOWN].contains(&body.code.as_str())
        && ([MISSING, UNKNOWN].contains(&body.message.as_str())
            || tuple_error_message_matches(&body.message, deletes, &TupleEffect::Absent));
    write_effect || delete_effect
}

enum TupleEffect {
    Present,
    Absent,
}

fn tuple_error_message_matches(message: &str, tuples: &[Tuple], effect: &TupleEffect) -> bool {
    let (prefix, action) = match effect {
        TupleEffect::Present => ("cannot write a tuple which already exists", "write"),
        TupleEffect::Absent => ("cannot delete a tuple which does not exist", "delete"),
    };
    tuples.iter().any(|tuple| {
        let key = TupleKey::from(tuple);
        message
            == format!(
                "{prefix}: user: '{}', relation: '{}', object: '{}': invalid {action} input",
                key.user, key.relation, key.object,
            )
    })
}

#[must_use]
pub fn normalize_tuple_delta(writes: &[Tuple], deletes: &[Tuple]) -> (Vec<Tuple>, Vec<Tuple>) {
    let writes: HashSet<Tuple> = writes.iter().cloned().collect();
    let deletes: HashSet<Tuple> = deletes.iter().cloned().collect();
    let both: HashSet<Tuple> = writes.intersection(&deletes).cloned().collect();
    (
        writes.difference(&both).cloned().collect(),
        deletes.difference(&both).cloned().collect(),
    )
}

fn parse_read_tuple(item: &serde_json::Value) -> Option<Tuple> {
    let key = item.get("key").unwrap_or(item);
    let object = key.get("object")?.as_str()?;
    let relation = key.get("relation")?.as_str()?;
    let user = key.get("user")?.as_str()?;
    let (object_type, object_id) = object.split_once(':')?;
    let (user_type, user_id) = user.split_once(':')?;
    Some(Tuple {
        object_type: object_type.to_string(),
        object_id: object_id.to_string(),
        relation: relation.to_string(),
        user_type: user_type.to_string(),
        user_id: user_id.to_string(),
    })
}

/// Build the write/delete batches for a wildcard sweep.
#[must_use]
pub fn wildcard_reconcile_ops(desired: &[(Uuid, bool)]) -> (Vec<Tuple>, Vec<Tuple>) {
    let mut writes = Vec::new();
    let mut deletes = Vec::new();
    for &(project_id, wants_wildcard) in desired {
        let tuple = Tuple::wildcard_user("project", project_id, "viewer");
        if wants_wildcard {
            writes.push(tuple);
        } else {
            deletes.push(tuple);
        }
    }
    (writes, deletes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_requires_exact_unconditional_tuple_evidence() {
        let tuple = Tuple::wildcard_user("project", Uuid::new_v4(), "viewer");
        let key = serde_json::to_value(TupleKey::from(&tuple)).unwrap();
        let present = serde_json::json!({"tuples": [{"key": key}]});
        let absent = serde_json::json!({"tuples": [], "continuation_token": ""});
        assert!(confirms(&tuple, true, &present));
        assert!(confirms(&tuple, false, &absent));
        assert!(!confirms(&tuple, false, &present));
        assert!(!confirms(&tuple, true, &absent));
        for invalid in [
            serde_json::json!({}),
            serde_json::json!({"tuples": [], "continuation_token": "more"}),
            serde_json::json!({"tuples": [], "continuation_token": false}),
            serde_json::json!({"tuples": [{"key": {"user": "user:*"}}]}),
        ] {
            assert!(!confirms(&tuple, false, &invalid));
            assert!(!confirms(&tuple, true, &invalid));
        }
        let mut null_condition = present.clone();
        null_condition["tuples"][0]["key"]["condition"] = serde_json::Value::Null;
        assert!(confirms(&tuple, true, &null_condition));
        let mut conditional = present;
        conditional["tuples"][0]["key"]["condition"] = serde_json::json!({"name":"other"});
        assert!(!confirms(&tuple, true, &conditional));
        conditional["tuples"][0]["key"]["condition"] = serde_json::json!({});
        assert!(!confirms(&tuple, true, &conditional));
    }

    #[test]
    fn subject_tuple_preserves_sdk_identity() -> Result<()> {
        use rustycog::permission::{PrincipalPolicy, PrincipalRef, Subject};

        let policy = PrincipalPolicy::new("https://platform.example/iam", false)?;
        let user_id = Uuid::new_v4();
        let platform = Subject::from_principal(
            PrincipalRef::new("https://platform.example/iam", user_id)?,
            &policy,
        )?;
        let foreign = Subject::from_principal(
            PrincipalRef::new("https://independent.example/iam", user_id)?,
            &policy,
        )?;
        for subject in [
            Subject::new(user_id),
            Subject::wildcard(),
            platform,
            foreign,
        ] {
            let tuple = Tuple::for_subject("organization", Uuid::new_v4(), "member", &subject)?;
            assert_eq!(
                format!("{}:{}", tuple.user_type, tuple.user_id),
                subject.to_string()
            );
        }
        Ok(())
    }

    #[test]
    fn idempotent_classifier_rejects_unattributed_error_text() {
        let tuple = Tuple::user("notification", Uuid::new_v4(), "recipient", Uuid::new_v4());
        for text in [
            "OpenFGA write request failed: cannot_write_tuple_which_already_exists",
            "OpenFGA write returned 400 Bad Request: cannot_write_tuple_which_already_exists",
        ] {
            let error = anyhow!(text);
            assert!(!is_idempotent_tuple_error(
                &error,
                std::slice::from_ref(&tuple),
                &[]
            ));
            assert_eq!(
                error.to_string(),
                text,
                "transport/unattributed errors stay observable"
            );
        }
    }

    #[test]
    fn reconcile_ops_writes_wanted_wildcards_and_deletes_unwanted() {
        let keep = Uuid::new_v4();
        let drop = Uuid::new_v4();
        let (writes, deletes) = wildcard_reconcile_ops(&[(keep, true), (drop, false)]);
        assert_eq!(
            writes,
            vec![Tuple::wildcard_user("project", keep, "viewer")]
        );
        assert_eq!(
            deletes,
            vec![Tuple::wildcard_user("project", drop, "viewer")]
        );
    }

    #[test]
    fn normalize_cancels_writes_and_deletes_of_the_same_tuple() {
        let keep = Uuid::new_v4();
        let tuple = Tuple::wildcard_user("project", keep, "viewer");
        let (writes, deletes) =
            normalize_tuple_delta(std::slice::from_ref(&tuple), std::slice::from_ref(&tuple));
        assert_eq!(writes, [] as [Tuple; 0]);
        assert_eq!(deletes, [] as [Tuple; 0]);
    }
}
