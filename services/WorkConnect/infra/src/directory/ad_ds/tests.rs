use super::{
    account_sid, check_response, filter, guid, password, Failure, Principal, ReaderChecks,
};
use ldap3::{
    asn1::{StructureTag, TagClass, PL},
    ResultEntry,
};
use uuid::Uuid;

const SID: [u8; 28] = [
    1, 5, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 232, 3, 0, 0,
];

fn bytes(value: &[u8]) -> StructureTag {
    StructureTag {
        class: TagClass::Universal,
        id: 4,
        payload: PL::P(value.to_vec()),
    }
}

fn row(dn: &[u8], attrs: Vec<StructureTag>) -> ResultEntry {
    ResultEntry::new(StructureTag {
        class: TagClass::Application,
        id: 4,
        payload: PL::C(vec![bytes(dn), sequence(16, attrs)]),
    })
}

fn field(name: &[u8], values: Vec<StructureTag>) -> StructureTag {
    sequence(16, vec![bytes(name), sequence(17, values)])
}

#[test]
fn samba_requires_both_the_pinned_name_and_the_session_user() -> Result<(), Failure> {
    use super::{
        samba::{verify_name, verify_user_sid},
        SambaDomain,
    };

    let domain = SambaDomain::try_from("ORION".to_owned()).map_err(|_| Failure::Denied)?;
    let entry = |account: &[u8]| {
        row(
            b"CN=Alex,OU=People,DC=example",
            vec![
                field(b"objectGUID", vec![bytes(b"abcdefghijklmnop")]),
                field(b"objectSid", vec![bytes(&SID)]),
                field(b"sAMAccountName", vec![bytes(account)]),
            ],
        )
    };
    let user = Principal::decode(&entry(b"alex"), true)?;
    let oid = Some(super::samba::WHO_AM_I);
    verify_name(&user, &domain, oid, Some(b"u:ORION\\alex"))?;
    for wrong in [None, Some(""), Some("1.3.6.1.4.1.4203.1.11.30")] {
        assert!(verify_name(&user, &domain, wrong, Some(b"u:ORION\\alex")).is_err());
    }
    assert!(Principal::decode(&entry(b"alex"), false).is_err());
    for bad in [b"".as_slice(), b"X\\alex", b"\xff", b"alex\0", b"alex "] {
        assert!(Principal::decode(&entry(bad), true).is_err());
    }
    for wrong in [
        None,
        Some(b"u:NOVA\\alex".as_slice()),
        Some(b"u:ORION\\sam"),
        Some(b"u:ORION\\alex\0"),
        Some(b"u:S-1-5-21-1-2-3-1000"),
    ] {
        assert!(verify_name(&user, &domain, oid, wrong).is_err());
    }
    let renamed = Principal::decode(&entry(b"sam"), true)?;
    assert!(user.subject(&renamed).is_err());
    assert_eq!(user.subject(&user)?, renamed.subject(&renamed)?);

    let mut other = SID;
    other[24] += 1;
    let tokens = |values| field(b"tokenGroups", values);
    let proof = || tokens(vec![bytes(&SID), bytes(&other)]);
    verify_user_sid(&row(b"", vec![proof()]), &user.sid)?;
    for bad in [
        ResultEntry::new(StructureTag {
            class: TagClass::Application,
            id: 4,
            payload: PL::C(vec![bytes(b"")]),
        }),
        row(b"", vec![sequence(16, vec![bytes(b"tokenGroups")])]),
        row(b"CN=Alex", vec![proof()]),
        row(b"", vec![tokens(vec![bytes(&other), bytes(&SID)])]),
        row(b"", vec![tokens(vec![])]),
        row(b"", vec![tokens(vec![bytes(&SID[..27])])]),
        row(b"", vec![proof(), proof()]),
        row(
            b"",
            vec![field(b"tokenGroups;range=0-*", vec![bytes(&SID)])],
        ),
    ] {
        assert!(verify_user_sid(&bad, &user.sid).is_err());
    }
    Ok(())
}

fn sequence(id: u64, fields: Vec<StructureTag>) -> StructureTag {
    StructureTag {
        class: TagClass::Universal,
        id,
        payload: PL::C(fields),
    }
}

#[test]
fn wire_entry_requires_both_single_valued_attributes_and_no_referral() -> Result<(), Failure> {
    let response = |id, attributes| {
        ResultEntry::new(StructureTag {
            class: TagClass::Application,
            id,
            payload: PL::C(vec![
                bytes(b"CN=Alex,OU=People,DC=test"),
                sequence(16, attributes),
            ]),
        })
    };
    let attribute = |name: &[u8], values| sequence(16, vec![bytes(name), sequence(17, values)]);
    let sid = || attribute(b"objectSid", vec![bytes(&SID)]);
    let value = || bytes(b"abcdefghijklmnop");
    let id = || attribute(b"objectGUID", vec![value()]);
    let selected = Principal::decode(&response(4, vec![sid(), id()]), false)?;
    assert_eq!(selected.guid, guid(b"abcdefghijklmnop")?);
    selected.verify(Some(b"u:S-1-5-21-1-2-3-1000"))?;
    for rejected in [
        response(19, vec![id(), sid()]),
        response(25, vec![id(), sid()]),
        response(4, vec![id()]),
        response(4, vec![id(), id()]),
        response(4, vec![id(), sid(), id()]),
        response(4, vec![sid(), attribute(b"objectGUID", vec![])]),
        response(
            4,
            vec![sid(), attribute(b"objectGUID", vec![value(), value()])],
        ),
        response(
            4,
            vec![id(), attribute(b"objectSid;range=0-0", vec![bytes(&SID)])],
        ),
    ] {
        assert!(Principal::decode(&rejected, false).is_err());
    }
    Ok(())
}

