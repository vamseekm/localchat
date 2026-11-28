use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    response::{IntoResponse, Response},
};

use crate::{http_error::map_storage_error, state::AppState};

/// Handles `GET /api/settings`, returning persisted backend settings and local storage counts.
pub(crate) async fn handle(State(state): State<Arc<AppState>>) -> Response {
    match state.storage.get_settings().await {
        Ok(settings) => Json(settings).into_response(),
        Err(err) => map_storage_error(err),
    }
}
