use futures::channel::mpsc::{self, UnboundedReceiver};
use js_sys::{Reflect, Uint8Array};
use protocol::{
    Conversation, ConversationSummary, CreateConversationRequest, HealthResponse,
    SendConversationMessageRequest, Settings, SettingsPatch, StreamEvent,
    UpdateConversationRequest, WeightsResponse,
};
use serde::{Serialize, de::DeserializeOwned};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    AbortController, Headers, ReadableStreamDefaultReader, Request, RequestInit, RequestMode,
    Response,
};

use super::sse::{SseChunkParser, endpoint_url};

pub struct AbortGuard {
    controller: Option<AbortController>,
}

impl Drop for AbortGuard {
    /// Signals the browser [`AbortController`] to cancel the in-flight `fetch` stream on drop.
    fn drop(&mut self) {
        if let Some(controller) = self.controller.take() {
            controller.abort();
        }
    }
}

/// Extracts a readable error string from a JavaScript [`JsValue`] exception or error object.
fn js_err(err: JsValue) -> String {
    err.as_string()
        .or_else(|| Reflect::get(&err, &JsValue::from_str("message")).ok()?.as_string())
        .unwrap_or_else(|| format!("{err:?}"))
}

/// Executes a same-origin browser `fetch` request with an optional JSON body and returns the
/// response body text when 2xx.
///
/// # Errors
/// Returns an error string if the browser `window` is unavailable, serialization or `fetch` fails,
/// or the HTTP status is non-2xx.
async fn fetch_text<B: Serialize>(
    method: &str,
    base_url: &str,
    path: &str,
    body: Option<&B>,
) -> Result<String, String> {
    // Construct a same-origin Fetch Request with optional JSON body and Content-Type header.
    let window = web_sys::window().ok_or_else(|| "browser window unavailable".to_string())?;
    let url = endpoint_url(base_url, path);
    let init = RequestInit::new();
    init.set_method(method);
    init.set_mode(RequestMode::SameOrigin);
    if let Some(payload) = body {
        let encoded = serde_json::to_string(payload).map_err(|err| err.to_string())?;
        init.set_body(&JsValue::from_str(&encoded));
        let headers = Headers::new().map_err(js_err)?;
        let _ = headers.set("Content-Type", "application/json");
        init.set_headers(&headers);
    }
    let req = Request::new_with_str_and_init(&url, &init).map_err(js_err)?;

    // Await the browser response and read its body text before checking HTTP status.
    let resp_val = JsFuture::from(window.fetch_with_request(&req))
        .await
        .map_err(|err| format!("failed to reach backend: {}", js_err(err)))?;
    let resp: Response = resp_val
        .dyn_into()
        .map_err(|_| "unexpected fetch response".to_string())?;
    let text_val = JsFuture::from(resp.text().map_err(js_err)?)
        .await
        .map_err(js_err)?;
    let text = text_val
        .as_string()
        .ok_or_else(|| "non-text backend response".to_string())?;

    // Map non-2xx responses to readable error text, preserving backend validation details.
    if !resp.ok() {
        let detail = text.trim();
        return Err(if detail.is_empty() {
            format!("backend returned HTTP {}", resp.status())
        } else {
            detail.to_string()
        });
    }
    Ok(text)
}

/// Executes a same-origin browser `fetch` request and deserializes the JSON body into `T`.
///
/// # Errors
/// Returns an error string on fetch rejection, non-2xx HTTP status, or JSON decoding failure.
async fn request_json<B: Serialize, T: DeserializeOwned>(
    method: &str,
    base_url: &str,
    path: &str,
    body: Option<&B>,
) -> Result<T, String> {
    let text = fetch_text(method, base_url, path, body).await?;
    serde_json::from_str(&text).map_err(|err| format!("invalid response payload: {err}"))
}

/// Fetches `GET /api/health` from `base_url` via browser `fetch`.
///
/// # Errors
/// Returns an error string on fetch rejection, non-2xx HTTP status, or invalid JSON.
pub async fn fetch_health(base_url: &str) -> Result<HealthResponse, String> {
    request_json::<(), _>("GET", base_url, "/api/health", None).await
}

/// Fetches `GET /api/weights` from `base_url` via browser `fetch`.
///
/// # Errors
/// Returns an error string on fetch rejection, non-2xx HTTP status, or invalid JSON.
pub async fn fetch_weights(base_url: &str) -> Result<WeightsResponse, String> {
    request_json::<(), _>("GET", base_url, "/api/weights", None).await
}

