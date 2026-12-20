use super::{transport::Session, wire::Record};
use ldap_client_proto::{DerefAliases, Filter, PagedResultsControl, SearchRequest, SearchScope};
use work_connect_domain::provisioning::{Issue, MAX_RECORDS};

const PAGE_SIZE: u16 = 32;
const MAX_PAGES: usize = MAX_RECORDS / PAGE_SIZE as usize + 1;
const SEARCH_SECONDS: i32 = 3;

pub(super) async fn paged_read<const N: usize>(
    ldap: &mut Session,
    suffix: &str,
    filter: Filter,
    attrs: [&'static str; N],
    mut collect: impl FnMut(Record<'_>) -> Result<(), Issue>,
) -> Result<(), Issue> {
    let search = request(suffix, SearchScope::WholeSubtree, filter, &attrs, 0);
    let mut cookie = Vec::new();
    for _ in 0..MAX_PAGES {
        let control = PagedResultsControl::new(i32::from(PAGE_SIZE)).with_cookie(cookie);
        let mut count = 0;
        cookie = ldap
            .search(search.clone(), &attrs, Some(control), |entry| {
                count += 1;
                if count > PAGE_SIZE {
                    return Err(Issue::Pages);
                }
                collect(entry)
            })
            .await?;
        if cookie.is_empty() {
            return Ok(());
        }
        if count == 0 {
            return Err(Issue::Pages);
        }
    }
    Err(Issue::Pages)
}

pub(super) async fn single_read<T>(
    ldap: &mut Session,
    base: &str,
    scope: SearchScope,
    filter: Filter,
    attrs: [&'static str; 1],
    read: impl FnOnce(Record<'_>) -> Result<T, Issue>,
) -> Result<T, Issue> {
    let mut read = Some(read);
    let mut value = None;
    ldap.search(
        request(base, scope, filter, &attrs, 1),
        &attrs,
        None,
        |entry| {
            let read = read.take().ok_or(Issue::Ambiguous)?;
            value = Some(read(entry));
            Ok(())
        },
    )
    .await?;
    value.ok_or(Issue::Missing)?
}

pub(super) fn request(
    base_dn: &str,
    scope: SearchScope,
    filter: Filter,
    attributes: &[&str],
    size_limit: i32,
) -> SearchRequest {
    SearchRequest {
        base_dn: base_dn.to_owned(),
        scope,
        deref_aliases: DerefAliases::NeverDerefAliases,
        size_limit,
        time_limit: SEARCH_SECONDS,
        types_only: false,
        filter,
        attributes: attributes
            .iter()
            .map(|attribute| (*attribute).to_owned())
            .collect(),
    }
}
