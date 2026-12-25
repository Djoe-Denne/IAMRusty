//! Signataire + registry P4 (feature `admit`).
//!
//! Pousse une enveloppe ORAS **non-CRI** et la signe avec Cosign + `OpenBao`
//! Transit. ORAS et Cosign passent par un enfant supervisé (binaire hôte ou
//! `docker run`) dont l'argv ne contient pas le mot de passe registry. Le HTTP
//! Transit (reqwest) vit **uniquement** ici — pas
//! dans le worker de build. Ce module ne compile ni n'exécute le code auteur.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::digest::ReleaseDigest;

mod cli_transport;

#[cfg(test)]
mod cli_transport_tests;
#[cfg(test)]
mod openbao_transport_tests;

/// Variable d'environnement pour un binaire Cosign hôte (sinon image Docker).
pub const COSIGN_BIN_ENV: &str = "APPARATUS_COSIGN_BIN";
/// Variable d'environnement pour un binaire ORAS hôte (sinon image Docker).
pub const ORAS_BIN_ENV: &str = "APPARATUS_ORAS_BIN";
/// Image Cosign pinée (helpers Windows sans binaire dans le PATH).
pub const COSIGN_IMAGE: &str = "gcr.io/projectsigstore/cosign:v2.4.3";
/// Image ORAS pinée.
pub const ORAS_IMAGE: &str = "ghcr.io/oras-project/oras:v1.2.2";
/// Type d'artifact ORAS : pas un index/manifeste CRI comme identité catalogue.
pub const ENVELOPE_ARTIFACT_TYPE: &str = "application/vnd.aiforall.apparatus.envelope.v1+json";

/// Identité HTTP pour pousser vers zot (seul le signer est autorisé).
#[derive(Debug, Clone)]
pub struct RegistryAuth {
    /// Utilisateur htpasswd.
    pub username: String,
    /// Mot de passe htpasswd (tests uniquement).
    pub password: String,
}

/// Cibles registry + Transit vues de l'hôte et du réseau Docker.
#[derive(Debug, Clone)]
pub struct AdmitTarget {
    /// `127.0.0.1:{port}` pour un binaire hôte.
    pub registry_host: String,
    /// `{container}:5000` pour un helper sur le réseau de test.
    pub registry_network: String,
    /// Réseau Docker des fixtures zot/`OpenBao`.
    pub docker_network: String,
    /// `http://127.0.0.1:{port}` pour reqwest (processus hôte).
    pub vault_addr_host: String,
    /// `http://{container}:8200` pour Cosign en conteneur.
    pub vault_addr_network: String,
    /// Token `OpenBao` (Transit).
    pub vault_token: String,
    /// Nom de clé Transit (`ecdsa-p256`).
    pub transit_key: String,
    /// Chemin de dépôt (`namespace/name`).
    pub repository: String,
    /// Tag d'enveloppe (pas l'identité catalogue).
    pub tag: String,
    /// Identité autorisée à pousser.
    pub auth: RegistryAuth,
}

impl AdmitTarget {
    /// Lit la cible Cosign/Transit/registry depuis les mêmes env que le Job Adm-A.
    ///
    /// Utilisé au schedule (controller) pour re-vérifier la signature. Env absentes
    /// ⇒ erreur (fail-closed côté appelant).
    ///
    /// # Errors
    ///
    /// Variable obligatoire absente ou vide.
    pub fn from_schedule_env() -> Result<Self, AdmitError> {
        fn or_default(name: &str, fallback: &str) -> String {
            std::env::var(name).unwrap_or_else(|_| fallback.to_owned())
        }
        Ok(Self {
            registry_host: env_required_admit("APPARATUS_REGISTRY_HOST")?,
            registry_network: env_required_admit("APPARATUS_REGISTRY_NETWORK")?,
            docker_network: env_required_admit("APPARATUS_DOCKER_NETWORK")?,
            vault_addr_host: env_required_admit("APPARATUS_VAULT_ADDR")?,
            vault_addr_network: env_required_admit("APPARATUS_VAULT_ADDR_NETWORK")?,
            vault_token: resolve_vault_token()?,
            transit_key: env_required_admit("APPARATUS_TRANSIT_KEY")?,
            repository: or_default("APPARATUS_REPOSITORY", "apparatus/envelope"),
            tag: or_default("APPARATUS_ENVELOPE_TAG", "t10"),
            auth: RegistryAuth {
                username: env_required_admit("APPARATUS_REGISTRY_USER")?,
                password: env_required_admit("APPARATUS_REGISTRY_PASSWORD")?,
            },
        })
    }
}

