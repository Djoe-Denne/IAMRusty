//! Explicit AD DS profile. No simple-bind name fallback is trusted as identity.

use super::{check_result, Directory};
use crate::{credentials::ReaderVerifier, CpuBudget, RegistrationSecrets};
use async_trait::async_trait;
use ldap3::{
    asn1::{StructureTag, TagClass, PL},
    exop::WhoAmI,
    ldap_escape, Ldap, LdapConnAsync, LdapConnSettings, ResultEntry, Scope, SearchOptions,
};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, SemaphorePermit};
use uuid::Uuid;
use work_connect_domain::{
    port::{Authenticator, Evidence, Redirect},
    Failure,
};
use zeroize::Zeroizing;

// Bound memory-hard verification across all connections, including requests
// whose caller timed out while the blocking worker was still running.
static READER_CHECKS: Semaphore = Semaphore::const_new(4);

struct ReaderChecks(Arc<Semaphore>);

impl ReaderChecks {
    fn new() -> Self {
        // A single directory cannot occupy every verification slot.
        Self(Arc::new(Semaphore::new(2)))
    }

    fn acquire(&self) -> Result<(OwnedSemaphorePermit, SemaphorePermit<'static>), Failure> {
        let local = Arc::clone(&self.0)
            .try_acquire_owned()
            .map_err(|_| Failure::Unavailable)?;
        let shared = READER_CHECKS
            .try_acquire()
            .map_err(|_| Failure::Unavailable)?;
        Ok((local, shared))
    }
}

/// A fixed domain controller, trust store, search scope and dedicated reader.
pub struct ActiveDirectory {
    directory: Directory,
    reader: Uuid,
    password_file: PathBuf,
    verifier: Arc<ReaderVerifier>,
    checks: ReaderChecks,
    cpu: CpuBudget,
}

fn read_bounded(path: &Path, limit: u64) -> Result<String, Failure> {
    let file = File::open(path).map_err(|_| Failure::Unavailable)?;
    let metadata = file.metadata().map_err(|_| Failure::Unavailable)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(Failure::Unavailable);
    }
    let mut value = String::new();
    file.take(limit + 1)
        .read_to_string(&mut value)
        .map_err(|_| Failure::Unavailable)?;
    if value.len() as u64 > limit {
        return Err(Failure::Unavailable);
    }
    Ok(value)
}

fn password(mut raw: String) -> Result<String, Failure> {
    if raw.ends_with('\n') {
        raw.pop();
        if raw.ends_with('\r') {
            raw.pop();
        }
    }
    if !(32..=4096).contains(&raw.len())
        || raw.trim().is_empty()
        || raw.chars().any(char::is_control)
    {
        return Err(Failure::Unavailable);
    }
    Ok(raw)
}

impl ActiveDirectory {
    /// # Errors
    /// Rejects invalid trust material, reader identity or managed password.
    pub fn new(
        endpoint: String,
        people_dn: String,
        ca_file: &Path,
        reader: Uuid,
        password_file: PathBuf,
        cpu: CpuBudget,
        secrets: &mut RegistrationSecrets,
    ) -> Result<Self, Failure> {
        if reader.is_nil() || people_dn.trim().is_empty() {
            return Err(Failure::Denied);
        }
        let ca = read_bounded(ca_file, 1024 * 1024)?;
        let secret = Zeroizing::new(password(read_bounded(&password_file, 4098)?)?);
        secrets.reserve(&secret)?;
        Ok(Self {
            directory: Directory::new(endpoint, people_dn, ca.as_bytes())?,
            reader,
            verifier: Arc::new(ReaderVerifier::new(&secret)?),
            checks: ReaderChecks::new(),
            password_file,
            cpu,
        })
    }

    async fn search_password(&self) -> Result<Zeroizing<String>, Failure> {
        let permits = self.checks.acquire()?;
        let path = self.password_file.clone();
        let verifier = Arc::clone(&self.verifier);
        self.cpu
            .run(move || {
                let _permits = permits;
                let secret = Zeroizing::new(password(read_bounded(&path, 4098)?)?);
                verifier.verify(&secret)?;
                Ok(secret)
            })
            .await
    }

