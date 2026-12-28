use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use protocol::{LinkLocalWeightRequest, WeightsResponse};
use storage::NewLocalWeight;

use crate::{http_error::ApiError, state::AppState, validated_json::ValidatedJson};

/// Handles `POST /api/weights/local`, validating the local `.gguf` path with `garde`, inspecting
/// the file (and any split shards) outside the Hugging Face cache, persisting the link in SQLite,
/// registering it in [`weights::WeightStore`], and returning `201 Created` with the updated
/// [`WeightsResponse`].
///
/// # Error responses
/// - `400 Bad Request` if the path fails validation, points to a directory/non-GGUF/auxiliary file,
///   or references an incomplete split set.
/// - `404 Not Found` if the file does not exist on disk.
/// - `409 Conflict` if the file is inside the Hugging Face cache or is already linked.
/// - `500 Internal Server Error` on unexpected filesystem or SQLite failures.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    ValidatedJson(request): ValidatedJson<LinkLocalWeightRequest>,
) -> Result<(StatusCode, Json<WeightsResponse>), ApiError> {
    // Inspect and verify the external GGUF file (plus optional Vision projector) on disk first.
    let inspected = state
        .weights
        .inspect_local_weight(&request.path, request.mmproj_path.as_deref())?;

    // Persist the verified link atomically under SQLite's active-path unique index.
    let linked = state
        .storage
        .create_local_weight(NewLocalWeight {
            name: inspected.name,
            quantization: inspected.quantization,
            entry_path: inspected.entry_path,
            files: inspected.files,
            size_bytes: inspected.size_bytes,
            mmproj_path: inspected.mmproj_path,
            mmproj_size_bytes: inspected.mmproj_size_bytes,
        })
        .await?;

    // Register in the in-memory weights store only after SQLite commits, then return snapshot.
    state.weights.register_linked_weight(linked);
    Ok((StatusCode::CREATED, Json(state.weights_snapshot())))
}