const K8S_SA_TOKEN_PATH: &str = "/var/run/secrets/kubernetes.io/serviceaccount/token";

fn env_required_admit(name: &str) -> Result<String, AdmitError> {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => Ok(value),
        _ => Err(AdmitError::new(format!(
            "missing required environment variable {name}"
        ))),
    }
}

/// `APPARATUS_VAULT_AUTH=kubernetes` → login SA JWT. Sinon `APPARATUS_VAULT_TOKEN` (IT).
/// Pas de fallback root.
fn resolve_vault_token() -> Result<String, AdmitError> {
    match std::env::var("APPARATUS_VAULT_AUTH") {
        Ok(mode) if mode.eq_ignore_ascii_case("kubernetes") => login_vault_kubernetes(),
        _ => env_required_admit("APPARATUS_VAULT_TOKEN"),
    }
}

fn login_vault_kubernetes() -> Result<String, AdmitError> {
    let role = env_required_admit("APPARATUS_VAULT_K8S_ROLE")?;
    let vault_addr = env_required_admit("APPARATUS_VAULT_ADDR")?;
    let jwt = fs::read_to_string(K8S_SA_TOKEN_PATH).map_err(|_| {
        AdmitError::new("missing kubernetes serviceaccount token (no root fallback)")
    })?;
    let jwt = jwt.trim();
    if jwt.is_empty() {
        return Err(AdmitError::new(
            "empty kubernetes serviceaccount token (no root fallback)",
        ));
    }
    let body = serde_json::json!({ "role": role, "jwt": jwt }).to_string();
    let (status, resp) = http_post_json(&vault_addr, "/v1/auth/kubernetes/login", &body)?;
    if status != 200 {
        return Err(AdmitError::new(format!(
            "kubernetes login failed status={status} (no root fallback)"
        )));
    }
    serde_json::from_str::<serde_json::Value>(&resp)
        .ok()
        .and_then(|v| {
            v.get("auth")?
                .get("client_token")?
                .as_str()
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
        })
        .ok_or_else(|| AdmitError::new("kubernetes login missing client_token"))
}

fn http_post_json(base: &str, path: &str, body: &str) -> Result<(u16, String), AdmitError> {
    http_post_json_with_ca(
        base,
        path,
        body,
        std::env::var("APPARATUS_VAULT_CA_CERT").ok(),
    )
}

fn is_local_dev_openbao_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.eq_ignore_ascii_case("host.docker.internal")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn validate_openbao_origin(
    base: &str,
    allow_insecure: bool,
    ca: Option<&str>,
) -> Result<reqwest::Url, AdmitError> {
    let url = reqwest::Url::parse(base).map_err(|_| AdmitError::new("invalid OpenBao origin"))?;
    let Some(host) = url.host_str() else {
        return Err(AdmitError::new("OpenBao address must be an HTTP(S) origin"));
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(AdmitError::new("OpenBao address must be an HTTP(S) origin"));
    }
    if url.scheme() == "http" && (!allow_insecure || !is_local_dev_openbao_host(host)) {
        return Err(AdmitError::new(
            "plaintext HTTP OpenBao is forbidden outside local development loopback",
        ));
    }
    if url.scheme() == "https" && ca.is_none_or(str::is_empty) {
        return Err(AdmitError::new(
            "HTTPS OpenBao requires APPARATUS_VAULT_CA_CERT",
        ));
    }
    Ok(url)
}

fn http_post_json_with_ca(
    base: &str,
    path: &str,
    body: &str,
    ca: Option<String>,
) -> Result<(u16, String), AdmitError> {
    let url = validate_openbao_origin(base, allow_insecure_local_registry(), ca.as_deref())?;
    let endpoint = url
        .join(path)
        .map_err(|_| AdmitError::new("invalid OpenBao path"))?;
    let body = body.to_owned();
    // Called from synchronous admission, including inside the controller runtime.
    // A separate OS thread avoids nesting/dropping an async runtime on its worker.
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| AdmitError::new("OpenBao transport unavailable"))?;
        // Read on this dedicated synchronous transport thread, before entering
        // its async runtime. No filesystem I/O blocks an async worker.
        let ca_pem = ca
            .map(|path| fs::read(path).map_err(|_| AdmitError::new("OpenBao CA unreadable")))
            .transpose()?;
        runtime.block_on(async move {
            let mut builder = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none());
            if let Some(pem) = ca_pem {
                let certs = reqwest::Certificate::from_pem_bundle(&pem)
                    .map_err(|_| AdmitError::new("OpenBao CA invalid"))?;
                if certs.is_empty() {
                    return Err(AdmitError::new("OpenBao CA empty"));
                }
                for cert in certs {
                    builder = builder.add_root_certificate(cert);
                }
            }
            let client = builder
                .build()
                .map_err(|_| AdmitError::new("OpenBao transport unavailable"))?;
            let mut response = client
                .post(endpoint)
                .header("Content-Type", "application/json")
                .body(body)
                .send()
                .await
                .map_err(|_| AdmitError::new("OpenBao request failed"))?;
            let status = response.status().as_u16();
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| AdmitError::new("OpenBao response failed"))?
            {
                if bytes.len() + chunk.len() > 65536 {
                    return Err(AdmitError::new("OpenBao response too large"));
                }
                bytes.extend_from_slice(&chunk);
            }
            let text = String::from_utf8(bytes)
                .map_err(|_| AdmitError::new("OpenBao response invalid"))?;
            Ok((status, text))
        })
    })
    .join()
    .map_err(|_| AdmitError::new("OpenBao transport failed"))?
}

