use futures::channel::mpsc::UnboundedReceiver;
use protocol::{
    Conversation, ConversationSummary, CreateConversationRequest, DownloadHubWeightRequest,
    HubWeightFilesResponse, HubWeightSearchResponse, HubWeightSort, SendConversationMessageRequest,
    Settings, SettingsPatch, StreamEvent, UpdateConversationRequest, WeightHealthResponse,
    WeightsResponse,
};
use serde::de::DeserializeOwned;

#[cfg(not(target_family = "wasm"))]
use super::native as transport;
#[cfg(target_family = "wasm")]
use super::wasm as transport;

/// Sends a bodyless JSON request and decodes the response into `T`.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
async fn req<T: DeserializeOwned + Send + 'static>(
    method: &'static str,
    base: &str,
    path: &str,
) -> Result<T, String> {
    transport::request_json::<(), T>(method, base, path, None).await
}

/// Percent-encodes one UTF-8 query parameter value without platform-specific dependencies.
fn encode_query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

/// Fetches `GET /api/weights/status`.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn fetch_weights_status(base: &str) -> Result<WeightHealthResponse, String> {
    req("GET", base, "/api/weights/status").await
}

/// Fetches `GET /api/weights`.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn fetch_weights(base: &str) -> Result<WeightsResponse, String> {
    req("GET", base, "/api/weights").await
}

/// Fetches `GET /api/weights/search?q=<query>&sort=<sort>`.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn search_hub_weights(
    base: &str,
    query: &str,
    sort: HubWeightSort,
) -> Result<HubWeightSearchResponse, String> {
    let q = encode_query_component(query);
    let path = format!("/api/weights/search?q={q}&sort={}", sort.as_str());
    req("GET", base, &path).await
}

/// Fetches `GET /api/weights/search/files` for merged GGUF precision variants and model card.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn fetch_hub_weight_files(
    base: &str,
    repos: &[String],
    base_repo: Option<&str>,
) -> Result<HubWeightFilesResponse, String> {
    let repos_q = encode_query_component(&repos.join(","));
    let mut path = format!("/api/weights/search/files?repos={repos_q}");
    if let Some(repo) = base_repo.map(str::trim).filter(|b| !b.is_empty()) {
        path.push_str("&base_repo=");
        path.push_str(&encode_query_component(repo));
    }
    req("GET", base, &path).await
}

/// Sends `POST /api/weights/download` to start downloading a custom Hugging Face GGUF variant.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn start_hub_weight_download(
    base: &str,
    request: DownloadHubWeightRequest,
) -> Result<WeightsResponse, String> {
    transport::request_json("POST", base, "/api/weights/download", Some(request)).await
}

/// Sends `POST /api/weights/{id}/download` to start or resume downloading weights entry `id`.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn start_weight_download(base: &str, id: &str) -> Result<WeightsResponse, String> {
    req("POST", base, &format!("/api/weights/{id}/download")).await
}

/// Sends `POST /api/weights/{id}/pause` to pause an active download for weights entry `id` while
/// keeping resumable partial files on disk.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn pause_weight_download(base: &str, id: &str) -> Result<WeightsResponse, String> {
    req("POST", base, &format!("/api/weights/{id}/pause")).await
}

/// Sends `POST /api/weights/{id}/cancel` to cancel an active download for weights entry `id`.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn cancel_weight_download(base: &str, id: &str) -> Result<WeightsResponse, String> {
    req("POST", base, &format!("/api/weights/{id}/cancel")).await
}

/// Sends `DELETE /api/weights/{id}` to delete downloaded weights from disk.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn delete_weight(base: &str, id: &str) -> Result<WeightsResponse, String> {
    req("DELETE", base, &format!("/api/weights/{id}")).await
}

/// Sends `POST /api/weights/{id}/load` to activate downloaded weights in the backend engine.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn load_weight(base: &str, id: &str) -> Result<WeightsResponse, String> {
    req("POST", base, &format!("/api/weights/{id}/load")).await
}

/// Fetches `GET /api/settings`.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn fetch_settings(base: &str) -> Result<Settings, String> {
    req("GET", base, "/api/settings").await
}

/// Sends `PATCH /api/settings` to persist partial settings updates.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn patch_settings(base: &str, patch: SettingsPatch) -> Result<Settings, String> {
    transport::request_json("PATCH", base, "/api/settings", Some(patch)).await
}

/// Fetches `GET /api/conversations` ordered by most recently updated first.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn fetch_conversations(base: &str) -> Result<Vec<ConversationSummary>, String> {
    req("GET", base, "/api/conversations").await
}

/// Sends `POST /api/conversations` to create a new saved conversation.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn create_conversation(
    base: &str,
    title: Option<String>,
) -> Result<Conversation, String> {
    let body = CreateConversationRequest { title };
    transport::request_json("POST", base, "/api/conversations", Some(body)).await
}

/// Fetches `GET /api/conversations/{id}` including all persisted messages.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn fetch_conversation(base: &str, id: &str) -> Result<Conversation, String> {
    req("GET", base, &format!("/api/conversations/{id}")).await
}

/// Sends `PATCH /api/conversations/{id}` to rename a conversation.
///
/// # Errors
/// Fails on network, non-2xx HTTP, or JSON decode errors.
pub async fn rename_conversation(
    base: &str,
    id: &str,
    title: String,
) -> Result<Conversation, String> {
    let path = format!("/api/conversations/{id}");
    let body = UpdateConversationRequest { title };
    transport::request_json("PATCH", base, &path, Some(body)).await
}

/// Sends `DELETE /api/conversations/{id}` to soft-delete a conversation.
///
/// # Errors
/// Fails on network or non-2xx HTTP errors.
pub async fn delete_conversation(base: &str, id: &str) -> Result<(), String> {
    transport::request_empty("DELETE", base, &format!("/api/conversations/{id}")).await
}

/// Starts a `POST /api/conversations/{id}/messages` SSE stream, returning the event receiver and
/// an [`AbortGuard`](transport::AbortGuard) that aborts the HTTP stream when dropped.
pub fn stream_conversation_message(
    base: String,
    conversation_id: String,
    request: SendConversationMessageRequest,
) -> (UnboundedReceiver<StreamEvent>, transport::AbortGuard) {
    let path = format!("/api/conversations/{conversation_id}/messages");
    transport::stream_json_sse(base, path, request)
}