    async fn identify(
        &self,
        ldap: &mut Ldap,
        query: &str,
        user_password: String,
    ) -> Result<String, Failure> {
        let secret = self.search_password().await?;
        bind(ldap, self.reader, &secret)
            .await
            .map_err(|_| Failure::Unavailable)?;
        let before = lookup(ldap, &self.directory.people_dn, query).await?;
        if before.guid == self.reader {
            return Err(Failure::Denied);
        }
        bind(ldap, before.guid, &user_password).await?;
        drop(user_password);
        let response = ldap
            .extended(WhoAmI)
            .await
            .map_err(|_| Failure::Unavailable)?;
        check_response(response.1.rc, !response.1.refs.is_empty())?;
        if response.0.name.is_some() {
            return Err(Failure::Denied);
        }
        before.verify(response.0.val.as_deref())?;

        // Re-run the same search under the same ACL on this same TLS connection.
        bind(ldap, self.reader, &secret)
            .await
            .map_err(|_| Failure::Unavailable)?;
        drop(secret);
        let after = lookup(ldap, &self.directory.people_dn, query).await?;
        before.subject(&after)
    }
}

#[async_trait]
impl Authenticator for ActiveDirectory {
    async fn start(&self, _: &str) -> Result<Option<Redirect>, Failure> {
        // Do not prompt for a user's password under stale reader material.
        // Recheck at bind as well: the form can outlive a rotation.
        drop(self.search_password().await?);
        Ok(None)
    }

    async fn authenticate(
        &self,
        pending: Option<String>,
        evidence: Evidence,
    ) -> Result<String, Failure> {
        let Evidence::Directory(login, user_password) = evidence else {
            return Err(Failure::Denied);
        };
        if pending.is_some()
            || user_password.is_empty()
            || user_password.len() > 4096
            || user_password.contains('\0')
        {
            return Err(Failure::Denied);
        }
        let query = filter(&login)?;
        let settings = LdapConnSettings::new()
            .set_config(self.directory.tls.clone())
            .set_conn_timeout(Duration::from_secs(3));
        let (driver, mut ldap) = LdapConnAsync::with_settings(settings, &self.directory.endpoint)
            .await
            .map_err(|_| Failure::Unavailable)?;
        // The bridge's eight-second deadline cancels the driver and every bind together.
        tokio::select! {
            result = self.identify(&mut ldap, &query, user_password) => result,
            _ = driver.drive() => Err(Failure::Unavailable),
        }
    }
}

fn check_response(code: u32, referrals: bool) -> Result<(), Failure> {
    check_result(code)?;
    if referrals {
        return Err(Failure::Denied);
    }
    Ok(())
}

async fn bind(ldap: &mut Ldap, id: Uuid, secret: &str) -> Result<(), Failure> {
    let result = ldap
        .simple_bind(&id.braced().to_string(), secret)
        .await
        .map_err(|_| Failure::Unavailable)?;
    check_response(result.rc, !result.refs.is_empty())
}

fn filter(login: &str) -> Result<String, Failure> {
    if login.is_empty()
        || login.len() > 256
        || login.trim() != login
        || login.chars().any(char::is_control)
    {
        return Err(Failure::Denied);
    }
    let value = ldap_escape(login).replace('/', r"\2f");
    Ok(format!(
        "(&(objectCategory=person)(objectClass=user)(sAMAccountType=805306368)\
         (!(objectClass=computer))(!(servicePrincipalName=*))\
         (userAccountControl:1.2.840.113556.1.4.803:=512)\
         (!(userAccountControl:1.2.840.113556.1.4.803:=2))\
         (|(userPrincipalName={value})(sAMAccountName={value})))"
    ))
}

