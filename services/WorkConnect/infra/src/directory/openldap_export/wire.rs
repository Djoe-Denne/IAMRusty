use super::{valid_dn, MAX_DN_BYTES, MAX_LABEL_BYTES};
use ldap_client_ber::{reader::decode_i64_bytes, BerReader};
use ldap_client_proto::{controls::PAGED_RESULTS_OID, MessageId};
use work_connect_domain::provisioning::{Issue, MAX_RECORDS};

// Fits one group with a full record budget of maximum-length member DNs.
const FRAME_BYTES: u32 = 9 * 1024 * 1024;
pub(super) const MAX_FRAME_BYTES: usize = FRAME_BYTES as usize;
const MAX_DEPTH: u8 = 5; // Message, entry, attribute list, attribute, value set.
const MAX_DIAGNOSTIC_BYTES: usize = 2048;
const MAX_PAGING_VALUE: usize = 1024;
const MAX_ATTRIBUTES: usize = 5;

pub(super) const SEQUENCE: u8 = 0x30;
const SET: u8 = 0x31;
const BOOLEAN: u8 = 0x01;
const INTEGER: u8 = 0x02;
const OCTETS: u8 = 0x04;
const ENUMERATED: u8 = 0x0a;
const BIND_RESPONSE: u8 = 0x61;
const SEARCH_ENTRY: u8 = 0x64;
const SEARCH_DONE: u8 = 0x65;
const SEARCH_REFERENCE: u8 = 0x73;
const REFERRAL: u8 = 0xa3;
const CONTROLS: u8 = 0xa0;

pub(super) fn bind_response(frame: &[u8], id: MessageId) -> Result<(), Issue> {
    let mut message = envelope(frame, id)?;
    if result(&mut message, BIND_RESPONSE)? != 0 || !message.empty() {
        return Err(Issue::Visibility);
    }
    Ok(())
}

pub(super) enum SearchResponse<'a> {
    Entry(Record<'a>),
    Done(&'a [u8]),
}

pub(super) fn search_response<'a>(
    frame: &'a [u8],
    id: MessageId,
    allowed: &[&'static str],
    paged: bool,
) -> Result<SearchResponse<'a>, Issue> {
    let mut message = envelope(frame, id)?;
    if message.next_is(SEARCH_REFERENCE) {
        return Err(Issue::Visibility);
    }
    if message.next_is(SEARCH_ENTRY) {
        let entry = Record::decode(message.nested(SEARCH_ENTRY)?, allowed)?;
        message.finish()?;
        return Ok(SearchResponse::Entry(entry));
    }
    match result(&mut message, SEARCH_DONE)? {
        0 => (),
        3 | 51 | 52 => return Err(Issue::Interrupted),
        4 | 11 | 12 => return Err(Issue::Pages),
        32 => return Err(Issue::Missing),
        _ => return Err(Issue::Visibility),
    }
    let cookie = if paged {
        page_cookie(&mut message).map_err(|_| Issue::Pages)?
    } else {
        &[]
    };
    message.finish()?;
    Ok(SearchResponse::Done(cookie))
}

fn envelope(frame: &[u8], id: MessageId) -> Result<Fields<'_>, Issue> {
    let mut root = Fields::new(frame, MAX_DEPTH);
    let mut message = root.nested(SEQUENCE)?;
    root.finish()?;
    if message.uint(INTEGER)? != id.get() {
        return Err(Issue::Proof);
    }
    Ok(message)
}

fn result(message: &mut Fields<'_>, tag: u8) -> Result<i32, Issue> {
    let mut result = message.nested(tag)?;
    let code = result.uint(ENUMERATED)?;
    let matched_dn = result.text(MAX_DN_BYTES)?;
    result.text(MAX_DIAGNOSTIC_BYTES)?;
    if code == 10 || result.next_is(REFERRAL) {
        return Err(Issue::Visibility);
    }
    if code == 0 && !matched_dn.is_empty() {
        return Err(Issue::Proof);
    }
    result.finish()?;
    Ok(code)
}

