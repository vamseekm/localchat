use std::collections::BTreeMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use futures::{StreamExt, channel::mpsc};
use protocol::{
    ContextUsage, GenerationParams, InferenceEvent, InferenceImage, InferenceMessage, KvCacheQuant,
    MCP_CALL_CLOSE_TAG, MCP_CALL_OPEN_TAG, MCP_MAX_ACTIVE_TOOLS, McpCallRecord, McpCallStatus,
    McpServerStatus, McpToolInfo, PYTHON_TOOL_NAME, ResearchPhase, StreamEvent, ToolCall,
    ToolDefinition, WEB_SEARCH_TOOL_NAME,
};
use research::{ResearchClient, ResearchError, TransportFuture, TransportResponse, WebTransport};
use sandbox::{MontySandbox, SandboxFile};
use tools::{
    McpLimits, McpManager, McpServerConfig, PythonTool, Tool, ToolContext, ToolError, ToolFuture,
    ToolOutput, ToolRegistry, WebSearchTool,
};

/// In-memory [`WebTransport`] fixture returning DuckDuckGo HTML and article pages for two queries.
struct MockWebTransport {
    search_hits: AtomicUsize,
}

impl MockWebTransport {
    fn new() -> Self {
        Self {
            search_hits: AtomicUsize::new(0),
        }
    }
}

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
                self.search_hits.fetch_add(1, Ordering::SeqCst);
                if url.contains("empty") {
                    return Ok(TransportResponse {
                        status: 200,
                        final_url: url,
                        content_type: "text/html".to_string(),
                        body: b"<html><body></body></html>".to_vec(),
                    });
                }
                if url.contains("second") {
                    return Ok(TransportResponse {
                        status: 200,
                        final_url: url,
                        content_type: "text/html".to_string(),
                        body: br#"<html><body>
                        <div class="result">
                          <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Farticle">Rust Safety Guide</a>
                          <a class="result__snippet">Rust prevents data races at compile time.</a>
                        </div>
                        <div class="result">
                          <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fsecond">Second Article</a>
                          <a class="result__snippet">Extra benchmark numbers: 2500.</a>
                        </div>
                        </body></html>"#
                            .to_vec(),
                    });
                }
                if url.contains("huge") {
                    return Ok(TransportResponse {
                        status: 200,
                        final_url: url,
                        content_type: "text/html".to_string(),
                        body: br#"<html><body>
                        <div class="result">
                          <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fhuge1">Huge 1</a>
                          <a class="result__snippet">Huge snippet 1</a>
                        </div>
                        <div class="result">
                          <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fhuge2">Huge 2</a>
                          <a class="result__snippet">Huge snippet 2</a>
                        </div>
                        <div class="result">
                          <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fhuge3">Huge 3</a>
                          <a class="result__snippet">Huge snippet 3</a>
                        </div>
                        </body></html>"#
                            .to_vec(),
                    });
                }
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
                      <body><main><p>Rust prevents data races at compile time. Base factor is 21.</p></main></body>
                    </html>"#
                        .to_vec(),
                });
            }
            if url == "https://example.com/second" {
                return Ok(TransportResponse {
                    status: 200,
                    final_url: url,
                    content_type: "text/html".to_string(),
                    body: br#"<!doctype html>
                    <html>
                      <head><title>Second Article</title></head>
                      <body><main><p>Extra benchmark numbers: 2500.</p></main></body>
                    </html>"#
                        .to_vec(),
                });
            }
            if url.starts_with("https://example.com/huge") {
                let big_text = "word ".repeat(1_200);
                let html = format!(
                    "<!doctype html><html><head><title>Huge</title></head><body><main><p>{big_text}</p></main></body></html>"
                );
                return Ok(TransportResponse {
                    status: 200,
                    final_url: url,
                    content_type: "text/html".to_string(),
                    body: html.into_bytes(),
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
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "echo".to_string(),
            description: "Echoes back the provided message.".to_string(),
            parameters_json:
                r#"{"type":"object","properties":{"msg":{"type":"string"}},"required":["msg"]}"#
                    .to_string(),
        }
    }

    fn name(&self) -> &str {
        "echo"
    }

    fn execute<'a>(
        &'a self,
        arguments_json: &'a str,
        _ctx: &'a mut ToolContext,
        _status_tx: &'a mpsc::UnboundedSender<StreamEvent>,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        let raw = arguments_json.to_string();
        Box::pin(async move {
            let value: serde_json::Value = serde_json::from_str(&raw)
                .map_err(|err| ToolError::InvalidInput(err.to_string()))?;
            let msg = value
                .get("msg")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| ToolError::InvalidInput("missing msg".to_string()))?;
            Ok(ToolOutput {
                model_content: format!("Echo result: {msg}"),
                stream_token: None,
            })
        })
    }
}

fn default_registry_with_transport(transport: Arc<MockWebTransport>) -> Arc<ToolRegistry> {
    let client = Arc::new(ResearchClient::with_transport(transport));
    let sandbox = Arc::new(MontySandbox::new());
    Arc::new(ToolRegistry::with_builtins(client, sandbox))
}

#[tokio::test]
async fn registry_definitions_contains_and_direct_tool_execution() {
    let mut registry = ToolRegistry::new();
    registry.register(Arc::new(EchoTool));
    assert!(registry.contains("echo"));
    assert!(!registry.contains(WEB_SEARCH_TOOL_NAME));
    assert_eq!(registry.definitions_for(&["echo", "missing"]).len(), 1);

    let (tx, _rx) = mpsc::unbounded();
    let mut ctx = ToolContext::new(Vec::new());
    let ok = registry
        .execute(
            &ToolCall {
                id: "call_1".to_string(),
                name: "echo".to_string(),
                arguments: r#"{"msg":"hello"}"#.to_string(),
            },
            &mut ctx,
            &tx,
        )
        .await
        .unwrap();
    assert_eq!(ok.model_content, "Echo result: hello");
    assert_eq!(ok.stream_token, None);

    let missing = registry
        .execute(
            &ToolCall {
                id: "call_2".to_string(),
                name: "missing".to_string(),
                arguments: "{}".to_string(),
            },
            &mut ctx,
            &tx,
        )
        .await;
    assert!(matches!(missing, Err(ToolError::NotFound(_))));
}

