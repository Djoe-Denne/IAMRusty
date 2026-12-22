use super::{
    browser_subject, create_personal_project, custody, grant_creator, grant_write,
    platform_subject, setup_with_peers, BrowserSessionRequest as _, Permission, ResourceRef,
};
use manifesto_setup::ManifestoOutboundOverrides;
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use serial_test::serial;
use std::sync::{atomic::Ordering, Arc};
use uuid::Uuid;

struct Editor {
    client: Client,
    session: String,
    path: String,
}

impl Editor {
    async fn post(&self, action: Value, status: StatusCode) -> Value {
        let response = self
            .client
            .post(&self.path)
            .browser_session(&self.session)
            .json(&action)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status);
        assert_eq!(response.headers()["cache-control"], "no-store");
        let body = response.text().await.unwrap();
        if status != StatusCode::OK {
            for marker in ["sentinel", "Blue flowers", "YWJj", "ciphertext", "wrapped"] {
                assert!(!body.contains(marker), "private content in error response");
            }
            if status == StatusCode::FORBIDDEN && !body.is_empty() {
                return serde_json::from_str(&body).unwrap();
            }
            return Value::Null;
        }
        serde_json::from_str(&body).unwrap()
    }

    async fn save(&self, action: Value) -> Value {
        let body = self.post(action, StatusCode::OK).await;
        assert_eq!(body["result"], "saved");
        let reference = &body["reference"];
        assert!(reference["record"]
            .as_str()
            .is_some_and(|s| Uuid::parse_str(s).is_ok()));
        assert!(reference["revision"].as_i64().is_some_and(|v| v >= 0));
        reference.clone()
    }
}

#[tokio::test]
#[serial]
async fn every_editor_operation_rechecks_current_project_access_and_key_authority() {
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
        .json(&json!({"name":"Private notes","owner_type":"organization","owner_id":org,"visibility":"private"}))
        .send().await.unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let id: Uuid =
        serde_json::from_value(created.json::<Value>().await.unwrap()["id"].clone()).unwrap();
    grant_creator(&fga, owner, id).await;
    let path = format!("{base}/api/projects/{id}/private-content");
    let collaborator = Uuid::new_v4();
    let second = Editor {
        client: client.clone(),
        session: browser_subject(collaborator),
        path: path.clone(),
    };
    let editor = Editor {
        client: client.clone(),
        session,
        path,
    };
    let draft = editor
        .save(json!({"action":"save_draft","text":"Draft sentinel"}))
        .await;
    let read = json!({"action":"read_draft","reference":draft});
    let restored = editor.post(read.clone(), StatusCode::OK).await;
    assert!(matches!(restored["text"].as_str(), Some("Draft sentinel")));
    let reads = records.reads.load(Ordering::SeqCst);
    let (_direct, direct_url) = fixture.direct_server().await.unwrap();
    for (request, expected) in [
        (client.post(&editor.path), StatusCode::UNAUTHORIZED),
        (
            Client::new()
                .post(format!("{direct_url}/api/projects/{id}/private-content"))
                .header("x-principal-iss", crate::common::PLATFORM_ISSUER)
                .header("x-principal-sub", owner.to_string()),
            StatusCode::FORBIDDEN,
        ),
    ] {
        let refusal = request.json(&read).send().await.unwrap();
        assert_eq!(refusal.status(), expected);
        assert!(!refusal.text().await.unwrap().contains("sentinel"));
    }
    let foreign = second.post(read.clone(), StatusCode::FORBIDDEN).await;
    assert!(
        foreign.is_null(),
        "project guard must reject before the handler"
    );
    assert_eq!(records.reads.load(Ordering::SeqCst), reads);
    let added = client
        .post(format!("{base}/api/projects/{id}/members"))
        .browser_session(&editor.session)
        .json(&json!({"user_id":collaborator,"resource":"project","permission":"write"}))
        .send()
        .await
        .unwrap();
    assert_eq!(added.status(), StatusCode::CREATED);
    grant_write(&fga, collaborator, id).await;
    fga.allow(
        platform_subject(collaborator),
        Permission::Read,
        ResourceRef::new("project", id),
    )
    .await
    .unwrap();
    let personal = create_personal_project(&client, &base, &editor.session, "private").await;
    let personal_id = serde_json::from_value::<Uuid>(personal["id"].clone()).unwrap();
    grant_creator(&fga, owner, personal_id).await;
    let personal = Editor {
        client,
        session: editor.session.clone(),
        path: format!("{base}/api/projects/{personal_id}/private-content"),
    };
    personal.post(read.clone(), StatusCode::FORBIDDEN).await;
    exercise_materials(&editor, &second, &records, read, draft, org).await;
}

async fn exercise_materials(
    editor: &Editor,
    second: &Editor,
    records: &custody::Records,
    read: Value,
    draft: Value,
    org: Uuid,
) {
    editor
        .post(
            json!({"action":"save_draft","text":"sentinel","organization":org}),
            StatusCode::BAD_REQUEST,
        )
        .await;
    editor.post(json!({"action":"post_message","text":"sentinel","attachment":{"name":"../file","data":"eA=="}}),
        StatusCode::UNPROCESSABLE_ENTITY).await;
    let attachment = json!({"name":"sentinel.txt","data":"YWJj".repeat(300)});
    let text = "The sentinel arrived. Blue flowers opened. Birds left.";
    let message = editor
        .save(json!({"action":"post_message","text":text,"attachment":attachment}))
        .await;
    let fetch = json!({"action":"read_message","reference":message});
    let loaded = editor.post(fetch.clone(), StatusCode::OK).await;
    assert!(loaded["text"] == text && loaded["attachment"] == attachment);
    let find = json!({"action":"search","reference":message,"query":"blue flowers"});
    assert!(matches!(
        editor.post(find.clone(), StatusCode::OK).await["matched"].as_bool(),
        Some(true)
    ));
    let request = json!({"action":"prepare_summary","reference":message,"question":"flowers"});
    let job = editor.save(request.clone()).await;
    let run = json!({"action":"run_summary","reference":job});
    let summary = editor.save(run.clone()).await;
    let answer = json!({"action":"read_summary","reference":summary});
    let generated = editor.post(answer.clone(), StatusCode::OK).await;
    assert!(matches!(
        generated["text"].as_str(),
        Some("Blue flowers opened.")
    ));
    let shared = second.post(fetch.clone(), StatusCode::OK).await;
    assert!(shared["text"] == text && shared["attachment"] == attachment);
    for action in [&read, &run, &answer] {
        let denial = second.post(action.clone(), StatusCode::FORBIDDEN).await;
        assert!(denial["error"]
            .as_str()
            .is_some_and(|message| message.contains("Author required")));
    }
    let after = editor.post(answer.clone(), StatusCode::OK).await;
    assert!(matches!(
        after["text"].as_str(),
        Some("Blue flowers opened.")
    ));
    editor
        .post(
            json!({"action":"read_message","reference":draft}),
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await;
    records.withdrawn.store(true, Ordering::SeqCst);
    for action in [
        read,
        fetch,
        find,
        request,
        run.clone(),
        answer,
        json!({"action":"save_draft","text":"sentinel"}),
    ] {
        editor.post(action, StatusCode::SERVICE_UNAVAILABLE).await;
    }
    records.withdrawn.store(false, Ordering::SeqCst);
    assert_ne!(editor.save(run).await, summary);
}
