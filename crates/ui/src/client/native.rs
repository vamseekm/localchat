use std::sync::OnceLock;

use futures::{
    StreamExt,
    channel::mpsc::{self, UnboundedReceiver},
};
use protocol::StreamEvent;
use serde::{Serialize, de::DeserializeOwned};

use super::sse::{SseChunkParser, endpoint_url, flush_sse_tail, forward_sse_bytes};

/// Cancellation handle that aborts the background Tokio SSE task when dropped.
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

/// Maps a non-2xx `reqwest::Response` into a human-readable error message preserving body detail.
async fn read_error_response(resp: reqwest::Response) -> String {
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    let detail = body.trim();
    if detail.is_empty() {
        format!("backend returned HTTP {status}")
    } else {
        detail.to_string()
    }
}

/// Sends an HTTP request with an optional JSON body on the background Tokio runtime and
/// deserializes a JSON response into `T`.
///
/// # Errors
/// Returns a human-readable error string if `method` is invalid, the backend is unreachable, the
/// HTTP status is non-2xx, JSON decoding fails, or the request task is cancelled.
pub(super) async fn request_json<B, T>(
    method: &'static str,
    base_url: &str,
    path: &str,
    body: Option<B>,
) -> Result<T, String>
where
    B: Serialize + Send + 'static,
    T: DeserializeOwned + Send + 'static,
{
    let url = endpoint_url(base_url, path);
    let (tx, rx) = futures::channel::oneshot::channel();
    // Run reqwest on the dedicated Tokio pool so GPUI's async executor stays independent of Tokio.
    runtime().spawn(async move {
        let result = async {
            let parsed_method = reqwest::Method::from_bytes(method.as_bytes())
                .map_err(|err| format!("invalid HTTP method: {err}"))?;
            let mut builder = http_client().request(parsed_method, &url);
            if let Some(payload) = body {
                builder = builder.json(&payload);
            }
            let resp = builder
                .send()
                .await
                .map_err(|err| format!("failed to reach backend: {err}"))?;

            if !resp.status().is_success() {
                return Err(read_error_response(resp).await);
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

/// Sends an HTTP request expecting an empty 2xx response (such as `204 No Content`).
///
/// # Errors
/// Returns a human-readable error string if the backend is unreachable or returns non-2xx.
pub(super) async fn request_empty(
    method: &'static str,
    base_url: &str,
    path: &str,
) -> Result<(), String> {
    let url = endpoint_url(base_url, path);
    let (tx, rx) = futures::channel::oneshot::channel();
    // Dispatch the request on the background Tokio pool and check for a 2xx status.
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
                return Err(read_error_response(resp).await);
            }
            Ok(())
        }
        .await;
        let _ = tx.send(result);
    });
    rx.await
        .unwrap_or_else(|_| Err("request cancelled".to_string()))
}

/// Starts a JSON `POST` SSE stream on the background Tokio runtime and returns the event receiver
/// alongside an [`AbortGuard`] that cancels the request when dropped.
pub(super) fn stream_json_sse<B: Serialize + Send + 'static>(
    base_url: String,
    path: String,
    body: B,
) -> (UnboundedReceiver<StreamEvent>, AbortGuard) {
    let (tx, rx) = mpsc::unbounded();
    let url = endpoint_url(&base_url, &path);
    let join = runtime().spawn(async move {
        // Send the POST request and map transport or non-2xx HTTP errors into StreamEvent::Error.
        let resp = match http_client().post(&url).json(&body).send().await {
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
            let text = resp.text().await.unwrap_or_default();
            let message = if text.trim().is_empty() {
                format!("backend returned HTTP {status}")
            } else {
                format!("backend returned HTTP {status}: {}", text.trim())
            };
            let _ = tx.unbounded_send(StreamEvent::Error(message));
            return;
        }

        // Incrementally decode SSE frames from raw byte chunks until Done, Error, or EOF.
        let mut parser = SseChunkParser::default();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(bytes) => {
                    if !forward_sse_bytes(&mut parser, &bytes, &tx) {
                        return;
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
        flush_sse_tail(&mut parser, &tx);
    });

    (
        rx,
        AbortGuard {
            handle: Some(join.abort_handle()),
        },
    )
}
