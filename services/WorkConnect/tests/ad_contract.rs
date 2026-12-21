//! Real `WorkConnect` protocol clients against a deterministic AD protocol peer.
//! The hosted k6 shard separately exercises Samba AD and shares the fault cases.
//! Only generated test identities and a private, ephemeral loopback listener are used.
use anyhow::{anyhow, ensure, Result};
use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};
use tempfile::TempDir;
use uuid::Uuid;
use work_connect_domain::{
    port::{Authenticator, Evidence},
    provisioning::{
        export_fingerprint, Attributes, Binding, ConfigRevision, DirectoryRevision, Edge, Entry,
        Epoch, GroupKey, Head, Issue, Key, PersonKey, Position, Scope, Snapshot, SourceKind,
    },
    Failure,
};
use work_connect_infra::{
    ActiveDirectory, CpuBudget, OpenLdapExport, RegistrationSecrets, SealedExport,
};
use zeroize::Zeroizing;

const BASE: &str = "dc=example,dc=org";

struct Peer {
    child: Child,
    files: TempDir,
    person: Uuid,
    reader: Uuid,
    password: String,
    export_password: String,
    seals: [Uuid; 2],
    primary: Uuid,
    team: Uuid,
}

impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn tls(root: &Path) -> Result<()> {
    let mut params = CertificateParams::new(Vec::new())?;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let key = KeyPair::generate()?;
    let ca = params.self_signed(&key)?;
    let pair = KeyPair::generate()?;
    let cert = CertificateParams::new(vec!["127.0.0.1".into()])?.signed_by(&pair, &ca, &key)?;
    fs::write(root.join("ca.crt"), ca.pem())?;
    fs::write(root.join("tls.crt"), cert.pem())?;
    fs::write(root.join("tls.key"), pair.serialize_pem())?;
    Ok(())
}

impl Peer {
    fn start() -> Result<Self> {
        let files = tempfile::tempdir()?;
        tls(files.path())?;
        let person = Uuid::new_v4();
        let reader = Uuid::new_v4();
        let primary = Uuid::new_v4();
        let team = Uuid::new_v4();
        let password = Uuid::new_v4().to_string();
        let export_password = Uuid::new_v4().to_string();
        let reader_password = Uuid::new_v4().to_string();
        let seals = [Uuid::new_v4(), Uuid::new_v4()];
        let seed = serde_json::json!({
            "person":person, "reader":reader, "primary":primary, "team":team,
            "password":password, "reader_password":reader_password,
            "replacement":Uuid::new_v4(), "seals":seals, "export_password":export_password
        });
        fs::write(files.path().join("seed.json"), serde_json::to_vec(&seed)?)?;
        fs::write(files.path().join("reader"), reader_password)?;
        let script =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ops/tests/k6/ci/ad_peer.py");
        let child = Command::new(if cfg!(windows) { "python" } else { "python3" })
            .current_dir(files.path())
            .args(["-I", "-B"])
            .arg(script)
            .arg("--loopback")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        Ok(Self {
            child,
            files,
            person,
            reader,
            password,
            export_password,
            seals,
            primary,
            team,
        })
    }

    fn address(&mut self) -> Result<String> {
        let output = self
            .child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("peer stdout"))?;
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            if BufReader::new(output).read_line(&mut line).is_ok() {
                let _ = sender.send(line.trim().parse::<u16>());
            }
        });
        let port = receiver.recv_timeout(Duration::from_secs(10))??;
        ensure!(port != 0, "missing loopback port");
        Ok(format!("ldaps://127.0.0.1:{port}"))
    }

    fn phase(&self, phase: &str) -> Result<()> {
        fs::write(self.files.path().join("phase"), phase)?;
        Ok(())
    }

    fn authenticator(&self, endpoint: &str) -> Result<ActiveDirectory> {
        use work_connect_configuration::{Config, Provider};

        // Validate the actual hosted provider template before invoking the
        // adapter. Only the ephemeral endpoint and mounted paths differ.
        let profile = include_str!("../../../ops/tests/k6/ci/config/ad-provider.toml.in")
            .replace("__AD_ENDPOINT__", endpoint)
            .replace("__AD_READER__", &self.reader.to_string());
        let mut config: Config = toml::from_str(include_str!("../config/example.toml"))?;
        let connection = &mut config.connections[0];
        connection.test_redirect_uri = Some(
            connection
                .redirect_uri
                .replace("/callback", "/test-callback"),
        );
        connection.provider = toml::from_str(&profile)?;
        config
            .validate()
            .map_err(|_| anyhow!("invalid hosted AD profile"))?;
        let Provider::AdDs {
            endpoint,
            people_dn,
            search_account_guid,
            ..
        } = config.connections.remove(0).provider
        else {
            return Err(anyhow!("expected an AD profile"));
        };
        Ok(ActiveDirectory::new(
            endpoint,
            people_dn,
            &self.files.path().join("ca.crt"),
            search_account_guid,
            self.files.path().join("reader"),
            CpuBudget::default(),
            &mut RegistrationSecrets::new()?,
        )?)
    }

    fn seal(&self, binding: Binding, revised: bool) -> SealedExport {
        let mut view = Snapshot::default();
        let person = PersonKey(binding.scope, Key::Ad(self.person));
        view.people.insert(
            person.clone(),
            Entry {
                attributes: Attributes::new(if revised { b"Sam" } else { b"Alex" }).unwrap(),
                active: Some(!revised),
            },
        );
        for (id, name) in [(self.primary, "Primary"), (self.team, "Research")] {
            let group = GroupKey(binding.scope, Key::Ad(id));
            view.groups
                .insert(group.clone(), Attributes::new(name.as_bytes()).unwrap());
            if !revised || id == self.primary {
                view.edges.insert(Edge(group, person.clone()));
            }
        }
        let position = Position(1 + u64::from(revised));
        SealedExport {
            binding,
            export_id: self.seals[usize::from(revised)],
            position,
            projection: export_fingerprint(binding, position, &view),
        }
    }
}

