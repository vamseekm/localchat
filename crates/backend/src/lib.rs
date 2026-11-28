pub mod runner;

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use futures::StreamExt;
use protocol::{
    ChatRequest, HealthResponse, StreamEvent, parse_openai_sse_line,
};
use serde::Serialize;
use tower_http::{
    compression::CompressionLayer,
    services::{ServeDir, ServeFile},
};

#[derive(Clone)]
pub struct BackendConfig {
    pub upstream_base_url: Option<String>,
    pub model_name: String,
    pub web_dist: Option<PathBuf>,
}

#[derive(Clone)]
struct AppState {
    upstream_base_url: Option<String>,
    model_name: String,
    http: reqwest::Client,
}

pub fn model_display_name(model_path: &Path) -> String {
    model_path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("local-model.gguf")
        .to_string()
}

pub fn build_router(config: BackendConfig) -> Router {
    let state = Arc::new(AppState {
        upstream_base_url: config
            .upstream_base_url
            .map(|url| url.trim_end_matches('/').to_string()),
        model_name: config.model_name,
        http: reqwest::Client::new(),
    });

    let mut router = Router::new()
        .route("/api/health", get(health_handler))
        .route("/api/chat", post(chat_handler))
        .with_state(state);

    if let Some(dist_dir) = config.web_dist {
        let index_path = dist_dir.join("index.html");
        let service = ServeDir::new(dist_dir).not_found_service(ServeFile::new(index_path));
        // Compress static web assets (WASM/JS/HTML) without buffering SSE chat streams.
        let static_router = Router::new()
            .fallback_service(service)
            .layer(CompressionLayer::new());
        router = router.merge(static_router);
    }

    router
}

async fn health_handler(State(state): State<Arc<AppState>>) -> Json<HealthResponse> {
    let Some(upstream) = state.upstream_base_url.as_deref() else {
        return Json(HealthResponse {
            ready: false,
            model_name: state.model_name.clone(),
            error: Some(
                "Set LCHAT_MODEL or pass --model <path.gguf> to run a local model.".to_string(),
            ),
        });
    };
    let url = format!("{upstream}/health");
    match state.http.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => Json(HealthResponse {
            ready: true,
            model_name: state.model_name.clone(),
            error: None,
        }),
        Ok(resp) if resp.status() == StatusCode::SERVICE_UNAVAILABLE => Json(HealthResponse {
            ready: false,
            model_name: state.model_name.clone(),
            error: Some("Loading model...".to_string()),
        }),
        Ok(resp) => Json(HealthResponse {
            ready: false,
            model_name: state.model_name.clone(),
            error: Some(format!("Model runner returned HTTP {}", resp.status().as_u16())),
        }),
        Err(err) => Json(HealthResponse {
            ready: false,
            model_name: state.model_name.clone(),
            error: Some(format!("Model runner unavailable: {err}")),
        }),
    }
}

#[derive(Serialize)]
struct UpstreamChatRequest<'a> {
    model: &'a str,
    messages: &'a [protocol::ChatMessage],
    stream: bool,
}

