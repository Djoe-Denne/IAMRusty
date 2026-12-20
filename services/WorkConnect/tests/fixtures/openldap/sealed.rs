use super::{super::Lab, testcontainer::image};
use crate::fixtures::{certificates, free_port};
use anyhow::{anyhow, ensure, Result};
use ldap3::{Ldap, LdapConnAsync, LdapConnSettings, Scope, SearchEntry};
use rustls::{pki_types::pem::PemObject, ClientConfig, RootCertStore};
use rustycog::testing::testcontainers::ImageExt;
use std::{collections::BTreeMap, fmt::Write as _, sync::Arc, time::Duration};
use url::Url;
use uuid::Uuid;
use work_connect_domain::provisioning::{
    Attributes, Binding, Edge, Entry, GroupKey, Key, PersonKey, Snapshot,
};
use work_connect_infra::OpenLdapExport;
use zeroize::Zeroizing;

pub const SUFFIX: &str = "dc=example,dc=org";
const FULL: &str = "reader";
const RESTRICTED: &str = "restricted";
const ORACLE: &str = "oracle";
pub const PEOPLE: usize = 34;

/// One imported person. A carried UUID keeps identity across generations.
pub struct Person {
    pub dn: String,
    pub uid: String,
    pub cn: String,
    pub active: bool,
    pub uuid: Option<Uuid>,
}

/// One direct-membership group.
pub struct Group {
    pub dn: String,
    pub cn: String,
    pub members: Vec<String>,
    pub uuid: Option<Uuid>,
}

/// One sealed generation. `hidden` is invisible to the restricted reader only.
pub struct Spec {
    pub people: Vec<Person>,
    pub group: Option<Group>,
    pub hidden: Option<String>,
}

pub fn person_dn(person: usize) -> String {
    format!("uid=p-{person},{SUFFIX}")
}

fn stock_person(person: usize) -> Person {
    Person {
        dn: person_dn(person),
        uid: format!("p-{person}"),
        cn: format!("Person {person}"),
        active: person != 1,
        uuid: None,
    }
}

/// The original sealed fixture: one inactive person and one hidden person.
pub fn stock_spec(with_people: bool) -> Spec {
    if !with_people {
        return Spec {
            people: Vec::new(),
            group: None,
            hidden: None,
        };
    }
    Spec {
        people: (0..PEOPLE).map(stock_person).collect(),
        group: Some(Group {
            dn: format!("cn=Build Team,{SUFFIX}"),
            cn: "Build Team".into(),
            // The reader must resolve this member through server DN equality.
            members: vec![person_dn(0).to_ascii_uppercase(), person_dn(1)],
            uuid: None,
        }),
        hidden: Some(person_dn(PEOPLE - 1)),
    }
}

pub struct Peer {
    url: Url,
    ca: String,
    passwords: [Zeroizing<String>; 3],
    pub export_id: Uuid,
}

impl Peer {
    /// Create a private, independently observed export mount for the service.
    ///
    /// # Errors
    /// Returns an error if the oracle read or fixture file creation fails.
    pub async fn registration(
        &self,
        directory: &std::path::Path,
        binding: Binding,
        position: work_connect_domain::provisioning::Position,
        expected: &Snapshot,
        login: work_connect_configuration::LoginBinding,
    ) -> Result<work_connect_configuration::DirectoryExport> {
        use work_connect_domain::provisioning::export_fingerprint;
        let manifest = serde_json::json!({
            "binding": binding,
            "export_id": self.export_id,
            "position": position,
            "projection": export_fingerprint(binding, position, expected),
        });
        let password_file = directory.join("password");
        let ca_file = directory.join("ca.pem");
        let manifest_file = directory.join("manifest.json");
        tokio::fs::write(&password_file, self.passwords[0].as_bytes()).await?;
        tokio::fs::write(&ca_file, &self.ca).await?;
        tokio::fs::write(&manifest_file, serde_json::to_vec(&manifest)?).await?;
        Ok(work_connect_configuration::DirectoryExport {
            organization: binding.scope.organization,
            population: binding.scope.population,
            source: binding.scope.source,
            fingerprint: binding.fingerprint,
            active_directory: false,
            endpoint: self.url.to_string(),
            suffix: SUFFIX.into(),
            reader_dn: dn(FULL),
            password_file,
            ca_file,
            manifest_file,
            login: Some(login),
        })
    }

