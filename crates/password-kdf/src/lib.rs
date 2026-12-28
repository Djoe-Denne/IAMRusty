//! The caller owns admission and the independent verifier protection key.
//! Never serialize the output of this crate or accept costs from stored input.
use argon2::{Algorithm, Argon2, Block, Params, Version};
use rand::{rngs::OsRng, RngCore as _};
use std::sync::{Mutex, PoisonError};
use zeroize::{Zeroize as _, Zeroizing};

/// Fixed 128 MiB workspace per operation, in KiB.
pub const MEMORY_KIB: u32 = 131_072;
/// Memory passes in the v1 application profile.
pub const PASSES: u32 = 3;
/// Logical lanes. They do not determine the number of admitted requests.
pub const LANES: u32 = 4;
/// Independent random salt length.
pub const SALT_BYTES: usize = 16;
/// Size of the ephemeral derivation before separate protection.
pub const OUTPUT_BYTES: usize = 32;
/// Canonical metadata authenticated by the verifier authority.
pub const PROFILE: &str = "argon2id-v19-m131072-t3-p4";
/// Public per-verifier randomness.
pub type Salt = [u8; SALT_BYTES];
/// Operation-local output, cleared on drop.
pub type Derived = Zeroizing<[u8; OUTPUT_BYTES]>;

/// Bounded pool of reusable Argon2id workspaces.
///
/// Every workspace is explicitly zeroized on drop—including on error or panic
/// unwind—before it is returned to the pool or deallocated. Keeping up to
/// `capacity` zeroized buffers mapped avoids ~32k page faults and TLB
/// shootdowns per password operation without retaining secret material.
pub struct WorkspacePool {
    capacity: usize,
    buffers: Mutex<Vec<Vec<Block>>>,
}

struct PooledWorkspace<'a> {
    pool: &'a WorkspacePool,
    buffer: Option<Vec<Block>>,
}

impl Drop for PooledWorkspace<'_> {
    fn drop(&mut self) {
        if let Some(mut buffer) = self.buffer.take() {
            buffer.zeroize();
            let mut buffers = self
                .pool
                .buffers
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if buffers.len() < self.pool.capacity {
                buffers.push(buffer);
            }
        }
    }
}

impl WorkspacePool {
    /// Create a pool retaining at most `capacity` zeroized workspaces.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            buffers: Mutex::new(Vec::with_capacity(capacity)),
        }
    }

    fn checkout(&self, block_count: usize) -> Option<PooledWorkspace<'_>> {
        let existing = {
            let mut buffers = self.buffers.lock().unwrap_or_else(PoisonError::into_inner);
            buffers.pop()
        };
        let buffer = match existing {
            Some(buf) if buf.len() == block_count => buf,
            _ => {
                let mut fresh = Vec::new();
                fresh.try_reserve_exact(block_count).ok()?;
                fresh.resize(block_count, Block::default());
                fresh
            }
        };
        Some(PooledWorkspace {
            pool: self,
            buffer: Some(buffer),
        })
    }

    /// Run only on an admitted blocking worker. The workspace is erased on
    /// success, error or unwind before returning to the pool.
    #[must_use]
    pub fn derive(&self, password: &[u8], salt: &Salt) -> Option<Derived> {
        if password.is_empty() || password.len() > 4096 {
            return None;
        }
        let params = Params::new(MEMORY_KIB, PASSES, LANES, Some(OUTPUT_BYTES)).ok()?;
        let mut workspace = self.checkout(params.block_count())?;
        let memory = workspace.buffer.as_mut()?;
        let engine = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let mut result = Zeroizing::new([0; OUTPUT_BYTES]);
        engine
            .hash_password_into_with_memory(password, salt, &mut *result, memory)
            .ok()?;
        drop(workspace);
        Some(result)
    }
}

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
    use super::{
        derive, salt, WorkspacePool, LANES, MEMORY_KIB, OUTPUT_BYTES, PASSES, PROFILE, SALT_BYTES,
    };
    use argon2::{Algorithm, Argon2, Block, Params, Version};
    use zeroize::Zeroizing;

    #[test]
    fn exact_installed_profile_and_bounded_input() {
        assert_eq!(
            (MEMORY_KIB, PASSES, LANES, SALT_BYTES, OUTPUT_BYTES),
            (131_072, 3, 4, 16, 32)
        );
        assert_eq!(PROFILE, "argon2id-v19-m131072-t3-p4");
        let salt_a = salt().unwrap();
        assert_ne!(salt_a, salt().unwrap());
        assert!(derive(b"", &salt_a).is_none());
        assert!(derive(&[1; 4097], &salt_a).is_none());
        let params = Params::new(131_072, 3, 4, Some(32)).unwrap();
        assert_eq!(params.block_count() * size_of::<Block>(), 128 * 1024 * 1024);
        let derived = derive(b"disposable control", &salt_a).unwrap();
        let pool = WorkspacePool::new(1);
        let pooled_first = pool.derive(b"disposable control", &salt_a).unwrap();
        let pooled_second = pool.derive(b"disposable control", &salt_a).unwrap();
        assert_eq!(pooled_first.as_slice(), derived.as_slice());
        assert_eq!(pooled_second.as_slice(), derived.as_slice());
        assert!(pool.derive(b"", &salt_a).is_none());
        assert!(pool.derive(&[1; 4097], &salt_a).is_none());
        let zero_cap_pool = WorkspacePool::new(0);
        assert_eq!(
            zero_cap_pool
                .derive(b"disposable control", &salt_a)
                .unwrap()
                .as_slice(),
            derived.as_slice()
        );
        assert!(zero_cap_pool.buffers.lock().unwrap().is_empty());
        // Mismatched-length pooled entry is safely discarded and replaced with a fresh buffer.
        {
            let mut buffers = pool.buffers.lock().unwrap();
            buffers.clear();
            buffers.push(Vec::new());
        }
        assert_eq!(
            pool.derive(b"disposable control", &salt_a)
                .unwrap()
                .as_slice(),
            derived.as_slice()
        );
        {
            let buffers = pool.buffers.lock().unwrap();
            let count = buffers.len();
            let all_zero = count == 1
                && buffers[0]
                    .iter()
                    .all(|block| block.as_ref().iter().all(|&word| word == 0));
            drop(buffers);
            assert_eq!(count, 1);
            assert!(all_zero);
        }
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
