//! Read-only connector for independently attested, sealed LDAP and AD DS exports.

mod ad;
mod search;
mod transport;
mod wire;

use super::ldap_tls;
use ldap_client_proto::{Filter, SearchScope};
use rustls::ClientConfig;
use search::{paged_read, single_read};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use transport::Session;
use uuid::Uuid;
use wire::Record;
use work_connect_domain::{
    provisioning::{
        export_fingerprint, Attributes, Binding, Cut, Edge, Entry, Envelope, GroupKey, Head, Issue,
        Key, PersonKey, Position, Snapshot, SourceKind, MAX_RECORDS,
    },
    Failure,
};
use zeroize::Zeroizing;

const SESSION_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_DN_BYTES: usize = 2048;
const MAX_LABEL_BYTES: usize = 1024;

/// Approved manifest delivered to the worker through its trusted source
/// configuration. An LDAP response or browser request is not a manifest.
#[derive(Clone, Copy)]
pub struct SealedExport {
    /// Binding associated with the producer and its approved directory scope.
    pub binding: Binding,
    /// Unique immutable export identifier, also visible on the suffix entry.
    pub export_id: Uuid,
    /// Position assigned by the trusted, serialized export producer.
    pub position: Position,
    /// Fingerprint from an independent projection of the sealed backend.
    pub projection: [u8; 32],
}

/// Evidence that this exact cut passed the bounded reader and manifest checks.
pub struct VerifiedOpenLdapCut(Cut);

impl VerifiedOpenLdapCut {
    pub(crate) const fn as_cut(&self) -> &Cut {
        &self.0
    }

    pub(crate) fn into_cut(self) -> Cut {
        self.0
    }
}

/// One approved suffix and a provisioning-only credential.
pub struct OpenLdapExport {
    binding: Binding,
    endpoint: url::Url,
    suffix: String,
    reader_dn: String,
    secret: Zeroizing<String>,
    tls: Arc<ClientConfig>,
}

impl OpenLdapExport {
    /// Create a reader from operator-approved settings and private credentials.
    ///
    /// # Errors
    /// Refuses unauthenticated binds, non-LDAPS endpoints and invalid CA material.
    pub fn new(
        binding: Binding,
        endpoint: url::Url,
        suffix: String,
        reader_dn: String,
        secret: Zeroizing<String>,
        ca: &[u8],
    ) -> Result<Self, Failure> {
        if !matches!(binding.kind, SourceKind::Ldap | SourceKind::Ad)
            || endpoint.scheme() != "ldaps"
            || endpoint.host().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || !matches!(endpoint.path(), "" | "/")
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || !valid_dn(&suffix)
            || !valid_dn(&reader_dn)
            || secret.is_empty()
            || secret.len() > 4096
        {
            return Err(Failure::Denied);
        }
        Ok(Self {
            binding,
            endpoint,
            suffix,
            reader_dn,
            secret,
            tls: ldap_tls(ca)?,
        })
    }

    /// Read and validate a cut without writing anything to the directory.
    ///
    /// # Errors
    /// The error is a redacted incomplete reason. A timed-out or dropped
    /// connection must be restarted from the first page; cookies do not survive it.
    pub async fn read(&self, head: Head, manifest: &SealedExport) -> Result<Cut, Issue> {
        self.read_verified(
            head,
            manifest,
            tokio::time::Instant::now() + SESSION_TIMEOUT,
        )
        .await
        .map(VerifiedOpenLdapCut::into_cut)
    }

    pub(crate) async fn read_verified(
        &self,
        head: Head,
        manifest: &SealedExport,
        lease_deadline: tokio::time::Instant,
    ) -> Result<VerifiedOpenLdapCut, Issue> {
        if self.binding != head.binding
            || manifest.binding != head.binding
            || !head.binding.enabled
            || manifest.export_id.is_nil()
            || manifest.position <= head.cursor
        {
            return Err(Issue::Proof);
        }
        let now = tokio::time::Instant::now();
        let deadline = (now + SESSION_TIMEOUT).min(lease_deadline);
        if deadline <= now {
            return Err(Issue::Interrupted);
        }
        let cut = tokio::time::timeout_at(deadline, self.read_connection(head, manifest))
            .await
            .map_err(|_| Issue::Interrupted)??;
        if tokio::time::Instant::now() >= deadline {
            return Err(Issue::Interrupted);
        }
        Ok(VerifiedOpenLdapCut(cut))
    }

    async fn read_connection(&self, head: Head, manifest: &SealedExport) -> Result<Cut, Issue> {
        let mut ldap = Session::connect(&self.endpoint, Arc::clone(&self.tls)).await?;
        self.collect(&mut ldap, head, manifest).await
    }

    async fn collect(
        &self,
        ldap: &mut Session,
        head: Head,
        manifest: &SealedExport,
    ) -> Result<Cut, Issue> {
        ldap.bind(&self.reader_dn, self.secret.as_bytes()).await?;
        check_marker(ldap, &self.suffix, manifest.export_id).await?;
        let snapshot = match head.binding.kind {
            SourceKind::Ldap => read_projection(ldap, &self.suffix, head.binding).await?,
            SourceKind::Ad => ad::read(ldap, &self.suffix, head.binding.scope).await?,
            SourceKind::Scim => return Err(Issue::Proof),
        };
        check_marker(ldap, &self.suffix, manifest.export_id).await?;
        if export_fingerprint(head.binding, manifest.position, &snapshot) != manifest.projection {
            return Err(Issue::Visibility);
        }
        Ok(Cut {
            envelope: Envelope {
                binding: head.binding,
                operation: manifest.export_id,
                position: manifest.position,
            },
            run: manifest.export_id,
            base: head.cursor,
            snapshot,
        })
    }
}