async fn lookup(ldap: &mut Ldap, base: &str, query: &str) -> Result<Principal, Failure> {
    let mut stream = ldap
        .with_search_options(SearchOptions::new().sizelimit(2).timelimit(2))
        .streaming_search(base, Scope::Subtree, query, ["objectGUID", "objectSid"])
        .await
        .map_err(|_| Failure::Unavailable)?;
    let first = stream.next().await.map_err(|_| Failure::Unavailable)?;
    if first.is_some()
        && stream
            .next()
            .await
            .map_err(|_| Failure::Unavailable)?
            .is_some()
    {
        return Err(Failure::Denied);
    }
    let result = stream.finish().await;
    check_response(result.rc, !result.refs.is_empty())?;
    if !result.ctrls.is_empty() {
        return Err(Failure::Denied);
    }
    Principal::decode(&first.ok_or(Failure::Denied)?)
}

#[derive(PartialEq, Eq)]
struct Principal {
    guid: Uuid,
    sid: String,
}

impl Principal {
    // Read the original octets, including GUIDs that happen to be valid UTF-8.
    // Do not collapse repeated attribute descriptions into a map.
    fn decode(entry: &ResultEntry) -> Result<Self, Failure> {
        let StructureTag {
            class: TagClass::Application,
            id: 4,
            payload: PL::C(parts),
        } = &entry.0
        else {
            return Err(Failure::Denied);
        };
        let [dn, attributes] = parts.as_slice() else {
            return Err(Failure::Denied);
        };
        let attrs = constructed(attributes, 16)?;
        if !entry.1.is_empty() || octets(dn)?.is_empty() || attrs.len() != 2 {
            return Err(Failure::Denied);
        }
        Ok(Self {
            guid: guid(single(attrs, b"objectGUID")?)?,
            sid: account_sid(single(attrs, b"objectSid")?)?,
        })
    }

    fn verify(&self, authz_id: Option<&[u8]>) -> Result<(), Failure> {
        // MS-ADTS 3.1.1.3.4.2.4 also permits DOMAIN\name. Mutable names,
        // SID history and membership in a token's groups are not identity proof.
        if authz_id != Some(format!("u:{}", self.sid).as_bytes()) {
            return Err(Failure::Denied);
        }
        Ok(())
    }

    fn subject(&self, rechecked: &Self) -> Result<String, Failure> {
        if self != rechecked {
            return Err(Failure::Denied);
        }
        Ok(format!("ad_ds:{}", self.guid))
    }
}

fn constructed(tag: &StructureTag, id: u64) -> Result<&[StructureTag], Failure> {
    match &tag.payload {
        PL::C(parts) if tag.class == TagClass::Universal && tag.id == id => Ok(parts),
        _ => Err(Failure::Denied),
    }
}

fn octets(tag: &StructureTag) -> Result<&[u8], Failure> {
    match &tag.payload {
        PL::P(value) if tag.class == TagClass::Universal && tag.id == 4 => Ok(value),
        _ => Err(Failure::Denied),
    }
}

fn single<'a>(attrs: &'a [StructureTag], name: &[u8]) -> Result<&'a [u8], Failure> {
    for attr in attrs {
        let [kind, values] = constructed(attr, 16)? else {
            return Err(Failure::Denied);
        };
        if octets(kind)?.eq_ignore_ascii_case(name) {
            let [value] = constructed(values, 17)? else {
                return Err(Failure::Denied);
            };
            return octets(value);
        }
    }
    Err(Failure::Denied)
}

pub(super) fn guid(raw: &[u8]) -> Result<Uuid, Failure> {
    let id = Uuid::from_bytes_le(raw.try_into().map_err(|_| Failure::Denied)?);
    if id.is_nil() {
        return Err(Failure::Denied);
    }
    Ok(id)
}

pub(super) fn account_sid(raw: &[u8]) -> Result<String, Failure> {
    // Only a domain account SID: revision 1, NT authority, S-1-5-21-A-B-C-RID.
    let [1, 5, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, tail @ ..] = raw else {
        return Err(Failure::Denied);
    };
    let ([a, b, c, rid], []) = tail.as_chunks::<4>() else {
        return Err(Failure::Denied);
    };
    let [a, b, c, rid] = [*a, *b, *c, *rid].map(u32::from_le_bytes);
    if rid == 0 {
        return Err(Failure::Denied);
    }
    Ok(format!("S-1-5-21-{a}-{b}-{c}-{rid}"))
}

#[cfg(test)]
mod tests;
