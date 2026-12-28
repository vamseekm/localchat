use std::sync::Arc;

use axum::{Extension, Json, extract::State};
use protocol::OpenAiModelListResponse;

use crate::{
    openai::{error::OpenAiApiError, guard::AuthorizedOpenAiSettings, translate},
    state::AppState,
};

/// Handles `GET /v1/models`, listing the currently active (or idle-reloadable) local weights as an
/// OpenAI model inventory.
///
/// # Error responses
/// - `404` / `403` / `401` enforced by `/v1/*` access-guard middleware.
/// - `503 Service Unavailable` with `Retry-After: 2` while weights are loading.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    Extension(AuthorizedOpenAiSettings(settings)): Extension<AuthorizedOpenAiSettings>,
) -> Result<Json<OpenAiModelListResponse>, OpenAiApiError> {
    let response = translate::list_models(&state, &settings)?;
    Ok(Json(response))
}