/// Document d'enveloppe : digest 0002 + pin CRI.
#[derive(Debug, Clone)]
pub struct Envelope {
    /// Identité catalogue ([`ReleaseDigest`] ADR-0002).
    pub descriptor_digest: ReleaseDigest,
    /// Image runtime pinée `name@sha256:…` (pas `latest`).
    pub cri_image: String,
}

/// Résultat d'un push + signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedEnvelope {
    /// Identité catalogue = digest descripteur 0002.
    pub catalog_digest: ReleaseDigest,
    /// Digest OCI de l'enveloppe (≠ [`Self::catalog_digest`]).
    pub envelope_oci_digest: String,
    /// Référence registry (`host/repo@sha256:…`).
    pub reference: String,
    /// Pin CRI recopié.
    pub cri_image: String,
    /// Type d'artifact ORAS.
    pub artifact_type: String,
    /// `true` uniquement si `cosign verify` a réussi (pas un tag `.sig`).
    pub signature_verified: bool,
}

/// Erreur d'admission / signature (messages sans secret).
#[derive(Debug)]
pub struct AdmitError {
    message: String,
}

impl AdmitError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for AdmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AdmitError {}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EnvelopeDocument {
    descriptor_digest: String,
    cri_image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pq_signatures: Option<Vec<crate::pq_envelope::PqAttachedSignature>>,
}

/// Re-verify the actual signed OCI manifest and its sole envelope blob.
///
/// A `.sig` tag or independently supplied CRI pin is insufficient.
/// This is Adm-A's costly check; callers must re-read their authoritative record
/// afterwards under the same inter-process mutation lock.
///
/// # Errors
/// Rejects invalid references, unavailable helpers, failed signatures or a
/// manifest/blob whose content does not bind the requested descriptor and image.
pub fn verify_materialization_envelope(
    target: &AdmitTarget,
    reference: &str,
    descriptor: &ReleaseDigest,
    cri_image: &str,
) -> Result<(), AdmitError> {
    use sha2::{Digest as _, Sha256};
    apparatus_contracts::runtime::validate_runtime_oci_pin(reference)
        .map_err(|_| AdmitError::new("non-canonical envelope reference"))?;
    apparatus_contracts::runtime::validate_runtime_oci_pin(cri_image)
        .map_err(|_| AdmitError::new("non-canonical CRI reference"))?;
    validate_cri_pin(cri_image)?;
    validate_cri_pin(reference)?;
    let (repository, manifest_digest) = reference
        .split_once('@')
        .ok_or_else(|| AdmitError::new("invalid envelope pin"))?;
    if repository != format!("{}/{}", target.registry_host, target.repository)
        && repository != format!("{}/{}", target.registry_network, target.repository)
    {
        return Err(AdmitError::new("envelope repository is not approved"));
    }
    verify_cosign_signature(target, reference)?;
    let allow_insecure = allow_insecure_local_registry();
    let manifest_args = oras_fetch_args(&target.auth.username, reference, false, allow_insecure);
    let manifest = invoke_oras(target, &manifest_args, None)?;
    if !manifest.status.success()
        || manifest.stdout.len() > 65_536
        || format!("sha256:{}", hex::encode(Sha256::digest(&manifest.stdout))) != manifest_digest
    {
        return Err(AdmitError::new("envelope manifest integrity failed"));
    }
    let document: serde_json::Value =
        apparatus_contracts::runtime::parse_runtime_json(&manifest.stdout)
            .map_err(|_| AdmitError::new("invalid envelope manifest"))?;
    if document["artifactType"] != ENVELOPE_ARTIFACT_TYPE {
        return Err(AdmitError::new("wrong envelope artifact type"));
    }
    let layers = document["layers"]
        .as_array()
        .filter(|layers| layers.len() == 1)
        .ok_or_else(|| AdmitError::new("ambiguous envelope layers"))?;
    let layer = &layers[0];
    let digest = layer["digest"]
        .as_str()
        .ok_or_else(|| AdmitError::new("envelope layer digest absent"))?;
    ReleaseDigest::new(digest).map_err(|_| AdmitError::new("invalid envelope layer pin"))?;
    if layer["mediaType"] != ENVELOPE_ARTIFACT_TYPE
        || layer["size"].as_u64().is_none_or(|size| size > 65_536)
    {
        return Err(AdmitError::new("invalid envelope layer"));
    }
    let blob_ref = format!("{repository}@{digest}");
    let blob_args = oras_blob_fetch_args(&target.auth.username, &blob_ref, allow_insecure);
    let blob = invoke_oras(target, &blob_args, None)?;
    if !blob.status.success()
        || blob.stdout.len() > 65_536
        || layer["size"].as_u64() != Some(blob.stdout.len() as u64)
        || format!("sha256:{}", hex::encode(Sha256::digest(&blob.stdout))) != digest
    {
        return Err(AdmitError::new("envelope blob integrity failed"));
    }
    let envelope: EnvelopeDocument = apparatus_contracts::runtime::parse_runtime_json(&blob.stdout)
        .map_err(|_| AdmitError::new("invalid envelope document"))?;
    if envelope.descriptor_digest != descriptor.as_str() || envelope.cri_image != cri_image {
        return Err(AdmitError::new("envelope descriptor/CRI binding mismatch"));
    }
    crate::pq_envelope::verify_envelope_pq_if_configured(
        &envelope.descriptor_digest,
        &envelope.cri_image,
        envelope.pq_signatures.as_deref(),
    )?;
    Ok(())
}

