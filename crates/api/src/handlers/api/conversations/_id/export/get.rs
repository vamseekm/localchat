use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use protocol::{ConversationExporter, ExportConversationQuery};

use crate::{http_error::ApiError, state::AppState, validated_query::ValidatedQuery};

/// Handles `GET /api/conversations/{id}/export?format=markdown|html&mode=standard|print`,
/// formatting a saved conversation into downloadable Markdown or standalone print-ready HTML.
///
/// # Error responses
/// - `400 Bad Request` if `format` or `mode` is invalid (for example `format=json` or
///   `format=markdown&mode=print`).
/// - `404 Not Found` if `id` does not exist or was soft-deleted.
/// - `500 Internal Server Error` if loading the conversation from SQLite fails.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    ValidatedQuery(query): ValidatedQuery<ExportConversationQuery>,
) -> Result<Response, ApiError> {
    let conversation = state.storage.get_conversation(&id).await?;
    let exported = ConversationExporter::export(&conversation, query.format, query.mode);

    let disposition = HeaderValue::from_str(&exported.content_disposition)
        .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    let headers = [
        (
            header::CONTENT_TYPE,
            HeaderValue::from_static(exported.content_type),
        ),
        (header::CONTENT_DISPOSITION, disposition),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        (
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ),
    ];
    Ok((StatusCode::OK, headers, exported.body).into_response())
}
