use std::sync::OnceLock;

use futures::{
    StreamExt,
    channel::mpsc::{self, UnboundedReceiver},
};
use protocol::StreamEvent;
use serde::{Serialize, de::DeserializeOwned};

use super::sse::{
    SseChunkParser, endpoint_url, flush_sse_tail, format_http_error, forward_sse_bytes,
};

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

/// Maps a non-2xx `reqwest::Response` into a readable error string preserving body detail.
async fn read_error_response(resp: reqwest::Response, prefix_status: bool) -> String {
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    format_http_error(status, &body, prefix_status)
}

/// Dispatches an HTTP request with an optional JSON body on the background Tokio pool and runs
/// `decode` on any 2xx response.
///
/// # Errors
/// Returns an error string if `method` is invalid, the backend is unreachable, the status is
/// non-2xx, `decode` fails, or the task is cancelled.
async fn send_request<B, T, F, Fut>(
    method: &'static str,
    base_url: &str,
    path: &str,
    body: Option<B>,
    decode: F,
) -> Result<T, String>
where
    B: Serialize + Send + 'static,
    T: Send + 'static,
    F: FnOnce(reqwest::Response) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<T, String>> + Send,
{
    let url = endpoint_url(base_url, path);
    let (tx, rx) = futures::channel::oneshot::channel();
    // Run reqwest on the dedicated Tokio pool so GPUI's executor stays independent of Tokio.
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
                return Err(read_error_response(resp, false).await);
            }
            decode(resp).await
        }
        .await;
        let _ = tx.send(result);
    });
    rx.await
        .unwrap_or_else(|_| Err("request cancelled".to_string()))
}

/// Sends an HTTP request with an optional JSON body and deserializes a JSON response into `T`.
///
/// # Errors
/// Returns an error string on network failure, non-2xx status, invalid JSON, or cancellation.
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
    send_request(method, base_url, path, body, |resp| async move {
        resp.json::<T>()
            .await
            .map_err(|err| format!("invalid response payload: {err}"))
    })
    .await
}

/// Sends an HTTP request expecting an empty 2xx response (such as `204 No Content`).
///
/// # Errors
/// Returns an error string if the backend is unreachable or returns non-2xx.
pub(super) async fn request_empty(
    method: &'static str,
    base_url: &str,
    path: &str,
) -> Result<(), String> {
    send_request::<(), _, _, _>(method, base_url, path, None, |_| async { Ok(()) }).await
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
        let req = http_client().post(&url).json(&body);
        let result: Result<(), String> = async {
            // Send the POST request and fail fast on transport or non-2xx HTTP errors.
            let resp = req
                .send()
                .await
                .map_err(|err| format!("failed to reach backend: {err}"))?;
            if !resp.status().is_success() {
                return Err(read_error_response(resp, true).await);
            }

            // Incrementally decode SSE frames from raw byte chunks until Done, Error, or EOF.
            let mut parser = SseChunkParser::default();
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let bytes = chunk.map_err(|err| format!("stream interrupted: {err}"))?;
                if !forward_sse_bytes(&mut parser, &bytes, &tx) {
                    return Ok(());
                }
            }
            flush_sse_tail(&mut parser, &tx);
            Ok(())
        }
        .await;
        if let Err(err) = result {
            let _ = tx.unbounded_send(StreamEvent::Error(err));
        }
    });

    (
        rx,
        AbortGuard {
            handle: Some(join.abort_handle()),
        },
    )
}
