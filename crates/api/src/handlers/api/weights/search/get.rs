use std::str::FromStr;
use std::sync::Arc;

use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
};
use protocol::{HubWeightSearchResponse, HubWeightSort};
use serde::Deserialize;

use crate::{http_error::ApiError, state::AppState};

const DEFAULT_SEARCH_LIMIT: usize = 15;

#[derive(Debug, Deserialize)]
pub(crate) struct SearchWeightsQuery {
    #[serde(default)]
    q: String,
    sort: Option<String>,
    limit: Option<usize>,
}

/// Handles `GET /api/weights/search?q=<query>&sort=<trending|newest|downloads|likes>&limit=<n>`,
/// returning Hugging Face GGUF repositories ordered by `sort` (browsing all GGUF repositories when
/// `q` is empty).
///
/// # Error responses
/// - `400 Bad Request` if `sort` is unrecognized.
/// - `502 Bad Gateway` if Hugging Face Hub cannot be reached or rejects the request.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SearchWeightsQuery>,
) -> Result<Json<HubWeightSearchResponse>, ApiError> {
    let sort = query
        .sort
        .as_deref()
        .map(HubWeightSort::from_str)
        .transpose()
        .map_err(|msg| ApiError::new(StatusCode::BAD_REQUEST, msg))?
        .unwrap_or(HubWeightSort::Trending);
    let limit = query.limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
    Ok(Json(state.weights.search_hub(&query.q, sort, limit).await?))
}
