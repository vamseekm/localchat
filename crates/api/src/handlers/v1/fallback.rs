use axum::http::Uri;

use crate::openai::error::OpenAiApiError;

/// Handles unmatched paths under `/v1/*` with a structured OpenAI `404 Not Found` JSON error.
pub(crate) async fn handle(uri: Uri) -> OpenAiApiError {
    let suffix = uri.path();
    let full_path = if suffix == "/" {
        "/v1".to_string()
    } else {
        format!("/v1{suffix}")
    };
    OpenAiApiError::not_found(&full_path)
}

/// Handles unsupported HTTP methods on matched `/v1/*` routes with an OpenAI `405` JSON error.
pub(crate) async fn method_not_allowed() -> OpenAiApiError {
    OpenAiApiError::method_not_allowed()
}
