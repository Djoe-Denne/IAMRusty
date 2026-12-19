use ldap3::{
    asn1::{parse_tag, StructureTag, TagClass, PL},
    controls::{Control, MakeCritical, PagedResults},
    Ldap, LdapResult, ResultEntry, Scope, SearchOptions,
};
use std::collections::BTreeMap;
use work_connect_domain::provisioning::{Issue, MAX_RECORDS};

const PAGE_SIZE: usize = 32;
const MAX_PAGES: usize = MAX_RECORDS / PAGE_SIZE + 1;
const PAGE_RESULTS: &str = "1.2.840.113556.1.4.319";
const MAX_PAGING_VALUE: usize = 1024;
const SEARCH_SECONDS: i32 = 3;

pub(super) async fn paged_read<const N: usize>(
    ldap: &mut Ldap,
    suffix: &str,
    filter: &str,
    attrs: [&str; N],
    mut collect: impl FnMut(Record<'_>) -> Result<(), Issue>,
) -> Result<(), Issue> {
    let mut cookie = Vec::new();
    for _ in 0..MAX_PAGES {
        let control = PagedResults {
            size: i32::try_from(PAGE_SIZE).map_err(|_| Issue::Pages)?,
            cookie,
        };
        let mut search = ldap
            .with_controls(control.critical())
            .with_search_options(SearchOptions::new().timelimit(SEARCH_SECONDS))
            .streaming_search(suffix, Scope::Subtree, filter, attrs)
            .await
            .map_err(|_| Issue::Interrupted)?;
        let mut count = 0;
        while let Some(record) = search.next().await.map_err(|_| Issue::Interrupted)? {
            count += 1;
            if count > PAGE_SIZE {
                return Err(Issue::Pages);
            }
            collect(Record::decode(&record, &attrs)?)?;
        }
        let result = search.finish().await;
        check_result(&result)?;
        cookie = page_cookie(&result.ctrls)?;
        if cookie.is_empty() {
            return Ok(());
        }
        if count == 0 {
            return Err(Issue::Pages);
        }
    }
    Err(Issue::Pages)
}

pub(super) async fn single_read<T, const N: usize>(
    ldap: &mut Ldap,
    base: &str,
    scope: Scope,
    filter: &str,
    attrs: [&str; N],
    read: impl FnOnce(Record<'_>) -> Result<T, Issue>,
) -> Result<T, Issue> {
    let mut search = ldap
        .with_search_options(SearchOptions::new().timelimit(SEARCH_SECONDS).sizelimit(1))
        .streaming_search(base, scope, filter, attrs)
        .await
        .map_err(|_| Issue::Interrupted)?;
    let first = search.next().await.map_err(|_| Issue::Interrupted)?;
    if first.is_some()
        && search
            .next()
            .await
            .map_err(|_| Issue::Interrupted)?
            .is_some()
    {
        return Err(Issue::Ambiguous);
    }
    let result = search.finish().await;
    check_result(&result)?;
    if !result.ctrls.is_empty() {
        return Err(Issue::Proof);
    }
    let entry = first.ok_or(Issue::Missing)?;
    read(Record::decode(&entry, &attrs)?)
}

const fn check_result(result: &LdapResult) -> Result<(), Issue> {
    if !result.refs.is_empty() {
        return Err(Issue::Visibility);
    }
    match result.rc {
        0 => Ok(()),
        3 | 51 | 52 => Err(Issue::Interrupted),
        4 | 11 | 12 => Err(Issue::Pages),
        32 => Err(Issue::Missing),
        _ => Err(Issue::Visibility),
    }
}

fn page_cookie(controls: &[Control]) -> Result<Vec<u8>, Issue> {
    let [Control(_, raw)] = controls else {
        return Err(Issue::Pages);
    };
    if raw.ctype != PAGE_RESULTS {
        return Err(Issue::Pages);
    }
    let bytes = raw.val.as_deref().ok_or(Issue::Pages)?;
    if bytes.len() > MAX_PAGING_VALUE {
        return Err(Issue::Pages);
    }
    let ([], tag) = parse_tag(bytes).map_err(|_| Issue::Pages)? else {
        return Err(Issue::Pages);
    };
    let [estimate, cookie] = constructed(&tag, 16).map_err(|_| Issue::Pages)? else {
        return Err(Issue::Pages);
    };
    // The size is informational and is never used for completeness.
    let size = primitive(estimate, 2).map_err(|_| Issue::Pages)?;
    if size.is_empty() || size.len() > size_of::<i32>() || size[0] & 0x80 != 0 {
        return Err(Issue::Pages);
    }
    primitive(cookie, 4)
        .map(<[u8]>::to_vec)
        .map_err(|_| Issue::Pages)
}

pub(super) struct Record<'a> {
    attributes: BTreeMap<&'a str, &'a [StructureTag]>,
}

impl<'a> Record<'a> {
    fn decode(entry: &'a ResultEntry, allowed: &[&str]) -> Result<Self, Issue> {
        // The raw LDAP stream also yields search references; only accept entries.
        let StructureTag {
            class: TagClass::Application,
            id: 4,
            payload: PL::C(parts),
        } = &entry.0
        else {
            return Err(Issue::Visibility);
        };
        let [dn, attrs] = parts.as_slice() else {
            return Err(Issue::Proof);
        };
        let attrs = constructed(attrs, 16)?;
        if !entry.1.is_empty() || !super::valid_dn(Self::text(dn)?) || attrs.len() > allowed.len() {
            return Err(Issue::Proof);
        }
        let mut attributes: BTreeMap<&str, &[StructureTag]> = BTreeMap::new();
        for attr in attrs {
            let [name, values] = constructed(attr, 16)? else {
                return Err(Issue::Proof);
            };
            let name = Self::text(name)?;
            if !allowed
                .iter()
                .any(|allowed| name.eq_ignore_ascii_case(allowed))
            {
                return Err(Issue::Proof);
            }
            if attributes
                .keys()
                .any(|previous| name.eq_ignore_ascii_case(previous))
            {
                return Err(Issue::Ambiguous);
            }
            attributes.insert(name, constructed(values, 17)?);
        }
        Ok(Self { attributes })
    }

    pub(super) fn values(&self, name: &str) -> Result<&'a [StructureTag], Issue> {
        self.attributes
            .iter()
            .find_map(|(attribute, values)| name.eq_ignore_ascii_case(attribute).then_some(*values))
            .filter(|values| !values.is_empty())
            .ok_or(Issue::Visibility)
    }

    pub(super) fn single(&self, name: &str) -> Result<&'a str, Issue> {
        let [value] = self.values(name)? else {
            return Err(Issue::Ambiguous);
        };
        Self::text(value)
    }

    pub(super) fn text(value: &StructureTag) -> Result<&str, Issue> {
        std::str::from_utf8(primitive(value, 4)?).map_err(|_| Issue::Proof)
    }
}

fn constructed(tag: &StructureTag, id: u64) -> Result<&[StructureTag], Issue> {
    match &tag.payload {
        PL::C(parts) if tag.class == TagClass::Universal && tag.id == id => Ok(parts),
        _ => Err(Issue::Proof),
    }
}

fn primitive(tag: &StructureTag, id: u64) -> Result<&[u8], Issue> {
    match &tag.payload {
        PL::P(value) if tag.class == TagClass::Universal && tag.id == id => Ok(value),
        _ => Err(Issue::Proof),
    }
}