/// Pousse l'enveloppe non-CRI et la signe (Cosign + Transit).
///
/// Le signer ne lance pas de compilateur et n'exécute pas de `build.rs` auteur.
///
/// # Errors
///
/// Transit injoignable, pin CRI invalide, échec ORAS/Cosign, ou digest OCI
/// identique au digest catalogue (ne devrait pas arriver).
pub async fn push_and_sign_envelope(
    target: &AdmitTarget,
    envelope: &Envelope,
) -> Result<SignedEnvelope, AdmitError> {
    validate_cri_pin(&envelope.cri_image)?;
    inspect_transit_key(
        &target.vault_addr_host,
        &target.vault_token,
        &target.transit_key,
    )
    .await?;

    let document = EnvelopeDocument {
        descriptor_digest: envelope.descriptor_digest.as_str().to_owned(),
        cri_image: envelope.cri_image.clone(),
        pq_signatures: None,
    };
    let json = serde_json::to_string(&document)
        .map_err(|err| AdmitError::new(format!("serialize envelope: {err}")))?;

    let workdir = make_workdir()?;
    let envelope_path = workdir.join("envelope.json");
    tokio::task::spawn_blocking(move || fs::write(&envelope_path, json))
        .await
        .map_err(|err| AdmitError::new(format!("write envelope.json join: {err}")))?
        .map_err(|err| AdmitError::new(format!("write envelope.json: {err}")))?;

    let oras_host = host_tool(ORAS_BIN_ENV);
    let registry = if oras_host.is_some() {
        target.registry_host.as_str()
    } else {
        target.registry_network.as_str()
    };
    let tagged = format!("{registry}/{}:{}", target.repository, target.tag);
    let oci_digest = oras_push_and_oci_digest(target, workdir.as_path(), &tagged)?;
    if oci_digest == envelope.descriptor_digest.as_str() {
        return Err(AdmitError::new(
            "OCI envelope digest unexpectedly equals catalog descriptor_digest",
        ));
    }

    let digest_ref = format!("{registry}/{}@{oci_digest}", target.repository);
    let signature_verified = sign_and_verify(target, &digest_ref)?;
    let _ = tokio::task::spawn_blocking({
        let workdir = workdir.clone();
        move || fs::remove_dir_all(workdir)
    })
    .await;

    Ok(SignedEnvelope {
        catalog_digest: envelope.descriptor_digest.clone(),
        envelope_oci_digest: oci_digest,
        reference: digest_ref,
        cri_image: envelope.cri_image.clone(),
        artifact_type: ENVELOPE_ARTIFACT_TYPE.to_owned(),
        signature_verified,
    })
}

