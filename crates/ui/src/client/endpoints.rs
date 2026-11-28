use futures::channel::mpsc::UnboundedReceiver;
use protocol::{
    Conversation, ConversationSummary, CreateConversationRequest, WeightHealthResponse,
    SendConversationMessageRequest, Settings, SettingsPatch, StreamEvent,
    UpdateConversationRequest, WeightsResponse,
};

#[cfg(not(target_family = "wasm"))]
use super::native as transport;
#[cfg(target_family = "wasm")]
use super::wasm as transport;

/// Fetches `GET /api/weights/status` from `base_url`.
///
/// # Errors
/// Returns an error string on network failure, non-2xx HTTP status, or invalid JSON.
pub async fn fetch_weights_status(base_url: &str) -> Result<WeightHealthResponse, String> {
    transport::request_json::<(), _>("GET", base_url, "/api/weights/status", None).await
}

/// Fetches `GET /api/weights` from `base_url`.
///
/// # Errors
/// Returns an error string on network failure, non-2xx HTTP status, or invalid JSON.
pub async fn fetch_weights(base_url: &str) -> Result<WeightsResponse, String> {
    transport::request_json::<(), _>("GET", base_url, "/api/weights", None).await
}

/// Sends `POST /api/weights/{id}/download` to start downloading weights entry `id`.
///
/// # Errors
/// Returns an error string on network failure, non-2xx HTTP status, or invalid JSON.
pub async fn start_weight_download(base_url: &str, id: &str) -> Result<WeightsResponse, String> {
    transport::request_json::<(), _>("POST", base_url, &format!("/api/weights/{id}/download"), None)
        .await
}

/// Sends `POST /api/weights/{id}/cancel` to cancel an active download for weights entry `id`.
///
/// # Errors
/// Returns an error string on network failure, non-2xx HTTP status, or invalid JSON.
pub async fn cancel_weight_download(base_url: &str, id: &str) -> Result<WeightsResponse, String> {
    transport::request_json::<(), _>("POST", base_url, &format!("/api/weights/{id}/cancel"), None)
        .await
}

/// Sends `DELETE /api/weights/{id}` to delete downloaded weights from disk.
///
/// # Errors
/// Returns an error string on network failure, `409 Conflict` / `404 Not Found` / `500` responses,
/// or invalid JSON.
pub async fn delete_weight(base_url: &str, id: &str) -> Result<WeightsResponse, String> {
    transport::request_json::<(), _>("DELETE", base_url, &format!("/api/weights/{id}"), None).await
}

/// Sends `POST /api/weights/{id}/load` to activate downloaded weights in the backend engine.
///
/// # Errors
/// Returns an error string on network failure, `409 Conflict` / `404 Not Found` / `500` responses,
/// or invalid JSON.
pub async fn load_weight(base_url: &str, id: &str) -> Result<WeightsResponse, String> {
    transport::request_json::<(), _>("POST", base_url, &format!("/api/weights/{id}/load"), None)
        .await
}

/// Fetches `GET /api/settings` from `base_url`.
///
/// # Errors
/// Returns an error string on network failure, non-2xx HTTP status, or invalid JSON.
pub async fn fetch_settings(base_url: &str) -> Result<Settings, String> {
    transport::request_json::<(), _>("GET", base_url, "/api/settings", None).await
}

/// Sends `PATCH /api/settings` to persist partial settings updates.
///
/// # Errors
/// Returns an error string on network failure, `400 Bad Request`, `500`, or invalid JSON.
pub async fn patch_settings(base_url: &str, patch: SettingsPatch) -> Result<Settings, String> {
    transport::request_json("PATCH", base_url, "/api/settings", Some(patch)).await
}

/// Fetches `GET /api/conversations` ordered by most recently updated first.
///
/// # Errors
/// Returns an error string on network failure, non-2xx HTTP status, or invalid JSON.
pub async fn fetch_conversations(base_url: &str) -> Result<Vec<ConversationSummary>, String> {
    transport::request_json::<(), _>("GET", base_url, "/api/conversations", None).await
}

/// Sends `POST /api/conversations` to create a new saved conversation.
///
/// # Errors
/// Returns an error string on network failure, non-2xx HTTP status, or invalid JSON.
pub async fn create_conversation(
    base_url: &str,
    title: Option<String>,
) -> Result<Conversation, String> {
    transport::request_json(
        "POST",
        base_url,
        "/api/conversations",
        Some(CreateConversationRequest { title }),
    )
    .await
}

/// Fetches `GET /api/conversations/{id}` including all persisted messages.
///
/// # Errors
/// Returns an error string on network failure, `404 Not Found`, or invalid JSON.
pub async fn fetch_conversation(base_url: &str, id: &str) -> Result<Conversation, String> {
    transport::request_json::<(), _>("GET", base_url, &format!("/api/conversations/{id}"), None)
        .await
}

/// Sends `PATCH /api/conversations/{id}` to rename a conversation.
///
/// # Errors
/// Returns an error string on network failure, `400` / `404`, or invalid JSON.
pub async fn rename_conversation(
    base_url: &str,
    id: &str,
    title: String,
) -> Result<Conversation, String> {
    transport::request_json(
        "PATCH",
        base_url,
        &format!("/api/conversations/{id}"),
        Some(UpdateConversationRequest { title }),
    )
    .await
}

/// Sends `DELETE /api/conversations/{id}` to soft-delete a conversation.
///
/// # Errors
/// Returns an error string on network failure or non-2xx HTTP status.
pub async fn delete_conversation(base_url: &str, id: &str) -> Result<(), String> {
    transport::request_empty("DELETE", base_url, &format!("/api/conversations/{id}")).await
}

/// Starts a `POST /api/conversations/{conversation_id}/messages` SSE stream, returning the event
/// receiver and an [`AbortGuard`](transport::AbortGuard) that aborts the HTTP stream when dropped.
///
/// Connection errors, non-2xx responses, stream interruptions, and invalid SSE frames are
/// delivered as [`StreamEvent::Error`] over the returned channel.
pub fn stream_conversation_message(
    base_url: String,
    conversation_id: String,
    request: SendConversationMessageRequest,
) -> (UnboundedReceiver<StreamEvent>, transport::AbortGuard) {
    transport::stream_json_sse(
        base_url,
        format!("/api/conversations/{conversation_id}/messages"),
        request,
    )
}
