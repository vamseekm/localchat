use std::sync::OnceLock;

use futures::{
    StreamExt,
    channel::mpsc::{self, UnboundedReceiver},
};
use protocol::{ChatRequest, HealthResponse, StreamEvent, WeightsResponse};
use serde::de::DeserializeOwned;

use super::sse::{SseChunkParser, endpoint_url};

pub struct AbortGuard {
    handle: Option<tokio::task::AbortHandle>,
}

impl Drop for AbortGuard {
    /// Aborts the background Tokio streaming task when the guard is dropped.
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

/// Returns the shared 2-thread Tokio runtime used by the native desktop HTTP client.
///
/// # Panics
/// Panics if the Tokio multi-thread runtime cannot be constructed.
fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("failed to build HTTP runtime")
    })
}

/// Returns the process-wide pooled `reqwest::Client` for native HTTP requests.
fn http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(reqwest::Client::new)
}

/// Sends an HTTP request on the background Tokio runtime and deserializes a JSON response into `T`.
///
/// # Errors
/// Returns a human-readable error string if `method` is invalid, the backend is unreachable, the
/// HTTP status is non-2xx, JSON decoding fails, or the request task is cancelled.
async fn request_json<T: DeserializeOwned + Send + 'static>(
    method: &'static str,
    base_url: &str,
    path: &str,
) -> Result<T, String> {
    let url = endpoint_url(base_url, path);
    let (tx, rx) = futures::channel::oneshot::channel();
    runtime().spawn(async move {
        let result = async {
            let parsed_method = reqwest::Method::from_bytes(method.as_bytes())
                .map_err(|err| format!("invalid HTTP method: {err}"))?;
            let resp = http_client()
                .request(parsed_method, &url)
                .send()
                .await
                .map_err(|err| format!("failed to reach backend: {err}"))?;
            if !resp.status().is_success() {
                let status = resp.status().as_u16();
                let body = resp.text().await.unwrap_or_default();
                let detail = body.trim();
                return Err(if detail.is_empty() {
                    format!("backend returned HTTP {status}")
                } else {
                    detail.to_string()
                });
            }
            resp.json::<T>()
                .await
                .map_err(|err| format!("invalid response payload: {err}"))
        }
        .await;
        let _ = tx.send(result);
    });
    rx.await
        .unwrap_or_else(|_| Err("request cancelled".to_string()))
}

/// Fetches `GET /api/health` from `base_url`.
///
/// # Errors
/// Returns an error string on network failure, non-2xx HTTP status, or invalid JSON.
pub async fn fetch_health(base_url: &str) -> Result<HealthResponse, String> {
    request_json("GET", base_url, "/api/health").await
}

/// Fetches `GET /api/weights` from `base_url`.
///
/// # Errors
/// Returns an error string on network failure, non-2xx HTTP status, or invalid JSON.
pub async fn fetch_weights(base_url: &str) -> Result<WeightsResponse, String> {
    request_json("GET", base_url, "/api/weights").await
}

/// Sends `POST /api/weights/{id}/download` to start downloading weights entry `id`.
///
/// # Errors
/// Returns an error string on network failure, non-2xx HTTP status (such as `404` or `500`), or
/// invalid JSON.
pub async fn start_weight_download(base_url: &str, id: &str) -> Result<WeightsResponse, String> {
    request_json("POST", base_url, &format!("/api/weights/{id}/download")).await
}

/// Sends `POST /api/weights/{id}/cancel` to cancel an active download for weights entry `id`.
///
/// # Errors
/// Returns an error string on network failure, non-2xx HTTP status, or invalid JSON.
pub async fn cancel_weight_download(base_url: &str, id: &str) -> Result<WeightsResponse, String> {
    request_json("POST", base_url, &format!("/api/weights/{id}/cancel")).await
}

/// Sends `DELETE /api/weights/{id}` to delete downloaded weights from disk.
///
/// # Errors
/// Returns an error string on network failure, `409 Conflict` / `404 Not Found` / `500` responses,
/// or invalid JSON.
pub async fn delete_weight(base_url: &str, id: &str) -> Result<WeightsResponse, String> {
    request_json("DELETE", base_url, &format!("/api/weights/{id}")).await
}

/// Sends `POST /api/weights/{id}/load` to activate downloaded weights in the backend engine.
///
/// # Errors
/// Returns an error string on network failure, `409 Conflict` / `404 Not Found` / `500` responses,
/// or invalid JSON.
pub async fn load_weight(base_url: &str, id: &str) -> Result<WeightsResponse, String> {
    request_json("POST", base_url, &format!("/api/weights/{id}/load")).await
}

/// Starts a `POST /api/chat` SSE stream on the background Tokio runtime, returning the event
/// receiver and an [`AbortGuard`] that aborts the HTTP request when dropped.
///
/// Connection errors, non-2xx responses, stream interruptions, and invalid SSE JSON frames are
/// delivered as [`StreamEvent::Error`] over the returned channel.
pub fn stream_chat(
    base_url: String,
    request: ChatRequest,
) -> (UnboundedReceiver<StreamEvent>, AbortGuard) {
    let (tx, rx) = mpsc::unbounded();
    let url = endpoint_url(&base_url, "/api/chat");
    let join = runtime().spawn(async move {
        let resp = match http_client().post(&url).json(&request).send().await {
            Ok(resp) => resp,
            Err(err) => {
                let _ = tx.unbounded_send(StreamEvent::Error(format!(
                    "failed to reach backend: {err}"
                )));
                return;
            }
        };
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            let message = if body.trim().is_empty() {
                format!("backend returned HTTP {status}")
            } else {
                format!("backend returned HTTP {status}: {}", body.trim())
            };
            let _ = tx.unbounded_send(StreamEvent::Error(message));
            return;
        }

        let mut parser = SseChunkParser::default();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(bytes) => {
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
                Err(err) => {
                    let _ = tx.unbounded_send(StreamEvent::Error(format!(
                        "stream interrupted: {err}"
                    )));
                    return;
                }
            }
        }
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

    (
        rx,
        AbortGuard {
            handle: Some(join.abort_handle()),
        },
    )
}
