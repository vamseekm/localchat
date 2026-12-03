use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use js_sys::{Reflect, Uint8Array};
use protocol::StreamEvent;
use serde::{Serialize, de::DeserializeOwned};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    AbortController, AbortSignal, Headers, ReadableStreamDefaultReader, Request, RequestInit,
    RequestMode, Response,
};

use super::sse::{
    SseChunkParser, endpoint_url, flush_sse_tail, format_http_error, forward_sse_bytes,
};

/// Cancellation handle that aborts the browser `fetch` stream via [`AbortController`] on drop.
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

/// Reads a named JS property from `obj`, returning `None` if absent or unreadable.
fn js_prop(obj: &JsValue, key: &str) -> Option<JsValue> {
    Reflect::get(obj, &JsValue::from_str(key)).ok()
}

/// Extracts a readable error string from a JavaScript [`JsValue`] exception or error object.
fn js_err(err: JsValue) -> String {
    err.as_string()
        .or_else(|| js_prop(&err, "message")?.as_string())
        .unwrap_or_else(|| format!("{err:?}"))
}

/// Executes a same-origin browser `fetch` with an optional JSON body and abort signal.
///
/// # Errors
/// Returns an error string if `window` is unavailable, JSON encoding fails, or `fetch` rejects.
async fn send_fetch<B: Serialize>(
    method: &str,
    base_url: &str,
    path: &str,
    body: Option<&B>,
    signal: Option<&AbortSignal>,
) -> Result<Response, String> {
    // Build a same-origin Fetch Request with optional abort signal and JSON payload.
    let window = web_sys::window().ok_or_else(|| "browser window unavailable".to_string())?;
    let url = endpoint_url(base_url, path);
    let init = RequestInit::new();
    init.set_method(method);
    init.set_mode(RequestMode::SameOrigin);
    if let Some(signal) = signal {
        init.set_signal(Some(signal));
    }
    if let Some(payload) = body {
        let encoded = serde_json::to_string(payload).map_err(|err| err.to_string())?;
        init.set_body(&JsValue::from_str(&encoded));
        let headers = Headers::new().map_err(js_err)?;
        let _ = headers.set("Content-Type", "application/json");
        init.set_headers(&headers);
    }
    let req = Request::new_with_str_and_init(&url, &init).map_err(js_err)?;

    // Dispatch the browser fetch request and downcast the resolved JS Response object.
    let resp_val = JsFuture::from(window.fetch_with_request(&req))
        .await
        .map_err(|err| format!("failed to reach backend: {}", js_err(err)))?;
    resp_val
        .dyn_into()
        .map_err(|_| "unexpected fetch response".to_string())
}

/// Executes a same-origin browser `fetch` request and returns the response text when 2xx.
///
/// # Errors
/// Returns an error string on fetch rejection, non-text response, or non-2xx HTTP status.
async fn fetch_text<B: Serialize>(
    method: &str,
    base_url: &str,
    path: &str,
    body: Option<&B>,
) -> Result<String, String> {
    let resp = send_fetch(method, base_url, path, body, None).await?;
    let text_val = JsFuture::from(resp.text().map_err(js_err)?)
        .await
        .map_err(js_err)?;
    let text = text_val
        .as_string()
        .ok_or_else(|| "non-text backend response".to_string())?;
    if !resp.ok() {
        return Err(format_http_error(resp.status(), &text, false));
    }
    Ok(text)
}

/// Executes a same-origin browser `fetch` request and deserializes the JSON body into `T`.
///
/// # Errors
/// Returns an error string on fetch rejection, non-2xx HTTP status, or JSON decoding failure.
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
    let text = fetch_text(method, base_url, path, body.as_ref()).await?;
    serde_json::from_str(&text).map_err(|err| format!("invalid response payload: {err}"))
}

/// Sends a same-origin browser `fetch` request expecting an empty 2xx response.
///
/// # Errors
/// Returns an error string on fetch rejection or non-2xx HTTP status.
pub(super) async fn request_empty(
    method: &'static str,
    base_url: &str,
    path: &str,
) -> Result<(), String> {
    let _ = fetch_text::<()>(method, base_url, path, None).await?;
    Ok(())
}

/// Runs the browser `POST` SSE stream and forwards decoded events to `tx`.
///
/// # Errors
/// Returns an error string if the request, HTTP status check, or stream read fails.
async fn run_sse_stream<B: Serialize>(
    base_url: &str,
    path: &str,
    body: &B,
    signal: Option<&AbortSignal>,
    tx: &UnboundedSender<StreamEvent>,
) -> Result<(), String> {
    // Issue the POST fetch bound to the AbortSignal and verify a readable 2xx stream.
    let resp = send_fetch("POST", base_url, path, Some(body), signal).await?;
    if !resp.ok() {
        let detail = match resp.text() {
            Ok(promise) => JsFuture::from(promise)
                .await
                .ok()
                .and_then(|val| val.as_string())
                .unwrap_or_default(),
            Err(_) => String::new(),
        };
        return Err(format_http_error(resp.status(), &detail, true));
    }
    let stream = resp
        .body()
        .ok_or_else(|| "response had no readable stream".to_string())?;
    let reader: ReadableStreamDefaultReader = stream
        .get_reader()
        .dyn_into()
        .map_err(|_| "failed to open stream reader".to_string())?;

    // Read ReadableStream chunks and decode SSE events until Done, Error, or EOF.
    let mut parser = SseChunkParser::default();
    loop {
        let chunk = JsFuture::from(reader.read()).await.map_err(js_err)?;
        if js_prop(&chunk, "done")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            break;
        }
        let Some(value) = js_prop(&chunk, "value").filter(|v| !v.is_undefined() && !v.is_null())
        else {
            continue;
        };
        let bytes = Uint8Array::new(&value).to_vec();
        if !forward_sse_bytes(&mut parser, &bytes, tx) {
            return Ok(());
        }
    }
    flush_sse_tail(&mut parser, tx);
    Ok(())
}

/// Starts a JSON `POST` SSE stream using `fetch`, `ReadableStreamDefaultReader`, and an
/// [`AbortController`], returning the [`StreamEvent`] receiver and [`AbortGuard`].
pub(super) fn stream_json_sse<B: Serialize + Send + 'static>(
    base_url: String,
    path: String,
    body: B,
) -> (UnboundedReceiver<StreamEvent>, AbortGuard) {
    let (tx, rx) = mpsc::unbounded();
    let controller = AbortController::new().ok();
    let signal = controller.as_ref().map(AbortController::signal);

    spawn_local(async move {
        if let Err(err) = run_sse_stream(&base_url, &path, &body, signal.as_ref(), &tx).await {
            let _ = tx.unbounded_send(StreamEvent::Error(err));
        }
    });

    (rx, AbortGuard { controller })
}