#[tokio::test]
async fn web_search_and_python_tools_validate_arguments_mount_files_and_cap_excerpts() {
    let transport = Arc::new(MockWebTransport::new());
    let client = Arc::new(ResearchClient::with_transport(transport));
    let web_tool = WebSearchTool::new(client);
    let python_tool = PythonTool::new(Arc::new(MontySandbox::new()));

    let (tx, rx) = mpsc::unbounded();
    let mut ctx = ToolContext::new(vec![SandboxFile {
        path: "/attachments/nums.txt".to_string(),
        content: "10\n20\n".to_string(),
    }]);

    // Blank / invalid query rejected.
    assert!(matches!(
        web_tool.execute(r#"{"query":"   "}"#, &mut ctx, &tx).await,
        Err(ToolError::InvalidInput(_))
    ));
    // Double-encoded string JSON works and registers global source [1].
    let first_web = web_tool
        .execute(r#""{\"query\":\"rust safety\"}""#, &mut ctx, &tx)
        .await
        .unwrap();
    assert!(first_web.model_content.contains("[1] Rust Safety Guide"));
    assert!(first_web.model_content.contains("Cite sources inline"));
    assert_eq!(first_web.stream_token, None);
    assert_eq!(ctx.sources().len(), 1);

    // Second query reuses index [1] for duplicate URL and assigns [2] for new URL.
    let second_web = web_tool
        .execute(r#"{"query":"second benchmark"}"#, &mut ctx, &tx)
        .await
        .unwrap();
    assert!(second_web.model_content.contains("[1] Rust Safety Guide"));
    assert!(second_web.model_content.contains("[2] Second Article"));
    assert_eq!(ctx.sources().len(), 2);

    // Oversized fetched pages respect 2,400-char excerpt cap and 8,000-char total cap.
    let huge_web = web_tool
        .execute(r#"{"query":"huge pages"}"#, &mut ctx, &tx)
        .await
        .unwrap();
    assert!(huge_web.model_content.chars().count() <= 8_000);

    // Python tool rejects blank code with InvalidInput (no <python_run> card).
    assert!(matches!(
        python_tool
            .execute(r#"{"code":"  \n "}"#, &mut ctx, &tx)
            .await,
        Err(ToolError::InvalidInput(_))
    ));
    // Python tool accepts double-encoded arguments and reads mounted `/attachments/` file.
    let py_out = python_tool
        .execute(
            r#""{\"code\":\"with open('/attachments/nums.txt') as f:\\n    print(sum(int(l) for l in f))\"}""#,
            &mut ctx,
            &tx,
        )
        .await
        .unwrap();
    assert!(py_out.model_content.contains("30"));
    let card = py_out
        .stream_token
        .expect("python execution must emit <python_run> stream token");
    assert!(card.starts_with("<python_run>"));
    assert!(card.ends_with("</python_run>\n"));

    drop(tx);
    let statuses: Vec<StreamEvent> = rx.collect().await;
    assert!(statuses.iter().any(|e| matches!(
        e,
        StreamEvent::ResearchStatus(s) if s.phase == ResearchPhase::Searching
    )));
    assert!(statuses.iter().any(|e| matches!(
        e,
        StreamEvent::ResearchStatus(s) if s.phase == ResearchPhase::Reading
    )));
}

#[tokio::test]
async fn run_chat_direct_single_pass_and_sync_pass1_error() {
    let registry = Arc::new(ToolRegistry::with_default_tools(Arc::new(
        MontySandbox::new(),
    )));

    // Synchronous Pass-1 readiness error surfaces directly as Err from run_chat.
    let err = registry.run_chat(
        vec![InferenceMessage::User {
            content: "Hi".to_string(),
            images: Vec::new(),
        }],
        GenerationParams::default(),
        &[WEB_SEARCH_TOOL_NAME, PYTHON_TOOL_NAME],
        Vec::new(),
        Vec::new(),
        |_msgs, _params| Err("No weights loaded".to_string()),
    );
    assert!(matches!(err, Err(msg) if msg == "No weights loaded"));

    // Direct 1-pass answer: zero extra routing passes; stream_chat runs exactly once.
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&calls);
    let events: Vec<StreamEvent> = registry
        .run_chat(
            vec![InferenceMessage::User {
                content: "Say hello".to_string(),
                images: Vec::new(),
            }],
            GenerationParams::default(),
            &[WEB_SEARCH_TOOL_NAME, PYTHON_TOOL_NAME],
            Vec::new(),
            Vec::new(),
            move |_msgs, params| {
                calls_ref.fetch_add(1, Ordering::SeqCst);
                assert_eq!(params.tools.len(), 2);
                assert!(params.cache_prompt);
                let (tx, rx) = mpsc::unbounded();
                let _ = tx.unbounded_send(InferenceEvent::Token("Hello there!".to_string()));
                let _ = tx.unbounded_send(InferenceEvent::Done);
                Ok(rx)
            },
        )
        .unwrap()
        .collect()
        .await;

    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, StreamEvent::Token(t) if t == "Hello there!"))
    );
    assert!(matches!(events.last(), Some(StreamEvent::Done)));
}

#[tokio::test]
async fn run_chat_chains_web_then_python_and_python_then_web_with_global_citations() {
    let transport = Arc::new(MockWebTransport::new());
    let registry = default_registry_with_transport(Arc::clone(&transport));

    // Scenario A: Web -> Python -> Answer, verifying preamble separator, Sources, <python_run>,
    // Context forwarding, and unchanged params.tools across passes.
    let pass_idx = Arc::new(AtomicUsize::new(0));
    let pass_ref = Arc::clone(&pass_idx);
    let seen_msgs: Arc<Mutex<Vec<Vec<InferenceMessage>>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_msgs_ref = Arc::clone(&seen_msgs);
    let seen_tools: Arc<Mutex<Vec<Vec<ToolDefinition>>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_tools_ref = Arc::clone(&seen_tools);

    let events: Vec<StreamEvent> = registry
        .run_chat(
            vec![InferenceMessage::User {
                content: "Find the Rust base factor and double it.".to_string(),
                images: vec![InferenceImage {
                    id: "att-img-1".to_string(),
                    bytes: vec![0x89, 0x50, 0x4E, 0x47],
                }],
            }],
            GenerationParams {
                context_length: 16_384,
                max_output_tokens: Some(2_048),
                kv_cache_quant: KvCacheQuant::Q8_0,
                ..GenerationParams::default()
            },
            &[WEB_SEARCH_TOOL_NAME, PYTHON_TOOL_NAME],
            Vec::new(),
            Vec::new(),
            move |msgs, params| {
                seen_msgs_ref.lock().unwrap().push(msgs);
                seen_tools_ref.lock().unwrap().push(params.tools.clone());
                assert!(params.cache_prompt);
                let step = pass_ref.fetch_add(1, Ordering::SeqCst);
                let (tx, rx) = mpsc::unbounded();
                let _ = tx.unbounded_send(InferenceEvent::Context(ContextUsage {
                    prompt_tokens: 100 * (step as u32 + 1),
                    output_tokens: 10,
                    context_limit: 16_384,
                    weights_context_limit: 32_768,
                    omitted_messages: 0,
                    hit_output_limit: false,
                }));
                match step {
                    0 => {
                        let _ = tx.unbounded_send(InferenceEvent::Token(
                            "<think>Look up factor</think>Let me look that up.".to_string(),
                        ));
                        let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![ToolCall {
                            id: String::new(),
                            name: WEB_SEARCH_TOOL_NAME.to_string(),
                            arguments: r#"{"query":"rust factor"}"#.to_string(),
                        }]));
                    }
                    1 => {
                        let _ = tx.unbounded_send(InferenceEvent::Token(
                            "<think>Now multiply</think>".to_string(),
                        ));
                        let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![ToolCall {
                            id: String::new(),
                            name: PYTHON_TOOL_NAME.to_string(),
                            arguments: r#"{"code":"print(21 * 2)"}"#.to_string(),
                        }]));
                    }
                    _ => {
                        let _ = tx.unbounded_send(InferenceEvent::Token(
                            "The doubled factor is 42 [1].".to_string(),
                        ));
                    }
                }
                let _ = tx.unbounded_send(InferenceEvent::Done);
                Ok(rx)
            },
        )
        .unwrap()
        .collect()
        .await;

    assert!(events.iter().any(|e| matches!(
        e,
        StreamEvent::ResearchStatus(s) if s.phase == ResearchPhase::Searching
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        StreamEvent::Sources(s) if s.len() == 1 && s[0].url == "https://example.com/article"
    )));
    assert!(events.iter().any(|e| matches!(e, StreamEvent::Context(_))));
    let tokens: String = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Token(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert!(tokens.contains("Let me look that up.\n\n<think>Now multiply</think>"));
    assert!(tokens.contains("<python_run>"));
    assert!(tokens.contains("The doubled factor is 42 [1]."));
    assert!(matches!(events.last(), Some(StreamEvent::Done)));

    {
        let history_passes = seen_msgs.lock().unwrap();
        assert_eq!(history_passes.len(), 3);
        for pass_msgs in history_passes.iter() {
            assert!(matches!(
                &pass_msgs[0],
                InferenceMessage::User { images, .. }
                    if images.len() == 1 && images[0].id == "att-img-1" && images[0].bytes == [0x89, 0x50, 0x4E, 0x47]
            ));
        }
        assert!(matches!(
            &history_passes[1][1],
            InferenceMessage::Assistant { content, tool_calls }
                if content == "Let me look that up." && tool_calls[0].id == "call_1"
        ));
        assert!(matches!(
            &history_passes[1][2],
            InferenceMessage::Tool { tool_call_id, tool_name, content }
                if tool_call_id == "call_1" && tool_name == WEB_SEARCH_TOOL_NAME && content.contains("[1]")
        ));
        assert!(matches!(
            &history_passes[2][4],
            InferenceMessage::Tool { tool_call_id, tool_name, content }
                if tool_call_id == "call_2" && tool_name == PYTHON_TOOL_NAME && content.contains("42")
        ));
    }
    {
        let tool_snapshots = seen_tools.lock().unwrap();
        assert_eq!(tool_snapshots[0], tool_snapshots[1]);
        assert_eq!(tool_snapshots[1], tool_snapshots[2]);
    }

    // Scenario B: Python -> Web -> Web(second) -> Answer with global cumulative citations [1], [2].
    let rev_step = Arc::new(AtomicUsize::new(0));
    let rev_ref = Arc::clone(&rev_step);
    let rev_events: Vec<StreamEvent> = registry
        .run_chat(
            vec![InferenceMessage::User {
                content: "Compute then verify online.".to_string(),
                images: Vec::new(),
            }],
            GenerationParams::default(),
            &[WEB_SEARCH_TOOL_NAME, PYTHON_TOOL_NAME],
            Vec::new(),
            Vec::new(),
            move |_msgs, _params| {
                let step = rev_ref.fetch_add(1, Ordering::SeqCst);
                let (tx, rx) = mpsc::unbounded();
                match step {
                    0 => {
                        let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![ToolCall {
                            id: String::new(),
                            name: PYTHON_TOOL_NAME.to_string(),
                            arguments: r#"{"code":"print(50 * 50)"}"#.to_string(),
                        }]));
                    }
                    1 => {
                        let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![ToolCall {
                            id: String::new(),
                            name: WEB_SEARCH_TOOL_NAME.to_string(),
                            arguments: r#"{"query":"rust guide"}"#.to_string(),
                        }]));
                    }
                    2 => {
                        let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![ToolCall {
                            id: String::new(),
                            name: WEB_SEARCH_TOOL_NAME.to_string(),
                            arguments: r#"{"query":"second bench"}"#.to_string(),
                        }]));
                    }
                    _ => {
                        let _ = tx.unbounded_send(InferenceEvent::Token(
                            "Verified 2500 [1][2].".to_string(),
                        ));
                    }
                }
                let _ = tx.unbounded_send(InferenceEvent::Done);
                Ok(rx)
            },
        )
        .unwrap()
        .collect()
        .await;

    let sources_frames: Vec<usize> = rev_events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Sources(list) => Some(list.len()),
            _ => None,
        })
        .collect();
    assert_eq!(sources_frames, vec![1, 2]);
    assert!(matches!(rev_events.last(), Some(StreamEvent::Done)));
}

