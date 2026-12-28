use std::sync::Arc;

use attachments::SandboxProjection;
use axum::{Json, extract::State};
use protocol::{SandboxRunRequest, SandboxRunResponse};

use crate::{
    attachment_context::{to_prompt_attachment, to_sandbox_files},
    http_error::ApiError,
    state::AppState,
    validated_json::ValidatedJson,
};

/// Handles `POST /api/sandbox/run`, executing validated Python source code inside the isolated
/// embedded sandbox (optionally exposing read-only attached data files for `req.conversation_id`
/// under `/attachments/`) and returning captured stdout, stderr, return value, and execution
/// status.
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects `req` (for example, blank code, oversized
///   script, blank `conversation_id`, or out-of-range `timeout_ms`).
/// - `404 Not Found` if `req.conversation_id` does not exist or is soft-deleted.
/// - `500 Internal Server Error` if the sandbox worker fails unexpectedly.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    ValidatedJson(req): ValidatedJson<SandboxRunRequest>,
) -> Result<Json<SandboxRunResponse>, ApiError> {
    let files = match req.conversation_id.as_deref() {
        Some(conv_id) => {
            let stored = state.storage.load_conversation_attachments(conv_id).await?;
            let prompt_atts: Vec<_> = stored.iter().map(to_prompt_attachment).collect();
            let projected = SandboxProjection::build(&prompt_atts);
            to_sandbox_files(&projected)
        }
        None => Vec::new(),
    };
    let response = state.sandbox.run(req, files).await?;
    Ok(Json(response))
}
