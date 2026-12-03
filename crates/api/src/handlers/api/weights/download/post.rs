use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::{DownloadHubWeightRequest, WeightsResponse};

use crate::{http_error::ApiError, state::AppState, validated_json::ValidatedJson};

/// Handles `POST /api/weights/download`, validating the Hugging Face GGUF selection with `garde`,
/// registering and starting the download via [`weights::WeightStore`], and returning the updated
/// weights list.
///
/// # Error responses
/// - `400 Bad Request` if the repository identifier or GGUF file paths fail validation.
/// - `500 Internal Server Error` if creating the cache directory or initializing the Hub client fails.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    ValidatedJson(request): ValidatedJson<DownloadHubWeightRequest>,
) -> Result<Json<WeightsResponse>, ApiError> {
    state.weights.start_hub_download(&request)?;
    Ok(Json(state.weights_snapshot()))
}