fn allow_insecure_local_registry() -> bool {
    let run_env = std::env::var("RUN_ENV").ok();
    let in_k8s = std::env::var_os("KUBERNETES_SERVICE_HOST").is_some();
    let explicit_opt_in = std::env::var("APPARATUS_ALLOW_INSECURE_LOCAL_DEV")
        .is_ok_and(|v| v.trim().eq_ignore_ascii_case("true"));
    allow_insecure_for_env_with_opt_in(run_env.as_deref(), in_k8s, explicit_opt_in)
}

fn allow_insecure_for_env_with_opt_in(
    run_env: Option<&str>,
    in_kubernetes: bool,
    explicit_opt_in: bool,
) -> bool {
    let Some(env) = run_env.map(str::trim).filter(|e| !e.is_empty()) else {
        return false;
    };
    let is_local = env.eq_ignore_ascii_case("development")
        || env.eq_ignore_ascii_case("dev")
        || env.eq_ignore_ascii_case("test")
        || env.eq_ignore_ascii_case("local");
    is_local && (!in_kubernetes || explicit_opt_in)
}

#[cfg(test)]
fn allow_insecure_for_env(run_env: Option<&str>, in_kubernetes: bool) -> bool {
    allow_insecure_for_env_with_opt_in(run_env, in_kubernetes, false)
}

fn oras_blob_fetch_args(username: &str, reference: &str, allow_insecure: bool) -> Vec<String> {
    let mut args = vec!["blob".to_owned(), "fetch".to_owned()];
    if allow_insecure {
        args.push("--plain-http".to_owned());
    }
    args.extend([
        "--username".to_owned(),
        username.to_owned(),
        "--password-stdin".to_owned(),
        "--output".to_owned(),
        "-".to_owned(),
        reference.to_owned(),
    ]);
    args
}

fn oras_push_args(username: &str, tagged: &str, allow_insecure: bool) -> Vec<String> {
    let mut args = vec!["push".to_owned()];
    if allow_insecure {
        args.push("--plain-http".to_owned());
    }
    args.extend([
        "--username".to_owned(),
        username.to_owned(),
        "--password-stdin".to_owned(),
        tagged.to_owned(),
        "--artifact-type".to_owned(),
        ENVELOPE_ARTIFACT_TYPE.to_owned(),
        format!("envelope.json:{ENVELOPE_ARTIFACT_TYPE}"),
    ]);
    args
}

fn oras_fetch_args(
    username: &str,
    reference: &str,
    descriptor: bool,
    allow_insecure: bool,
) -> Vec<String> {
    let mut args = vec!["manifest".to_owned(), "fetch".to_owned()];
    if allow_insecure {
        args.push("--plain-http".to_owned());
    }
    args.extend([
        "--username".to_owned(),
        username.to_owned(),
        "--password-stdin".to_owned(),
    ]);
    if descriptor {
        args.push("--descriptor".to_owned());
    }
    args.push(reference.to_owned());
    args
}

fn oras_push_and_oci_digest(
    target: &AdmitTarget,
    workdir: &Path,
    tagged: &str,
) -> Result<String, AdmitError> {
    let allow_insecure = allow_insecure_local_registry();
    let push_args = oras_push_args(&target.auth.username, tagged, allow_insecure);
    let push = invoke_oras(target, &push_args, Some(workdir))?;
    if !push.status.success() {
        return Err(cli_failed("oras push", push.status));
    }

    let desc_args = oras_fetch_args(&target.auth.username, tagged, true, allow_insecure);
    let desc = invoke_oras(target, &desc_args, None)?;
    if !desc.status.success() {
        return Err(cli_failed("oras manifest fetch", desc.status));
    }
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&push.stdout),
        String::from_utf8_lossy(&desc.stdout)
    );
    parse_oci_digest(&combined)
}