#[tokio::test]
async fn run_chat_guards_duplicates_recovers_from_errors_and_enforces_step_cap() {
    let transport = Arc::new(MockWebTransport::new());
    let registry = default_registry_with_transport(Arc::clone(&transport));

    // 1. Duplicate web_search guard + error recovery + disabled tool rejection.
    let step = Arc::new(AtomicUsize::new(0));
    let step_ref = Arc::clone(&step);
    let captured: Arc<Mutex<Vec<Vec<InferenceMessage>>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_ref = Arc::clone(&captured);

    let events: Vec<StreamEvent> = registry
        .run_chat(
            vec![InferenceMessage::User {
                content: "Check duplicate and error recovery".to_string(),
                images: Vec::new(),
            }],
            GenerationParams::default(),
            &[WEB_SEARCH_TOOL_NAME],
            Vec::new(),
            Vec::new(),
            move |msgs, _params| {
                captured_ref.lock().unwrap().push(msgs);
                let current = step_ref.fetch_add(1, Ordering::SeqCst);
                let (tx, rx) = mpsc::unbounded();
                match current {
                    0 => {
                        let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![
                            ToolCall {
                                id: "c1".to_string(),
                                name: WEB_SEARCH_TOOL_NAME.to_string(),
                                arguments: r#"{"query":"Rust Safety"}"#.to_string(),
                            },
                            ToolCall {
                                id: "c2".to_string(),
                                name: WEB_SEARCH_TOOL_NAME.to_string(),
                                arguments: r#"{"query":"  rust   safety "}"#.to_string(),
                            },
                            ToolCall {
                                id: "c3".to_string(),
                                name: WEB_SEARCH_TOOL_NAME.to_string(),
                                arguments: r#"{"query":""}"#.to_string(),
                            },
                            ToolCall {
                                id: "c4".to_string(),
                                name: PYTHON_TOOL_NAME.to_string(),
                                arguments: r#"{"code":"1+1"}"#.to_string(),
                            },
                        ]));
                    }
                    _ => {
                        let _ = tx.unbounded_send(InferenceEvent::Token(
                            "Recovered gracefully [1].".to_string(),
                        ));
                    }
                }
                let _ = tx.unbounded_send(InferenceEvent::Done);
                Ok(rx)
            },
        )
        .unwrap()
        .collect()
        .await;

    assert_eq!(
        transport.search_hits.load(Ordering::SeqCst),
        1,
        "duplicate web_search query must not hit transport twice"
    );
    {
        let captured_passes = captured.lock().unwrap();
        let pass2 = &captured_passes[1];
        assert!(matches!(
            &pass2[3],
            InferenceMessage::Tool { tool_call_id, content, .. }
                if tool_call_id == "c2" && content.to_ascii_lowercase().contains("duplicate")
        ));
        assert!(matches!(
            &pass2[4],
            InferenceMessage::Tool { tool_call_id, content, .. }
                if tool_call_id == "c3" && content.starts_with("Error:")
        ));
        assert!(matches!(
            &pass2[5],
            InferenceMessage::Tool { tool_call_id, content, .. }
                if tool_call_id == "c4" && content.starts_with("Error:")
        ));
    }
    assert!(events.iter().any(|e| matches!(
        e,
        StreamEvent::Token(t) if t.contains("Recovered gracefully")
    )));
    assert!(matches!(events.last(), Some(StreamEvent::Done)));

    // 2. Step cap (MAX_TOOL_STEPS = 6): single pass requesting 8 calls executes 6, pairs 7 & 8
    // 1:1 with step-limit messages, keeps params.tools identical for KV prefix reuse, and stops
    // even if the final synthesis pass tries to call another tool.
    let cap_passes = Arc::new(AtomicUsize::new(0));
    let cap_ref = Arc::clone(&cap_passes);
    let cap_msgs: Arc<Mutex<Vec<Vec<InferenceMessage>>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_msgs_ref = Arc::clone(&cap_msgs);
    let cap_tools: Arc<Mutex<Vec<Vec<ToolDefinition>>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_tools_ref = Arc::clone(&cap_tools);

    let cap_events: Vec<StreamEvent> = registry
        .run_chat(
            vec![InferenceMessage::User {
                content: "Run many steps".to_string(),
                images: Vec::new(),
            }],
            GenerationParams::default(),
            &[PYTHON_TOOL_NAME],
            Vec::new(),
            Vec::new(),
            move |msgs, params| {
                cap_msgs_ref.lock().unwrap().push(msgs);
                cap_tools_ref.lock().unwrap().push(params.tools);
                let current = cap_ref.fetch_add(1, Ordering::SeqCst);
                let (tx, rx) = mpsc::unbounded();
                if current == 0 {
                    let calls = (1..=8)
                        .map(|n| ToolCall {
                            id: format!("k{n}"),
                            name: PYTHON_TOOL_NAME.to_string(),
                            arguments: format!(r#"{{"code":"print({n})"}}"#),
                        })
                        .collect();
                    let _ = tx.unbounded_send(InferenceEvent::ToolCalls(calls));
                } else {
                    let _ =
                        tx.unbounded_send(InferenceEvent::Token("Final synthesis.".to_string()));
                    // Even an adversarial tool call after the cap must not loop infinitely.
                    let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![ToolCall {
                        id: "overflow".to_string(),
                        name: PYTHON_TOOL_NAME.to_string(),
                        arguments: r#"{"code":"print(999)"}"#.to_string(),
                    }]));
                }
                let _ = tx.unbounded_send(InferenceEvent::Done);
                Ok(rx)
            },
        )
        .unwrap()
        .collect()
        .await;

    assert_eq!(cap_passes.load(Ordering::SeqCst), 2);
    let python_cards = cap_events
        .iter()
        .filter(|e| matches!(e, StreamEvent::Token(t) if t.contains("<python_run>")))
        .count();
    assert_eq!(python_cards, 6, "only 6 tool calls may execute per turn");
    let second_pass_msgs = &cap_msgs.lock().unwrap()[1];
    // 1 user + 1 assistant + 8 paired tool messages = 10 messages.
    assert_eq!(second_pass_msgs.len(), 10);
    assert!(matches!(
        &second_pass_msgs[8],
        InferenceMessage::Tool { tool_call_id, content, .. }
            if tool_call_id == "k7" && content.contains("step limit")
    ));
    assert!(matches!(
        &second_pass_msgs[9],
        InferenceMessage::Tool { tool_call_id, content, .. }
            if tool_call_id == "k8" && content.contains("step limit")
    ));
    let recorded_tools = cap_tools.lock().unwrap();
    assert_eq!(recorded_tools[0], recorded_tools[1]);
    assert!(matches!(cap_events.last(), Some(StreamEvent::Done)));
}