/// Sends `POST /api/weights/{id}/download` via browser `fetch`.
///
/// # Errors
/// Returns an error string on fetch rejection, non-2xx HTTP status, or invalid JSON.
pub async fn start_weight_download(base_url: &str, id: &str) -> Result<WeightsResponse, String> {
    request_json::<(), _>("POST", base_url, &format!("/api/weights/{id}/download"), None).await
}

/// Sends `POST /api/weights/{id}/cancel` via browser `fetch`.
///
/// # Errors
/// Returns an error string on fetch rejection, non-2xx HTTP status, or invalid JSON.
pub async fn cancel_weight_download(base_url: &str, id: &str) -> Result<WeightsResponse, String> {
    request_json::<(), _>("POST", base_url, &format!("/api/weights/{id}/cancel"), None).await
}

/// Sends `DELETE /api/weights/{id}` via browser `fetch`.
///
/// # Errors
/// Returns an error string on fetch rejection, non-2xx HTTP status, or invalid JSON.
pub async fn delete_weight(base_url: &str, id: &str) -> Result<WeightsResponse, String> {
    request_json::<(), _>("DELETE", base_url, &format!("/api/weights/{id}"), None).await
}

/// Sends `POST /api/weights/{id}/load` via browser `fetch`.
///
/// # Errors
/// Returns an error string on fetch rejection, non-2xx HTTP status, or invalid JSON.
pub async fn load_weight(base_url: &str, id: &str) -> Result<WeightsResponse, String> {
    request_json::<(), _>("POST", base_url, &format!("/api/weights/{id}/load"), None).await
}

/// Fetches `GET /api/settings` via browser `fetch`.
///
/// # Errors
/// Returns an error string on fetch rejection, non-2xx HTTP status, or invalid JSON.
pub async fn fetch_settings(base_url: &str) -> Result<Settings, String> {
    request_json::<(), _>("GET", base_url, "/api/settings", None).await
}

/// Sends `PATCH /api/settings` via browser `fetch`.
///
/// # Errors
/// Returns an error string on fetch rejection, non-2xx HTTP status, or invalid JSON.
pub async fn patch_settings(base_url: &str, patch: SettingsPatch) -> Result<Settings, String> {
    request_json("PATCH", base_url, "/api/settings", Some(&patch)).await
}

/// Fetches `GET /api/conversations` via browser `fetch`.
///
/// # Errors
/// Returns an error string on fetch rejection, non-2xx HTTP status, or invalid JSON.
pub async fn fetch_conversations(base_url: &str) -> Result<Vec<ConversationSummary>, String> {
    request_json::<(), _>("GET", base_url, "/api/conversations", None).await
}

/// Sends `POST /api/conversations` via browser `fetch`.
///
/// # Errors
/// Returns an error string on fetch rejection, non-2xx HTTP status, or invalid JSON.
pub async fn create_conversation(
    base_url: &str,
    title: Option<String>,
) -> Result<Conversation, String> {
    let payload = CreateConversationRequest { title };
    request_json("POST", base_url, "/api/conversations", Some(&payload)).await
}

/// Fetches `GET /api/conversations/{id}` via browser `fetch`.
///
/// # Errors
/// Returns an error string on fetch rejection, `404 Not Found`, or invalid JSON.
pub async fn fetch_conversation(base_url: &str, id: &str) -> Result<Conversation, String> {
    request_json::<(), _>("GET", base_url, &format!("/api/conversations/{id}"), None).await
}

/// Sends `PATCH /api/conversations/{id}` via browser `fetch`.
///
/// # Errors
/// Returns an error string on fetch rejection, `400` / `404`, or invalid JSON.
pub async fn rename_conversation(
    base_url: &str,
    id: &str,
    title: String,
) -> Result<Conversation, String> {
    let payload = UpdateConversationRequest { title };
    request_json(
        "PATCH",
        base_url,
        &format!("/api/conversations/{id}"),
        Some(&payload),
    )
    .await
}

/// Sends `DELETE /api/conversations/{id}` via browser `fetch`.
///
/// # Errors
/// Returns an error string on fetch rejection or non-2xx HTTP status.
pub async fn delete_conversation(base_url: &str, id: &str) -> Result<(), String> {
    let _ = fetch_text::<()>("DELETE", base_url, &format!("/api/conversations/{id}"), None).await?;
    Ok(())
}

