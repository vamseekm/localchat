use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::Settings;

use crate::{http_error::ApiError, state::AppState};

/// Handles `GET /api/settings`, returning persisted backend settings, runtime local API URL, and
/// local storage counts.
pub(crate) async fn handle(State(state): State<Arc<AppState>>) -> Result<Json<Settings>, ApiError> {
    let settings = state.storage.get_settings().await?;
    Ok(Json(state.hydrate_settings(settings)))
}
