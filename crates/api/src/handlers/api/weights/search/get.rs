use std::str::FromStr;
use std::sync::Arc;

use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use protocol::HubWeightSort;
use serde::Deserialize;

use crate::{http_error::map_weight_error, state::AppState};

const DEFAULT_SEARCH_LIMIT: usize = 12;

#[derive(Debug, Deserialize)]
pub(crate) struct SearchWeightsQuery {
    #[serde(default)]
    q: String,
    sort: Option<String>,
    limit: Option<usize>,
}

/// Handles `GET /api/weights/search?q=<query>&sort=<downloads|trending|likes|recent>&limit=<n>`,
/// returning merged Hugging Face GGUF models ordered by `sort`.
///
/// # Error responses
/// - `400 Bad Request` if `q` is empty or `sort` is unrecognized.
/// - `502 Bad Gateway` if Hugging Face Hub cannot be reached or rejects the request.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SearchWeightsQuery>,
) -> Response {
    let sort = match query.sort.as_deref() {
        Some(raw) => match HubWeightSort::from_str(raw) {
            Ok(parsed) => parsed,
            Err(msg) => return (StatusCode::BAD_REQUEST, msg).into_response(),
        },
        None => HubWeightSort::Downloads,
    };
    let limit = query.limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
    match state.weights.search_hub(&query.q, sort, limit).await {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => map_weight_error(err),
    }
}
