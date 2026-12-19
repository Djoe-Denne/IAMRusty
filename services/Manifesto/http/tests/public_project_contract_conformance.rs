use manifesto_application::dto::project::ProjectResponse;
use serde_json::Value;
use std::collections::BTreeSet;
use uuid::Uuid;

const CONTRACT_JSON: &str = include_str!("../../../../contracts/web-backend-contract.json");

#[test]
fn project_response_matches_canonical_web_contract_schema_and_transcript() {
    let contract: Value = serde_json::from_str(CONTRACT_JSON).expect("contract json");
    let operations = contract["operations"].as_array().expect("operations");
    let op = operations
        .iter()
        .find(|entry| entry["id"] == "manifesto.public_project.get")
        .expect("manifesto operation");

    let required_fields: BTreeSet<String> = op["response"]["backend_producer_schema"]["required"]
        .as_array()
        .expect("required")
        .iter()
        .map(|val| val.as_str().expect("field").to_string())
        .collect();

    let transcripts = contract["canonical_transcripts"]
        .as_array()
        .expect("transcripts");
    let transcript = transcripts
        .iter()
        .find(|entry| entry["id"] == "manifesto.public_project.active_read")
        .expect("manifesto transcript");
    let expected_body = &transcript["response"]["body"];

    let dto: ProjectResponse =
        serde_json::from_value(expected_body.clone()).expect("deserialize ProjectResponse");
    assert_eq!(
        dto.id,
        Uuid::parse_str("00fbda13-b49e-40f5-9447-db2fdff6517f").expect("id")
    );
    assert_eq!(dto.name, "Community Garden");
    assert_eq!(dto.status, "active");
    assert_eq!(dto.visibility, "public");
    assert_eq!(dto.owner_type, "organization");
    assert!(dto.published_at.is_some());

    let serialized = serde_json::to_value(&dto).expect("serialize ProjectResponse");
    let actual_fields: BTreeSet<String> = serialized
        .as_object()
        .expect("object")
        .keys()
        .cloned()
        .collect();

    assert_eq!(actual_fields, required_fields);
    assert_eq!(&serialized, expected_body);
}
