//! Samba-specific proof from the same verified LDAPS connection as the GUID bind.

use super::{
    account_sid, constructed, entry_attributes, octets, single, Failure, Principal, ResultEntry,
    SambaDomain, StructureTag,
};

// Samba 4.19 echoes the request OID in responseName, unlike RFC 4532 §2.
pub(super) const WHO_AM_I: &str = "1.3.6.1.4.1.4203.1.11.3";

pub(super) fn account(attrs: &[StructureTag]) -> Result<String, Failure> {
    let name =
        std::str::from_utf8(single(attrs, b"sAMAccountName")?).map_err(|_| Failure::Denied)?;
    if name.is_empty()
        || name.len() > 256
        || name.contains('\\')
        || name.trim() != name
        || name.chars().any(char::is_control)
    {
        return Err(Failure::Denied);
    }
    Ok(name.to_owned())
}

pub(super) fn verify_name(
    principal: &Principal,
    domain: &SambaDomain,
    response_name: Option<&str>,
    authz_id: Option<&[u8]>,
) -> Result<(), Failure> {
    let name = principal.samba_account.as_deref().ok_or(Failure::Denied)?;
    let expected = format!("u:{}\\{name}", domain.as_ref());
    if response_name != Some(WHO_AM_I) || authz_id != Some(expected.as_bytes()) {
        return Err(Failure::Denied);
    }
    Ok(())
}

pub(super) fn verify_user_sid(entry: &ResultEntry, expected: &str) -> Result<(), Failure> {
    let [attribute] = entry_attributes(entry, true)? else {
        return Err(Failure::Denied);
    };
    let [name, values] = constructed(attribute, 16)? else {
        return Err(Failure::Denied);
    };
    if !octets(name)?.eq_ignore_ascii_case(b"tokenGroups") {
        return Err(Failure::Denied);
    }
    // Samba RootDSE emits the authenticated session token in its native order
    // (PRIMARY_USER_SID_INDEX = 0). Never accept membership or SID history.
    // This is not a portable LDAP ordering rule. See ADR 0424.
    let values = constructed(values, 17)?;
    let first = values.first().ok_or(Failure::Denied)?;
    if account_sid(octets(first)?)? != expected {
        return Err(Failure::Denied);
    }
    Ok(())
}
