pub mod binding;
pub mod common;
pub mod component;
pub mod member;
pub mod project;

pub use binding::*;
pub use common::*;
pub use component::*;
pub use member::*;
pub use project::*;

#[cfg(test)]
mod request_bounds {
    use super::*;
    use serde_json::json;
    use validator::Validate;

    #[test]
    fn project_patch_keeps_omission_and_clear_but_rejects_excess_and_unknown_fields() {
        for value in [
            json!({}),
            json!({"description":null}),
            json!({"description":"x".repeat(1000)}),
        ] {
            let patch: UpdateProjectRequest = serde_json::from_value(value).unwrap();
            assert!(patch.validate().is_ok());
        }
        assert!(serde_json::from_value::<UpdateProjectRequest>(json!({"unexpected":1})).is_err());
        let long: UpdateProjectRequest =
            serde_json::from_value(json!({"description":"x".repeat(1001)})).unwrap();
        assert!(long.validate().is_err());
    }

    #[test]
    fn member_permissions_reject_unknown_nested_fields_and_excess_entries() {
        let grant = json!({"permission":"read", "resource":"project"});
        let decode = |permissions| {
            serde_json::from_value::<UpdateMemberPermissionsRequest>(
                json!({"permissions":permissions}),
            )
        };
        assert!(decode(vec![grant.clone(); 64]).unwrap().validate().is_ok());
        assert!(decode(vec![grant.clone(); 65]).unwrap().validate().is_err());
        let mut unknown = grant;
        unknown["extra"] = json!(true);
        assert!(decode(vec![unknown]).is_err());
    }
}
