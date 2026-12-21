//! Interoperability with existing immutable Hive records and their Transit context.
use tenant_vault::{DataKey, RecordId, TenantAuthority, VaultError, VerifiedTenantCap};
use uuid::Uuid;
use zeroize::Zeroizing;

struct ApprovedProject(Option<Uuid>);

impl TenantAuthority for ApprovedProject {
    fn current_owner(&self) -> Option<Uuid> {
        self.0
    }
}

const fn record() -> RecordId<'static> {
    RecordId {
        organization: Uuid::from_bytes([1; 16]),
        object: Uuid::from_bytes([2; 16]),
        record: Uuid::from_bytes([3; 16]),
        reference: Uuid::from_bytes([4; 16]),
        revision: 5,
        purpose: "attachment_chunk",
    }
}

fn approved() -> VerifiedTenantCap<ApprovedProject> {
    let owner = record().organization;
    VerifiedTenantCap::verify(&ApprovedProject(Some(owner)), owner).unwrap()
}

#[test]
fn absent_or_foreign_ownership_never_grants_a_binding() {
    let owner = record().organization;
    for resolved in [None, Some(Uuid::nil()), Some(Uuid::new_v4())] {
        assert!(matches!(
            VerifiedTenantCap::verify(&ApprovedProject(resolved), owner),
            Err(VaultError::Denied)
        ));
    }
    assert!(VerifiedTenantCap::verify(&ApprovedProject(Some(Uuid::nil())), Uuid::nil()).is_err());
    let foreign = RecordId {
        organization: Uuid::new_v4(),
        ..record()
    };
    assert!(matches!(approved().bind(foreign), Err(VaultError::Denied)));
}

#[test]
fn hive_v1_context_is_stable_and_all_record_fields_authenticate() {
    let id = record();
    let binding = approved().bind(id).unwrap();
    // Independent SHA-256 vector for the v1 protocol, including the JSON string quotes.
    assert_eq!(
        binding.context(),
        &[
            0x75, 0xa6, 0x1d, 0xba, 0xdb, 0xbe, 0xd0, 0x62, 0x39, 0xee, 0x6b, 0x33, 0x6c, 0x28,
            0xd1, 0x7b, 0xec, 0x1d, 0x76, 0xde, 0x58, 0x29, 0x3f, 0x22, 0x0d, 0xc7, 0x00, 0x78,
            0x72, 0xf7, 0xea, 0x2f,
        ]
    );
    let key: DataKey = Zeroizing::new([7; 32]);
    let sealed = binding.seal(&key, b"synthetic record").unwrap();
    let open = |candidate: RecordId<'_>| {
        let owner = ApprovedProject(Some(candidate.organization));
        VerifiedTenantCap::verify(&owner, candidate.organization)?
            .bind(candidate)?
            .open(&key, &sealed.nonce, &sealed.ciphertext)
    };
    assert!(matches!(open(id), Ok(v) if v.as_slice() == b"synthetic record"));
    let other = Uuid::new_v4();
    for changed in [
        RecordId {
            organization: other,
            ..id
        },
        RecordId {
            object: other,
            ..id
        },
        RecordId {
            record: other,
            ..id
        },
        RecordId {
            reference: other,
            ..id
        },
        RecordId { revision: 6, ..id },
        RecordId {
            purpose: "message",
            ..id
        },
    ] {
        assert!(matches!(open(changed), Err(VaultError::Integrity)));
    }
}

#[test]
fn invalid_shapes_and_failed_authentication_release_no_data() {
    let id = record();
    for changed in [
        RecordId {
            object: Uuid::nil(),
            ..id
        },
        RecordId {
            record: Uuid::nil(),
            ..id
        },
        RecordId {
            reference: Uuid::nil(),
            ..id
        },
        RecordId { revision: -1, ..id },
        RecordId { purpose: "", ..id },
        RecordId {
            purpose: "not canonical",
            ..id
        },
    ] {
        assert!(approved().bind(changed).is_err());
    }
    let key = Zeroizing::new([1; 32]);
    for length in [0, 65_537] {
        let result = approved().bind(id).unwrap().seal(&key, &vec![0; length]);
        assert!(matches!(result, Err(VaultError::Limit)));
    }
    let mut sealed = approved().bind(id).unwrap().seal(&key, &[0; 1]).unwrap();
    let open = |nonce: &[u8], data: &[u8]| approved().bind(id).unwrap().open(&key, nonce, data);
    assert!(open(&[0; 11], &sealed.ciphertext).is_err());
    assert!(open(&sealed.nonce, &[0; 16]).is_err());
    assert!(open(&sealed.nonce, &vec![0; 65_553]).is_err());
    sealed.ciphertext[0] ^= 1;
    assert!(matches!(
        open(&sealed.nonce, &sealed.ciphertext),
        Err(VaultError::Integrity)
    ));
}
