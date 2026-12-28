//! One-shot `Manifesto` DB → `OpenFGA` reconciliation.
//!
//! Reads live project memberships, owners, parents, grants and visibility
//! from Postgres, compares them with existing `project`/`component` tuples,
//! and applies the exact write/delete delta without resetting the store.

use std::collections::HashSet;

use anyhow::{Context, Result};
use manifesto_events::authz::exact_user_tuple;
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement};
use uuid::Uuid;

use crate::fga_client::{OpenFgaWriteClient, Tuple};

const PAGE_SIZE: i64 = 500;
const WRITE_CHUNK: usize = 40;

/// Build the exact user tuples that should exist for an active grant.
#[must_use]
pub fn tuple_for_grant(
    resource: &str,
    permission: &str,
    project_id: Uuid,
    user_id: Uuid,
) -> Option<Tuple> {
    exact_user_tuple(resource, permission, project_id, user_id).map(|tuple| {
        Tuple::user(
            tuple.object_type,
            tuple.object_id,
            tuple.relation,
            tuple.user_id,
        )
    })
}

/// Wildcard public-read tuple for a public active project.
#[must_use]
pub fn public_wildcard(project_id: Uuid) -> Tuple {
    Tuple::wildcard_user("project", project_id, "viewer")
}

/// Compute writes = desired − existing and deletes = existing − desired.
#[must_use]
pub fn diff_tuples(desired: &[Tuple], existing: &[Tuple]) -> (Vec<Tuple>, Vec<Tuple>) {
    let desired: HashSet<Tuple> = desired.iter().cloned().collect();
    let existing: HashSet<Tuple> = existing.iter().cloned().collect();
    (
        desired.difference(&existing).cloned().collect(),
        existing.difference(&desired).cloned().collect(),
    )
}

/// Reconcile `Manifesto` rows into `OpenFGA` without deleting the store.
///
/// Only `project` and `component` tuples are compared. Other types are left
/// untouched. Missing desired tuples are written; leftover Manifesto tuples
/// are deleted.
///
/// # Errors
///
/// Returns if the database or `OpenFGA` write fails.
pub async fn reconcile_manifesto(database_url: &str, fga: &OpenFgaWriteClient) -> Result<usize> {
    let db = Database::connect(crate::runtime_database(database_url))
        .await
        .context("failed to connect to Manifesto database")?;
    let desired = load_desired_tuples(&db).await?;
    let existing = fga.read_manifesto_tuples().await?;
    let (writes, deletes) = diff_tuples(&desired, &existing);
    let mut applied = 0;
    for chunk in writes.chunks(WRITE_CHUNK) {
        fga.write_idempotent(chunk, &[]).await?;
        applied += chunk.len();
    }
    for chunk in deletes.chunks(WRITE_CHUNK) {
        fga.write_idempotent(&[], chunk).await?;
        applied += chunk.len();
    }
    Ok(applied)
}

async fn load_desired_tuples(db: &DatabaseConnection) -> Result<Vec<Tuple>> {
    load_desired_tuples_with_page_size(db, PAGE_SIZE).await
}

/// Load desired `Manifesto` tuples using keyset pagination with an explicit page size.
///
/// # Errors
///
/// Returns an error if `page_size < 1` or any PostgreSQL query fails.
pub async fn load_desired_tuples_with_page_size(
    db: &DatabaseConnection,
    page_size: i64,
) -> Result<Vec<Tuple>> {
    load_desired_tuples_from(db, page_size).await
}

async fn load_desired_tuples_from<S: KeysetSource>(
    source: &S,
    page_size: i64,
) -> Result<Vec<Tuple>> {
    let page_limit = usize::try_from(page_size)
        .ok()
        .filter(|limit| *limit > 0)
        .context("page_size must be positive")?;
    let mut tuples = HashSet::new();
    load_grant_tuples(source, page_size, page_limit, &mut tuples).await?;
    load_owner_tuples(source, page_size, page_limit, &mut tuples).await?;
    load_project_parent_tuples(source, page_size, page_limit, &mut tuples).await?;
    load_visibility_tuples(source, page_size, page_limit, &mut tuples).await?;
    load_component_parent_tuples(source, page_size, page_limit, &mut tuples).await?;
    Ok(tuples.into_iter().collect())
}

