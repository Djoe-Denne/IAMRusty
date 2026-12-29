use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
use validator::Validate;

use hive_domain::Organization;

/// DTO for creating a new organization
#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateOrganizationRequest {
    pub protection: hive_domain::port::custody::Selection,

    #[validate(length(
        min = 1,
        max = 255,
        message = "Name must be between 1 and 255 characters"
    ))]
    pub name: String,

    #[validate(length(
        min = 1,
        max = 100,
        message = "Slug must be between 1 and 100 characters"
    ))]
    pub slug: String,

    #[validate(length(max = 1000, message = "Description cannot exceed 1000 characters"))]
    pub description: Option<String>,

    #[validate(length(max = 2048), url(message = "Avatar URL must be a valid URL"))]
    pub avatar_url: Option<String>,
}

/// DTO for updating an organization
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateOrganizationRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub avatar_url: Option<String>,
    pub settings: Option<Value>,
}

impl Validate for UpdateOrganizationRequest {
    fn validate(&self) -> Result<(), validator::ValidationErrors> {
        #[derive(Validate)]
        struct Metadata<'a> {
            #[validate(length(
                min = 1,
                max = 255,
                message = "Name must be between 1 and 255 characters"
            ))]
            name: Option<&'a str>,
            #[validate(length(max = 1000, message = "Description cannot exceed 1000 characters"))]
            description: Option<&'a str>,
            #[validate(length(max = 2048), url(message = "Avatar URL must be a valid URL"))]
            avatar_url: Option<&'a str>,
        }
        Metadata {
            name: self.name.as_deref(),
            description: self.description.as_deref(),
            avatar_url: self.avatar_url.as_deref(),
        }
        .validate()?;
        super::common::validate_options([("settings", self.settings.as_ref())])
    }
}

/// DTO for organization response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizationResponse {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub avatar_url: Option<String>,
    pub owner_user_id: Uuid,
    pub settings: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<DateTime<Utc>>,

    // Additional computed fields
    pub member_count: Option<i64>,
    pub role_count: Option<i64>,
    pub is_owner: Option<bool>,
    pub user_role: Option<String>,
}

/// DTO for organization list response with pagination
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizationListResponse {
    pub organizations: Vec<OrganizationResponse>,
    pub pagination: super::PaginationResponse,
}

/// DTO for organization search request
#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct OrganizationSearchRequest {
    #[validate(length(
        min = 1,
        max = 256,
        message = "Search term must contain 1 to 256 characters"
    ))]
    pub query: String,

    #[validate(range(min = 1, max = 100, message = "Page size must be between 1 and 100"))]
    pub page_size: Option<u32>,

    /// Organization listing and search use zero-based page numbers.
    #[validate(range(max = 100, message = "Page must be at most 100"))]
    pub page: Option<u32>,

    #[validate(length(max = 256))]
    pub role_filter: Option<String>,
}

/// DTO for organization statistics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizationStatsResponse {
    pub organization_id: Uuid,
    pub total_members: i64,
    pub active_members: i64,
    pub pending_members: i64,
    pub suspended_members: i64,
    pub total_roles: i64,
    pub custom_roles: i64,
    pub pending_invitations: i64,
    pub external_links: i64,
    pub active_sync_jobs: i64,
}

impl From<Organization> for OrganizationResponse {
    fn from(org: Organization) -> Self {
        Self {
            id: org.id,
            name: org.name,
            slug: org.slug,
            description: org.description,
            avatar_url: org.avatar_url,
            owner_user_id: org.owner_user_id,
            settings: org.settings,
            created_at: org.created_at,
            updated_at: org.updated_at,
            archived: org.archived_at.is_some(),
            archived_at: org.archived_at,
            member_count: None,
            role_count: None,
            is_owner: None,
            user_role: None,
        }
    }
}

impl OrganizationResponse {
    /// Create response with additional computed fields
    #[must_use]
    pub fn with_details(
        organization: Organization,
        member_count: Option<i64>,
        role_count: Option<i64>,
        is_owner: Option<bool>,
        user_role: Option<String>,
    ) -> Self {
        Self {
            id: organization.id,
            name: organization.name,
            slug: organization.slug,
            description: organization.description,
            avatar_url: organization.avatar_url,
            owner_user_id: organization.owner_user_id,
            settings: organization.settings,
            created_at: organization.created_at,
            updated_at: organization.updated_at,
            archived: organization.archived_at.is_some(),
            archived_at: organization.archived_at,
            member_count,
            role_count,
            is_owner,
            user_role,
        }
    }
}

impl OrganizationListResponse {
    /// Create a new list response
    #[must_use]
    pub const fn new(
        organizations: Vec<OrganizationResponse>,
        pagination: super::PaginationResponse,
    ) -> Self {
        Self {
            organizations,
            pagination,
        }
    }
}

impl Default for OrganizationSearchRequest {
    fn default() -> Self {
        Self {
            query: String::new(),
            page_size: Some(20),
            page: Some(0),
            role_filter: None,
        }
    }
}

#[cfg(test)]
mod pagination_cap_tests {
    use super::OrganizationSearchRequest;
    use crate::dto::PaginationRequest;
    use validator::Validate;

    #[test]
    fn search_and_list_requests_cap_page_at_100() {
        let valid_search = OrganizationSearchRequest {
            query: "acme".to_owned(),
            page: Some(100),
            page_size: Some(20),
            role_filter: None,
        };
        assert!(valid_search.validate().is_ok());

        let deep_search = OrganizationSearchRequest {
            page: Some(101),
            ..valid_search
        };
        assert!(deep_search.validate().is_err());

        let valid_page = PaginationRequest {
            page: Some(100),
            page_size: Some(20),
            cursor: None,
        };
        assert!(valid_page.validate().is_ok());

        let deep_page = PaginationRequest {
            page: Some(101),
            ..valid_page
        };
        assert!(deep_page.validate().is_err());
    }
}
