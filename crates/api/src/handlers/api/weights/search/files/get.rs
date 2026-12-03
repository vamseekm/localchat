use std::sync::Arc;

use axum::{
    Json,
    extract::{Query, State},
};
use protocol::HubWeightFilesResponse;
use serde::Deserialize;

use crate::{http_error::ApiError, state::AppState};

#[derive(Debug, Deserialize)]
pub(crate) struct SearchWeightFilesQuery {
    #[serde(default)]
    repo: String,
    #[serde(default)]
    repos: String,
    base_repo: Option<String>,
}

/// Handles `GET /api/weights/search/files?repos=<r1,r2>&base_repo=<owner/name>` (or single `?repo=`),
/// merging loadable GGUF precision variants across all listed Hugging Face repositories into one
/// list and returning the cleaned model card.
///
/// # Error responses
/// - `400 Bad Request` if no valid `owner/name` repository is provided.
/// - `404 Not Found` if none of the repositories exist on Hugging Face.
/// - `502 Bad Gateway` if Hugging Face Hub cannot be reached or requires authentication.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SearchWeightFilesQuery>,
) -> Result<Json<HubWeightFilesResponse>, ApiError> {
    let repos: Vec<String> = if !query.repos.trim().is_empty() {
        query
            .repos
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        let repo = query.repo.trim();
        (!repo.is_empty())
            .then(|| repo.to_string())
            .into_iter()
            .collect()
    };

    Ok(Json(
        state
            .weights
            .list_hub_variants(&repos, query.base_repo.as_deref())
            .await?,
    ))
}