#[tokio::test]
async fn sign_in_rechecks_the_bound_identity_and_rejects_stale_reader_material() -> Result<()> {
    let mut peer = Peer::start()?;
    let endpoint = peer.address()?;
    let directory = peer.authenticator(&endpoint)?;
    let expected = format!("ad_ds:{}", peer.person);
    for (phase, login) in [("initial", "alex@example.org"), ("renamed", "sam")] {
        peer.phase(phase)?;
        let evidence = Evidence::Directory(login.into(), peer.password.clone());
        let subject = directory
            .authenticate(None, evidence)
            .await
            .map_err(|error| anyhow!("AD sign-in failed: {phase}, {error}"))?;
        ensure!(subject == expected, "identity changed: {phase}");
    }
    for phase in [
        "disabled",
        "mutable",
        "mismatch",
        "rechecked",
        "moved",
        "echo",
    ] {
        peer.phase(phase)?;
        let evidence = Evidence::Directory("sam".into(), peer.password.clone());
        ensure!(
            matches!(
                directory.authenticate(None, evidence).await,
                Err(Failure::Denied)
            ),
            "expected a closed identity denial: {phase}"
        );
    }
    peer.phase("recreated")?;
    let evidence = Evidence::Directory("sam".into(), peer.password.clone());
    ensure!(directory
        .authenticate(None, evidence)
        .await
        .is_ok_and(|s| s != expected));
    fs::write(peer.files.path().join("reader"), Uuid::new_v4().to_string())?;
    ensure!(
        directory.start("orion").await.is_err(),
        "reader rotation requires restart"
    );
    let events = fs::read_to_string(peer.files.path().join("events"))?;
    ensure!(events.lines().filter(|e| *e == "guid-changed").count() == 1);
    ensure!(!events.contains("unexpected-operation"));
    Ok(())
}

#[tokio::test]
async fn samba_requires_the_pinned_who_am_i_even_when_the_sid_matches() -> Result<()> {
    let mut peer = Peer::start()?;
    let endpoint = peer.address()?;
    let domain = work_connect_configuration::SambaDomain::try_from("EXAMPLE".to_owned())
        .map_err(|_| anyhow!("invalid test domain"))?;
    let directory = peer
        .authenticator(&endpoint)?
        .with_samba_domain(Some(domain));
    let expected = format!("ad_ds:{}", peer.person);
    for phase in [
        "samba-valid",
        "samba-domain",
        "samba-account",
        "samba-oid",
        "samba-unnamed",
        "samba-valid",
    ] {
        peer.phase(phase)?;
        let evidence = Evidence::Directory("sam".into(), peer.password.clone());
        let result = directory.authenticate(None, evidence).await;
        if phase == "samba-valid" {
            ensure!(
                result.is_ok_and(|value| value == expected),
                "control failed"
            );
        } else {
            ensure!(matches!(result, Err(Failure::Denied)), "bad proof: {phase}");
        }
    }
    let events = fs::read_to_string(peer.files.path().join("events"))?;
    ensure!(!events.contains("unexpected-operation"));
    Ok(())
}

#[tokio::test]
async fn sealed_export_restarts_without_publishing_a_partial_membership_change() -> Result<()> {
    let mut peer = Peer::start()?;
    let binding = Binding {
        scope: Scope {
            organization: Uuid::new_v4(),
            population: Uuid::new_v4(),
            source: Uuid::new_v4(),
        },
        kind: SourceKind::Ad,
        fingerprint: [4; 32],
        epoch: Epoch(1),
        config: ConfigRevision(1),
        enabled: true,
    };
    let reader = OpenLdapExport::new(
        binding,
        peer.address()?.parse()?,
        BASE.into(),
        format!("cn=reader,{BASE}"),
        Zeroizing::new(peer.export_password.clone()),
        &fs::read(peer.files.path().join("ca.crt"))?,
    )
    .map_err(|_| anyhow!("export setup"))?;
    let head = Head {
        binding,
        cursor: Position(0),
        revision: DirectoryRevision(0),
        needs_cut: true,
    };
    let original = reader
        .read(head, &peer.seal(binding, false))
        .await
        .map_err(|e| anyhow!("initial: {e:?}"))?;
    ensure!(original.snapshot.edges.len() == 2);
    let head = Head {
        cursor: Position(1),
        revision: DirectoryRevision(1),
        ..head
    };
    let seal = peer.seal(binding, true);
    peer.phase("interrupted")?;
    ensure!(matches!(
        reader.read(head, &seal).await,
        Err(Issue::Interrupted)
    ));
    peer.phase("resumed")?;
    let next = reader
        .read(head, &seal)
        .await
        .map_err(|e| anyhow!("revised: {e:?}"))?;
    let person = PersonKey(binding.scope, Key::Ad(peer.person));
    ensure!(original.snapshot.people[&person].active == Some(true));
    ensure!(next.snapshot.people[&person].active == Some(false));
    ensure!(next.snapshot.edges.len() == 1);
    ensure!(next.snapshot.edges.contains(&Edge(
        GroupKey(binding.scope, Key::Ad(peer.primary)),
        person
    )));
    ensure!(!fs::read_to_string(peer.files.path().join("events"))?.contains("unexpected-operation"));
    Ok(())
}
