//! A scripted LDAPS exporter, independent of Microsoft deployment evidence.
//! Complete the real bind, seal, paged reads, range continuation and final seal.
use super::{entry_with_id, field, scope, sid};
use crate::directory::openldap_export::{OpenLdapExport, SealedExport};
use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
use rustls::{pki_types::PrivatePkcs8KeyDer, ServerConfig};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::{server::TlsStream, TlsAcceptor};
use uuid::Uuid;
use work_connect_domain::provisioning::{
    export_fingerprint, Attributes, Binding, ConfigRevision, DirectoryRevision, Edge, Entry, Epoch,
    GroupKey, Head, Issue, Key, PersonKey, Position, Snapshot, SourceKind,
};
use zeroize::Zeroizing;

const BASE: &str = "DC=example";
const TEAM: &str = "CN=Team,DC=example";

fn tls() -> (String, TlsAcceptor) {
    let mut params = CertificateParams::new(Vec::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let root = KeyPair::generate().unwrap();
    let ca = params.self_signed(&root).unwrap();
    let pair = KeyPair::generate().unwrap();
    let cert = CertificateParams::new(vec!["127.0.0.1".into()])
        .unwrap()
        .signed_by(&pair, &ca, &root)
        .unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.der().clone()],
        PrivatePkcs8KeyDer::from(pair.serialize_der()).into(),
    )
    .unwrap();
    (ca.pem(), TlsAcceptor::from(Arc::new(config)))
}

async fn request(connection: &mut TlsStream<TcpStream>, id: u8, matchers: &[&[u8]]) {
    assert_eq!(connection.read_u8().await.unwrap(), 0x30);
    let length = match connection.read_u8().await.unwrap() {
        short @ 0..=127 => usize::from(short),
        0x81 => usize::from(connection.read_u8().await.unwrap()),
        0x82 => usize::from(connection.read_u16().await.unwrap()),
        _ => panic!("unexpected fixture request length"),
    };
    assert!(length <= 4096);
    let mut data = Zeroizing::new(vec![0; length]);
    connection.read_exact(&mut data).await.unwrap();
    assert!(data.starts_with(&[2, 1, id]));
    for matcher in matchers {
        assert!(
            data.windows(matcher.len()).any(|part| part == *matcher),
            "search shape at {id}"
        );
    }
}

fn done(id: u8, paged: bool) -> Vec<u8> {
    let mut payload = field(2, &[id]);
    payload.extend(field(
        if id == 1 { 0x61 } else { 0x65 },
        &[10, 1, 0, 4, 0, 4, 0],
    ));
    if paged {
        let control = [
            field(4, b"1.2.840.113556.1.4.319"),
            field(4, &field(0x30, &[2, 1, 0, 4, 0])),
        ]
        .concat();
        payload.extend(field(0xa0, &field(0x30, &control)));
    }
    field(0x30, &payload)
}

fn user(name: &str, id: u32, flag: &[u8]) -> Vec<u8> {
    entry_with_id(
        3,
        &format!("CN={name},{BASE}"),
        &[
            ("objectGUID", &Uuid::from_u128(u128::from(id)).to_bytes_le()),
            ("objectSid", &sid(id)),
            ("userAccountControl", flag),
            ("primaryGroupID", b"513"),
            ("cn", name.as_bytes()),
        ],
    )
}

