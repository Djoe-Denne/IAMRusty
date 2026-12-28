//! Formal verification harnesses for `crates/tenant-vault` (STORY-040.07 / ADR 0511 Pillar 4.4).
//!
//! Verification is split across three complementary layers:
//! 1. Deductive SMT non-interference proofs for `Verus` + Z3 in
//!    `crates/tenant-vault/verus/non_interference.rs`, executed directly by `verus`
//!    in Linux CI (`supply-chain.yml` -> `formal-verification`) alongside live
//!    negative-mutation proofs that breaking the org guard fails Z3.
//! 2. Bounded model-checking harnesses for `Kani` + CBMC (`#[cfg(kani)]` below),
//!    executed directly on this crate via `cargo kani` in Linux CI.
//! 3. Executable adversarial non-interference unit tests (`#[cfg(test)]` below)
//!    proving that even a total PostgreSQL RLS bypass returning Tenant B's raw
//!    ciphertext row fails `AES-256-GCM` authentication under Tenant A's
//!    `VerifiedTenantCap<A>`.

#[cfg(kani)]
mod kani_harnesses {
    use crate::transaction::is_allowed_rls_setting;
    use crate::{
        RecordId, TenantAuthority, UserAuthority, VaultError, VerifiedTenantCap, VerifiedUserCap,
    };
    use uuid::Uuid;

    struct SymbolicAuthority(Option<Uuid>);

    impl TenantAuthority for SymbolicAuthority {
        fn current_owner(&self) -> Option<Uuid> {
            self.0
        }
    }

    impl UserAuthority for SymbolicAuthority {
        fn current_user(&self) -> Option<Uuid> {
            self.0
        }
    }

    #[kani::proof]
    fn verify_tenant_cap_rejects_nil_and_mismatched_owner() {
        let has_auth: bool = kani::any();
        let a_bytes: [u8; 16] = kani::any();
        let b_bytes: [u8; 16] = kani::any();
        let org_a = Uuid::from_bytes(a_bytes);
        let org_b = Uuid::from_bytes(b_bytes);
        let auth = SymbolicAuthority(has_auth.then_some(org_a));

        let res = VerifiedTenantCap::verify(&auth, org_b);
        if !has_auth || org_b.is_nil() || org_a != org_b {
            assert_eq!(res.err(), Some(VaultError::Denied));
        } else {
            assert!(res.is_ok());
        }
    }

    #[kani::proof]
    fn verify_user_cap_rejects_nil_and_mismatched_user() {
        let has_auth: bool = kani::any();
        let a_bytes: [u8; 16] = kani::any();
        let b_bytes: [u8; 16] = kani::any();
        let user_a = Uuid::from_bytes(a_bytes);
        let user_b = Uuid::from_bytes(b_bytes);
        let auth = SymbolicAuthority(has_auth.then_some(user_a));

        let res = VerifiedUserCap::verify(&auth, user_b);
        if !has_auth || user_b.is_nil() || user_a != user_b {
            assert_eq!(res.err(), Some(VaultError::Denied));
        } else {
            assert!(res.is_ok());
        }
    }

    #[kani::proof]
    #[kani::unwind(70)]
    fn verify_bound_record_forbids_cross_tenant_aad_binding() {
        let a_bytes: [u8; 16] = kani::any();
        let b_bytes: [u8; 16] = kani::any();
        let org_a = Uuid::from_bytes(a_bytes);
        let org_b = Uuid::from_bytes(b_bytes);
        kani::assume(!org_a.is_nil() && !org_b.is_nil() && org_a != org_b);

        let auth = SymbolicAuthority(Some(org_a));
        let cap = VerifiedTenantCap::verify(&auth, org_a).expect("valid cap");
        let foreign_record = RecordId {
            organization: org_b,
            object: Uuid::from_bytes([1; 16]),
            record: Uuid::from_bytes([2; 16]),
            reference: Uuid::from_bytes([3; 16]),
            revision: 1,
            purpose: "connector_secret",
        };
        assert_eq!(
            cap.validate_record(&foreign_record).err(),
            Some(VaultError::Denied)
        );
    }

    #[kani::proof]
    #[kani::unwind(70)]
    fn verify_bound_record_rejects_malformed_record_fields() {
        let org_bytes: [u8; 16] = kani::any();
        let org = Uuid::from_bytes(org_bytes);
        kani::assume(!org.is_nil());

        let invalid_case: u8 = kani::any();
        kani::assume(invalid_case < 5);

        let auth = SymbolicAuthority(Some(org));
        let cap = VerifiedTenantCap::verify(&auth, org).expect("valid cap");
        let valid_id = Uuid::from_bytes([7; 16]);
        let record = match invalid_case {
            0 => RecordId {
                organization: org,
                object: Uuid::nil(),
                record: valid_id,
                reference: valid_id,
                revision: 1,
                purpose: "connector_secret",
            },
            1 => RecordId {
                organization: org,
                object: valid_id,
                record: Uuid::nil(),
                reference: valid_id,
                revision: 1,
                purpose: "connector_secret",
            },
            2 => RecordId {
                organization: org,
                object: valid_id,
                record: valid_id,
                reference: Uuid::nil(),
                revision: 1,
                purpose: "connector_secret",
            },
            3 => {
                let neg_rev: i64 = kani::any();
                kani::assume(neg_rev < 0);
                RecordId {
                    organization: org,
                    object: valid_id,
                    record: valid_id,
                    reference: valid_id,
                    revision: neg_rev,
                    purpose: "connector_secret",
                }
            }
            _ => RecordId {
                organization: org,
                object: valid_id,
                record: valid_id,
                reference: valid_id,
                revision: 1,
                purpose: "BAD\"PURPOSE",
            },
        };
        assert_eq!(
            cap.validate_record(&record).err(),
            Some(VaultError::Integrity)
        );
    }

