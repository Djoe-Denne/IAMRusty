use super::{
    authenticated_get, authenticated_list_contains, browser_subject, create_personal_project,
    custody, grant_creator, platform_subject, setup_with_peers, BrowserSessionRequest as _,
    ResourceRef,
};
use manifesto_setup::ManifestoOutboundOverrides;
use reqwest::{Client, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use serde_json::{json, Value};
use serial_test::serial;
use std::sync::{atomic::Ordering, Arc};
use uuid::Uuid;

const TITLE: &str = "Private project sentinel";
const EDIT: &str = "Private revised sentinel";
const DESCRIPTION: &str = "Confidential details sentinel";

async fn writer(db: &DatabaseConnection, project: Uuid, expected: i64) -> Uuid {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT name,description,content_id,content_revision FROM projects WHERE id=$1",
            [project.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(row.try_get::<String>("", "name"), Ok(label) if label=="Protected project"));
    assert!(row
        .try_get::<Option<String>>("", "description")
        .unwrap()
        .is_none());
    assert_eq!(
        row.try_get::<i64>("", "content_revision").unwrap(),
        expected
    );
    let events=db.query_all_raw(Statement::from_sql_and_values(DbBackend::Postgres,
        "SELECT payload_json::text AS payload FROM rustycog_outbox_events WHERE aggregate_id=$1",
        [project.into()])).await.unwrap();
    assert!(!events.is_empty());
    for event in events {
        let body: String = event.try_get("", "payload").unwrap();
        assert!([TITLE, EDIT, DESCRIPTION]
            .iter()
            .all(|secret| !body.contains(secret)));
    }
    row.try_get("", "content_id").unwrap()
}

async fn denied(client: &Client, base: &str, session: &str, id: Uuid, org: Uuid) {
    let resource = format!("{base}/api/projects/{id}");
    let listed = format!("{base}/api/projects");
    for request in [
        client.get(&resource),
        client.get(format!("{resource}/details")),
        client
            .get(&listed)
            .query(&[("owner_id", org.to_string()), ("search", EDIT.into())]),
        client.put(&resource).json(&json!({"description":null})),
        client
            .post(&listed)
            .json(&json!({"name":TITLE,"owner_type":"organization","owner_id":org})),
    ] {
        let response = request.browser_session(session).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()["cache-control"], "no-store");
        let body = response.text().await.unwrap();
        assert!(!body.contains("Scripted") && !body.contains(EDIT) && !body.contains(DESCRIPTION));
    }
}

async fn pending(db: &DatabaseConnection, project: Uuid) -> i64 {
    db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT count(*) AS pending FROM manifesto_custody_deliveries WHERE project_id=$1",
        [project.into()],
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get("", "pending")
    .unwrap()
}

async fn retry_receipts(db: Arc<DatabaseConnection>, records: &Arc<custody::Records>, id: Uuid) {
    use manifesto_application::ProjectPublications;
    use manifesto_infra::repository::project_publication::ProjectPublicationWriter;
    let delivery = ProjectPublications::new(
        Arc::new(ProjectPublicationWriter(db.clone())),
        records.clone(),
    );
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE manifesto_custody_deliveries SET due_at=clock_timestamp() WHERE project_id=$1",
        [id.into()],
    ))
    .await
    .unwrap();
    delivery.reconcile().await.unwrap();
    assert_eq!(pending(&db, id).await, 0);
}

