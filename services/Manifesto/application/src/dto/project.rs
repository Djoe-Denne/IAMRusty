use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use manifesto_domain::value_objects::FieldUpdate;

use crate::dto::ComponentResponse;

/// Request to create a new project
#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateProjectRequest {
    #[validate(length(min = 1, max = 255))]
    pub name: String,

    #[validate(length(max = 1000))]
    pub description: Option<String>,

    #[validate(length(max = 32))]
    pub owner_type: String, // personal or organization

    pub owner_id: Option<Uuid>, // Required for organization projects

    #[validate(length(max = 32))]
    pub visibility: Option<String>, // private, internal, public
}

/// Request to update a project
#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateProjectRequest {
    #[validate(length(min = 1, max = 255))]
    pub name: Option<String>,

    #[serde(default, skip_serializing_if = "FieldUpdate::is_unchanged")]
    #[validate(custom(function = "validate_description_change"))]
    pub description: FieldUpdate<Option<String>>,

    #[validate(length(max = 32))]
    pub visibility: Option<String>,
}

fn validate_description_change(
    value: &FieldUpdate<Option<String>>,
) -> Result<(), validator::ValidationError> {
    if matches!(value, FieldUpdate::Set(Some(text)) if text.len() > 1000) {
        return Err(validator::ValidationError::new("description_too_long"));
    }
    Ok(())
}

/// Project response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectResponse {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub status: String,
    pub owner_type: String,
    pub owner_id: Uuid,
    pub created_by: Uuid,
    pub visibility: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by_label: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub published_at: Option<DateTime<Utc>>,
}

/// Detailed project response with components and member count
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectDetailResponse {
    #[serde(flatten)]
    pub project: ProjectResponse,
    pub components: Vec<ComponentResponse>,
    pub member_count: i64,
}

/// List projects response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectListResponse {
    pub data: Vec<ProjectResponse>,
    pub pagination: crate::dto::PaginationResponse,
}
