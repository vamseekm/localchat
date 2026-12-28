use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::{DownloadHubVisionRequest, WeightsResponse};

use crate::{http_error::ApiError, state::AppState, validated_json::ValidatedJson};

/// Handles `POST /api/weights/vision/download`, validating the Hugging Face Vision (`mmproj`)
/// sidecar request with `garde`, registering and starting or queuing the download via
/// [`weights::WeightStore`], and returning the updated [`WeightsResponse`].
///
/// # Error responses
/// - `400 Bad Request` if the repository identifier or Vision `.gguf` file paths fail validation.
/// - `500 Internal Server Error` if creating the cache directory or initializing the Hub client fails.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    ValidatedJson(request): ValidatedJson<DownloadHubVisionRequest>,
) -> Result<Json<WeightsResponse>, ApiError> {
    state.weights.start_hub_vision_download(&request)?;
    Ok(Json(state.weights_snapshot()))
}