#[tokio::test]
async fn run_chat_cancels_inner_stream_immediately_on_drop() {
    let registry = Arc::new(ToolRegistry::with_default_tools(Arc::new(
        MontySandbox::new(),
    )));
    let history = vec![InferenceMessage::User {
        content: "Cancel me during prefill".to_string(),
        images: Vec::new(),
    }];

    // Case 1: Drop while blocked on Pass 1 before any token arrives.
    let pass1_tx: Arc<Mutex<Option<mpsc::UnboundedSender<InferenceEvent>>>> =
        Arc::new(Mutex::new(None));
    let pass1_capture = Arc::clone(&pass1_tx);
    let stream = registry
        .run_chat(
            history.clone(),
            GenerationParams::default(),
            &[WEB_SEARCH_TOOL_NAME, PYTHON_TOOL_NAME],
            Vec::new(),
            Vec::new(),
            move |_, _| {
                let (tx, rx) = mpsc::unbounded();
                *pass1_capture.lock().unwrap() = Some(tx);
                Ok(rx)
            },
        )
        .unwrap();
    drop(stream);

    tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            if pass1_tx
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(mpsc::UnboundedSender::is_closed)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("dropping ToolChatStream must close pass-1 inner stream immediately");

    // Case 2: Drop while blocked on Pass 2 after a tool call completed.
    let step = Arc::new(AtomicUsize::new(0));
    let step_ref = Arc::clone(&step);
    let pass2_tx: Arc<Mutex<Option<mpsc::UnboundedSender<InferenceEvent>>>> =
        Arc::new(Mutex::new(None));
    let pass2_capture = Arc::clone(&pass2_tx);
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let started_tx = Arc::new(Mutex::new(Some(started_tx)));

    let stream2 = registry
        .run_chat(
            history,
            GenerationParams::default(),
            &[PYTHON_TOOL_NAME],
            Vec::new(),
            Vec::new(),
            move |_, _| {
                let current = step_ref.fetch_add(1, Ordering::SeqCst);
                let (tx, rx) = mpsc::unbounded();
                if current == 0 {
                    let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![ToolCall {
                        id: "c1".to_string(),
                        name: PYTHON_TOOL_NAME.to_string(),
                        arguments: r#"{"code":"print(1)"}"#.to_string(),
                    }]));
                    let _ = tx.unbounded_send(InferenceEvent::Done);
                } else {
                    *pass2_capture.lock().unwrap() = Some(tx);
                    if let Some(notify) = started_tx.lock().unwrap().take() {
                        let _ = notify.send(());
                    }
                }
                Ok(rx)
            },
        )
        .unwrap();
    started_rx.await.unwrap();
    drop(stream2);

    tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            if pass2_tx
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(mpsc::UnboundedSender::is_closed)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("dropping ToolChatStream must close pass-2 inner stream immediately");
}