fn page_cookie<'a>(message: &mut Fields<'a>) -> Result<&'a [u8], Issue> {
    let mut controls = message.nested(CONTROLS)?;
    let mut control = controls.nested(SEQUENCE)?;
    if control.octets(OCTETS, PAGED_RESULTS_OID.len())? != PAGED_RESULTS_OID.as_bytes() {
        return Err(Issue::Proof);
    }
    // The response's criticality has no effect; the default FALSE is omitted.
    if control.next_is(BOOLEAN) && control.octets(BOOLEAN, 1)? != [0xff] {
        return Err(Issue::Proof);
    }
    let mut embedded = control.child(OCTETS, MAX_PAGING_VALUE)?;
    let mut paging = embedded.nested(SEQUENCE)?;
    paging.uint(INTEGER)?; // Informational estimate, never a completeness proof.
    let cookie = paging.octets(OCTETS, MAX_PAGING_VALUE)?;
    paging.finish()?;
    embedded.finish()?;
    control.finish()?;
    controls.finish()?;
    Ok(cookie)
}

pub(super) struct Record<'a> {
    pub(super) dn: &'a str,
    attributes: Box<[Option<(&'a str, Values<'a>)>; MAX_ATTRIBUTES]>,
}

impl<'a> Record<'a> {
    fn decode(mut entry: Fields<'a>, allowed: &[&'static str]) -> Result<Self, Issue> {
        let dn = entry.text(MAX_DN_BYTES)?;
        if !valid_dn(dn) {
            return Err(Issue::Proof);
        }
        let mut list = entry.nested(SEQUENCE)?;
        entry.finish()?;
        let mut attributes = Box::new([None; MAX_ATTRIBUTES]);
        let mut count = 0;
        while !list.empty() {
            if count >= allowed.len().min(MAX_ATTRIBUTES) {
                return Err(Issue::Proof);
            }
            count += 1;
            let mut field = list.nested(SEQUENCE)?;
            let name = field.text(48)?;
            let index = allowed
                .iter()
                .position(|attr| {
                    attr.eq_ignore_ascii_case(name)
                        || (*attr == "member;range=0-*"
                            && (name.eq_ignore_ascii_case("member")
                                || name
                                    .get(..13)
                                    .is_some_and(|p| p.eq_ignore_ascii_case("member;range="))))
                })
                .ok_or(Issue::Proof)?;
            let slot = attributes.get_mut(index).ok_or(Issue::Proof)?;
            if slot.is_some() {
                return Err(Issue::Ambiguous);
            }
            let values = Values::decode(field.nested(SET)?, allowed[index])?;
            field.finish()?;
            *slot = Some((name, values));
        }
        Ok(Self { dn, attributes })
    }

    pub(super) fn members(&self) -> Option<(&'a str, Values<'a>)> {
        self.attributes.iter().flatten().copied().find(|(name, _)| {
            name.eq_ignore_ascii_case("member")
                || name
                    .get(..13)
                    .is_some_and(|p| p.eq_ignore_ascii_case("member;range="))
        })
    }

    pub(super) fn binary(&self, name: &str) -> Result<&'a [u8], Issue> {
        let values = self.values(name)?;
        if values.len() != 1 {
            return Err(Issue::Ambiguous);
        }
        Fields::new(values.encoded, 0).octets(OCTETS, values.limit)
    }

    pub(super) fn values(&self, name: &str) -> Result<Values<'a>, Issue> {
        self.attributes
            .iter()
            .flatten()
            .find_map(|(attribute, values)| name.eq_ignore_ascii_case(attribute).then_some(*values))
            .filter(|values| values.len() != 0)
            .ok_or(Issue::Visibility)
    }

    pub(super) fn single(&self, name: &str) -> Result<&'a str, Issue> {
        let values = self.values(name)?;
        if values.len() != 1 {
            return Err(Issue::Ambiguous);
        }
        values.iter().next().ok_or(Issue::Proof)?
    }
}

