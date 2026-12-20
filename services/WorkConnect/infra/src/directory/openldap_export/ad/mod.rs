//! Sealed AD DS reads share the TLS connection, export marker and independent
//! projection check with LDAP. SIDs resolve primary membership; GUIDs own identity.

use super::{label, paged_read, reserve, search, unique, valid_dn, Record, Session};
use crate::directory::ad_ds::{account_sid, guid};
use ldap_client_proto::{Filter, SearchScope};
use std::collections::{BTreeMap, BTreeSet};
use work_connect_domain::provisioning::{
    Edge, Entry, GroupKey, Issue, Key, PersonKey, Scope, Snapshot, MAX_RECORDS,
};

#[cfg(test)]
mod tests;

const USER_FIELDS: [&str; 5] = [
    "objectGUID",
    "objectSid",
    "cn",
    "userAccountControl",
    "primaryGroupID",
];
const GROUP_FIELDS: [&str; 4] = ["objectGUID", "objectSid", "cn", "member;range=0-*"];
const NEXT_FIELDS: [&str; 2] = ["objectGUID", "member;range=0-*"];

struct User {
    key: PersonKey,
    entry: Entry,
    sid: String,
    primary: String,
}

fn number(value: &str) -> Result<u32, Issue> {
    let n: u32 = value.parse().map_err(|_| Issue::Proof)?;
    if n.to_string() != value {
        return Err(Issue::Proof);
    }
    Ok(n)
}

fn identity(row: &Record<'_>) -> Result<Key, Issue> {
    guid(row.binary("objectGUID")?)
        .map(Key::Ad)
        .map_err(|_| Issue::Proof)
}

fn sid(row: &Record<'_>) -> Result<String, Issue> {
    account_sid(row.binary("objectSid")?).map_err(|_| Issue::Proof)
}

fn person(row: &Record<'_>, scope: Scope) -> Result<User, Issue> {
    let flags = number(row.single("userAccountControl")?)?;
    let rid = number(row.single("primaryGroupID")?)?;
    // Normal users only. A trust or machine account cannot qualify as a person.
    if flags & 0x3b00 != 0x0200 || rid == 0 {
        return Err(Issue::Proof);
    }
    let sid = sid(row)?;
    let (domain, _) = sid.rsplit_once('-').ok_or(Issue::Proof)?;
    let primary = format!("{domain}-{rid}");
    Ok(User {
        key: PersonKey(scope, identity(row)?),
        entry: Entry {
            attributes: label(row)?,
            active: Some(flags & 2 == 0),
        },
        sid,
        primary,
    })
}

#[derive(Default)]
struct People {
    by_dn: BTreeMap<String, PersonKey>,
    primary: Vec<(PersonKey, String)>,
    sids: BTreeSet<String>,
}

impl People {
    fn add(
        &mut self,
        row: &Record<'_>,
        scope: Scope,
        view: &mut Snapshot,
        count: &mut usize,
    ) -> Result<(), Issue> {
        reserve(count, 2)?; // Person and its mandatory primary group edge.
        let user = person(row, scope)?;
        if !self.sids.insert(user.sid) {
            return Err(Issue::Ambiguous);
        }
        unique(&mut self.by_dn, row.dn.to_owned(), user.key.clone())?;
        unique(&mut view.people, user.key.clone(), user.entry)?;
        self.primary.push((user.key, user.primary));
        Ok(())
    }

    fn primary_edges(&self, groups: &Groups, view: &mut Snapshot) -> Result<(), Issue> {
        for (person, primary) in &self.primary {
            let group = groups.by_sid.get(primary).ok_or(Issue::Missing)?;
            view.edges.insert(Edge(group.clone(), person.clone()));
        }
        Ok(())
    }

    fn edge(
        &self,
        groups: &Groups,
        view: &mut Snapshot,
        group: &GroupKey,
        dn: &str,
    ) -> Result<(), Issue> {
        if groups.dns.contains(dn) {
            return Err(Issue::Nested);
        }
        let person = self.by_dn.get(dn).ok_or(Issue::Missing)?;
        if !view.edges.insert(Edge(group.clone(), person.clone())) {
            return Err(Issue::Ambiguous);
        }
        Ok(())
    }
}

struct Page {
    members: Vec<String>,
    next: Option<usize>,
}