/// GET Transit `keys/{name}` depuis le process hôte (reqwest, pas le CLI).
///
/// # Errors
///
/// HTTP non-succès, JSON inattendu, ou type de clé autre que ECDSA P-256.
pub async fn inspect_transit_key(
    vault_addr: &str,
    token: &str,
    key: &str,
) -> Result<(), AdmitError> {
    let ca = std::env::var("APPARATUS_VAULT_CA_CERT").ok();
    let base = validate_openbao_origin(vault_addr, allow_insecure_local_registry(), ca.as_deref())?;
    let endpoint = base
        .join(&format!("v1/transit/keys/{key}"))
        .map_err(|_| AdmitError::new("invalid Transit key path"))?;
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(10));
    if let Some(path) = ca.filter(|p| !p.is_empty()) {
        let pem = tokio::task::spawn_blocking(move || fs::read(path))
            .await
            .map_err(|_| AdmitError::new("OpenBao CA task failed"))?
            .map_err(|_| AdmitError::new("OpenBao CA unreadable"))?;
        let certs = reqwest::Certificate::from_pem_bundle(&pem)
            .map_err(|_| AdmitError::new("OpenBao CA invalid"))?;
        if certs.is_empty() {
            return Err(AdmitError::new("OpenBao CA empty"));
        }
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
    }
    let mut response = builder
        .build()
        .map_err(|err| AdmitError::new(format!("reqwest client: {err}")))?
        .get(endpoint.clone())
        .header("X-Vault-Token", token)
        .send()
        .await
        .map_err(|err| AdmitError::new(format!("Transit GET {endpoint}: {err}")))?;
    let status = response.status();
    let mut raw = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| AdmitError::new(format!("Transit body: {err}")))?
    {
        if raw.len().saturating_add(chunk.len()) > 65_536 {
            return Err(AdmitError::new("Transit response too large"));
        }
        raw.extend_from_slice(&chunk);
    }
    let body = String::from_utf8(raw).map_err(|_| AdmitError::new("Transit body invalid UTF-8"))?;
    if !status.is_success() {
        return Err(AdmitError::new(format!(
            "Transit GET {endpoint} failed: {status} {}",
            redact(&body, token)
        )));
    }
    let value: serde_json::Value = serde_json::from_str(&body)
        .map_err(|err| AdmitError::new(format!("Transit JSON: {err}")))?;
    let key_type = value
        .get("data")
        .and_then(|data| data.get("type"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if key_type != "ecdsa-p256" {
        return Err(AdmitError::new(format!(
            "Transit key type must be ecdsa-p256, got {key_type}"
        )));
    }
    Ok(())
}

fn validate_cri_pin(cri_image: &str) -> Result<(), AdmitError> {
    let Some((_, digest)) = cri_image.split_once("@sha256:") else {
        return Err(AdmitError::new(
            "cri_image must be pinned as name@sha256:<64 hex>",
        ));
    };
    let valid_digest = digest.len() == 64
        && digest
            .as_bytes()
            .iter()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !valid_digest {
        return Err(AdmitError::new(
            "cri_image must be pinned as name@sha256:<64 hex>",
        ));
    }
    if cri_image.ends_with(":latest") || cri_image.contains(":latest@") {
        return Err(AdmitError::new("cri_image must not use tag latest"));
    }
    Ok(())
}

fn cosign_sign_args(
    username: &str,
    key_uri: &str,
    digest_ref: &str,
    allow_insecure: bool,
) -> Vec<String> {
    let mut args = vec!["sign".to_owned(), "--yes".to_owned()];
    if allow_insecure {
        args.extend([
            "--tlog-upload=false".to_owned(),
            "--allow-insecure-registry".to_owned(),
            "--allow-http-registry".to_owned(),
        ]);
    }
    args.extend([
        "--registry-username".to_owned(),
        username.to_owned(),
        "--key".to_owned(),
        key_uri.to_owned(),
        digest_ref.to_owned(),
    ]);
    args
}

fn cosign_verify_args(
    username: &str,
    key_uri: &str,
    digest_ref: &str,
    allow_insecure: bool,
) -> Vec<String> {
    let mut args = vec!["verify".to_owned()];
    if allow_insecure {
        args.extend([
            "--insecure-ignore-tlog".to_owned(),
            "--allow-insecure-registry".to_owned(),
            "--allow-http-registry".to_owned(),
        ]);
    }
    args.extend([
        "--registry-username".to_owned(),
        username.to_owned(),
        "--key".to_owned(),
        key_uri.to_owned(),
        digest_ref.to_owned(),
    ]);
    args
}

fn sign_and_verify(target: &AdmitTarget, digest_ref: &str) -> Result<bool, AdmitError> {
    let key_uri = format!("hashivault://{}", target.transit_key);
    let sign_args = cosign_sign_args(
        &target.auth.username,
        &key_uri,
        digest_ref,
        allow_insecure_local_registry(),
    );
    let signed = invoke_cosign(target, &sign_args)?;
    if !signed.status.success() {
        return Err(cli_failed("cosign sign", signed.status));
    }

    verify_cosign_signature(target, digest_ref)?;
    Ok(true)
}

/// `Ok` uniquement si `cosign verify` réussit. Un tag `.sig` n'est pas une preuve.
///
/// # Errors
///
/// `cosign verify` non-succès (y compris tag `.sig` fetchable mais crypto KO).
pub fn verify_cosign_signature(target: &AdmitTarget, digest_ref: &str) -> Result<(), AdmitError> {
    let key_uri = format!("hashivault://{}", target.transit_key);
    let verify_args = cosign_verify_args(
        &target.auth.username,
        &key_uri,
        digest_ref,
        allow_insecure_local_registry(),
    );
    let verified = invoke_cosign(target, &verify_args)?;
    if verified.status.success() {
        return Ok(());
    }
    Err(cli_failed(
        "cosign verify (Vault-compat Transit)",
        verified.status,
    ))
}

/// Existence du tag Cosign `:sha256-{hex}.sig` (précondition de test, pas un oracle crypto).
///
/// # Errors
///
/// ORAS injoignable.
pub fn signature_tag_exists(target: &AdmitTarget, digest_ref: &str) -> Result<bool, AdmitError> {
    let Some((_, digest)) = digest_ref.rsplit_once('@') else {
        return Ok(false);
    };
    let hex = digest.trim_start_matches("sha256:");
    let host_oras = host_tool(ORAS_BIN_ENV).is_some();
    let registry = if host_oras {
        target.registry_host.as_str()
    } else {
        target.registry_network.as_str()
    };
    let sig_ref = format!("{registry}/{}:sha256-{hex}.sig", target.repository);
    let args = oras_fetch_args(
        &target.auth.username,
        &sig_ref,
        false,
        allow_insecure_local_registry(),
    );
    let output = invoke_oras(target, &args, None)?;
    Ok(output.status.success())
}

fn invoke_oras(
    target: &AdmitTarget,
    args: &[String],
    workdir: Option<&Path>,
) -> Result<Output, AdmitError> {
    let frame = cli_transport::oras_password_frame(&target.auth.password);
    let secrets = [target.auth.password.as_str(), target.vault_token.as_str()];
    cli_transport::run_cli(&cli_transport::RunRequest {
        bin_env: ORAS_BIN_ENV,
        image: ORAS_IMAGE,
        network: &target.docker_network,
        extra_env: &[],
        args,
        workdir,
        stdin: Some(frame.as_slice()),
        secrets: &secrets,
    })
}

fn invoke_cosign(target: &AdmitTarget, args: &[String]) -> Result<Output, AdmitError> {
    let host_cosign = host_tool(COSIGN_BIN_ENV).is_some();
    let vault_addr = if host_cosign {
        target.vault_addr_host.as_str()
    } else {
        target.vault_addr_network.as_str()
    };
    cli_transport::with_registry_config(target, |config_dir| {
        let mut env_vars = vec![
            ("VAULT_ADDR", vault_addr),
            ("VAULT_TOKEN", target.vault_token.as_str()),
            ("TRANSIT_SECRET_ENGINE_PATH", "transit"),
            ("COSIGN_YES", "1"),
            ("DOCKER_CONFIG", config_dir),
        ];
        let ca = std::env::var("APPARATUS_VAULT_CA_CERT").ok();
        if let Some(path) = ca.as_deref() {
            if !host_cosign {
                return Err(AdmitError::new(
                    "custom OpenBao CA requires the mounted host Cosign binary",
                ));
            }
            env_vars.push(("VAULT_CACERT", path));
            env_vars.push(("VAULT_SKIP_VERIFY", "false"));
        }
        let secrets = [target.auth.password.as_str(), target.vault_token.as_str()];
        cli_transport::run_cli(&cli_transport::RunRequest {
            bin_env: COSIGN_BIN_ENV,
            image: COSIGN_IMAGE,
            network: &target.docker_network,
            extra_env: &env_vars,
            args,
            workdir: None,
            stdin: None,
            secrets: &secrets,
        })
    })
}

fn host_tool(bin_env: &str) -> Option<PathBuf> {
    #[cfg(test)]
    if let cli_transport::OptionalField::Set(forced) = cli_transport::forced_host(bin_env) {
        return forced;
    }
    std::env::var_os(bin_env).map(PathBuf::from)
}

fn docker_host_path(path: &Path) -> Result<String, AdmitError> {
    let canonical = fs::canonicalize(path)
        .map_err(|err| AdmitError::new(format!("canonicalize {}: {err}", path.display())))?;
    let mut rendered = canonical.to_string_lossy().into_owned();
    if let Some(stripped) = rendered.strip_prefix(r"\\?\") {
        rendered = stripped.to_owned();
    }
    Ok(rendered.replace('\\', "/"))
}

fn make_workdir() -> Result<PathBuf, AdmitError> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("apparatus-admit-{nanos}"));
    fs::create_dir_all(&dir).map_err(|err| AdmitError::new(format!("create workdir: {err}")))?;
    Ok(dir)
}

