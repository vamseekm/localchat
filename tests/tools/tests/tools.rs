use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use futures::{StreamExt, channel::mpsc};
use protocol::{
    ChatMessage, ContextUsage, GenerationParams, KvCacheQuant, ResearchPhase, Role, StreamEvent,
};
use research::{ResearchClient, ResearchError, TransportFuture, TransportResponse, WebTransport};
use tools::{Tool, ToolCall, ToolError, ToolFuture, ToolOutput, ToolPrompt, ToolRegistry};

/// In-memory [`WebTransport`] fixture returning DuckDuckGo HTML and an article page.
struct MockWebTransport;

impl WebTransport for MockWebTransport {
    fn get<'a>(
        &'a self,
        url: &'a str,
        _accept: Option<&'a str>,
        _max_bytes: Option<usize>,
    ) -> TransportFuture<'a, Result<TransportResponse, ResearchError>> {
        let url = url.to_string();
        Box::pin(async move {
            if url.starts_with("https://html.duckduckgo.com/html/") {
                return Ok(TransportResponse {
                    status: 200,
                    final_url: url,
                    content_type: "text/html".to_string(),
                    body: br#"<html><body>
                    <div class="result">
                      <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Farticle">Rust Safety Guide</a>
                      <a class="result__snippet">Rust prevents data races at compile time.</a>
                    </div>
                    </body></html>"#
                        .to_vec(),
                });
            }
            if url == "https://example.com/article" {
                return Ok(TransportResponse {
                    status: 200,
                    final_url: url,
                    content_type: "text/html".to_string(),
                    body: br#"<!doctype html>
                    <html>
                      <head><title>Rust Safety Guide</title></head>
                      <body><main><p>Rust prevents data races at compile time.</p></main></body>
                    </html>"#
                        .to_vec(),
                });
            }
            Ok(TransportResponse {
                status: 200,
                final_url: url,
                content_type: "application/json".to_string(),
                body: br#"{"query":{"search":[]}}"#.to_vec(),
            })
        })
    }
}

struct EchoTool;

impl Tool for EchoTool {
    fn name(&self) -> &'static str {
        "echo"
    }

    fn description(&self) -> &'static str {
        "Echoes back the provided argument."
    }

    fn execute<'a>(
        &'a self,
        argument: &'a str,
        _status_tx: &'a mpsc::UnboundedSender<StreamEvent>,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        let arg = argument.to_string();
        Box::pin(async move {
            Ok(ToolOutput {
                summary: format!("echoed: {arg}"),
                content: format!("Echo result: {arg}"),
                sources: Vec::new(),
            })
        })
    }
}

#[test]
fn prompt_parses_generic_and_search_tool_calls_and_ignores_plain_text() {
    let calls = ToolPrompt::parse_calls(
        "<think>check tools</think>\n1. TOOL: web_search | \"rust borrow checker\"\n- SEARCH: cargo workspaces\n- TOOL: unknown | ignored\n",
        &["web_search", "echo"],
        &[],
        3,
    );
    assert_eq!(
        calls,
        vec![
            ToolCall {
                name: "web_search".to_string(),
                argument: "rust borrow checker".to_string(),
            },
            ToolCall {
                name: "web_search".to_string(),
                argument: "cargo workspaces".to_string(),
            },
        ]
    );

    assert!(ToolPrompt::parse_calls("NO_TOOL", &["web_search"], &[], 2).is_empty());
    assert!(ToolPrompt::parse_calls("Hello! How can I help?", &["web_search"], &[], 2).is_empty());

    // Deduplicates against previously executed calls.
    let followup = ToolPrompt::parse_calls(
        "TOOL: web_search | rust borrow checker\nTOOL: echo | ping",
        &["web_search", "echo"],
        &calls,
        2,
    );
    assert_eq!(
        followup,
        vec![ToolCall {
            name: "echo".to_string(),
            argument: "ping".to_string(),
        }]
    );
}

#[tokio::test]
async fn registry_executes_custom_tools_and_reports_unknown_tool() {
    let mut registry = ToolRegistry::new();
    registry.register(Arc::new(EchoTool));
    assert_eq!(
        registry.list(),
        vec![("echo", "Echoes back the provided argument.")]
    );

    let (tx, _rx) = mpsc::unbounded();
    let ok = registry
        .execute(
            &ToolCall {
                name: "echo".to_string(),
                argument: "hello".to_string(),
            },
            &tx,
        )
        .await
        .unwrap();
    assert_eq!(ok.content, "Echo result: hello");

    let missing = registry
        .execute(
            &ToolCall {
                name: "missing".to_string(),
                argument: "x".to_string(),
            },
            &tx,
        )
        .await;
    assert!(matches!(missing, Err(ToolError::NotFound(_))));
}