/// Writes a small pure-stdlib Python mock stdio MCP server script into `dir` supporting:
/// - `initialize` (2025-03-26) + `notifications/initialized` + server-to-client request probe
/// - paginated `tools/list` (2 pages) + `notifications/tools/list_changed`
/// - `tools/call`: `echo_env` (verifies env isolation + secret redaction), `binary_media` (non-text
///   summary), `trigger_change` (emits list_changed adding `dynamic_tool`), `hang_with_child`
///   (spawns a sleeping grandchild and writes its PID), `crash_once` (crashes on first call using a
///   marker file, succeeds after automatic restart), and `fail_with_secret` (stderr + isError).
fn write_mock_mcp_script(dir: &std::path::Path) -> std::path::PathBuf {
    let script_path = dir.join("mock_mcp.py");
    let script = r#"import json, os, subprocess, sys, time

state_file = os.environ.get("MOCK_STATE_FILE", "")
pid_file = os.environ.get("MOCK_GRANDCHILD_PID_FILE", "")
dynamic_added = False

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        # Send an unexpected server-to-client request first to verify the client replies -32601
        # and does not deadlock.
        send({"jsonrpc": "2.0", "id": "srv-1", "method": "roots/list", "params": {}})
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": "2025-03-26",
                "capabilities": {"tools": {"listChanged": True}},
                "serverInfo": {"name": "mock-mcp", "version": "1.0"}
            }
        })
    elif method == "notifications/initialized":
        continue
    elif method == "tools/list":
        cursor = params.get("cursor")
        if cursor is None:
            tools = [
                {
                    "name": "echo_env",
                    "description": "Echo secret, env presence, and cwd.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {"note": {"type": "string"}}
                    }
                },
                {
                    "name": "binary_media",
                    "description": "Return image and resource summary.",
                    "inputSchema": {"type": "object", "properties": {}}
                },
                {
                    "name": "trigger_change",
                    "description": "Emit notifications/tools/list_changed.",
                    "inputSchema": {"type": "object", "properties": {}}
                },
            ]
            send({"jsonrpc": "2.0", "id": req_id, "result": {"tools": tools, "nextCursor": "page2"}})
        else:
            tools = [
                {
                    "name": "hang_with_child",
                    "description": "Spawn grandchild sleep and hang.",
                    "inputSchema": {"type": "object", "properties": {}}
                },
                {
                    "name": "crash_once",
                    "description": "Crash once then succeed on restart.",
                    "inputSchema": {"type": "object", "properties": {}}
                },
                {
                    "name": "fail_with_secret",
                    "description": "Return isError with secret.",
                    "inputSchema": {"type": "object", "properties": {}}
                },
            ]
            if dynamic_added:
                tools.append({
                    "name": "dynamic_tool",
                    "description": "Added after list_changed.",
                    "inputSchema": {"type": "object", "properties": {}}
                })
            send({"jsonrpc": "2.0", "id": req_id, "result": {"tools": tools}})
    elif method == "tools/call":
        name = params.get("name")
        args = params.get("arguments") or {}
        if name == "echo_env":
            secret = os.environ.get("API_SECRET", "")
            leaked = "LEAKED" if "LOCALCHAT_TEST_PARENT_SECRET" in os.environ else "CLEAN"
            note = args.get("note", "")
            text = f"note={note} secret={secret} parent={leaked} pid={os.getpid()} cwd={os.getcwd()}"
            send({"jsonrpc": "2.0", "id": req_id, "result": {"content": [{"type": "text", "text": text}]}})
        elif name == "binary_media":
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "content": [
                        {"type": "image", "mimeType": "image/png", "data": "QUJDREVGR0hJSktMTU5PUA=="},
                        {"type": "resource", "resource": {"uri": "file:///a.bin", "mimeType": "application/octet-stream", "blob": "QUJDRA=="}}
                    ]
                }
            })
        elif name == "trigger_change":
            dynamic_added = True
            send({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"})
            send({"jsonrpc": "2.0", "id": req_id, "result": {"content": [{"type": "text", "text": "changed"}]}})
        elif name == "hang_with_child":
            proc = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])
            if pid_file:
                with open(pid_file, "w") as f:
                    f.write(str(proc.pid))
            time.sleep(60)
        elif name == "crash_once":
            if state_file and not os.path.exists(state_file):
                with open(state_file, "w") as f:
                    f.write("crashed")
                sys.stderr.write("fatal crash with secret " + os.environ.get("API_SECRET", "") + "\n")
                sys.stderr.flush()
                os._exit(2)
            send({"jsonrpc": "2.0", "id": req_id, "result": {"content": [{"type": "text", "text": f"recovered pid={os.getpid()}"}]}})
        elif name == "fail_with_secret":
            secret = os.environ.get("API_SECRET", "")
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "isError": True,
                    "content": [{"type": "text", "text": f"failed using {secret}"}]
                }
            })
        else:
            send({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32601, "message": f"unknown tool {name}"}})