fn parse_oci_digest(text: &str) -> Result<String, AdmitError> {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text.trim()) {
        if let Some(digest) = value.get("digest").and_then(serde_json::Value::as_str) {
            if is_sha256_digest(digest) {
                return Ok(digest.to_owned());
            }
        }
    }
    for line in text.lines() {
        let trimmed = line.trim();
        let candidate = trimmed.strip_prefix("Digest:").unwrap_or(trimmed).trim();
        if let Some(idx) = candidate.find("sha256:") {
            let digest = candidate[idx..]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches(|c: char| !c.is_ascii_hexdigit() && c != ':');
            if is_sha256_digest(digest) {
                return Ok(digest.to_owned());
            }
        }
    }
    Err(AdmitError::new(
        "cannot parse OCI envelope digest from oras output",
    ))
}

fn is_sha256_digest(value: &str) -> bool {
    value.starts_with("sha256:")
        && value.len() == 71
        && value.as_bytes()[7..].iter().all(u8::is_ascii_hexdigit)
}

fn cli_failed(op: &str, status: ExitStatus) -> AdmitError {
    AdmitError::new(format!("{op} failed status={:?}", status.code()))
}

fn redact(text: &str, token: &str) -> String {
    if token.is_empty() {
        return text.to_owned();
    }
    text.replace(token, "***")
}

