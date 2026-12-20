//! Representative AD entries exercise the actual bounded BER decoder. Live DC
//! qualification is independent of these inputs.
use super::{group_page, person, Groups, People, GROUP_FIELDS, USER_FIELDS};
use crate::directory::openldap_export::wire::{search_response, Record, SearchResponse};
use ldap_client_proto::MessageId;
use uuid::Uuid;
use work_connect_domain::provisioning::{Issue, Key, Scope, Snapshot};

mod ldaps;

fn field(tag: u8, data: &[u8]) -> Vec<u8> {
    let len = u16::try_from(data.len()).expect("small fixture");
    let mut buffer = vec![tag];
    match len {
        0..=127 => buffer.push(len.to_be_bytes()[1]),
        128..=255 => buffer.extend_from_slice(&[0x81, len.to_be_bytes()[1]]),
        _ => {
            buffer.push(0x82);
            buffer.extend_from_slice(&len.to_be_bytes());
        }
    }
    buffer.extend_from_slice(data);
    buffer
}

fn entry(dn: &str, values: &[(&str, &[u8])]) -> Vec<u8> {
    entry_with_id(1, dn, values)
}

fn entry_with_id(id: u8, dn: &str, values: &[(&str, &[u8])]) -> Vec<u8> {
    let mut attributes = Vec::new();
    for (name, value) in values {
        let pair = [field(4, name.as_bytes()), field(0x31, &field(4, value))].concat();
        attributes.extend(field(0x30, &pair));
    }
    let body = [field(4, dn.as_bytes()), field(0x30, &attributes)].concat();
    field(0x30, &[field(2, &[id]), field(0x64, &body)].concat())
}

fn decode<'a>(frame: &'a [u8], allowed: &[&'static str]) -> Result<Record<'a>, Issue> {
    let SearchResponse::Entry(row) = search_response(frame, MessageId::FIRST, allowed, true)?
    else {
        return Err(Issue::Missing);
    };
    Ok(row)
}

fn sid(rid: u32) -> Vec<u8> {
    let mut bytes = vec![1, 5, 0, 0, 0, 0, 0, 5];
    for value in [21, 10, 20, 30, rid] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

fn scope() -> Scope {
    Scope {
        organization: Uuid::from_u128(1),
        population: Uuid::from_u128(2),
        source: Uuid::from_u128(3),
    }
}

fn user(name: &str, flags: &[u8]) -> Vec<u8> {
    let guid = Uuid::from_u128(0x1122_3344_5566_7788_99aa_bbcc_ddee_ff01);
    entry(
        &format!("CN={name},DC=example"),
        &[
            ("objectGUID", &guid.to_bytes_le()),
            ("objectSid", &sid(1024)),
            ("userAccountControl", flags),
            ("primaryGroupID", b"513"),
            ("cn", name.as_bytes()),
        ],
    )
}

#[test]
fn binary_identity_survives_rename_and_explicit_disable() -> Result<(), Issue> {
    let first = person(&decode(&user("Pat", b"512"), &USER_FIELDS)?, scope())?;
    let second = person(&decode(&user("Casey", b"514"), &USER_FIELDS)?, scope())?;
    assert_eq!(first.key, second.key);
    assert_eq!(
        first.key.1,
        Key::Ad(Uuid::from_u128(0x1122_3344_5566_7788_99aa_bbcc_ddee_ff01))
    );
    assert_ne!(first.entry.attributes, second.entry.attributes);
    assert_eq!(first.entry.active, Some(true));
    assert_eq!(second.entry.active, Some(false));
    assert_eq!(second.primary, "S-1-5-21-10-20-30-513");
    for invalid in [b"0".as_slice(), b"4096", b"-1", b"0512", b"512 "] {
        assert!(person(&decode(&user("Pat", invalid), &USER_FIELDS)?, scope()).is_err());
    }
    Ok(())
}

#[test]
fn ranges_require_continuity_count_and_a_final_marker() -> Result<(), Issue> {
    let page = |range: &str, start| {
        let bytes = entry("CN=Team,DC=example", &[(range, b"CN=Pat,DC=example")]);
        group_page(&decode(&bytes, &GROUP_FIELDS)?, start)
    };
    assert_eq!(page("member;range=0-0", 0)?.next, Some(1));
    assert_eq!(page("member;range=1-*", 1)?.next, None);
    for (range, start) in [
        ("member;range=0-1", 0),
        ("member;range=2-*", 1),
        ("member;range=0-*", 1),
        ("member;range=x-*", 0),
        ("member", 1),
    ] {
        assert!(page(range, start).is_err());
    }
    Ok(())
}

#[test]
fn primary_group_is_an_edge_and_unknown_or_nested_targets_stop_publication() -> Result<(), Issue> {
    let mut view = Snapshot::default();
    let mut people = People::default();
    let mut groups = Groups::default();
    let mut count = 0;
    people.add(
        &decode(&user("Pat", b"512"), &USER_FIELDS)?,
        scope(),
        &mut view,
        &mut count,
    )?;
    assert_eq!(
        people.primary_edges(&groups, &mut view),
        Err(Issue::Missing)
    );
    let bytes = entry(
        "CN=Team,DC=example",
        &[
            ("objectGUID", &Uuid::from_u128(11).to_bytes_le()),
            ("objectSid", &sid(513)),
            ("cn", b"Team"),
        ],
    );
    groups.add(
        &decode(&bytes, &GROUP_FIELDS)?,
        scope(),
        &mut view,
        &mut count,
    )?;
    people.primary_edges(&groups, &mut view)?;
    assert_eq!(view.edges.len(), 1);
    let group = view.groups.keys().next().ok_or(Issue::Missing)?.clone();
    assert_eq!(
        people.edge(&groups, &mut view, &group, "CN=Team,DC=example"),
        Err(Issue::Nested)
    );
    assert_eq!(
        people.edge(&groups, &mut view, &group, "CN=Absent,DC=example"),
        Err(Issue::Missing)
    );
    Ok(())
}