    pub fn reader(&self, binding: Binding, limited: bool) -> Result<OpenLdapExport> {
        let name = if limited { RESTRICTED } else { FULL };
        Ok(OpenLdapExport::new(
            binding,
            self.url.clone(),
            SUFFIX.into(),
            dn(name),
            self.passwords[usize::from(limited)].clone(),
            self.ca.as_bytes(),
        )?)
    }

    pub async fn expected(&self, binding: Binding) -> Result<Snapshot> {
        self.expected_for(binding, &stock_spec(true)).await
    }

    /// Actual server-assigned UUID for every entry named by the spec.
    pub async fn ids(&self, spec: &Spec) -> Result<BTreeMap<String, Uuid>> {
        let (driver, mut ldap) = self.connect().await?;
        let read = async {
            bind(&mut ldap, ORACLE, &self.passwords[2]).await?;
            let mut ids = BTreeMap::new();
            for entry in spec
                .people
                .iter()
                .map(|p| &p.dn)
                .chain(spec.group.iter().map(|g| &g.dn))
            {
                ids.insert(entry.clone(), uuid_of(&mut ldap, entry).await?);
            }
            Ok(ids)
        };
        tokio::select! {
            outcome = read => outcome,
            _ = driver.drive() => Err(anyhow!("oracle connection closed")),
        }
    }

    /// Independent projection of the spec, resolved by the oracle identity.
    pub async fn expected_for(&self, binding: Binding, spec: &Spec) -> Result<Snapshot> {
        let (driver, mut ldap) = self.connect().await?;
        let read = expected_for(&mut ldap, &self.passwords[2], binding, spec);
        tokio::select! {
            outcome = read => outcome,
            _ = driver.drive() => Err(anyhow!("oracle connection closed")),
        }
    }

    pub async fn verify_restricted_search(&self) -> Result<()> {
        self.verify_restricted_count(PEOPLE - 1).await
    }

    /// The restricted reader completes a successful search with fewer people.
    pub async fn verify_restricted_count(&self, expected: usize) -> Result<()> {
        let (driver, mut ldap) = self.connect().await?;
        let check = async {
            bind(&mut ldap, RESTRICTED, &self.passwords[1]).await?;
            let (entries, result) = ldap
                .search(
                    SUFFIX,
                    Scope::OneLevel,
                    "(objectClass=inetOrgPerson)",
                    ["entryUUID"],
                )
                .await?
                .success()?;
            ensure!(result.refs.is_empty() && entries.len() == expected);
            Ok(())
        };
        tokio::select! {
            outcome = check => outcome,
            _ = driver.drive() => Err(anyhow!("restricted probe connection closed")),
        }
    }

    /// The full-visibility oracle proves that the named entry does not exist.
    pub async fn verify_absent(&self, entry: &str) -> Result<()> {
        let (driver, mut ldap) = self.connect().await?;
        let check = async {
            bind(&mut ldap, ORACLE, &self.passwords[2]).await?;
            // A successful search with no match, using the server's own DN
            // equality. The absent entry is never used as a search base.
            let filter = format!("(entryDN={})", ldap3::ldap_escape(entry));
            let (entries, result) = ldap
                .search(SUFFIX, Scope::Subtree, &filter, ["entryUUID"])
                .await?
                .success()?;
            ensure!(entries.is_empty() && result.refs.is_empty());
            Ok(())
        };
        tokio::select! {
            outcome = check => outcome,
            _ = driver.drive() => Err(anyhow!("oracle connection closed")),
        }
    }