fn group_page(row: &Record<'_>, start: usize) -> Result<Page, Issue> {
    let Some((attribute, values)) = row.members() else {
        if start != 0 {
            return Err(Issue::Pages);
        }
        return Ok(Page {
            members: Vec::new(),
            next: None,
        });
    };
    let next = if attribute.eq_ignore_ascii_case("member") && start == 0 {
        None
    } else {
        let (low, high) = attribute
            .get(13..)
            .and_then(|v| v.split_once('-'))
            .ok_or(Issue::Pages)?;
        if low != start.to_string() || values.len() == 0 {
            return Err(Issue::Pages);
        }
        let end = start
            .checked_add(values.len())
            .filter(|n| *n <= MAX_RECORDS)
            .ok_or(Issue::Pages)?;
        match high {
            "*" => None,
            _ if high == (end - 1).to_string() && end < MAX_RECORDS => Some(end),
            _ => return Err(Issue::Pages),
        }
    };
    let members = values
        .iter()
        .map(|value| {
            let dn = value?;
            if !valid_dn(dn) {
                return Err(Issue::Proof);
            }
            Ok(dn.to_owned())
        })
        .collect::<Result<_, _>>()?;
    Ok(Page { members, next })
}

#[derive(Default)]
struct Groups {
    by_sid: BTreeMap<String, GroupKey>,
    dns: BTreeSet<String>,
    pages: Vec<(GroupKey, String, Page)>,
}

impl Groups {
    fn add(
        &mut self,
        row: &Record<'_>,
        scope: Scope,
        view: &mut Snapshot,
        count: &mut usize,
    ) -> Result<(), Issue> {
        let group = GroupKey(scope, identity(row)?);
        if view.people.contains_key(&PersonKey(scope, group.1.clone()))
            || !self.dns.insert(row.dn.to_owned())
        {
            return Err(Issue::Ambiguous);
        }
        let page = group_page(row, 0)?;
        reserve(count, page.members.len() + 1)?;
        unique(&mut self.by_sid, sid(row)?, group.clone())?;
        unique(&mut view.groups, group.clone(), label(row)?)?;
        self.pages.push((group, row.dn.to_owned(), page));
        Ok(())
    }
}

async fn next_page(
    ldap: &mut Session,
    suffix: &str,
    group: &GroupKey,
    dn: &str,
    start: usize,
) -> Result<Page, Issue> {
    let range = format!("member;range={start}-*");
    // Keep the approved base. A returned DN is only a typed equality operand.
    let request = search::request(
        suffix,
        SearchScope::WholeSubtree,
        Filter::eq("distinguishedName", dn),
        &["objectGUID", &range],
        1,
    );
    let mut page = None;
    ldap.search(request, &NEXT_FIELDS, None, |row| {
        if page.is_some() || row.dn != dn || identity(&row)? != group.1 {
            return Err(Issue::Proof);
        }
        page = Some(group_page(&row, start)?);
        Ok(())
    })
    .await?;
    page.ok_or(Issue::Pages)
}

pub(super) async fn read(
    ldap: &mut Session,
    suffix: &str,
    scope: Scope,
) -> Result<Snapshot, Issue> {
    let mut view = Snapshot::default();
    let mut count = 0;
    let mut people = People::default();
    let mut groups = Groups::default();
    let users = Filter::and(vec![
        Filter::eq("objectCategory", "person"),
        Filter::eq("objectClass", "user"),
    ]);
    paged_read(ldap, suffix, users, USER_FIELDS, |row| {
        people.add(&row, scope, &mut view, &mut count)
    })
    .await?;
    paged_read(
        ldap,
        suffix,
        Filter::eq("objectClass", "group"),
        GROUP_FIELDS,
        |row| {
            if people.sids.contains(&sid(&row)?) || people.by_dn.contains_key(row.dn) {
                return Err(Issue::Ambiguous);
            }
            groups.add(&row, scope, &mut view, &mut count)
        },
    )
    .await?;
    for (group, dn, mut page) in std::mem::take(&mut groups.pages) {
        loop {
            for member in page.members {
                people.edge(&groups, &mut view, &group, &member)?;
            }
            let Some(start) = page.next else { break };
            page = next_page(ldap, suffix, &group, &dn, start).await?;
            reserve(&mut count, page.members.len())?;
        }
    }
    people.primary_edges(&groups, &mut view)?;
    Ok(view)
}
