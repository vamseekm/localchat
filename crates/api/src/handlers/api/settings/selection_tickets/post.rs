use std::sync::Arc;

use axum::{Json, extract::State};

use crate::{http_error::ApiError, state::AppState};

/// Reserves a selection ticket for a browser action and its retries.
///
/// # Errors
/// Returns a server error if the ticket cannot be stored.
pub(crate) async fn handle(State(state): State<Arc<AppState>>) -> Result<Json<i64>, ApiError> {
    Ok(Json(state.storage.issue_selection_ticket().await?))
}
