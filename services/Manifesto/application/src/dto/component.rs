use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

/// Request to add a component to a project
#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct AddComponentRequest {
    #[validate(length(min = 1, max = 100))]
    pub component_type: String,
}

/// Request to update a component's status
#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateComponentRequest {
    #[validate(length(max = 64))]
    pub status: String, // pending, configured, active, disabled
}

/// Component response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentResponse {
    pub id: Uuid,
    pub component_type: String,
    pub status: String,
    pub added_at: DateTime<Utc>,
    pub configured_at: Option<DateTime<Utc>>,
    pub activated_at: Option<DateTime<Utc>>,
    pub disabled_at: Option<DateTime<Utc>>,
}

/// List components response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentListResponse {
    pub data: Vec<ComponentResponse>,
}
