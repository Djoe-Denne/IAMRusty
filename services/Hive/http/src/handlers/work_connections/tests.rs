use super::{
    input, json_numbers_are_js_safe, reply, version, Action, Scope, BAD, MAX_SAFE_JS_CAS_VERSION,
    MAX_SAFE_JS_INTEGER, MAX_SAFE_JS_SIGNED,
};
use axum::{
    body::to_bytes,
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
};
use hive_domain::port::work_connection::{
    Connection, Fact, Receipt, Reference, RegistrationChoice, Revision, TestOutcome, WorkReply,
    WorkRequest,
};
use serde_json::{json, Value};
use uuid::Uuid;

const CONTRACT_JSON: &str = include_str!("../../../../../../contracts/web-backend-contract.json");

fn headers_from_json(map: &serde_json::Map<String, Value>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (key, value) in map {
        let name = HeaderName::from_bytes(key.as_bytes()).expect("header name");
        let val = HeaderValue::from_str(value.as_str().expect("header string")).expect("header");
        headers.insert(name, val);
    }
    headers
}

fn sample_connection(ver: u64) -> Connection {
    Connection {
        connection_id: Uuid::parse_str("33e779e7-9fc6-4d02-84b5-ade278029d2f").expect("uuid"),
        registration_id: Uuid::parse_str("ba6366fb-2cf1-4bfc-94e3-7ae5caf21e1e").expect("uuid"),
        state: "enabled".to_string(),
        version: ver,
        generation: 1,
        revision: 1,
        label: "Annuaire Recherche".to_string(),
        configuration_version: 1,
        active_revision: Some(1),
        test_status: "verified".to_string(),
        configuration_versions: Some(vec![1]),
        history: Some(vec![Revision {
            version: ver,
            revision: 1,
            generation: 1,
            configuration_version: 1,
            active_revision: Some(1),
            state: "enabled".to_string(),
            test_status: "verified".to_string(),
            at: 1_797_225_630,
        }]),
    }
}

fn action_for_step(step_action: &str) -> Action {
    match step_action {
        "create" => Action::Create,
        "test_start" => Action::Test,
        "test_finish" => Action::Finish,
        "enable" => Action::Enable,
        "detail" => Action::Get,
        other => panic!("unexpected transcript step action: {other}"),
    }
}

fn reply_for_step(step_action: &str, expected_body: &Value) -> WorkReply {
    match step_action {
        "detail" => {
            let detail: Connection =
                serde_json::from_value(expected_body.clone()).expect("detail deserialize");
            WorkReply::Detail(detail)
        }
        "test_finish" => WorkReply::Receipt(Receipt {
            connection_id: Uuid::parse_str("33e779e7-9fc6-4d02-84b5-ade278029d2f").expect("uuid"),
            operation_id: Uuid::parse_str("11111111-2222-4333-8444-555555555553").expect("uuid"),
            version: 3,
            revision: 1,
            generation: 0,
            at: 1_797_225_620,
            fact: Fact::TestFinished {
                outcome: TestOutcome::Passed,
            },
        }),
        _ => {
            let receipt: Receipt =
                serde_json::from_value(expected_body.clone()).expect("receipt deserialize");
            WorkReply::Receipt(receipt)
        }
    }
}

#[tokio::test]
async fn canonical_hive_transcript_replays_exact_status_headers_and_json() {
    let contract: Value = serde_json::from_str(CONTRACT_JSON).expect("contract json");
    assert_eq!(
        contract["max_safe_js_integer"].as_u64(),
        Some(MAX_SAFE_JS_INTEGER)
    );
    let transcripts = contract["canonical_transcripts"].as_array().expect("array");
    let lifecycle = transcripts
        .iter()
        .find(|item| item["id"] == "hive.work_connections.create_draft_test_enable_lifecycle")
        .expect("hive transcript");

    let org = Uuid::parse_str("7f078991-da14-4361-a6ee-aef89875b287").expect("org");
    let conn = Uuid::parse_str("33e779e7-9fc6-4d02-84b5-ade278029d2f").expect("conn");
    let test_id = Uuid::parse_str("d14acf14-637b-45ab-9328-1b9f1fb24236").expect("test");

    for step in lifecycle["steps"].as_array().expect("steps") {
        let name = step["action"].as_str().expect("action");
        let action = action_for_step(name);
        let req = &step["request"];
        let headers = headers_from_json(req["headers"].as_object().expect("req headers"));
        let body_bytes = req
            .get("body")
            .map_or_else(Vec::new, |val| serde_json::to_vec(val).expect("req body"));
        let scope = Scope {
            organization: org,
            connection: (name != "create").then_some(conn),
            operation: None,
            reference: None,
            test: (name == "test_finish").then_some(test_id),
        };
        let parsed = input(action, &scope, &headers, &body_bytes);
        assert!(parsed.is_ok(), "step {name} input rejected");

        let resp_spec = &step["response"];
        let work_reply = reply_for_step(name, &resp_spec["body"]);
        let response = reply(action, &work_reply).expect("reply ok");
        assert_eq!(
            u64::from(response.status().as_u16()),
            resp_spec["status"].as_u64().expect("status"),
            "step {name} status"
        );
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL),
            Some(&HeaderValue::from_static("no-store"))
        );
        if let Some(expected_etag) = resp_spec["headers"]["etag"].as_str() {
            assert_eq!(
                response
                    .headers()
                    .get(header::ETAG)
                    .and_then(|v| v.to_str().ok()),
                Some(expected_etag),
                "step {name} etag"
            );
        }
        let bytes = to_bytes(response.into_body(), 16_384).await.expect("bytes");
        let actual_json: Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(&actual_json, &resp_spec["body"], "step {name} body");
    }
}

