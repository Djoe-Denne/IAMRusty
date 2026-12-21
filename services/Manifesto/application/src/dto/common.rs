use serde::{Deserialize, Serialize};

/// Pagination request parameters
#[derive(Debug, Clone, Serialize, Deserialize, validator::Validate)]
#[serde(deny_unknown_fields)]
pub struct PaginationRequest {
    #[validate(length(max = 1024))]
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

impl PaginationRequest {
    #[must_use]
    pub fn page_size(&self) -> u32 {
        self.limit.unwrap_or(20).min(100)
    }

    #[must_use]
    pub fn page_size_with_defaults(&self, default_page_size: u32, max_page_size: u32) -> u32 {
        self.limit
            .unwrap_or(default_page_size)
            .min(max_page_size.max(1))
    }

    #[must_use]
    pub fn page(&self) -> u32 {
        self.cursor
            .as_ref()
            .and_then(|c| c.parse::<u32>().ok())
            .unwrap_or(0)
    }
}

/// Pagination response metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaginationResponse {
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub total_count: Option<i64>,
}

impl PaginationResponse {
    #[must_use]
    pub const fn new(
        next_cursor: Option<String>,
        has_more: bool,
        total_count: Option<i64>,
    ) -> Self {
        Self {
            next_cursor,
            has_more,
            total_count,
        }
    }
}
