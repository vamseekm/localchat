use std::sync::Arc;

use axum::{
    Json,
    extract::{Query, State},
    response::{IntoResponse, Response},
};
use serde::Deserialize;

use crate::{http_error::map_weight_error, state::AppState};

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
) -> Response {
    let repos: Vec<String> = if !query.repos.trim().is_empty() {
        query
            .repos
            .split(',')
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect()
    } else if !query.repo.trim().is_empty() {
        vec![query.repo.trim().to_string()]
    } else {
        Vec::new()
    };

    match state
        .weights
        .list_hub_variants(&repos, query.base_repo.as_deref())
        .await
    {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => map_weight_error(err),
    }
}