#[tokio::test]
#[serial]
async fn only_the_compare_and_set_winner_is_published_and_uncertain_receipts_are_reconciled() {
    let records = Arc::new(custody::Records::default());
    let (fixture, base, client, fga, _) = Box::pin(setup_with_peers(ManifestoOutboundOverrides {
        custody: Some(records.clone()),
        ..Default::default()
    }))
    .await
    .unwrap();
    let owner = Uuid::new_v4();
    let session = browser_subject(owner);
    let org = Uuid::new_v4();
    fga.allow_all(
        platform_subject(owner),
        ResourceRef::new("organization", org),
    )
    .await
    .unwrap();
    let created = client.post(format!("{base}/api/projects")).browser_session(&session)
        .json(&json!({"owner_type":"organization","owner_id":org,"visibility":"private","name":TITLE}))
        .send().await.unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let id: Uuid =
        serde_json::from_value(created.json::<Value>().await.unwrap()["id"].clone()).unwrap();
    grant_creator(&fga, owner, id).await;
    let path = format!("{base}/api/projects/{id}");
    let update = |title: &str| {
        client
            .put(&path)
            .browser_session(&session)
            .json(&json!({"name":title}))
            .send()
    };
    *records.barrier.lock().unwrap() = Some(Arc::new(tokio::sync::Barrier::new(2)));
    let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        tokio::join!(update("First candidate"), update("Second candidate"))
    })
    .await
    .expect("both preparations must finish before either project CAS");
    *records.barrier.lock().unwrap() = None;
    let mut codes = [first.unwrap().status(), second.unwrap().status()];
    codes.sort();
    assert_eq!(codes, [StatusCode::OK, StatusCode::CONFLICT]);
    assert_eq!(records.counts(), (2, 0, 1));
    assert_eq!(pending(&fixture.db(), id).await, 0);
    writer(&fixture.db(), id, 1).await;

    // The writer commits, then delivery fails before Hive sees it.
    records.offline.store(true, Ordering::SeqCst);
    assert_eq!(
        update(EDIT).await.unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    let saved = writer(&fixture.db(), id, 2).await;
    assert_eq!(records.counts(), (2, 1, 1));
    assert_eq!(pending(&fixture.db(), id).await, 1);
    assert_eq!(
        authenticated_get(&client, &base, &session, id).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    records.offline.store(false, Ordering::SeqCst);
    retry_receipts(fixture.db(), &records, id).await;
    assert_eq!(records.counts(), (3, 0, 1));
    assert_eq!(saved, writer(&fixture.db(), id, 2).await);
    assert!(authenticated_list_contains(&client, &base, &session, id, EDIT).await);

    // Hive commits but its response is lost. No second revision may be created.
    records.lose_receipt.store(true, Ordering::SeqCst);
    assert_eq!(
        update(TITLE).await.unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(records.counts(), (4, 0, 1));
    let last = writer(&fixture.db(), id, 3).await;
    assert_eq!(pending(&fixture.db(), id).await, 1);
    retry_receipts(fixture.db(), &records, id).await;
    assert_eq!(records.counts(), (4, 0, 1));
    assert_eq!(last, writer(&fixture.db(), id, 3).await);
}

#[tokio::test]
#[serial]
async fn protected_project_metadata_and_outbox_hold_only_references_and_refuse_each_new_use() {
    let records = Arc::new(custody::Records::default());
    let (fixture, base, client, fga, _) = Box::pin(setup_with_peers(ManifestoOutboundOverrides {
        custody: Some(records.clone()),
        ..Default::default()
    }))
    .await
    .unwrap();
    let owner = Uuid::new_v4();
    let session = browser_subject(owner);
    let org = Uuid::new_v4();
    fga.allow_all(
        platform_subject(owner),
        ResourceRef::new("organization", org),
    )
    .await
    .unwrap();
    let resource = format!("{base}/api/projects");
    let create = |visibility: &str| {
        client.post(&resource).browser_session(&session).json(&json!({
        "owner_type":"organization","owner_id":org,"visibility":visibility,"name":TITLE,"description":DESCRIPTION
    }))
    };
    assert_eq!(
        create("public").send().await.unwrap().status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let created = create("private").send().await.unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    assert_eq!(created.headers()["cache-control"], "no-store");
    let body: Value = created.json().await.unwrap();
    let id: Uuid = serde_json::from_value(body["id"].clone()).unwrap();
    assert!(body["name"] == TITLE && body["description"] == DESCRIPTION);
    let first = writer(&fixture.db(), id, 0).await;
    grant_creator(&fga, owner, id).await;
    assert!(authenticated_list_contains(&client, &base, &session, id, TITLE).await);
    let path = format!("{resource}/{id}");
    let update = client
        .put(&path)
        .browser_session(&session)
        .json(&json!({"name":EDIT}))
        .send()
        .await
        .unwrap();
    assert_eq!(update.status(), StatusCode::OK);
    let body: Value = update.json().await.unwrap();
    assert!(body["name"] == EDIT && body["description"] == DESCRIPTION);
    let second = writer(&fixture.db(), id, 1).await;
    assert_ne!(first, second);
    assert!(!authenticated_list_contains(&client, &base, &session, id, TITLE).await);
    assert!(authenticated_list_contains(&client, &base, &session, id, EDIT).await);
    records.withdrawn.store(true, Ordering::SeqCst);
    denied(&client, &base, &session, id, org).await;
    assert_eq!(second, writer(&fixture.db(), id, 1).await);
    assert!(!authenticated_list_contains(&client, &base, &session, id, EDIT).await);
    let personal = create_personal_project(&client, &base, &session, "private").await;
    assert_eq!(personal["owner_id"], owner.to_string());
    records.withdrawn.store(false, Ordering::SeqCst);
    assert_eq!(
        authenticated_get(&client, &base, &session, id).await,
        StatusCode::OK
    );
    let reply = client
        .get(&path)
        .browser_session(&session)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert!(reply["name"] == EDIT && reply["description"] == DESCRIPTION);
}