/// Starts a `POST /api/conversations/{id}/messages` streaming request using `fetch`,
/// `ReadableStreamDefaultReader`, and an [`AbortController`], returning the [`StreamEvent`]
/// receiver and [`AbortGuard`].
///
/// Missing browser APIs, JSON serialization failures, fetch rejections, non-2xx HTTP statuses,
/// stream reader errors, and invalid SSE frames are sent as [`StreamEvent::Error`].
pub fn stream_conversation_message(
    base_url: String,
    conversation_id: String,
    request: SendConversationMessageRequest,
) -> (UnboundedReceiver<StreamEvent>, AbortGuard) {
    let (tx, rx) = mpsc::unbounded();
    let controller = AbortController::new().ok();
    let signal = controller.as_ref().map(AbortController::signal);
    let url = endpoint_url(
        &base_url,
        &format!("/api/conversations/{conversation_id}/messages"),
    );

    spawn_local(async move {
        // Build the JSON POST Request bound to the AbortController signal for Stop cancellation.
        let Some(window) = web_sys::window() else {
            let _ = tx.unbounded_send(StreamEvent::Error(
                "browser window unavailable".to_string(),
            ));
            return;
        };
        let body = match serde_json::to_string(&request) {
            Ok(body) => body,
            Err(err) => {
                let _ = tx.unbounded_send(StreamEvent::Error(err.to_string()));
                return;
            }
        };

        let init = RequestInit::new();
        init.set_method("POST");
        init.set_mode(RequestMode::SameOrigin);
        init.set_body(&JsValue::from_str(&body));
        if let Some(signal) = signal.as_ref() {
            init.set_signal(Some(signal));
        }

        let headers = match Headers::new() {
            Ok(h) => h,
            Err(err) => {
                let _ = tx.unbounded_send(StreamEvent::Error(js_err(err)));
                return;
            }
        };
        let _ = headers.set("Content-Type", "application/json");
        init.set_headers(&headers);

        let req = match Request::new_with_str_and_init(&url, &init) {
            Ok(req) => req,
            Err(err) => {
                let _ = tx.unbounded_send(StreamEvent::Error(js_err(err)));
                return;
            }
        };

        // Issue fetch and verify a readable 2xx response stream before entering the read loop.
        let resp_val = match JsFuture::from(window.fetch_with_request(&req)).await {
            Ok(val) => val,
            Err(err) => {
                let _ = tx.unbounded_send(StreamEvent::Error(format!(
                    "failed to reach backend: {}",
                    js_err(err)
                )));
                return;
            }
        };
        let resp: Response = match resp_val.dyn_into() {
            Ok(resp) => resp,
            Err(_) => {
                let _ = tx.unbounded_send(StreamEvent::Error(
                    "unexpected fetch response".to_string(),
                ));
                return;
            }
        };

        if !resp.ok() {
            let status = resp.status();
            let _ = tx.unbounded_send(StreamEvent::Error(format!(
                "backend returned HTTP {status}"
            )));
            return;
        }

        let Some(stream) = resp.body() else {
            let _ = tx.unbounded_send(StreamEvent::Error(
                "response had no readable stream".to_string(),
            ));
            return;
        };
        let reader: ReadableStreamDefaultReader = match stream.get_reader().dyn_into() {
            Ok(reader) => reader,
            Err(_) => {
                let _ = tx.unbounded_send(StreamEvent::Error(
                    "failed to open stream reader".to_string(),
                ));
                return;
            }
        };

        // Read ReadableStream chunks and decode SSE events until Done, Error, or EOF.
        let mut parser = SseChunkParser::default();
        loop {
            let chunk_val = match JsFuture::from(reader.read()).await {
                Ok(val) => val,
                Err(err) => {
                    let _ = tx.unbounded_send(StreamEvent::Error(js_err(err)));
                    return;
                }
            };
            let done = Reflect::get(&chunk_val, &JsValue::from_str("done"))
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if done {
                break;
            }
            let Ok(value) = Reflect::get(&chunk_val, &JsValue::from_str("value")) else {
                continue;
            };
            if value.is_undefined() || value.is_null() {
                continue;
            }
            let bytes = Uint8Array::new(&value).to_vec();
            let text = String::from_utf8_lossy(&bytes);
            for parsed in parser.push_str(&text) {
                match parsed {
                    Ok(event) => {
                        let is_done =
                            matches!(event, StreamEvent::Done | StreamEvent::Error(_));
                        if tx.unbounded_send(event).is_err() || is_done {
                            return;
                        }
                    }
                    Err(err) => {
                        let _ = tx.unbounded_send(StreamEvent::Error(err));
                        return;
                    }
                }
            }
        }
        // Flush any trailing unterminated SSE frame after the stream closes.
        for parsed in parser.finish() {
            match parsed {
                Ok(event) => {
                    let _ = tx.unbounded_send(event);
                }
                Err(err) => {
                    let _ = tx.unbounded_send(StreamEvent::Error(err));
                }
            }
        }
    });

    (rx, AbortGuard { controller })
}