async fn exporter(listener: TcpListener, acceptor: TlsAcceptor, marker: Uuid, changed: bool) {
    let mut tls = acceptor
        .accept(listener.accept().await.unwrap().0)
        .await
        .unwrap();
    request(&mut tls, 1, &[b"CN=Reader,DC=example"]).await;
    tls.write_all(&done(1, false)).await.unwrap();
    let seal = |id| {
        [
            entry_with_id(id, BASE, &[("description", marker.to_string().as_bytes())]),
            done(id, false),
        ]
        .concat()
    };
    request(&mut tls, 2, &[b"description"]).await;
    tls.write_all(&seal(2)).await.unwrap();
    request(
        &mut tls,
        3,
        &[
            b"objectCategory",
            b"person",
            b"primaryGroupID",
            b"userAccountControl",
        ],
    )
    .await;
    tls.write_all(
        &[
            user("Pat", 1024, b"512"),
            user("Jo", 1025, b"514"),
            done(3, true),
        ]
        .concat(),
    )
    .await
    .unwrap();
    request(
        &mut tls,
        4,
        &[b"objectClass", b"group", b"member;range=0-*"],
    )
    .await;
    let primary = entry_with_id(
        4,
        "CN=Primary,DC=example",
        &[
            ("objectGUID", &Uuid::from_u128(21).to_bytes_le()),
            ("objectSid", &sid(513)),
            ("cn", b"Primary"),
        ],
    );
    let group = entry_with_id(
        4,
        TEAM,
        &[
            ("objectGUID", &Uuid::from_u128(22).to_bytes_le()),
            ("objectSid", &sid(514)),
            ("cn", b"Team"),
            ("member;range=0-0", b"CN=Pat,DC=example"),
        ],
    );
    tls.write_all(&[primary, group, done(4, true)].concat())
        .await
        .unwrap();
    request(
        &mut tls,
        5,
        &[
            b"distinguishedName",
            TEAM.as_bytes(),
            b"member;range=1-*",
            b"objectGUID",
        ],
    )
    .await;
    let guid = Uuid::from_u128(if changed { 23 } else { 22 });
    let tail = entry_with_id(
        5,
        TEAM,
        &[
            ("objectGUID", &guid.to_bytes_le()),
            ("member;range=1-*", b"CN=Jo,DC=example"),
        ],
    );
    tls.write_all(&[tail, done(5, false)].concat())
        .await
        .unwrap();
    if !changed {
        request(&mut tls, 6, &[b"description"]).await;
        tls.write_all(&seal(6)).await.unwrap();
    }
}

fn expected() -> Snapshot {
    let mut data = Snapshot::default();
    for (id, name) in [(21, "Primary"), (22, "Team")] {
        data.groups.insert(
            GroupKey(scope(), Key::Ad(Uuid::from_u128(id))),
            Attributes::new(name.as_bytes()).unwrap(),
        );
    }
    for (id, name, active) in [(1024, "Pat", true), (1025, "Jo", false)] {
        let person = PersonKey(scope(), Key::Ad(Uuid::from_u128(id)));
        data.people.insert(
            person.clone(),
            Entry {
                attributes: Attributes::new(name.as_bytes()).unwrap(),
                active: Some(active),
            },
        );
        for key in data.groups.keys() {
            data.edges.insert(Edge(key.clone(), person.clone()));
        }
    }
    data
}

#[tokio::test]
async fn ranged_groups_and_primary_membership_require_the_exact_sealed_guid() {
    let binding = Binding {
        scope: scope(),
        kind: SourceKind::Ad,
        fingerprint: [4; 32],
        epoch: Epoch(1),
        config: ConfigRevision(1),
        enabled: true,
    };
    let head = Head {
        binding,
        cursor: Position(0),
        revision: DirectoryRevision(0),
        needs_cut: true,
    };
    let data = expected();
    let manifest = SealedExport {
        binding,
        export_id: Uuid::new_v4(),
        position: Position(1),
        projection: export_fingerprint(binding, Position(1), &data),
    };
    for changed in [false, true] {
        let (ca, acceptor) = tls();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("ldaps://{}", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        let reader = OpenLdapExport::new(
            binding,
            endpoint,
            BASE.into(),
            "CN=Reader,DC=example".into(),
            Zeroizing::new(Uuid::new_v4().to_string()),
            ca.as_bytes(),
        )
        .unwrap();
        let task = exporter(listener, acceptor, manifest.export_id, changed);
        let result = tokio::time::timeout(Duration::from_secs(8), async {
            let (result, ()) = tokio::join!(reader.read(head, &manifest), task);
            result
        })
        .await
        .unwrap();
        if changed {
            assert!(matches!(result, Err(Issue::Proof)));
        } else {
            assert_eq!(result.unwrap().snapshot, data);
        }
    }
}