    pub async fn verify_empty(&self) -> Result<()> {
        let (driver, mut ldap) = self.connect().await?;
        let check = async {
            bind(&mut ldap, ORACLE, &self.passwords[2]).await?;
            let (entries, result) = ldap
                .search(
                    SUFFIX,
                    Scope::Subtree,
                    "(|(objectClass=inetOrgPerson)(objectClass=groupOfNames))",
                    ["entryUUID"],
                )
                .await?
                .success()?;
            ensure!(result.refs.is_empty() && entries.is_empty());
            Ok(())
        };
        tokio::select! {
            outcome = check => outcome,
            _ = driver.drive() => Err(anyhow!("empty fixture oracle connection closed")),
        }
    }

    async fn connect(&self) -> Result<(LdapConnAsync, Ldap)> {
        let mut roots = RootCertStore::empty();
        roots.add(rustls::pki_types::CertificateDer::from_pem_slice(
            self.ca.as_bytes(),
        )?)?;
        let tls = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let settings = LdapConnSettings::new()
            .set_config(Arc::new(tls))
            .set_conn_timeout(Duration::from_secs(2));
        Ok(LdapConnAsync::with_settings(settings, self.url.as_str()).await?)
    }

    async fn ready(&self) -> Result<()> {
        let (driver, mut ldap) = self.connect().await?;
        tokio::select! {
            outcome = bind(&mut ldap, ORACLE, &self.passwords[2]) => outcome,
            _ = driver.drive() => Err(anyhow!("readiness connection closed")),
        }
    }
}

pub async fn start(lab: &mut Lab) -> Result<Peer> {
    start_spec(lab, &stock_spec(true)).await
}

pub async fn start_empty(lab: &mut Lab) -> Result<Peer> {
    start_spec(lab, &stock_spec(false)).await
}

pub async fn start_spec(lab: &mut Lab, spec: &Spec) -> Result<Peer> {
    let tls = certificates(103)?;
    let port = free_port()?;
    let export_id = Uuid::new_v4();
    let passwords = [(); 3].map(|()| Zeroizing::new(Uuid::new_v4().simple().to_string()));
    let entries = ldif(&passwords, spec)?;
    let acls = acls(spec);
    let image = image(&tls)
        .with_copy_to(
            "/container/services/openldap-bootstrap/assets/ldif/config/custom/61-projection.ldif",
            acls.into_bytes(),
        )
        .with_copy_to(
            "/container/services/openldap-bootstrap/assets/ldif/config/custom/68-seal.ldif",
            b"olcReadonly: TRUE\n".to_vec(),
        )
        .with_copy_to(
            "/container/services/openldap-bootstrap/assets/ldif/data/custom/09-export.ldif",
            format!("description: {export_id}\n").into_bytes(),
        )
        .with_copy_to(
            "/container/services/openldap-bootstrap/assets/ldif/data/custom/90-export.ldif",
            entries.into_bytes(),
        );
    lab.start("openldap", port, image, 6360).await?;
    let peer = Peer {
        url: Url::parse(&format!("ldaps://127.0.0.1:{port}"))?,
        ca: tls.ca,
        passwords,
        export_id,
    };
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if peer.ready().await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    })
    .await
    .map_err(|_| anyhow!("sealed OpenLDAP fixture did not become ready"))?;
    lab.ready()?;
    Ok(peer)
}

fn acls(spec: &Spec) -> String {
    let hidden = spec.hidden.as_ref().map_or_else(String::new, |entry| {
        format!(
            "olcAccess: to dn.exact=\"{entry}\" by dn.exact=\"{}\" none by * break\n",
            dn(RESTRICTED)
        )
    });
    format!(
        "{hidden}olcAccess: to attrs=entry,objectClass,entryDN,entryUUID,cn,employeeType,description,member \
           by dn.exact=\"{}\" read by dn.exact=\"{}\" read by dn.exact=\"{}\" read by * break\n",
        dn(FULL),
        dn(RESTRICTED),
        dn(ORACLE),
    )
}

