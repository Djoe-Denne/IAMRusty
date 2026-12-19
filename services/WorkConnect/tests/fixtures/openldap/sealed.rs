use super::{super::Lab, testcontainer::image};
use crate::fixtures::{certificates, free_port};
use anyhow::{anyhow, ensure, Result};
use ldap3::{Ldap, LdapConnAsync, LdapConnSettings, Scope, SearchEntry};
use rustls::{pki_types::pem::PemObject, ClientConfig, RootCertStore};
use rustycog::testing::testcontainers::ImageExt;
use std::{fmt::Write as _, sync::Arc, time::Duration};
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
const GROUP: &str = "cn=Build Team,dc=example,dc=org";
const PEOPLE: usize = 34;

pub struct Peer {
    url: Url,
    ca: String,
    passwords: [Zeroizing<String>; 3],
    pub export_id: Uuid,
}

impl Peer {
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
        let (driver, mut ldap) = self.connect().await?;
        tokio::select! {
            outcome = expected(&mut ldap, &self.passwords[2], binding) => outcome,
            _ = driver.drive() => Err(anyhow!("oracle connection closed")),
        }
    }

    pub async fn verify_restricted_search(&self) -> Result<()> {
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
            ensure!(result.refs.is_empty() && entries.len() == PEOPLE - 1);
            Ok(())
        };
        tokio::select! {
            outcome = check => outcome,
            _ = driver.drive() => Err(anyhow!("restricted probe connection closed")),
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
    start_export(lab, true).await
}

pub async fn start_empty(lab: &mut Lab) -> Result<Peer> {
    start_export(lab, false).await
}

async fn start_export(lab: &mut Lab, with_people: bool) -> Result<Peer> {
    let tls = certificates(103)?;
    let port = free_port()?;
    let export_id = Uuid::new_v4();
    let passwords = [(); 3].map(|()| Zeroizing::new(Uuid::new_v4().simple().to_string()));
    let entries = ldif(&passwords, with_people)?;
    let acls = format!(
        "olcAccess: to dn.exact=\"{}\" by dn.exact=\"{}\" none by * break\n\
         olcAccess: to attrs=entry,objectClass,entryDN,entryUUID,cn,employeeType,description,member \
           by dn.exact=\"{}\" read by dn.exact=\"{}\" read by dn.exact=\"{}\" read by * break\n",
        person_dn(PEOPLE - 1),
        dn(RESTRICTED),
        dn(FULL),
        dn(RESTRICTED),
        dn(ORACLE),
    );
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

fn ldif(passwords: &[Zeroizing<String>; 3], with_people: bool) -> Result<String> {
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
    if !with_people {
        return Ok(entries);
    }
    for person in 0..PEOPLE {
        let status = if person == 1 { "inactive" } else { "active" };
        write!(
            entries,
            "dn: {}\nobjectClass: inetOrgPerson\nuid: p-{person}\ncn: Person {person}\n\
             sn: Fixture\nemployeeType: {status}\n\n",
            person_dn(person),
        )?;
    }
    writeln!(
        entries,
        "dn: {GROUP}\nobjectClass: groupOfNames\ncn: Build Team\nmember: {}\nmember: {}",
        person_dn(0).to_ascii_uppercase(),
        person_dn(1),
    )?;
    Ok(entries)
}

async fn expected(ldap: &mut Ldap, password: &str, binding: Binding) -> Result<Snapshot> {
    bind(ldap, ORACLE, password).await?;
    let mut snapshot = Snapshot::default();
    let group = GroupKey(binding.scope, stable_id(ldap, GROUP).await?);
    snapshot
        .groups
        .insert(group.clone(), attributes("Build Team")?);
    for person in 0..PEOPLE {
        let key = PersonKey(binding.scope, stable_id(ldap, &person_dn(person)).await?);
        if person < 2 {
            snapshot.edges.insert(Edge(group.clone(), key.clone()));
        }
        snapshot.people.insert(
            key,
            Entry {
                attributes: attributes(&format!("Person {person}"))?,
                active: Some(person != 1),
            },
        );
    }
    ensure!(snapshot.people.len() == PEOPLE && snapshot.edges.len() == 2);
    Ok(snapshot)
}

async fn stable_id(ldap: &mut Ldap, dn: &str) -> Result<Key> {
    let (mut entries, result) = ldap
        .search(dn, Scope::Base, "(objectClass=*)", ["entryUUID"])
        .await?
        .success()?;
    ensure!(result.refs.is_empty() && entries.len() == 1);
    let entry = SearchEntry::construct(entries.remove(0));
    let Some([id]) = entry.attrs.get("entryUUID").map(Vec::as_slice) else {
        return Err(anyhow!("oracle did not read an entry UUID"));
    };
    Ok(Key::Ldap(Uuid::parse_str(id)?))
}

async fn bind(ldap: &mut Ldap, name: &str, password: &str) -> Result<()> {
    let result = ldap.simple_bind(&dn(name), password).await?.success()?;
    ensure!(result.refs.is_empty());
    Ok(())
}

fn dn(name: &str) -> String {
    format!("cn={name},{SUFFIX}")
}

fn person_dn(person: usize) -> String {
    format!("uid=p-{person},{SUFFIX}")
}

fn attributes(name: &str) -> Result<Attributes> {
    Attributes::new(name.as_bytes()).ok_or_else(|| anyhow!("invalid fixture label"))
}