#[cfg(test)]
mod security_args_tests {
    use super::{
        allow_insecure_for_env, cosign_sign_args, cosign_verify_args, oras_blob_fetch_args,
        oras_fetch_args, oras_push_args, validate_openbao_origin,
    };

    #[test]
    fn hardened_runtime_strips_all_insecure_cosign_and_oras_flags() {
        for env in ["production", "prod", "staging", "preprod", ""] {
            assert!(!allow_insecure_for_env(Some(env), false), "{env:?}");
            assert!(!allow_insecure_for_env(Some(env), true), "{env:?}");
        }
        assert!(!allow_insecure_for_env(None, true));
        assert!(!allow_insecure_for_env(None, false));
        for local in ["development", "dev", "test", "local"] {
            assert!(!allow_insecure_for_env(Some(local), true), "{local:?}");
            assert!(allow_insecure_for_env(Some(local), false), "{local:?}");
            assert!(
                super::allow_insecure_for_env_with_opt_in(Some(local), true, true),
                "{local:?}"
            );
        }

        let sign = cosign_sign_args("signer", "hashivault://k", "reg/repo@sha256:abc", false);
        let verify = cosign_verify_args("reader", "hashivault://k", "reg/repo@sha256:abc", false);
        let push = oras_push_args("signer", "reg/repo:tag", false);
        let fetch = oras_fetch_args("reader", "reg/repo:tag", true, false);
        let blob = oras_blob_fetch_args("reader", "reg/repo@sha256:abc", false);
        for flag in [
            "--insecure-ignore-tlog",
            "--allow-insecure-registry",
            "--allow-http-registry",
            "--tlog-upload=false",
            "--plain-http",
        ] {
            assert!(!sign.iter().any(|arg| arg == flag), "sign leaked {flag}");
            assert!(
                !verify.iter().any(|arg| arg == flag),
                "verify leaked {flag}"
            );
            assert!(!push.iter().any(|arg| arg == flag), "push leaked {flag}");
            assert!(!fetch.iter().any(|arg| arg == flag), "fetch leaked {flag}");
            assert!(!blob.iter().any(|arg| arg == flag), "blob leaked {flag}");
        }
    }

    #[test]
    fn openbao_origin_rejects_plaintext_in_hardened_runtime_and_remote_hosts() {
        assert!(validate_openbao_origin("http://127.0.0.1:8200", false, None).is_err());
        assert!(validate_openbao_origin("http://openbao.prod.internal:8200", true, None).is_err());
        assert!(validate_openbao_origin("http://127.0.0.1:8200", true, None).is_ok());
        assert!(validate_openbao_origin("http://host.docker.internal:8200", true, None).is_ok());
        assert!(
            validate_openbao_origin("https://openbao.prod.internal:8200", false, None).is_err()
        );
        assert!(validate_openbao_origin(
            "https://openbao.prod.internal:8200",
            false,
            Some("/run/openbao-ca/ca.crt"),
        )
        .is_ok());
    }
}