trait RowReader {
    fn uuid(&self, column: &str) -> Result<Uuid>;
    fn string(&self, column: &str) -> Result<String>;
}

impl RowReader for sea_orm::QueryResult {
    fn uuid(&self, column: &str) -> Result<Uuid> {
        Ok(self.try_get("", column)?)
    }

    fn string(&self, column: &str) -> Result<String> {
        Ok(self.try_get("", column)?)
    }
}

#[async_trait::async_trait]
trait KeysetSource: Sync {
    type Row: RowReader + Send;

    async fn query_page(
        &self,
        query: &KeysetQuery<'_>,
        page_size: i64,
        cursor_values: Vec<sea_orm::Value>,
    ) -> Result<Vec<Self::Row>>;
}

#[async_trait::async_trait]
impl KeysetSource for DatabaseConnection {
    type Row = sea_orm::QueryResult;

    async fn query_page(
        &self,
        query: &KeysetQuery<'_>,
        page_size: i64,
        mut cursor_values: Vec<sea_orm::Value>,
    ) -> Result<Vec<Self::Row>> {
        let sql = build_keyset_sql(query, !cursor_values.is_empty());
        cursor_values.push(page_size.into());
        self.query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            cursor_values,
        ))
        .await
        .map_err(Into::into)
    }
}

struct KeysetQuery<'a> {
    select_from: &'a str,
    base_where: Option<&'a str>,
    cursor_predicate: &'a str,
    order_by: &'a str,
    cursor_params: usize,
}

fn build_keyset_sql(query: &KeysetQuery<'_>, has_cursor: bool) -> String {
    let limit_param = if has_cursor {
        query.cursor_params + 1
    } else {
        1
    };
    let where_clause = match (query.base_where, has_cursor) {
        (Some(base), true) => format!("WHERE ({base}) AND ({})", query.cursor_predicate),
        (Some(base), false) => format!("WHERE {base}"),
        (None, true) => format!("WHERE {}", query.cursor_predicate),
        (None, false) => String::new(),
    };
    format!(
        "{} {where_clause} ORDER BY {} LIMIT ${limit_param}",
        query.select_from, query.order_by
    )
}

async fn for_each_keyset_page<C, R, Fut, Fetch, Handle>(
    page_limit: usize,
    mut fetch: Fetch,
    mut handle: Handle,
) -> Result<()>
where
    Fut: std::future::Future<Output = Result<Vec<R>>>,
    Fetch: FnMut(Option<&C>) -> Fut,
    Handle: FnMut(R) -> Result<C>,
{
    let mut cursor: Option<C> = None;
    loop {
        let rows = fetch(cursor.as_ref()).await?;
        let count = rows.len();
        for row in rows {
            cursor = Some(handle(row)?);
        }
        if count < page_limit {
            break;
        }
    }
    Ok(())
}

const GRANTS_QUERY: KeysetQuery<'static> = KeysetQuery {
    select_from: "SELECT pm.id AS member_id, pm.user_id, pm.project_id, r.name AS resource, p.level AS permission \
        FROM project_members pm \
        JOIN project_member_role_permissions pmr ON pmr.member_id = pm.id \
        JOIN role_permissions rp ON rp.id = pmr.role_permission_id \
        JOIN permissions p ON p.id = rp.permission_id \
        JOIN resources r ON r.id = rp.resource_id",
    base_where: Some("pm.removed_at IS NULL"),
    cursor_predicate: "(pm.id, r.name, p.level) > ($1, $2, $3)",
    order_by: "pm.id, r.name, p.level",
    cursor_params: 3,
};

const OWNERS_QUERY: KeysetQuery<'static> = KeysetQuery {
    select_from: "SELECT user_id, project_id FROM project_members",
    base_where: Some("is_owner AND removed_at IS NULL"),
    cursor_predicate: "(project_id, user_id) > ($1, $2)",
    order_by: "project_id, user_id",
    cursor_params: 2,
};

const PARENTS_QUERY: KeysetQuery<'static> = KeysetQuery {
    select_from: "SELECT id, owner_id FROM projects",
    base_where: Some("owner_type = 'organization'"),
    cursor_predicate: "id > $1",
    order_by: "id",
    cursor_params: 1,
};