async fn check_marker(ldap: &mut Session, suffix: &str, expected: Uuid) -> Result<(), Issue> {
    let marker = single_read(
        ldap,
        suffix,
        SearchScope::BaseObject,
        Filter::present("objectClass"),
        ["description"],
        |entry| Uuid::parse_str(entry.single("description")?).map_err(|_| Issue::Proof),
    )
    .await?;
    if marker != expected {
        return Err(Issue::Proof);
    }
    Ok(())
}

async fn read_projection(
    ldap: &mut Session,
    suffix: &str,
    binding: Binding,
) -> Result<Snapshot, Issue> {
    let scope = binding.scope;
    let mut snapshot = Snapshot::default();
    let mut memberships = Vec::new();
    let mut records = 0;
    paged_read(
        ldap,
        suffix,
        Filter::eq("objectClass", "inetOrgPerson"),
        ["entryUUID", "cn", "employeeType"],
        |entry| {
            reserve(&mut records, 1)?;
            let key = PersonKey(scope, entry_key(&entry)?);
            let active = match entry.single("employeeType")? {
                "active" => true,
                "inactive" => false,
                _ => return Err(Issue::Proof),
            };
            let entry = Entry {
                attributes: label(&entry)?,
                active: Some(active),
            };
            unique(&mut snapshot.people, key, entry)
        },
    )
    .await?;
    paged_read(
        ldap,
        suffix,
        Filter::eq("objectClass", "groupOfNames"),
        ["entryUUID", "cn", "member"],
        |entry| {
            let key = GroupKey(scope, entry_key(&entry)?);
            if snapshot
                .people
                .contains_key(&PersonKey(scope, key.1.clone()))
            {
                return Err(Issue::Ambiguous);
            }
            let members = entry.values("member")?;
            reserve(&mut records, members.len() + 1)?;
            let dns = members
                .iter()
                .map(|value| {
                    let dn = value?;
                    if valid_dn(dn) {
                        Ok(dn.to_owned())
                    } else {
                        Err(Issue::Proof)
                    }
                })
                .collect::<Result<Vec<_>, _>>()?;
            unique(&mut snapshot.groups, key.clone(), label(&entry)?)?;
            memberships.push((key, dns));
            Ok(())
        },
    )
    .await?;
    resolve_members(ldap, suffix, binding, &mut snapshot, memberships).await?;
    Ok(snapshot)
}

async fn resolve_members(
    ldap: &mut Session,
    suffix: &str,
    binding: Binding,
    snapshot: &mut Snapshot,
    memberships: Vec<(GroupKey, Vec<String>)>,
) -> Result<(), Issue> {
    let mut resolved: BTreeMap<String, Key> = BTreeMap::new();
    for (group, members) in memberships {
        for dn in members {
            let key = match resolved.entry(dn) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.get().clone(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    // Use the server's distinguishedNameMatch within the approved suffix.
                    // A directory-supplied DN is a filter value, never a search base.
                    let filter = Filter::eq("entryDN", entry.key().as_str());
                    let key = single_read(
                        ldap,
                        suffix,
                        SearchScope::WholeSubtree,
                        filter,
                        ["entryUUID"],
                        |entry| entry_key(&entry),
                    )
                    .await?;
                    entry.insert(key).clone()
                }
            };
            let scope = binding.scope;
            if snapshot.groups.contains_key(&GroupKey(scope, key.clone())) {
                return Err(Issue::Nested);
            }
            let person = PersonKey(scope, key);
            if !snapshot.people.contains_key(&person) {
                return Err(Issue::Missing);
            }
            if !snapshot.edges.insert(Edge(group.clone(), person)) {
                return Err(Issue::Ambiguous);
            }
        }
    }
    Ok(())
}

fn entry_key(entry: &Record<'_>) -> Result<Key, Issue> {
    let value = entry.single("entryUUID")?;
    let id = Uuid::parse_str(value).map_err(|_| Issue::Proof)?;
    if id.is_nil() || value != id.hyphenated().encode_lower(&mut Uuid::encode_buffer()) {
        return Err(Issue::Proof);
    }
    Ok(Key::Ldap(id))
}

fn label(entry: &Record<'_>) -> Result<Attributes, Issue> {
    let name = entry.single("cn")?;
    if name.is_empty() || name.len() > MAX_LABEL_BYTES || name.chars().any(char::is_control) {
        return Err(Issue::Proof);
    }
    Attributes::new(name.as_bytes()).ok_or(Issue::Proof)
}

fn reserve(total: &mut usize, count: usize) -> Result<(), Issue> {
    *total = total.checked_add(count).ok_or(Issue::Pages)?;
    if *total > MAX_RECORDS {
        return Err(Issue::Pages);
    }
    Ok(())
}

fn unique<K: Ord, V>(values: &mut BTreeMap<K, V>, key: K, value: V) -> Result<(), Issue> {
    if values.insert(key, value).is_some() {
        return Err(Issue::Ambiguous);
    }
    Ok(())
}

fn valid_dn(dn: &str) -> bool {
    !dn.trim().is_empty() && dn.len() <= MAX_DN_BYTES && !dn.chars().any(char::is_control)
}