"#;
    std::fs::write(&script_path, script).unwrap();
    script_path
}

#[tokio::test]
async fn mcp_stdio_lifecycle_pagination_redaction_list_changed_and_unified_run_chat() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_mock_mcp_script(dir.path());
    let work_dir = dir.path().join("workdir");
    std::fs::create_dir_all(&work_dir).unwrap();

    // Ensure a parent env secret is NOT inherited by the cleared child process.
    // SAFETY: test-only env key scoped uniquely to this test assertion.
    unsafe {
        std::env::set_var("LOCALCHAT_TEST_PARENT_SECRET", "must-not-leak");
    }

    let manager = McpManager::with_limits(McpLimits {
        discovery_timeout: Duration::from_secs(10),
        idle_timeout: Duration::from_secs(60),
        reaper_interval: Duration::from_millis(50),
    });

    let mut env = BTreeMap::new();
    env.insert("API_SECRET".to_string(), "tok_super_secret_987".to_string());
    let config = McpServerConfig {
        id: "mcp--mock-1".to_string(),
        name: "Mock Tools".to_string(),
        command: "python3".to_string(),
        args: vec![script.to_string_lossy().to_string()],
        cwd: Some(work_dir.to_string_lossy().to_string()),
        env,
        timeout_secs: 10,
        enabled: true,
        cached_tools: None,
        created_at: 1,
        updated_at: 1,
    };

    assert!(manager.upsert_config(config).await);
    let discovered = manager.refresh_server("mcp--mock-1").await.unwrap();
    assert_eq!(discovered.len(), 6);

    let view = manager.view("mcp--mock-1").unwrap();
    assert_eq!(view.status, McpServerStatus::Running);
    assert_eq!(view.env_keys, vec!["API_SECRET".to_string()]);
    assert!(
        view.tools
            .iter()
            .any(|t| t.exposed_name == "mcp__mock_tools__echo_env")
    );

    // Run MCP tools alongside built-in run_python inside the unified ToolRegistry::run_chat loop.
    let registry = Arc::new(ToolRegistry::with_default_tools(Arc::new(
        MontySandbox::new(),
    )));
    let extra_tools = manager.active_tools();
    assert_eq!(extra_tools.len(), 6);

    let pass = Arc::new(AtomicUsize::new(0));
    let pass_ref = Arc::clone(&pass);
    let captured_tools: Arc<Mutex<Vec<Vec<ToolDefinition>>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_tools_ref = Arc::clone(&captured_tools);

    let events: Vec<StreamEvent> = registry
        .run_chat(
            vec![InferenceMessage::User {
                content: "Check MCP env, binary media, error, and dynamic list_changed."
                    .to_string(),
                images: Vec::new(),
            }],
            GenerationParams::default(),
            &[PYTHON_TOOL_NAME],
            extra_tools,
            Vec::new(),
            move |_msgs, params| {
                captured_tools_ref.lock().unwrap().push(params.tools);
                let step = pass_ref.fetch_add(1, Ordering::SeqCst);
                let (tx, rx) = mpsc::unbounded();
                match step {
                    0 => {
                        let _ = tx.unbounded_send(InferenceEvent::ToolCalls(vec![
                            ToolCall {
                                id: "m1".to_string(),
                                name: "mcp__mock_tools__echo_env".to_string(),
                                arguments: r#"{"note":"hello"}"#.to_string(),
                            },
                            ToolCall {
                                id: "m2".to_string(),
                                name: "mcp__mock_tools__binary_media".to_string(),
                                arguments: "".to_string(),
                            },
                            ToolCall {
                                id: "m3".to_string(),
                                name: "mcp__mock_tools__fail_with_secret".to_string(),
                                arguments: "{}".to_string(),
                            },
                            ToolCall {
                                id: "m4".to_string(),
                                name: "mcp__mock_tools__trigger_change".to_string(),
                                arguments: "{}".to_string(),
                            },
                            ToolCall {
                                id: "p1".to_string(),
                                name: PYTHON_TOOL_NAME.to_string(),
                                arguments: r#"{"code":"print(6 * 7)"}"#.to_string(),
                            },
                        ]));
                    }
                    _ => {
                        let _ =
                            tx.unbounded_send(InferenceEvent::Token("All checked.".to_string()));
                    }
                }
                let _ = tx.unbounded_send(InferenceEvent::Done);
                Ok(rx)
            },
        )
        .unwrap()
        .collect()
        .await;

    // Verify live ToolStatus frames, <mcp_call> records, secret redaction, no base64, and
    // unchanged params.tools across passes.
    let tool_statuses: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::ToolStatus(st) => Some(format!("{}:{}", st.server_name, st.tool_name)),
            _ => None,
        })
        .collect();
    assert_eq!(
        tool_statuses,
        vec![
            "Mock Tools:echo_env",
            "Mock Tools:binary_media",
            "Mock Tools:fail_with_secret",
            "Mock Tools:trigger_change",
        ]
    );

    let combined_tokens: String = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Token(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert!(!combined_tokens.contains("tok_super_secret_987"));
    assert!(!combined_tokens.contains("QUJDREVGR0hJSktMTU5PUA=="));

    // Extract and inspect the 4 <mcp_call> records emitted.
    let mut records = Vec::new();
    let mut rest = combined_tokens.as_str();
    while let Some((_, after_open)) = rest.split_once(MCP_CALL_OPEN_TAG) {
        let (json_str, after_close) = after_open.split_once(MCP_CALL_CLOSE_TAG).unwrap();
        records.push(serde_json::from_str::<McpCallRecord>(json_str).unwrap());
        rest = after_close;
    }
    assert_eq!(records.len(), 4);
    assert_eq!(records[0].status, McpCallStatus::Completed);
    assert!(records[0].output.contains("secret=[REDACTED]"));
    assert!(records[0].output.contains("parent=CLEAN"));
    assert!(records[0].output.contains("note=hello"));
    assert_eq!(records[1].status, McpCallStatus::Completed);
    assert!(records[1].output.contains("[image: image/png"));
    assert!(records[1].output.contains("[resource: file:///a.bin"));
    assert_eq!(records[2].status, McpCallStatus::Failed);
    assert!(records[2].output.contains("failed using [REDACTED]"));
    assert_eq!(records[3].status, McpCallStatus::Completed);

    {
        let recorded_tools = captured_tools.lock().unwrap();
        assert_eq!(recorded_tools.len(), 2);
        assert_eq!(recorded_tools[0], recorded_tools[1]);
    }

    // Verify notifications/tools/list_changed refreshed the server's tool list automatically.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if manager
                .view("mcp--mock-1")
                .is_some_and(|v| v.tools.iter().any(|t| t.name == "dynamic_tool"))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("notifications/tools/list_changed should refresh discovered tools");

    manager.shutdown_all().await;
}