const VISIBILITY_QUERY: KeysetQuery<'static> = KeysetQuery {
    select_from: "SELECT id, visibility, status, owner_type, owner_id FROM projects",
    base_where: None,
    cursor_predicate: "id > $1",
    order_by: "id",
    cursor_params: 1,
};

const COMPONENTS_QUERY: KeysetQuery<'static> = KeysetQuery {
    select_from: "SELECT id, project_id FROM project_components",
    base_where: None,
    cursor_predicate: "id > $1",
    order_by: "id",
    cursor_params: 1,
};

fn bind_uuid(id: &Uuid) -> Vec<sea_orm::Value> {
    vec![(*id).into()]
}

fn bind_uuid_pair((first, second): &(Uuid, Uuid)) -> Vec<sea_orm::Value> {
    vec![(*first).into(), (*second).into()]
}

fn bind_grant_cursor(
    (member_id, resource, permission): &(Uuid, String, String),
) -> Vec<sea_orm::Value> {
    vec![
        (*member_id).into(),
        resource.clone().into(),
        permission.clone().into(),
    ]
}

async fn load_keyset<S, C, B, M>(
    source: &S,
    query: &KeysetQuery<'_>,
    page_size: i64,
    page_limit: usize,
    context: &'static str,
    mut bind: B,
    map: M,
) -> Result<()>
where
    S: KeysetSource,
    B: FnMut(&C) -> Vec<sea_orm::Value>,
    M: FnMut(S::Row) -> Result<C>,
{
    for_each_keyset_page(
        page_limit,
        |cursor: Option<&C>| {
            let params = cursor.map_or_else(Vec::new, &mut bind);
            async move {
                source
                    .query_page(query, page_size, params)
                    .await
                    .context(context)
            }
        },
        map,
    )
    .await
}

async fn load_grant_tuples<S: KeysetSource>(
    source: &S,
    page_size: i64,
    page_limit: usize,
    tuples: &mut HashSet<Tuple>,
) -> Result<()> {
    load_keyset(
        source,
        &GRANTS_QUERY,
        page_size,
        page_limit,
        "failed to load membership grants",
        bind_grant_cursor,
        |row| {
            let member_id = row.uuid("member_id")?;
            let user_id = row.uuid("user_id")?;
            let project_id = row.uuid("project_id")?;
            let resource = row.string("resource")?;
            let permission = row.string("permission")?;
            if let Some(tuple) = tuple_for_grant(&resource, &permission, project_id, user_id) {
                tuples.insert(tuple);
            }
            Ok((member_id, resource, permission))
        },
    )
    .await
}

async fn load_owner_tuples<S: KeysetSource>(
    source: &S,
    page_size: i64,
    page_limit: usize,
    tuples: &mut HashSet<Tuple>,
) -> Result<()> {
    load_keyset(
        source,
        &OWNERS_QUERY,
        page_size,
        page_limit,
        "failed to load project owners",
        bind_uuid_pair,
        |row| {
            let user_id = row.uuid("user_id")?;
            let project_id = row.uuid("project_id")?;
            tuples.insert(Tuple::user("project", project_id, "owner", user_id));
            Ok((project_id, user_id))
        },
    )
    .await
}

async fn load_project_parent_tuples<S: KeysetSource>(
    source: &S,
    page_size: i64,
    page_limit: usize,
    tuples: &mut HashSet<Tuple>,
) -> Result<()> {
    load_keyset(
        source,
        &PARENTS_QUERY,
        page_size,
        page_limit,
        "failed to load organization parents",
        bind_uuid,
        |row| {
            let project_id = row.uuid("id")?;
            let owner_id = row.uuid("owner_id")?;
            tuples.insert(Tuple::object(
                "project",
                project_id,
                "organization",
                "organization",
                owner_id,
            ));
            Ok(project_id)
        },
    )
    .await
}

fn visibility_tuple_for_row(
    project_id: Uuid,
    visibility: &str,
    status: &str,
    owner_type: &str,
    owner_id: Uuid,
) -> Option<Tuple> {
    if !status.eq_ignore_ascii_case("active") {
        return None;
    }
    if visibility.eq_ignore_ascii_case("public") {
        return Some(public_wildcard(project_id));
    }
    if visibility.eq_ignore_ascii_case("internal")
        && owner_type.eq_ignore_ascii_case("organization")
    {
        return Some(Tuple::userset(
            "project",
            project_id,
            "viewer",
            "organization",
            owner_id,
            "viewer",
        ));
    }
    None
}

