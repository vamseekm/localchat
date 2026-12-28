use std::sync::Arc;

use axum::{
    Extension, Json,
    extract::{Path, State},
};
use protocol::OpenAiModelObject;

use crate::{
    openai::{error::OpenAiApiError, guard::AuthorizedOpenAiSettings, translate},
    state::AppState,
};

/// Handles `GET /v1/models/{id}`, returning the active local weights descriptor when `{id}`
/// matches the loaded weights ID, display name, or a supported alias (`localchat`, `local`,
/// `default`).
///
/// # Error responses
/// - `404 model_not_found` if no weights are available or `{id}` does not match.
/// - `503 model_loading` with `Retry-After: 2` while weights are loading.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    Extension(AuthorizedOpenAiSettings(settings)): Extension<AuthorizedOpenAiSettings>,
    Path(id): Path<String>,
) -> Result<Json<OpenAiModelObject>, OpenAiApiError> {
    let model = translate::get_model(&state, &settings, &id)?;
    Ok(Json(model))
}
