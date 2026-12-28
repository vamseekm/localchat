use std::sync::Arc;

use axum::{Json, extract::State};
use protocol::{ConversationSearchResponse, SearchConversationsQuery};

use crate::{http_error::ApiError, state::AppState, validated_query::ValidatedQuery};

/// Handles `GET /api/conversations/search?q=<query>&limit=<n>`, running a bounded SQLite FTS5
/// search across active conversation titles and messages.
///
/// # Error responses
/// - `400 Bad Request` if `q` is missing/blank/too long or `limit` falls outside `1..=50`.
/// - `500 Internal Server Error` if querying SQLite fails.
pub(crate) async fn handle(
    State(state): State<Arc<AppState>>,
    ValidatedQuery(query): ValidatedQuery<SearchConversationsQuery>,
) -> Result<Json<ConversationSearchResponse>, ApiError> {
    Ok(Json(state.storage.search_conversations(&query).await?))
}