#[test]
fn binary_guid_is_mixed_endian_even_if_it_is_valid_utf8() -> Result<(), Failure> {
    let id = guid(b"abcdefghijklmnop")?;
    assert_eq!(
        id.braced().to_string(),
        "{64636261-6665-6867-696a-6b6c6d6e6f70}"
    );
    assert_eq!(guid(&[255; 16])?, Uuid::from_u128(u128::MAX));
    for bad in [&[0; 16][..], &[1; 15], &[1; 17], id.to_string().as_bytes()] {
        assert!(guid(bad).is_err());
    }
    Ok(())
}

#[test]
fn authenticated_sid_and_both_searches_must_agree() -> Result<(), Failure> {
    let original = Principal {
        guid: guid(b"abcdefghijklmnop")?,
        sid: account_sid(&SID)?,
        samba_account: None,
    };
    original.verify(Some(b"u:S-1-5-21-1-2-3-1000"))?;
    for wrong in [
        None,
        Some(&b""[..]),
        Some(b"u:EXAMPLE\\alex"),
        Some(b"dn:CN=alex"),
        Some(b"u:S-1-5-21-1-2-3-1001"),
        Some(b"u:S-1-5-21-1-2-3-1000\0"),
    ] {
        assert!(original.verify(wrong).is_err());
    }
    assert_eq!(
        original.subject(&original)?,
        "ad_ds:64636261-6665-6867-696a-6b6c6d6e6f70"
    );
    let mut changed = Principal {
        guid: Uuid::from_u128(1),
        sid: original.sid.clone(),
        samba_account: None,
    };
    assert!(original.subject(&changed).is_err());
    changed.guid = original.guid;
    changed.sid.push('1');
    assert!(original.subject(&changed).is_err());
    for index in [0, 1, 7, 8] {
        let mut bad = SID;
        bad[index] = 0;
        assert!(account_sid(&bad).is_err());
    }
    assert!(account_sid(&SID[..27]).is_err());
    Ok(())
}

#[test]
fn login_has_only_two_literal_equality_matches() -> Result<(), Failure> {
    for login in ["alex", "alex@example.org", r"a*)(x=*\"] {
        let query = filter(login)?;
        assert!(ldap3::parse_filter(&query).is_ok());
        assert!(query.contains("(objectCategory=person)(objectClass=user)"));
        assert!(query.contains("(sAMAccountType=805306368)"));
        assert!(query.contains("(!(userAccountControl:1.2.840.113556.1.4.803:=2))"));
        let literal = if login.starts_with("alex") {
            login
        } else {
            r"a\2a\29\28x=\2a\5c"
        };
        assert!(query.contains(&format!(
            "(|(userPrincipalName={literal})(sAMAccountName={literal}))"
        )));
    }
    for invalid in ["", " ", " alex", "alex\0", &"x".repeat(257)] {
        assert!(filter(invalid).is_err());
    }
    Ok(())
}

#[test]
fn partial_search_referrals_and_unavailable_are_never_success() {
    assert!(check_response(0, false).is_ok());
    assert!(check_response(0, true).is_err());
    for code in [3, 4, 9, 10, 11, 49] {
        assert!(matches!(check_response(code, false), Err(Failure::Denied)));
    }
    for code in [51, 52] {
        assert!(matches!(
            check_response(code, false),
            Err(Failure::Unavailable)
        ));
    }
}

#[test]
fn saturated_reader_preserves_peer_capacity_and_releases_both_slots() -> Result<(), Failure> {
    let first = ReaderChecks::new();
    let second = ReaderChecks::new();
    let third = ReaderChecks::new();
    let permit = first.acquire()?;
    let _other = first.acquire()?;
    assert!(matches!(first.acquire(), Err(Failure::Unavailable)));
    let _peer = second.acquire()?;
    let _another = second.acquire()?;
    assert!(matches!(third.acquire(), Err(Failure::Unavailable)));
    drop(permit);
    drop(first.acquire()?);
    drop(third.acquire()?);
    Ok(())
}

#[test]
fn managed_secret_is_bounded_and_only_one_line_ending_is_removed() {
    let value = "x".repeat(32);
    assert!(password(format!("{value}\r\n")).is_ok_and(|s| s == value));
    for bad in [
        String::new(),
        " ".repeat(32),
        format!("{value}\n\n"),
        "x".repeat(4097),
    ] {
        assert!(password(bad).is_err());
    }
}