#[test]
fn js_safe_integer_boundaries_are_enforced_on_inputs() {
    let mut headers = HeaderMap::new();
    headers.insert(
        "if-match",
        HeaderValue::from_str(&format!("\"{MAX_SAFE_JS_CAS_VERSION}\"")).expect("header"),
    );
    assert_eq!(version(&headers), Ok(MAX_SAFE_JS_CAS_VERSION));

    headers.insert(
        "if-match",
        HeaderValue::from_str(&format!("\"{MAX_SAFE_JS_INTEGER}\"")).expect("header"),
    );
    assert_eq!(
        version(&headers),
        Err(BAD),
        "expected_version == 2^53 - 1 would overflow committed version = expected_version + 1"
    );

    let scope = Scope {
        organization: Uuid::new_v4(),
        connection: Some(Uuid::new_v4()),
        operation: None,
        reference: None,
        test: None,
    };
    let mut mut_headers = HeaderMap::new();
    mut_headers.insert("content-type", HeaderValue::from_static("application/json"));
    mut_headers.insert(
        "idempotency-key",
        HeaderValue::from_str(&Uuid::new_v4().to_string()).expect("uuid"),
    );
    mut_headers.insert("if-match", HeaderValue::from_static("\"1\""));

    let ok_rev = serde_json::to_vec(&json!({ "revision": MAX_SAFE_JS_INTEGER })).expect("json");
    assert!(matches!(
        input(Action::Enable, &scope, &mut_headers, &ok_rev),
        Ok(WorkRequest::Enable { revision, .. }) if revision == MAX_SAFE_JS_INTEGER
    ));

    let unsafe_rev =
        serde_json::to_vec(&json!({ "revision": MAX_SAFE_JS_INTEGER + 1 })).expect("json");
    assert_eq!(
        input(Action::Enable, &scope, &mut_headers, &unsafe_rev).err(),
        Some(BAD)
    );

    let unsafe_draft = serde_json::to_vec(&json!({
        "label": "Directory",
        "configuration_version": MAX_SAFE_JS_INTEGER + 1
    }))
    .expect("json");
    assert_eq!(
        input(Action::Draft, &scope, &mut_headers, &unsafe_draft).err(),
        Some(BAD)
    );

    let ok_issue = serde_json::to_vec(&json!({ "expires_at": MAX_SAFE_JS_SIGNED })).expect("json");
    assert!(input(Action::Issue, &scope, &mut_headers, &ok_issue).is_ok());

    for bad_expiry in [0_i64, -5_i64, MAX_SAFE_JS_SIGNED + 1] {
        let body = serde_json::to_vec(&json!({ "expires_at": bad_expiry })).expect("json");
        assert_eq!(
            input(Action::Issue, &scope, &mut_headers, &body).err(),
            Some(BAD)
        );
    }
}

#[test]
fn reply_fails_closed_when_any_outbound_number_exceeds_js_safe_integer() {
    assert!(json_numbers_are_js_safe(&json!({
        "a": MAX_SAFE_JS_INTEGER,
        "b": -MAX_SAFE_JS_SIGNED,
        "nested": [0, 1, "text", true, null]
    })));
    assert!(!json_numbers_are_js_safe(&json!({
        "overflow": MAX_SAFE_JS_INTEGER + 1
    })));

    let safe_detail = WorkReply::Detail(sample_connection(MAX_SAFE_JS_INTEGER));
    assert_eq!(
        reply(Action::Get, &safe_detail).map(|res| res.status()),
        Ok(StatusCode::OK)
    );

    let unsafe_detail = WorkReply::Detail(sample_connection(MAX_SAFE_JS_INTEGER + 1));
    assert_eq!(
        reply(Action::Get, &unsafe_detail).err(),
        Some(StatusCode::SERVICE_UNAVAILABLE)
    );

    let unsafe_finish = WorkReply::Receipt(Receipt {
        connection_id: Uuid::new_v4(),
        operation_id: Uuid::new_v4(),
        version: MAX_SAFE_JS_INTEGER + 1,
        revision: 1,
        generation: 0,
        at: 1_797_225_620,
        fact: Fact::TestFinished {
            outcome: TestOutcome::Passed,
        },
    });
    assert_eq!(
        reply(Action::Finish, &unsafe_finish).err(),
        Some(StatusCode::SERVICE_UNAVAILABLE)
    );

    let list_reply = WorkReply::List {
        registrations: vec![RegistrationChoice {
            registration_id: Uuid::new_v4(),
            protocol: "ldap".to_string(),
            default_version: 1,
            configuration_versions: vec![1],
        }],
        connections: vec![],
    };
    assert_eq!(
        reply(Action::List, &list_reply).map(|res| res.status()),
        Ok(StatusCode::OK)
    );

    let issued = WorkReply::Reference(Reference::Issued {
        reference_id: Uuid::new_v4(),
        entry: "A".repeat(43),
    });
    assert_eq!(
        reply(Action::Issue, &issued).map(|res| res.status()),
        Ok(StatusCode::CREATED)
    );
}