    #[kani::proof]
    #[kani::unwind(32)]
    fn verify_rls_setting_allowlist_rejects_unknown_keys_and_blank_values() {
        let idx: u8 = kani::any();
        kani::assume(idx < 6);
        let candidate = match idx {
            0 => "app.current_org_id",
            1 => "app.current_user_id",
            2 => "role",
            3 => "search_path",
            4 => "app.current_org_id; DROP TABLE projects",
            _ => "",
        };
        let blank: bool = kani::any();
        let value = if blank { "   " } else { "tenant-value" };
        let allowed = is_allowed_rls_setting(candidate, value);
        if blank || idx >= 2 {
            assert!(!allowed);
        } else {
            assert!(allowed);
        }
    }
}

#[cfg(test)]
mod adversarial_non_interference_tests {
    use crate::transaction::is_allowed_rls_setting;
    use crate::{DataKey, RecordId, TenantAuthority, VaultError, VerifiedTenantCap};
    use uuid::Uuid;

    struct FixedAuthority(Option<Uuid>);

    impl TenantAuthority for FixedAuthority {
        fn current_owner(&self) -> Option<Uuid> {
            self.0
        }
    }

    #[test]
    fn simulated_postgres_rls_bypass_cannot_decrypt_tenant_b_ciphertext_under_tenant_a() {
        let org_a = Uuid::new_v4();
        let org_b = Uuid::new_v4();
        let object = Uuid::new_v4();
        let record = Uuid::new_v4();
        let reference = Uuid::new_v4();
        let shared_dek_worst_case = DataKey::new([0x5a_u8; 32]);

        let auth_a = FixedAuthority(Some(org_a));
        let auth_b = FixedAuthority(Some(org_b));

        // Cross-tenant binding fails before any AEAD or cache operation.
        let cap_a = VerifiedTenantCap::verify(&auth_a, org_a).expect("cap A");
        let rec_b = RecordId {
            organization: org_b,
            object,
            record,
            reference,
            revision: 1,
            purpose: "connector_secret",
        };
        assert_eq!(cap_a.bind(rec_b).err(), Some(VaultError::Denied));

        // Even if an attacker forces identical DEK bytes AND bypasses PostgreSQL RLS to
        // hand Tenant B's ciphertext row to Tenant A, AAD tenant binding rejects it.
        let sealed_b = VerifiedTenantCap::verify(&auth_b, org_b)
            .expect("cap B")
            .bind(rec_b)
            .expect("bind B")
            .seal(&shared_dek_worst_case, b"tenant-b-secret")
            .expect("seal B");

        let rec_a = RecordId {
            organization: org_a,
            object,
            record,
            reference,
            revision: 1,
            purpose: "connector_secret",
        };
        let bound_a = VerifiedTenantCap::verify(&auth_a, org_a)
            .expect("cap A")
            .bind(rec_a)
            .expect("bind A");
        assert_eq!(
            bound_a
                .open(
                    &shared_dek_worst_case,
                    &sealed_b.nonce,
                    &sealed_b.ciphertext
                )
                .err(),
            Some(VaultError::Integrity)
        );
    }

    #[test]
    fn nil_and_foreign_authority_claims_always_fail_closed() {
        let org_a = Uuid::new_v4();
        let org_b = Uuid::new_v4();
        assert_eq!(
            VerifiedTenantCap::verify(&FixedAuthority(None), org_a).err(),
            Some(VaultError::Denied)
        );
        assert_eq!(
            VerifiedTenantCap::verify(&FixedAuthority(Some(org_a)), Uuid::nil()).err(),
            Some(VaultError::Denied)
        );
        assert_eq!(
            VerifiedTenantCap::verify(&FixedAuthority(Some(org_a)), org_b).err(),
            Some(VaultError::Denied)
        );
    }

    #[test]
    fn rls_setting_allowlist_rejects_arbitrary_guc_keys_and_blank_values() {
        assert!(is_allowed_rls_setting("app.current_org_id", "abc"));
        assert!(is_allowed_rls_setting("app.current_user_id", "abc"));
        assert!(!is_allowed_rls_setting("app.current_org_id", "   "));
        assert!(!is_allowed_rls_setting("search_path", "public"));
        assert!(!is_allowed_rls_setting("role", "postgres"));
    }
}