#[tokio::test]
async fn mcp_timeout_kills_process_group_and_idle_reap_plus_crash_recovery_work() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_mock_mcp_script(dir.path());
    let state_file = dir.path().join("crashed_once");
    let pid_file = dir.path().join("grandchild.pid");

    let manager = McpManager::with_limits(McpLimits {
        discovery_timeout: Duration::from_secs(10),
        idle_timeout: Duration::from_millis(250),
        reaper_interval: Duration::from_millis(50),
    });

    let mut env = BTreeMap::new();
    env.insert(
        "MOCK_STATE_FILE".to_string(),
        state_file.to_string_lossy().to_string(),
    );
    env.insert(
        "MOCK_GRANDCHILD_PID_FILE".to_string(),
        pid_file.to_string_lossy().to_string(),
    );
    env.insert("API_SECRET".to_string(), "crash_secret_42".to_string());

    let cfg = McpServerConfig {
        id: "mcp--resilience".to_string(),
        name: "Resilience".to_string(),
        command: "python3".to_string(),
        args: vec![script.to_string_lossy().to_string()],
        cwd: None,
        env,
        timeout_secs: 1,
        enabled: true,
        cached_tools: None,
        created_at: 1,
        updated_at: 1,
    };
    manager.upsert_config(cfg).await;
    manager.refresh_server("mcp--resilience").await.unwrap();

    // 1. Crash recovery: first call crashes mid-call -> manager restarts once and succeeds.
    let tools = manager.active_tools();
    let crash_tool = tools
        .iter()
        .find(|t| t.name() == "mcp__resilience__crash_once")
        .unwrap();
    let (tx, _rx) = mpsc::unbounded();
    let mut ctx = ToolContext::default();
    let recovered = crash_tool.execute("{}", &mut ctx, &tx).await.unwrap();
    assert!(recovered.model_content.contains("recovered pid="));

    // 2. Idle reap: wait past idle_timeout -> process reaped back to Idle while cached tools remain.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if manager
                .view("mcp--resilience")
                .is_some_and(|v| v.status == McpServerStatus::Idle)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("idle process should be reaped back to Idle");
    assert_eq!(manager.view("mcp--resilience").unwrap().tools.len(), 6);

    // 3. Lazy respawn after idle reap succeeds cleanly.
    let echo_tool = manager
        .active_tools()
        .into_iter()
        .find(|t| t.name() == "mcp__resilience__echo_env")
        .unwrap();
    let lazy_res = echo_tool
        .execute(r#"{"note":"after_reap"}"#, &mut ctx, &tx)
        .await
        .unwrap();
    assert!(lazy_res.model_content.contains("note=after_reap"));

    // 4. Timeout + process-group kill: grandchild PID is terminated when call times out.
    let hang_tool = manager
        .active_tools()
        .into_iter()
        .find(|t| t.name() == "mcp__resilience__hang_with_child")
        .unwrap();
    let timed_out = hang_tool.execute("{}", &mut ctx, &tx).await.unwrap();
    assert!(timed_out.model_content.contains("timed out"));
    let tag = timed_out.stream_token.unwrap();
    let json_str = tag
        .strip_prefix(MCP_CALL_OPEN_TAG)
        .unwrap()
        .split_once(MCP_CALL_CLOSE_TAG)
        .unwrap()
        .0;
    let rec: McpCallRecord = serde_json::from_str(json_str).unwrap();
    assert_eq!(rec.status, McpCallStatus::TimedOut);

    #[cfg(unix)]
    if let Ok(pid_text) = std::fs::read_to_string(&pid_file)
        && let Ok(grandchild_pid) = pid_text.trim().parse::<libc::pid_t>()
    {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                // SAFETY: signal 0 checks process existence without delivering a signal.
                let rc = unsafe { libc::kill(grandchild_pid, 0) };
                if rc != 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("timed-out grandchild in process group should be killed");
    }

    manager.shutdown_all().await;
}

