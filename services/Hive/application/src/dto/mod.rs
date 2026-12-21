pub mod common;
pub mod external_link;
pub mod invitation;
pub mod member;
pub mod organization;
pub mod role;
pub mod sync_job;

// Re-export for convenience
pub use common::*;
pub use external_link::*;
pub use invitation::*;
pub use member::*;
pub use organization::*;
pub use role::*;
pub use sync_job::*;

#[cfg(test)]
mod request_bounds {
    use super::*;
    use serde_json::json;
    use uuid::Uuid;
    use validator::Validate;

    #[test]
    fn member_roles_are_closed_and_bounded_at_both_levels() {
        let role = json!({
            "organization_id": Uuid::new_v4(), "resource": "project", "permissions": "Read"
        });
        let mut request = json!({"roles": vec![role.clone(); 64]});
        let decode = |input| serde_json::from_value::<UpdateMemberRolesRequest>(input);
        assert!(decode(request.clone()).unwrap().validate().is_ok());
        request["extra"] = json!(true);
        assert!(decode(request.clone()).is_err());
        request.as_object_mut().unwrap().remove("extra");
        request["roles"][0]["extra"] = json!(true);
        assert!(decode(request).is_err());
        let excessive = decode(json!({"roles": vec![role.clone(); 65]})).unwrap();
        assert!(excessive.validate().is_err());
        let mut nested = decode(json!({"roles": [role]})).unwrap();
        nested.roles[0].resource = "x".repeat(257);
        assert!(nested.validate().is_err());
    }

    #[test]
    fn open_provider_configuration_is_bounded_inside_the_declared_field() {
        let config = |value| {
            serde_json::from_value::<CreateExternalLinkRequest>(json!({
                "provider_id": Uuid::new_v4(), "provider_config": {"items": value}
            }))
            .unwrap()
        };
        assert!(config(json!(vec![1; 64])).validate().is_ok());
        assert!(config(json!(vec![1; 65])).validate().is_err());
        assert!(config(json!("x".repeat(4097))).validate().is_err());
        let deep = (0..20).fold(json!(true), |child, _| json!({"node": child}));
        assert!(config(deep).validate().is_err());
    }

    #[test]
    fn provider_limits_apply_to_the_whole_tree_and_to_utf8_key_bytes() {
        let validate = |value| {
            CreateExternalLinkRequest {
                provider_id: Uuid::new_v4(),
                provider_config: value,
                sync_enabled: None,
                sync_settings: None,
            }
            .validate()
        };
        // Root array + 8 inner arrays + 7 * 63 leaves + 62 leaves = 512.
        let mut rows = vec![vec![1; 63]; 7];
        rows.push(vec![1; 62]);
        assert!(validate(json!(rows)).is_ok());
        rows[7].push(1);
        assert!(validate(json!(rows)).is_err());
        let key = "é".repeat(128);
        assert!(validate(json!({(key.as_str()): true})).is_ok());
        assert!(validate(json!({(format!("{key}a")): true})).is_err());
    }

    #[test]
    fn provider_validation_errors_do_not_retain_rejected_configuration() {
        let invalid = UpdateExternalLinkRequest {
            provider_config: None,
            sync_enabled: None,
            sync_settings: Some(json!({"payload": "x".repeat(4097)})),
        };
        let errors = invalid.validate().unwrap_err();
        let fields = errors.field_errors();
        let error = &fields["sync_settings"][0];
        assert_eq!(error.code, "options_limit");
        assert!(!error.params.contains_key("value"));
    }

    #[test]
    fn settings_and_sync_options_preserve_validation_of_the_other_fields() {
        let mut edit: UpdateOrganizationRequest = serde_json::from_value(json!({})).unwrap();
        assert!(edit.validate().is_ok());
        edit.settings = Some(json!(vec![1; 65]));
        assert!(edit
            .validate()
            .unwrap_err()
            .field_errors()
            .contains_key("settings"));
        edit.settings = None;
        edit.name = Some(String::new());
        edit.description = Some("x".repeat(1001));
        edit.avatar_url = Some("invalid".to_owned());
        let errors = edit.validate().unwrap_err();
        let fields = errors.field_errors();
        for field in ["name", "description", "avatar_url"] {
            assert!(fields.contains_key(field));
        }

        let mut job = StartSyncJobRequest {
            external_link_id: Uuid::new_v4(),
            job_type: "é".repeat(64),
            options: Some(json!(vec![1; 64])),
        };
        assert!(job.validate().is_ok());
        job.job_type.push('x');
        assert!(job
            .validate()
            .unwrap_err()
            .field_errors()
            .contains_key("job_type"));
        job.job_type.pop();
        job.options = Some(json!(vec![1; 65]));
        assert!(job
            .validate()
            .unwrap_err()
            .field_errors()
            .contains_key("options"));
    }
}