#[tokio::test]
async fn registry_run_chat_streams_web_search_status_sources_and_grounded_answer() {
    let client = Arc::new(ResearchClient::with_transport(Arc::new(MockWebTransport)));
    let registry = Arc::new(ToolRegistry::with_web_research(client));

    let call_index = Arc::new(AtomicUsize::new(0));
    let call_counter = Arc::clone(&call_index);
    let stream_chat = move |messages: Vec<ChatMessage>, params: GenerationParams| {
        let step = call_counter.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::unbounded();
        let reply = match step {
            0 => {
                assert_eq!(params.context_length, 16_384);
                assert_eq!(params.max_output_tokens, Some(128));
                assert_eq!(params.kv_cache_quant, KvCacheQuant::Q8_0);
                let _ = tx.unbounded_send(StreamEvent::Context(ContextUsage {
                    prompt_tokens: 50,
                    output_tokens: 10,
                    context_limit: 16_384,
                    weights_context_limit: 32_768,
                    omitted_messages: 0,
                    hit_output_limit: false,
                }));
                "TOOL: web_search | rust memory safety".to_string()
            }
            1 => {
                assert_eq!(params.context_length, 16_384);
                assert_eq!(params.max_output_tokens, Some(128));
                assert_eq!(params.kv_cache_quant, KvCacheQuant::Q8_0);
                "DONE".to_string()
            }
            _ => {
                assert_eq!(params.context_length, 16_384);
                assert_eq!(params.max_output_tokens, Some(2_048));
                assert_eq!(params.kv_cache_quant, KvCacheQuant::Q8_0);
                assert!(
                    messages
                        .last()
                        .unwrap()
                        .content
                        .contains("Rust prevents data races at compile time.")
                );
                let _ = tx.unbounded_send(StreamEvent::Context(ContextUsage {
                    prompt_tokens: 300,
                    output_tokens: 12,
                    context_limit: 16_384,
                    weights_context_limit: 32_768,
                    omitted_messages: 0,
                    hit_output_limit: false,
                }));
                "Rust prevents data races at compile time [1].".to_string()
            }
        };
        let _ = tx.unbounded_send(StreamEvent::Token(reply));
        let _ = tx.unbounded_send(StreamEvent::Done);
        Ok(rx)
    };

    let history = vec![ChatMessage {
        role: Role::User,
        content: "How does Rust prevent data races?".to_string(),
    }];
    let params = GenerationParams {
        context_length: 16_384,
        max_output_tokens: Some(2_048),
        kv_cache_quant: KvCacheQuant::Q8_0,
        ..GenerationParams::default()
    };
    let events: Vec<StreamEvent> = registry
        .run_chat(history, params, stream_chat)
        .collect()
        .await;

    assert!(events.iter().any(|e| matches!(
        e,
        StreamEvent::ResearchStatus(s) if s.phase == ResearchPhase::Searching
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        StreamEvent::ResearchStatus(s) if s.phase == ResearchPhase::Reading
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        StreamEvent::Sources(sources) if !sources.is_empty()
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        StreamEvent::Context(usage) if usage.prompt_tokens == 300 && usage.context_limit == 16_384
    )));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, StreamEvent::Context(usage) if usage.prompt_tokens == 50)),
        "internal router ContextUsage must not leak to the outer chat stream"
    );
    assert!(events.iter().any(|e| matches!(
        e,
        StreamEvent::Token(t) if t.contains("[1]")
    )));
    assert!(matches!(events.last(), Some(StreamEvent::Done)));
}

#[tokio::test]
async fn registry_run_chat_skips_tools_when_model_declines() {
    let registry = Arc::new(ToolRegistry::with_default_web_research());
    let call_index = Arc::new(AtomicUsize::new(0));
    let call_counter = Arc::clone(&call_index);
    let stream_chat = move |_messages: Vec<ChatMessage>, _params: GenerationParams| {
        let step = call_counter.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::unbounded();
        let reply = if step == 0 {
            "NO_TOOL".to_string()
        } else {
            "Hello there!".to_string()
        };
        let _ = tx.unbounded_send(StreamEvent::Token(reply));
        let _ = tx.unbounded_send(StreamEvent::Done);
        Ok(rx)
    };

    let history = vec![ChatMessage {
        role: Role::User,
        content: "Hi".to_string(),
    }];
    let events: Vec<StreamEvent> = registry
        .run_chat(history, GenerationParams::default(), stream_chat)
        .collect()
        .await;

    assert!(
        !events
            .iter()
            .any(|e| matches!(e, StreamEvent::ResearchStatus(_)))
    );
    assert!(!events.iter().any(|e| matches!(e, StreamEvent::Sources(_))));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, StreamEvent::Token(t) if t == "Hello there!"))
    );
    assert!(matches!(events.last(), Some(StreamEvent::Done)));
}
