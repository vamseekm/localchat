use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
};
use protocol::WeightsResponse;
use weights::WeightError;

use crate::{http_error::ApiError, state::AppState};

/// Handles `DELETE /api/weights/{id}`.
///
/// For externally linked local weights, this soft-deletes the SQLite record and unlinks it from
/// [`weights::WeightStore`] without ever deleting user-owned files on disk. For Hugging Face cache
/// weights, this delegates cache deletion and active/download guards to [`weights::WeightStore`].
///
/// # Error responses
/// - `404 Not Found` if `id` is neither a linked local weight nor in the catalog.
/// - `409 Conflict` if the weights entry is currently active/loading or has an active download job.
/// - `500 Internal Server Error` if updating SQLite or deleting a cached GGUF file fails.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<WeightsResponse>, ApiError> {
    let protected_weights = state.protected_weights_name();
    let protected = protected_weights.as_deref().unwrap_or("");

    // Externally linked local weights only unlink in DB + memory and never touch user disk files.
    if let Some(linked) = state.weights.linked_local(&id) {
        if protected == linked.active_label {
            return Err(WeightError::Conflict(
                "Cannot unlink the weights currently loaded in chat.".to_string(),
            )
            .into());
        }
        state.storage.delete_local_weight(&id).await?;
        let _ = state.weights.unlink_local(&id, "");
        return Ok(Json(state.weights_snapshot()));
    }

    state.weights.delete(&id, protected)?;
    state.storage.clear_active_weight_if_matches(&id).await?;
    Ok(Json(state.weights_snapshot()))
}