fn ldif(passwords: &[Zeroizing<String>; 3], spec: &Spec) -> Result<String> {
    let mut entries = String::new();
    for (name, password) in [FULL, RESTRICTED, ORACLE].into_iter().zip(passwords) {
        write!(
            entries,
            "dn: {}\nobjectClass: organizationalRole\nobjectClass: simpleSecurityObject\n\
             cn: {name}\nuserPassword: {}\n\n",
            dn(name),
            password.as_str(),
        )?;
    }
    for person in &spec.people {
        let status = if person.active { "active" } else { "inactive" };
        write!(
            entries,
            "dn: {}\nobjectClass: inetOrgPerson\nuid: {}\ncn: {}\nsn: Fixture\n\
             employeeType: {status}\n",
            person.dn, person.uid, person.cn,
        )?;
        if let Some(uuid) = person.uuid {
            writeln!(entries, "entryUUID: {uuid}")?;
        }
        entries.push('\n');
    }
    if let Some(group) = &spec.group {
        write!(
            entries,
            "dn: {}\nobjectClass: groupOfNames\ncn: {}\n",
            group.dn, group.cn,
        )?;
        if let Some(uuid) = group.uuid {
            writeln!(entries, "entryUUID: {uuid}")?;
        }
        for member in &group.members {
            writeln!(entries, "member: {member}")?;
        }
    }
    Ok(entries)
}

async fn expected_for(
    ldap: &mut Ldap,
    password: &str,
    binding: Binding,
    spec: &Spec,
) -> Result<Snapshot> {
    bind(ldap, ORACLE, password).await?;
    let scope = binding.scope;
    let mut snapshot = Snapshot::default();
    for person in &spec.people {
        let key = PersonKey(scope, Key::Ldap(uuid_of(ldap, &person.dn).await?));
        snapshot.people.insert(
            key,
            Entry {
                attributes: attributes(&person.cn)?,
                active: Some(person.active),
            },
        );
    }
    let Some(group) = &spec.group else {
        return Ok(snapshot);
    };
    let group_key = GroupKey(scope, Key::Ldap(uuid_of(ldap, &group.dn).await?));
    snapshot
        .groups
        .insert(group_key.clone(), attributes(&group.cn)?);
    for member in &group.members {
        let person = PersonKey(scope, Key::Ldap(member_id(ldap, member).await?));
        ensure!(
            snapshot.people.contains_key(&person),
            "member is not imported"
        );
        snapshot.edges.insert(Edge(group_key.clone(), person));
    }
    Ok(snapshot)
}

async fn uuid_of(ldap: &mut Ldap, entry: &str) -> Result<Uuid> {
    let (mut entries, result) = ldap
        .search(entry, Scope::Base, "(objectClass=*)", ["entryUUID"])
        .await?
        .success()?;
    ensure!(result.refs.is_empty() && entries.len() == 1);
    let entry = SearchEntry::construct(entries.remove(0));
    let Some([id]) = entry.attrs.get("entryUUID").map(Vec::as_slice) else {
        return Err(anyhow!("oracle did not read an entry UUID"));
    };
    Ok(Uuid::parse_str(id)?)
}

/// Resolve a member through the directory's own DN equality, like the reader.
async fn member_id(ldap: &mut Ldap, member: &str) -> Result<Uuid> {
    let filter = format!("(entryDN={})", ldap3::ldap_escape(member));
    let (mut entries, result) = ldap
        .search(SUFFIX, Scope::Subtree, &filter, ["entryUUID"])
        .await?
        .success()?;
    ensure!(result.refs.is_empty() && entries.len() == 1);
    let entry = SearchEntry::construct(entries.remove(0));
    let Some([id]) = entry.attrs.get("entryUUID").map(Vec::as_slice) else {
        return Err(anyhow!("oracle did not resolve a member UUID"));
    };
    Ok(Uuid::parse_str(id)?)
}

async fn bind(ldap: &mut Ldap, name: &str, password: &str) -> Result<()> {
    let result = ldap.simple_bind(&dn(name), password).await?.success()?;
    ensure!(result.refs.is_empty());
    Ok(())
}

fn dn(name: &str) -> String {
    format!("cn={name},{SUFFIX}")
}

fn attributes(name: &str) -> Result<Attributes> {
    Attributes::new(name.as_bytes()).ok_or_else(|| anyhow!("invalid fixture label"))
}