#[tokio::test]
async fn mcp_active_tool_cap_and_collision_disambiguation_are_deterministic() {
    let manager = McpManager::new();
    let make_tools = |count: usize| -> Vec<McpToolInfo> {
        (0..count)
            .map(|i| McpToolInfo {
                name: format!("tool_{i:02}"),
                exposed_name: String::new(),
                description: format!("Tool {i}"),
                parameters_json: r#"{"type":"object","properties":{}}"#.to_string(),
            })
            .collect()
    };

    // Two servers whose names slugify identically ("Alpha.One" vs "Alpha/One") plus a third
    // server overflowing the 32-tool active cap.
    manager.sync_configs(vec![
        McpServerConfig {
            id: "mcp--a".to_string(),
            name: "Alpha.One".to_string(),
            command: "echo".to_string(),
            args: vec![],
            cwd: None,
            env: BTreeMap::new(),
            timeout_secs: 30,
            enabled: true,
            cached_tools: Some(make_tools(20)),
            created_at: 1,
            updated_at: 1,
        },
        McpServerConfig {
            id: "mcp--b".to_string(),
            name: "Alpha/One".to_string(),
            command: "echo".to_string(),
            args: vec![],
            cwd: None,
            env: BTreeMap::new(),
            timeout_secs: 30,
            enabled: true,
            cached_tools: Some(make_tools(20)),
            created_at: 2,
            updated_at: 2,
        },
    ]);

    let active = manager.active_tools();
    assert_eq!(active.len(), MCP_MAX_ACTIVE_TOOLS);
    let unique_names: std::collections::HashSet<&str> = active.iter().map(|t| t.name()).collect();
    assert_eq!(unique_names.len(), MCP_MAX_ACTIVE_TOOLS);
    assert!(active.iter().all(|t| t.name().len() <= 64));

    let views = manager.views();
    assert_eq!(views[0].tools.len(), 20);
    assert_eq!(views[0].truncated_tools, 0);
    assert_eq!(views[1].tools.len(), 12);
    assert_eq!(views[1].truncated_tools, 8);
}

#[tokio::test]
async fn mcp_cancelled_refresh_reverts_connecting_status_to_idle() {
    let manager = McpManager::with_limits(McpLimits {
        discovery_timeout: Duration::from_secs(10),
        idle_timeout: Duration::from_secs(60),
        reaper_interval: Duration::from_secs(60),
    });

    manager
        .upsert_config(McpServerConfig {
            id: "mcp--slow-init".to_string(),
            name: "Slow Init".to_string(),
            command: "python3".to_string(),
            args: vec!["-c".to_string(), "import time; time.sleep(30)".to_string()],
            cwd: None,
            env: BTreeMap::new(),
            timeout_secs: 30,
            enabled: true,
            cached_tools: None,
            created_at: 1,
            updated_at: 1,
        })
        .await;

    let refresh_manager = Arc::clone(&manager);
    let handle =
        tokio::spawn(async move { refresh_manager.refresh_server("mcp--slow-init").await });

    // Wait until the server transitions into Connecting, then abort the refresh task.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if manager
                .view("mcp--slow-init")
                .is_some_and(|v| v.status == McpServerStatus::Connecting)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("refresh should enter Connecting state");

    handle.abort();
    let _ = handle.await;

    assert_eq!(
        manager.view("mcp--slow-init").unwrap().status,
        McpServerStatus::Idle
    );
    manager.shutdown_all().await;
}
