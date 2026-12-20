//! One canonical record format. Only an authenticated tag and public
//! derivation metadata are stored. No PHC or user-selected work parameters.
use super::{unavailable, Result};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine as _,
};
use password_kdf::{Derived, Salt, PROFILE};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
pub(super) struct Policy {
    pub profile: &'static str,
    pub id: Uuid,
    pub current: u32,
    pub previous_until: Option<i64>,
}

pub(super) struct Record<'a> {
    pub version: u32,
    pub salt: Salt,
    pub tag: &'a str,
}

impl Policy {
    pub fn admits(self, version: u32, now: i64) -> bool {
        version == self.current
            || (version > 0
                && version.checked_add(1) == Some(self.current)
                && self.previous_until.is_some_and(|end| now < end))
    }

    pub fn header(self, version: u32, salt: &Salt) -> String {
        format!(
            "$oodhive-v1${}${PROFILE}${}${version}${}",
            self.profile,
            self.id,
            URL_SAFE_NO_PAD.encode(salt)
        )
    }

    pub fn parse(self, raw: &str, now: i64) -> Result<Record<'_>> {
        if raw.len() > 255 || !raw.is_ascii() {
            return Err(unavailable());
        }
        let (header, tag) = raw.rsplit_once('$').ok_or_else(unavailable)?;
        let (prefix, salt) = header.rsplit_once('$').ok_or_else(unavailable)?;
        let (_, number) = prefix.rsplit_once('$').ok_or_else(unavailable)?;
        let version = number.parse::<u32>().map_err(|_| unavailable())?;
        if !self.admits(version, now) || salt.len() != 22 {
            return Err(unavailable());
        }
        let salt: Salt = URL_SAFE_NO_PAD
            .decode(salt)
            .map_err(|_| unavailable())?
            .try_into()
            .map_err(|_| unavailable())?;
        if header != self.header(version, &salt) {
            return Err(unavailable());
        }
        validate_tag(tag, version)?;
        Ok(Record { version, salt, tag })
    }
}

pub(super) fn validate_tag(tag: &str, version: u32) -> Result<()> {
    let encoded = tag
        .strip_prefix(&format!("vault:v{version}:"))
        .or_else(|| tag.strip_prefix(&format!("bao:v{version}:")))
        .ok_or_else(unavailable)?;
    if encoded.len() != 88 || STANDARD.decode(encoded).map_err(|_| unavailable())?.len() != 64 {
        return Err(unavailable());
    }
    Ok(())
}

pub(super) fn mac_input(user: Uuid, header: &str, tag: &Derived) -> Zeroizing<Vec<u8>> {
    // The writer's account identity is independent of the stored string.
    let mut input = Zeroizing::new(Vec::with_capacity(header.len() + tag.len() + 17));
    input.extend_from_slice(header.as_bytes());
    input.push(0);
    input.extend_from_slice(user.as_bytes());
    input.extend_from_slice(tag.as_slice());
    input
}
