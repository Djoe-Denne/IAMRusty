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
}
