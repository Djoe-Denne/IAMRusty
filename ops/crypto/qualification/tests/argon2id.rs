//! RFC 9106 section 5.3 known-answer test.
use argon2::{Algorithm, Argon2, AssociatedData, Block, ParamsBuilder, Version};
use zeroize::Zeroizing;

fn derive(
    engine: &Argon2<'_>,
    password: &[u8],
    salt: &[u8; 16],
) -> Result<Zeroizing<[u8; 32]>, &'static str> {
    let mut tag = Zeroizing::new([0; 32]);
    let blocks = engine.params().block_count();
    let mut memory = Zeroizing::new(Vec::new());
    memory.try_reserve_exact(blocks).map_err(|_| "allocation")?;
    memory.resize(blocks, Block::default());
    engine
        .hash_password_into_with_memory(password, salt, &mut *tag, &mut *memory)
        .map_err(|_| "derivation")?;
    Ok(tag)
}

fn control() -> Result<(), &'static str> {
    // RFC 9106 section 5.3. This small published vector is never a service profile.
    let params = ParamsBuilder::new()
        .m_cost(32)
        .t_cost(3)
        .p_cost(4)
        .data(AssociatedData::new(&[4; 12]).map_err(|_| "data")?)
        .build()
        .map_err(|_| "vector parameters")?;
    let engine = Argon2::new_with_secret(&[3; 8], Algorithm::Argon2id, Version::V0x13, params)
        .map_err(|_| "control")?;
    let expected = [
        0x0d, 0x64, 0x0d, 0xf5, 0x8d, 0x78, 0x76, 0x6c, 0x08, 0xc0, 0x37, 0xa3, 0x4a, 0x8b, 0x53,
        0xc9, 0xd0, 0x1e, 0xf0, 0x45, 0x2d, 0x75, 0xb6, 0x5e, 0xb5, 0x25, 0x20, 0xe9, 0x6b, 0x01,
        0xe6, 0x59,
    ];
    if *derive(&engine, &[1; 32], &[2; 16])? != expected {
        return Err("RFC 9106 control");
    }
    Ok(())
}

#[test]
fn published_control() {
    assert_eq!(control(), Ok(()));
}