async fn load_visibility_tuples<S: KeysetSource>(
    source: &S,
    page_size: i64,
    page_limit: usize,
    tuples: &mut HashSet<Tuple>,
) -> Result<()> {
    load_keyset(
        source,
        &VISIBILITY_QUERY,
        page_size,
        page_limit,
        "failed to load project visibility",
        bind_uuid,
        |row| {
            let project_id = row.uuid("id")?;
            let visibility = row.string("visibility")?;
            let status = row.string("status")?;
            let owner_type = row.string("owner_type")?;
            let owner_id = row.uuid("owner_id")?;
            if let Some(tuple) =
                visibility_tuple_for_row(project_id, &visibility, &status, &owner_type, owner_id)
            {
                tuples.insert(tuple);
            }
            Ok(project_id)
        },
    )
    .await
}

async fn load_component_parent_tuples<S: KeysetSource>(
    source: &S,
    page_size: i64,
    page_limit: usize,
    tuples: &mut HashSet<Tuple>,
) -> Result<()> {
    load_keyset(
        source,
        &COMPONENTS_QUERY,
        page_size,
        page_limit,
        "failed to load component parents",
        bind_uuid,
        |row| {
            let component_id = row.uuid("id")?;
            let project_id = row.uuid("project_id")?;
            tuples.insert(Tuple::object(
                "component",
                component_id,
                "project",
                "project",
                project_id,
            ));
            Ok(component_id)
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_read_becomes_viewer() {
        let project_id = Uuid::nil();
        let user_id = Uuid::from_u128(1);
        let tuple = tuple_for_grant("project", "read", project_id, user_id).expect("tuple");
        assert_eq!(tuple.object_type, "project");
        assert_eq!(tuple.relation, "viewer");
        assert_eq!(tuple.user_id, user_id.to_string());
    }

    #[test]
    fn generic_component_grant_becomes_component_viewer() {
        let tuple =
            tuple_for_grant("component", "read", Uuid::nil(), Uuid::from_u128(1)).expect("tuple");
        assert_eq!(tuple.object_type, "project");
        assert_eq!(tuple.relation, "component_viewer");
    }

    #[test]
    fn instance_uuid_becomes_component_editor_for_write() {
        let component_id = Uuid::from_u128(9);
        let tuple = tuple_for_grant(
            &component_id.to_string(),
            "write",
            Uuid::nil(),
            Uuid::from_u128(1),
        )
        .expect("tuple");
        assert_eq!(tuple.object_type, "component");
        assert_eq!(tuple.object_id, component_id.to_string());
        assert_eq!(tuple.relation, "editor");
    }

    #[test]
    fn diff_writes_missing_and_deletes_leftover() {
        let project_id = Uuid::from_u128(3);
        let desired = vec![Tuple::wildcard_user("project", project_id, "viewer")];
        let leftover = Tuple::user("project", project_id, "viewer", Uuid::from_u128(8));
        let (writes, deletes) = diff_tuples(&desired, std::slice::from_ref(&leftover));
        assert_eq!(writes, desired);
        assert_eq!(deletes, vec![leftover]);
    }

    #[test]
    fn diff_does_not_touch_already_matching_tuples() {
        let project_id = Uuid::from_u128(3);
        let tuple = Tuple::wildcard_user("project", project_id, "viewer");
        let (writes, deletes) =
            diff_tuples(std::slice::from_ref(&tuple), std::slice::from_ref(&tuple));
        assert_eq!(writes, [] as [Tuple; 0]);
        assert_eq!(deletes, [] as [Tuple; 0]);
    }

    #[test]
    fn active_internal_org_project_reconciles_org_viewer_userset() {
        let project_id = Uuid::from_u128(10);
        let org_id = Uuid::from_u128(20);
        let tuple =
            visibility_tuple_for_row(project_id, "internal", "active", "organization", org_id)
                .expect("internal org userset");
        assert_eq!(tuple.object_type, "project");
        assert_eq!(tuple.relation, "viewer");
        assert_eq!(tuple.user_type, "organization");
        assert_eq!(tuple.user_id, format!("{org_id}#viewer"));
        assert!(
            visibility_tuple_for_row(project_id, "internal", "active", "personal", org_id)
                .is_none()
        );
    }

    #[test]
    fn keyset_sql_builds_parameterized_initial_and_continuation_queries_without_offset() {
        for query in [
            &GRANTS_QUERY,
            &OWNERS_QUERY,
            &PARENTS_QUERY,
            &VISIBILITY_QUERY,
            &COMPONENTS_QUERY,
        ] {
            let first = build_keyset_sql(query, false);
            assert!(!first.contains("OFFSET"));
            assert!(first.ends_with("LIMIT $1"));
            let next = build_keyset_sql(query, true);
            assert!(!next.contains("OFFSET"));
            assert!(next.contains(query.cursor_predicate));
            assert!(next.ends_with(&format!("LIMIT ${}", query.cursor_params + 1)));
        }
    }

    #[tokio::test]
    async fn keyset_pager_streams_all_pages_without_duplicates_or_offset() {
        let data = vec![1_u32, 2, 3, 4, 5];
        let mut seen = Vec::new();
        for_each_keyset_page(
            2,
            |cursor: Option<&u32>| {
                let slice: Vec<u32> = data
                    .iter()
                    .copied()
                    .filter(|v| cursor.is_none_or(|c| v > c))
                    .take(2)
                    .collect();
                async move { Ok(slice) }
            },
            |item| {
                seen.push(item);
                Ok(item)
            },
        )
        .await
        .expect("keyset stream");
        assert_eq!(seen, data);

        // Exact page boundary terminates cleanly on the empty trailing page.
        let exact = vec![10_u32, 20, 30, 40];
        let mut seen_exact = Vec::new();
        for_each_keyset_page(
            2,
            |cursor: Option<&u32>| {
                let slice: Vec<u32> = exact
                    .iter()
                    .copied()
                    .filter(|v| cursor.is_none_or(|c| v > c))
                    .take(2)
                    .collect();
                async move { Ok(slice) }
            },
            |item| {
                seen_exact.push(item);
                Ok(item)
            },
        )
        .await
        .expect("exact-boundary keyset stream");
        assert_eq!(seen_exact, exact);
        assert_eq!(bind_uuid(&Uuid::nil()).len(), 1);
        assert_eq!(bind_uuid_pair(&(Uuid::nil(), Uuid::nil())).len(), 2);
        assert_eq!(
            bind_grant_cursor(&(Uuid::nil(), "project".into(), "read".into())).len(),
            3
        );
        let disconnected = DatabaseConnection::default();
        assert!(load_desired_tuples_with_page_size(&disconnected, 0)
            .await
            .is_err());
        assert!(load_desired_tuples_with_page_size(&disconnected, 2)
            .await
            .is_err());
    }

    struct FakeRow {
        uuids: std::collections::HashMap<&'static str, Uuid>,
        strings: std::collections::HashMap<&'static str, String>,
    }

    impl FakeRow {
        fn new(
            uuids: impl IntoIterator<Item = (&'static str, Uuid)>,
            strings: impl IntoIterator<Item = (&'static str, &'static str)>,
        ) -> Self {
            Self {
                uuids: uuids.into_iter().collect(),
                strings: strings
                    .into_iter()
                    .map(|(k, v)| (k, v.to_owned()))
                    .collect(),
            }
        }
    }

    impl RowReader for FakeRow {
        fn uuid(&self, column: &str) -> Result<Uuid> {
            self.uuids
                .get(column)
                .copied()
                .ok_or_else(|| anyhow::anyhow!("missing uuid {column}"))
        }

        fn string(&self, column: &str) -> Result<String> {
            self.strings
                .get(column)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("missing string {column}"))
        }
    }

    struct FakeSource {
        pages: std::sync::Mutex<std::collections::HashMap<&'static str, Vec<Vec<FakeRow>>>>,
        cursors: std::sync::Mutex<Vec<(String, usize)>>,
    }

    #[async_trait::async_trait]
    impl KeysetSource for FakeSource {
        type Row = FakeRow;

        async fn query_page(
            &self,
            query: &KeysetQuery<'_>,
            _page_size: i64,
            cursor_values: Vec<sea_orm::Value>,
        ) -> Result<Vec<Self::Row>> {
            let mut cursors = self
                .cursors
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            cursors.push((query.select_from.to_owned(), cursor_values.len()));
            drop(cursors);
            let mut pages = self
                .pages
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let queue = pages
                .get_mut(query.select_from)
                .expect("configured table pages");
            let rows = if queue.is_empty() {
                Vec::new()
            } else {
                queue.remove(0)
            };
            drop(pages);
            Ok(rows)
        }
    }

    fn fixture_keyset_source(
        u1: Uuid,
        u2: Uuid,
        projects: [Uuid; 3],
        o1: Uuid,
        c1: Uuid,
    ) -> FakeSource {
        let [p1, p2, p3] = projects;
        let (m1, m2, m3) = (
            Uuid::from_u128(41),
            Uuid::from_u128(42),
            Uuid::from_u128(43),
        );
        let grant = |m, u, p, res, perm| {
            FakeRow::new(
                [("member_id", m), ("user_id", u), ("project_id", p)],
                [("resource", res), ("permission", perm)],
            )
        };
        let vis = |id, v, s, ot, oid| {
            FakeRow::new(
                [("id", id), ("owner_id", oid)],
                [("visibility", v), ("status", s), ("owner_type", ot)],
            )
        };
        FakeSource {
            pages: std::sync::Mutex::new(std::collections::HashMap::from([
                (
                    GRANTS_QUERY.select_from,
                    vec![
                        vec![
                            grant(m1, u1, p1, "project", "read"),
                            grant(m2, u2, p2, "unknown", "read"),
                        ],
                        vec![grant(m3, u2, p1, "component", "read")],
                    ],
                ),
                (
                    OWNERS_QUERY.select_from,
                    vec![vec![FakeRow::new(
                        [("user_id", u1), ("project_id", p1)],
                        [],
                    )]],
                ),
                (
                    PARENTS_QUERY.select_from,
                    vec![vec![FakeRow::new([("id", p1), ("owner_id", o1)], [])]],
                ),
                (
                    VISIBILITY_QUERY.select_from,
                    vec![
                        vec![
                            vis(p1, "public", "active", "organization", o1),
                            vis(p2, "internal", "active", "organization", o1),
                        ],
                        vec![vis(p3, "public", "archived", "personal", u1)],
                    ],
                ),
                (
                    COMPONENTS_QUERY.select_from,
                    vec![vec![FakeRow::new([("id", c1), ("project_id", p1)], [])]],
                ),
            ])),
            cursors: std::sync::Mutex::new(Vec::new()),
        }
    }

    #[tokio::test]
    async fn keyset_loader_streams_all_five_tables_and_advances_cursors() {
        let (u1, u2) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let projects = [
            Uuid::from_u128(11),
            Uuid::from_u128(12),
            Uuid::from_u128(13),
        ];
        let [p1, p2, p3] = projects;
        let (o1, c1) = (Uuid::from_u128(21), Uuid::from_u128(31));
        let source = fixture_keyset_source(u1, u2, projects, o1, c1);
        let tuples: HashSet<Tuple> = load_desired_tuples_from(&source, 2)
            .await
            .expect("load all 5 tables")
            .into_iter()
            .collect();
        assert!(tuples.contains(&Tuple::user("project", p1, "viewer", u1)));
        assert!(tuples.contains(&Tuple::user("project", p1, "component_viewer", u2)));
        assert!(tuples.contains(&Tuple::user("project", p1, "owner", u1)));
        assert!(tuples.contains(&Tuple::object(
            "project",
            p1,
            "organization",
            "organization",
            o1
        )));
        assert!(tuples.contains(&public_wildcard(p1)));
        assert!(tuples.contains(&Tuple::userset(
            "project",
            p2,
            "viewer",
            "organization",
            o1,
            "viewer"
        )));
        assert!(!tuples.contains(&public_wildcard(p3)));
        assert!(tuples.contains(&Tuple::object("component", c1, "project", "project", p1)));
        let cursors = source
            .cursors
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert!(cursors.contains(&(GRANTS_QUERY.select_from.to_owned(), 0)));
        assert!(cursors.contains(&(GRANTS_QUERY.select_from.to_owned(), 3)));
        assert!(cursors.contains(&(VISIBILITY_QUERY.select_from.to_owned(), 0)));
        assert!(cursors.contains(&(VISIBILITY_QUERY.select_from.to_owned(), 1)));
    }
}