#[derive(Clone, Copy)]
pub(super) struct Values<'a> {
    encoded: &'a [u8],
    count: usize,
    limit: usize,
}

impl<'a> Values<'a> {
    fn decode(mut set: Fields<'a>, name: &str) -> Result<Self, Issue> {
        let limit = match name {
            "member" | "member;range=0-*" => MAX_DN_BYTES,
            "objectGUID" => 16,
            "objectSid" => 28,
            "userAccountControl" | "primaryGroupID" => 10,
            "cn" => MAX_LABEL_BYTES,
            "employeeType" => "inactive".len(),
            "entryUUID" => 36,
            "description" => 45, // Includes the UUID URN spelling.
            _ => return Err(Issue::Proof),
        };
        let encoded = set.reader.remaining();
        let mut count = 0;
        while !set.empty() {
            if count == MAX_RECORDS {
                return Err(Issue::Pages);
            }
            if !matches!(name, "member" | "member;range=0-*") && count == 1 {
                return Err(Issue::Ambiguous);
            }
            if matches!(name, "objectGUID" | "objectSid") {
                set.octets(OCTETS, limit)?;
            } else {
                set.text(limit)?;
            }
            count += 1;
        }
        Ok(Self {
            encoded,
            count,
            limit,
        })
    }

    pub(super) const fn len(self) -> usize {
        self.count
    }

    pub(super) fn iter(self) -> impl Iterator<Item = Result<&'a str, Issue>> {
        let mut fields = Fields::new(self.encoded, 0);
        (0..self.count).map(move |_| fields.text(self.limit))
    }
}

/// Only this fixed grammar opens nested readers. Expected one-octet tags are
/// checked before the BER reader sees a field; no generic recursive decoding.
struct Fields<'a> {
    reader: BerReader<'a>,
    depth_left: u8,
}

impl<'a> Fields<'a> {
    fn new(bytes: &'a [u8], depth_left: u8) -> Self {
        Self {
            reader: BerReader::new(bytes).with_max_element_size(FRAME_BYTES),
            depth_left,
        }
    }

    fn next_is(&self, tag: u8) -> bool {
        self.reader.remaining().first() == Some(&tag)
    }

    fn empty(&self) -> bool {
        self.reader.is_empty()
    }

    fn finish(&self) -> Result<(), Issue> {
        self.reader.finish().map_err(|_| Issue::Proof)
    }

    fn octets(&mut self, tag: u8, limit: usize) -> Result<&'a [u8], Issue> {
        if !self.next_is(tag) {
            return Err(Issue::Proof);
        }
        let (_, value) = self.reader.read_element().map_err(|_| Issue::Proof)?;
        if value.len() > limit {
            return Err(Issue::Proof);
        }
        Ok(value)
    }

    fn child(&mut self, tag: u8, limit: usize) -> Result<Self, Issue> {
        let depth_left = self.depth_left.checked_sub(1).ok_or(Issue::Proof)?;
        Ok(Self::new(self.octets(tag, limit)?, depth_left))
    }

    fn nested(&mut self, tag: u8) -> Result<Self, Issue> {
        self.child(tag, MAX_FRAME_BYTES)
    }

    fn text(&mut self, limit: usize) -> Result<&'a str, Issue> {
        std::str::from_utf8(self.octets(OCTETS, limit)?).map_err(|_| Issue::Proof)
    }

    fn uint(&mut self, tag: u8) -> Result<i32, Issue> {
        let bytes = self.octets(tag, size_of::<i32>())?;
        let [first, rest @ ..] = bytes else {
            return Err(Issue::Proof);
        };
        if first & 0x80 != 0 || (*first == 0 && rest.first().is_some_and(|byte| byte & 0x80 == 0)) {
            return Err(Issue::Proof);
        }
        i32::try_from(decode_i64_bytes(bytes).map_err(|_| Issue::Proof)?).map_err(|_| Issue::Proof)
    }
}