async fn chat_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ChatRequest>,
) -> Response {
    if req.messages.is_empty() {
        return (StatusCode::BAD_REQUEST, "messages must not be empty").into_response();
    }

    let Some(upstream) = state.upstream_base_url.as_deref() else {
        return single_error_sse(
            "No model configured. Set LCHAT_MODEL or pass --model <path.gguf>.".to_string(),
        )
        .into_response();
    };
    let url = format!("{upstream}/v1/chat/completions");
    let upstream_req = UpstreamChatRequest {
        model: &state.model_name,
        messages: &req.messages,
        stream: true,
    };

    let response = match state.http.post(&url).json(&upstream_req).send().await {
        Ok(resp) => resp,
        Err(err) => {
            return single_error_sse(format!("Model runner unavailable: {err}")).into_response();
        }
    };

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        let detail = if body.trim().is_empty() {
            format!("Model runner returned HTTP {}", status.as_u16())
        } else {
            format!("Model runner returned HTTP {}: {}", status.as_u16(), body.trim())
        };
        return single_error_sse(detail).into_response();
    }

    // Stream chunks directly from the upstream response so client disconnects drop it immediately.
    let byte_stream = response.bytes_stream();
    let sse_stream = futures::stream::unfold(
        (byte_stream, String::new(), false),
        |(mut byte_stream, mut buffer, done)| async move {
            if done {
                return None;
            }
            loop {
                if let Some(pos) = buffer.find('\n') {
                    let line = buffer[..pos].trim_end_matches('\r').to_string();
                    buffer.drain(..=pos);
                    match parse_openai_sse_line(&line) {
                        Ok(Some(event)) => {
                            let is_done = matches!(event, StreamEvent::Done | StreamEvent::Error(_));
                            return Some((Ok::<Event, Infallible>(to_axum_event(&event)), (byte_stream, buffer, is_done)));
                        }
                        Ok(None) => continue,
                        Err(err) => {
                            let event = StreamEvent::Error(err);
                            return Some((Ok(to_axum_event(&event)), (byte_stream, buffer, true)));
                        }
                    }
                }

                match byte_stream.next().await {
                    Some(Ok(bytes)) => {
                        buffer.push_str(&String::from_utf8_lossy(&bytes));
                    }
                    Some(Err(err)) => {
                        let event = StreamEvent::Error(format!("Upstream stream error: {err}"));
                        return Some((Ok(to_axum_event(&event)), (byte_stream, buffer, true)));
                    }
                    None => {
                        if !buffer.trim().is_empty() {
                            let line = std::mem::take(&mut buffer);
                            if let Ok(Some(event)) = parse_openai_sse_line(line.trim_end_matches('\r')) {
                                return Some((Ok(to_axum_event(&event)), (byte_stream, buffer, true)));
                            }
                        }
                        return Some((
                            Ok(to_axum_event(&StreamEvent::Done)),
                            (byte_stream, buffer, true),
                        ));
                    }
                }
            }
        },
    );

    Sse::new(sse_stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

fn to_axum_event(event: &StreamEvent) -> Event {
    let payload = serde_json::to_string(event).expect("StreamEvent serialization cannot fail");
    Event::default().data(payload)
}

fn single_error_sse(message: String) -> Sse<impl futures::Stream<Item = Result<Event, Infallible>>> {
    let event = to_axum_event(&StreamEvent::Error(message));
    Sse::new(futures::stream::once(async move { Ok::<Event, Infallible>(event) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json,
        extract::State,
        http::StatusCode,
        response::sse::{Event, Sse},
        routing::{get, post},
    };
    use futures::StreamExt;
    use protocol::{ChatMessage, ChatRequest, HealthResponse, Role, StreamEvent, decode_sse_data_line};
    use std::convert::Infallible;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::net::TcpListener;

    async fn spawn_router(router: Router) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        format!("http://{addr}")
    }

    #[test]
    fn derives_model_display_name_from_path() {
        assert_eq!(
            model_display_name(Path::new("/models/custom/local-model.gguf")),
            "local-model.gguf"
        );
    }

    #[tokio::test]
    async fn health_endpoint_reflects_upstream_ready_loading_and_offline() {
        let upstream_ready = spawn_router(Router::new().route("/health", get(|| async { StatusCode::OK }))).await;
        let backend_url = spawn_router(build_router(BackendConfig {
            upstream_base_url: Some(upstream_ready),
            model_name: "local-model.gguf".to_string(),
            web_dist: None,
        }))
        .await;

        let client = reqwest::Client::new();
        let res: HealthResponse = client
            .get(format!("{backend_url}/api/health"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            res,
            HealthResponse {
                ready: true,
                model_name: "local-model.gguf".to_string(),
                error: None,
            }
        );

        let upstream_loading = spawn_router(Router::new().route(
            "/health",
            get(|| async { StatusCode::SERVICE_UNAVAILABLE }),
        ))
        .await;
        let loading_backend = spawn_router(build_router(BackendConfig {
            upstream_base_url: Some(upstream_loading),
            model_name: "local-model.gguf".to_string(),
            web_dist: None,
        }))
        .await;
        let loading_res: HealthResponse = client
            .get(format!("{loading_backend}/api/health"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!loading_res.ready);
        assert!(loading_res.error.is_some());
    }

    #[tokio::test]
    async fn chat_endpoint_rejects_empty_and_streams_sse_tokens() {
        let upstream = spawn_router(Router::new().route(
            "/v1/chat/completions",
            post(|Json(_body): Json<serde_json::Value>| async move {
                let events = vec![
                    Ok::<Event, Infallible>(
                        Event::default().data(r#"{"choices":[{"delta":{"role":"assistant"}}]}"#),
                    ),
                    Ok(Event::default().data(r#"{"choices":[{"delta":{"content":"Hello"}}]}"#)),
                    Ok(Event::default().data(r#"{"choices":[{"delta":{"content":" local"}}]}"#)),
                    Ok(Event::default().data("[DONE]")),
                ];
                Sse::new(futures::stream::iter(events))
            }),
        ))
        .await;

        let backend_url = spawn_router(build_router(BackendConfig {
            upstream_base_url: Some(upstream),
            model_name: "local-model.gguf".to_string(),
            web_dist: None,
        }))
        .await;

        let client = reqwest::Client::new();

        let bad_resp = client
            .post(format!("{backend_url}/api/chat"))
            .json(&ChatRequest { messages: vec![] })
            .send()
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        let resp = client
            .post(format!("{backend_url}/api/chat"))
            .json(&ChatRequest {
                messages: vec![ChatMessage {
                    role: Role::User,
                    content: "Say hello".to_string(),
                }],
            })
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.text().await.unwrap();
        let events: Vec<StreamEvent> = body
            .lines()
            .filter_map(|line| decode_sse_data_line(line).unwrap())
            .collect();
        assert_eq!(
            events,
            vec![
                StreamEvent::Token("Hello".to_string()),
                StreamEvent::Token(" local".to_string()),
                StreamEvent::Done,
            ]
        );
    }

    #[tokio::test]
    async fn chat_endpoint_aborts_upstream_when_client_disconnects() {
        let dropped = Arc::new(AtomicBool::new(false));
        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let upstream = spawn_router(
            Router::new()
                .route(
                    "/v1/chat/completions",
                    post(|State(flag): State<Arc<AtomicBool>>| async move {
                        let guard = DropFlag(flag);
                        let stream = futures::stream::unfold((0usize, guard), |(i, guard)| async move {
                            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                            let event = Event::default().data(format!(
                                r#"{{"choices":[{{"delta":{{"content":"tok{i}"}}}}]}}"#
                            ));
                            Some((Ok::<Event, Infallible>(event), (i + 1, guard)))
                        });
                        Sse::new(stream)
                    }),
                )
                .with_state(dropped.clone()),
        )
        .await;

        let backend_url = spawn_router(build_router(BackendConfig {
            upstream_base_url: Some(upstream),
            model_name: "local-model.gguf".to_string(),
            web_dist: None,
        }))
        .await;

        let client = reqwest::Client::new();
        let resp = client
            .post(format!("{backend_url}/api/chat"))
            .json(&ChatRequest {
                messages: vec![ChatMessage {
                    role: Role::User,
                    content: "Stream forever".to_string(),
                }],
            })
            .send()
            .await
            .unwrap();
        let mut bytes = resp.bytes_stream();
        let first = bytes.next().await.unwrap().unwrap();
        assert!(!first.is_empty());
        drop(bytes);

        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while !dropped.load(Ordering::SeqCst) {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("upstream stream should cancel when client disconnects");
    }

    #[tokio::test]
    async fn serves_web_dist_with_gzip_and_without_iframe_blocking_coep() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), "<!doctype html><title>lchat</title>").unwrap();

        let backend_url = spawn_router(build_router(BackendConfig {
            upstream_base_url: Some("http://127.0.0.1:1".to_string()),
            model_name: "local-model.gguf".to_string(),
            web_dist: Some(dir.path().to_path_buf()),
        }))
        .await;

        let resp = reqwest::Client::new()
            .get(format!("{backend_url}/"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.headers().get("cross-origin-embedder-policy").is_none());
        assert!(resp.text().await.unwrap().contains("<title>lchat</title>"));

        let gzip_resp = reqwest::Client::new()
            .get(format!("{backend_url}/"))
            .header("accept-encoding", "gzip")
            .send()
            .await
            .unwrap();
        assert_eq!(gzip_resp.status(), StatusCode::OK);
        assert_eq!(
            gzip_resp
                .headers()
                .get("content-encoding")
                .and_then(|v| v.to_str().ok()),
            Some("gzip")
        );
    }

    #[tokio::test]
    async fn unconfigured_model_reports_not_ready_and_chat_error() {
        let backend_url = spawn_router(build_router(BackendConfig {
            upstream_base_url: None,
            model_name: "No model configured".to_string(),
            web_dist: None,
        }))
        .await;

        let client = reqwest::Client::new();
        let health: HealthResponse = client
            .get(format!("{backend_url}/api/health"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!health.ready);
        assert_eq!(health.model_name, "No model configured");
        assert!(health.error.as_deref().unwrap_or("").contains("LCHAT_MODEL"));

        let body = client
            .post(format!("{backend_url}/api/chat"))
            .json(&ChatRequest {
                messages: vec![ChatMessage {
                    role: Role::User,
                    content: "Hello".to_string(),
                }],
            })
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let events: Vec<StreamEvent> = body
            .lines()
            .filter_map(|line| decode_sse_data_line(line).unwrap())
            .collect();
        assert!(matches!(
            events.as_slice(),
            [StreamEvent::Error(msg)] if msg.contains("LCHAT_MODEL")
        ));
    }
}
