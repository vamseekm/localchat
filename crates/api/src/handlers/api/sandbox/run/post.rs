use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::{SandboxRunRequest, SandboxRunResponse};

use crate::{http_error::ApiError, state::AppState, validated_json::ValidatedJson};

/// Handles `POST /api/sandbox/run`, executing validated Python source code inside the isolated
/// embedded sandbox and returning captured stdout, stderr, return value, and execution status.
///
/// # Error responses
/// - `400 Bad Request` if `garde` validation rejects `req` (for example, blank code, oversized
///   script, or out-of-range `timeout_ms`).
/// - `500 Internal Server Error` if the sandbox worker fails unexpectedly.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    ValidatedJson(req): ValidatedJson<SandboxRunRequest>,
) -> Result<Json<SandboxRunResponse>, ApiError> {
    let response = state.sandbox.run(req).await?;
    Ok(Json(response))
}
