use futures::channel::mpsc::UnboundedReceiver;
use protocol::{ChatRequest, HealthResponse, StreamEvent, decode_sse_data_line};

/// Incrementally splits arbitrary UTF-8 chunks into SSE `StreamEvent` items.
#[derive(Default)]
pub struct SseChunkParser {
    buffer: String,
}

impl SseChunkParser {
    pub fn push_str(&mut self, chunk: &str) -> Vec<Result<StreamEvent, String>> {
        self.buffer.push_str(chunk);
        let mut events = Vec::new();
        while let Some(pos) = self.buffer.find('\n') {
            let line = self.buffer[..pos].trim_end_matches('\r').to_string();
            self.buffer.drain(..=pos);
            match decode_sse_data_line(&line) {
                Ok(Some(event)) => events.push(Ok(event)),
                Ok(None) => {}
                Err(err) => events.push(Err(err)),
            }
        }
        events
    }

    pub fn finish(&mut self) -> Vec<Result<StreamEvent, String>> {
        if self.buffer.trim().is_empty() {
            self.buffer.clear();
            return Vec::new();
        }
        let line = std::mem::take(&mut self.buffer);
        match decode_sse_data_line(line.trim_end_matches('\r')) {
            Ok(Some(event)) => vec![Ok(event)],
            Ok(None) => Vec::new(),
            Err(err) => vec![Err(err)],
        }
    }
}

pub fn endpoint_url(base_url: &str, path: &str) -> String {
    let trimmed = base_url.trim_end_matches('/');
    if trimmed.is_empty() {
        path.trim_start_matches('/').to_string()
    } else {
        format!("{trimmed}{path}")
    }
}

#[cfg(not(target_family = "wasm"))]
mod platform {
    use super::*;
    use futures::{StreamExt, channel::mpsc};
    use std::sync::OnceLock;

    pub struct AbortGuard {
        handle: Option<tokio::task::AbortHandle>,
    }

    impl Drop for AbortGuard {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                handle.abort();
            }
        }
    }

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

    fn http_client() -> &'static reqwest::Client {
        static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
        CLIENT.get_or_init(reqwest::Client::new)
    }

    pub async fn fetch_health(base_url: &str) -> Result<HealthResponse, String> {
        let url = endpoint_url(base_url, "/api/health");
        let (tx, rx) = futures::channel::oneshot::channel();
        runtime().spawn(async move {
            let result = async {
                let resp = http_client()
                    .get(&url)
                    .send()
                    .await
                    .map_err(|err| format!("failed to reach backend: {err}"))?;
                if !resp.status().is_success() {
                    return Err(format!("backend returned HTTP {}", resp.status().as_u16()));
                }
                resp.json::<HealthResponse>()
                    .await
                    .map_err(|err| format!("invalid health payload: {err}"))
            }
            .await;
            let _ = tx.send(result);
        });
        rx.await
            .unwrap_or_else(|_| Err("health check cancelled".to_string()))
    }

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
}

#[cfg(target_family = "wasm")]
mod platform {
    use super::*;
    use futures::channel::mpsc;
    use js_sys::{Reflect, Uint8Array};
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::{JsFuture, spawn_local};
    use web_sys::{
        AbortController, Headers, ReadableStreamDefaultReader, Request, RequestInit, RequestMode,
        Response,
    };

    pub struct AbortGuard {
        controller: Option<AbortController>,
    }

    impl Drop for AbortGuard {
        fn drop(&mut self) {
            if let Some(controller) = self.controller.take() {
                controller.abort();
            }
        }
    }

    fn js_err(err: JsValue) -> String {
        err.as_string()
            .or_else(|| Reflect::get(&err, &JsValue::from_str("message")).ok()?.as_string())
            .unwrap_or_else(|| format!("{err:?}"))
    }

    pub async fn fetch_health(base_url: &str) -> Result<HealthResponse, String> {
        let window = web_sys::window().ok_or_else(|| "browser window unavailable".to_string())?;
        let url = endpoint_url(base_url, "/api/health");
        let resp_val = JsFuture::from(window.fetch_with_str(&url))
            .await
            .map_err(|err| format!("failed to reach backend: {}", js_err(err)))?;
        let resp: Response = resp_val
            .dyn_into()
            .map_err(|_| "unexpected fetch response".to_string())?;
        if !resp.ok() {
            return Err(format!("backend returned HTTP {}", resp.status()));
        }
        let text_val = JsFuture::from(resp.text().map_err(js_err)?)
            .await
            .map_err(js_err)?;
        let text = text_val
            .as_string()
            .ok_or_else(|| "non-text health response".to_string())?;
        serde_json::from_str(&text).map_err(|err| format!("invalid health payload: {err}"))
    }

    pub fn stream_chat(
        base_url: String,
        request: ChatRequest,
    ) -> (UnboundedReceiver<StreamEvent>, AbortGuard) {
        let (tx, rx) = mpsc::unbounded();
        let controller = AbortController::new().ok();
        let signal = controller.as_ref().map(AbortController::signal);
        let url = endpoint_url(&base_url, "/api/chat");

        spawn_local(async move {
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
}

pub use platform::{AbortGuard, fetch_health, stream_chat};

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::encode_sse_event;

    #[test]
    fn parses_split_sse_chunks_across_boundaries() {
        let frame1 = encode_sse_event(&StreamEvent::Token("hel".to_string()));
        let frame2 = encode_sse_event(&StreamEvent::Token("lo".to_string()));
        let frame3 = encode_sse_event(&StreamEvent::Done);
        let combined = format!("{frame1}{frame2}{frame3}");

        let (first, second) = combined.split_at(11);
        let mut parser = SseChunkParser::default();
        let mut out = parser.push_str(first);
        out.extend(parser.push_str(second));
        out.extend(parser.finish());

        assert_eq!(
            out,
            vec![
                Ok(StreamEvent::Token("hel".to_string())),
                Ok(StreamEvent::Token("lo".to_string())),
                Ok(StreamEvent::Done),
            ]
        );
    }

    #[test]
    fn builds_same_origin_and_absolute_endpoint_urls() {
        assert_eq!(endpoint_url("", "/api/health"), "api/health");
        assert_eq!(
            endpoint_url("http://127.0.0.1:8080/", "/api/chat"),
            "http://127.0.0.1:8080/api/chat"
        );
    }
}
