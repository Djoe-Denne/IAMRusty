//! The caller owns admission and the independent verifier protection key.
//! Never serialize the output of this crate or accept costs from stored input.
use argon2::{Algorithm, Argon2, Block, Params, Version};
use rand::{rngs::OsRng, RngCore as _};
use zeroize::Zeroizing;

/// Fixed 512 MiB workspace per operation, in KiB.
pub const MEMORY_KIB: u32 = 524_288;
/// Memory passes in the v1 application profile.
pub const PASSES: u32 = 3;
/// Logical lanes. They do not determine the number of admitted requests.
pub const LANES: u32 = 4;
/// Independent random salt length.
pub const SALT_BYTES: usize = 16;
/// Size of the ephemeral derivation before separate protection.
pub const OUTPUT_BYTES: usize = 32;
/// Canonical metadata authenticated by the verifier authority.
pub const PROFILE: &str = "argon2id-v19-m524288-t3-p4";
/// Public per-verifier randomness.
pub type Salt = [u8; SALT_BYTES];
/// Operation-local output, cleared on drop.
pub type Derived = Zeroizing<[u8; OUTPUT_BYTES]>;

/// Return a new independent salt or refuse the operation on RNG failure.
#[must_use]
pub fn salt() -> Option<Salt> {
    let mut bytes = [0; SALT_BYTES];
    OsRng.try_fill_bytes(&mut bytes).ok()?;
    Some(bytes)
}

/// Run only on an admitted blocking worker. The workspace is erased on
/// success, error or unwind before this call returns to the worker.
#[must_use]
pub fn derive(password: &[u8], salt: &Salt) -> Option<Derived> {
    if password.is_empty() || password.len() > 4096 {
        return None;
    }
    let params = Params::new(MEMORY_KIB, PASSES, LANES, Some(OUTPUT_BYTES)).ok()?;
    let count = params.block_count();
    let mut memory = Zeroizing::new(Vec::new());
    memory.try_reserve_exact(count).ok()?;
    memory.resize(count, Block::default());
    let engine = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut result = Zeroizing::new([0; OUTPUT_BYTES]);
    engine
        .hash_password_into_with_memory(password, salt, &mut *result, &mut *memory)
        .ok()?;
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::{derive, salt, LANES, MEMORY_KIB, OUTPUT_BYTES, PASSES, PROFILE, SALT_BYTES};
    use argon2::{Algorithm, Argon2, Block, Params, Version};
    use zeroize::Zeroizing;

    #[test]
    fn exact_installed_profile_and_bounded_input() {
        assert_eq!(
            (MEMORY_KIB, PASSES, LANES, SALT_BYTES, OUTPUT_BYTES),
            (524_288, 3, 4, 16, 32)
        );
        assert_eq!(PROFILE, "argon2id-v19-m524288-t3-p4");
        let salt_a = salt().unwrap();
        assert_ne!(salt_a, salt().unwrap());
        assert!(derive(b"", &salt_a).is_none());
        assert!(derive(&[1; 4097], &salt_a).is_none());
        let params = Params::new(524_288, 3, 4, Some(32)).unwrap();
        assert_eq!(params.block_count() * size_of::<Block>(), 512 * 1024 * 1024);
        let derived = derive(b"disposable control", &salt_a).unwrap();
        let mut reference = Zeroizing::new([0_u8; 32]);
        let mut memory = Zeroizing::new(vec![Block::default(); params.block_count()]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into_with_memory(
                b"disposable control",
                &salt_a,
                &mut *reference,
                &mut *memory,
            )
            .unwrap();
        let matches_profile = derived.as_slice() == reference.as_slice();
        assert!(matches_profile, "fixed profile derivation differs");
    }
}
