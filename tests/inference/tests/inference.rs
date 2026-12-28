use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use futures::StreamExt;
use inference::{
    ChatSession, ContextPoolConfig, ContextWindow, InferenceEngine, LlamaCppEngine,
    PartialCheckpointStore, PrefixCacheTracker, UnloadError, WeightsLifecycle, WeightsTarget,
};
use protocol::{
    ChatMessage, ContextUsage, EngineStatus, GenerationParams, KvCacheQuant, ParsedMessage,
    PythonToolCall, Role, StreamEvent, TOOL_CALL_CLOSE_TAG, TOOL_CALL_OPEN_TAG,
    TOOL_RESPONSE_CLOSE_TAG, TOOL_RESPONSE_OPEN_TAG, WeightsFormat,
};

fn gguf_target(name: &str, path: impl Into<PathBuf>) -> WeightsTarget {
    WeightsTarget {
        name: name.to_string(),
        format: WeightsFormat::Gguf,
        path: path.into(),
    }
}

async fn collect_stream(
    engine: &LlamaCppEngine,
    messages: Vec<ChatMessage>,
    params: GenerationParams,
) -> String {
    let mut events = engine.stream_chat(messages, params).unwrap();
    let mut reply = String::new();
    loop {
        match events.next().await.expect("stream ended before Done") {
            StreamEvent::Token(text) => reply.push_str(&text),
            StreamEvent::ResearchStatus(_) | StreamEvent::Sources(_) | StreamEvent::Context(_) => {}
            StreamEvent::Done => break,
            StreamEvent::Error(error) => panic!("{error}"),
        }
    }
    reply
}

/// Checks thinking on/off and native Python tool calling on local Qwen4 weights.
#[tokio::test]
#[ignore = "requires LOCALCHAT_TEST_QWEN4_GGUF pointing to the first Qwen4 GGUF shard"]
async fn qwen4_stream_separates_thinking_from_answer() {
    let engine = LlamaCppEngine::new();
    let path = std::env::var_os("LOCALCHAT_TEST_QWEN4_GGUF").unwrap();
    engine
        .load_weights(gguf_target("Qwen4", path))
        .await
        .unwrap();
    assert_live_thinking_on_and_off(&engine, "Qwen4", 0.0).await;
    assert_live_python_tool_roundtrip(&engine, "Qwen4", 0.0, true).await;
}

/// Checks thinking-off replies and native Python tool calling on local Qwen3.5 0.8B weights.
#[tokio::test]
#[ignore = "requires LOCALCHAT_TEST_QWEN35_GGUF pointing to a Qwen3.5 GGUF file"]
async fn qwen35_stream_handles_thinking_and_python_tool_call() {
    let engine = LlamaCppEngine::new();
    let path = std::env::var_os("LOCALCHAT_TEST_QWEN35_GGUF").unwrap();
    engine
        .load_weights(gguf_target("Qwen3.5", path))
        .await
        .unwrap();
    let reply_off = collect_stream(
        &engine,
        vec![ChatMessage {
            role: Role::User,
            content: "Reply with just the word hello.".to_string(),
        }],
        GenerationParams {
            temperature: 0.0,
            enable_thinking: false,
            enable_python: false,
            ..GenerationParams::default()
        },
    )
    .await;
    let parsed_off = ParsedMessage::parse(&reply_off);
    assert!(
        parsed_off.thinking.is_none(),
        "Qwen3.5: expected no thinking block when thinking is disabled, got: {reply_off:?}"
    );
    assert!(
        !parsed_off.answer.trim().is_empty(),
        "Qwen3.5: expected non-empty answer with thinking off, got raw: {reply_off:?}"
    );
    assert_live_python_tool_roundtrip(&engine, "Qwen3.5", 0.0, false).await;
}

async fn assert_live_thinking_on_and_off(engine: &LlamaCppEngine, label: &str, temperature: f32) {
    let reply_on = collect_stream(
        engine,
        vec![ChatMessage {
            role: Role::User,
            content: "Reply with just the word hello.".to_string(),
        }],
        GenerationParams {
            temperature,
            enable_thinking: true,
            enable_python: false,
            ..GenerationParams::default()
        },
    )
    .await;
    let parsed_on = ParsedMessage::parse(&reply_on);
    assert!(
        !parsed_on.thinking_open,
        "{label}: completed thinking-on reply left <think> unclosed: {reply_on:?}"
    );
    assert!(
        !parsed_on.answer.trim().is_empty(),
        "{label}: expected non-empty answer with thinking on, got raw: {reply_on:?}"
    );

    let reply_off = collect_stream(
        engine,
        vec![ChatMessage {
            role: Role::User,
            content: "Reply with just the word hello.".to_string(),
        }],
        GenerationParams {
            temperature,
            enable_thinking: false,
            enable_python: false,
            ..GenerationParams::default()
        },
    )
    .await;
    let parsed_off = ParsedMessage::parse(&reply_off);
    assert!(
        parsed_off.thinking.is_none(),
        "{label}: expected no thinking block when thinking is disabled, got: {reply_off:?}"
    );
    assert!(
        !parsed_off.answer.trim().is_empty(),
        "{label}: expected non-empty answer with thinking off, got raw: {reply_off:?}"
    );
}

async fn assert_live_python_tool_roundtrip(
    engine: &LlamaCppEngine,
    label: &str,
    temperature: f32,
    enable_thinking: bool,
) {
    const EXACT_ANSWER: &str = "24737353469761476658724836841881695796222347087720495785247379456";
    let params = GenerationParams {
        temperature,
        enable_thinking,
        enable_python: true,
        ..GenerationParams::default()
    };
    let user_msg = ChatMessage {
        role: Role::User,
        content: "What is 232334^12? Use run_python to compute the exact integer.".to_string(),
    };

    let pass1 = collect_stream(engine, vec![user_msg.clone()], params.clone()).await;
    let parsed1 = ParsedMessage::parse(&pass1);
    let call = PythonToolCall::find_first(&parsed1.answer).unwrap_or_else(|| {
        panic!("{label}: expected native run_python tool call, got raw: {pass1:?}")
    });
    assert!(
        call.code.contains("232334") && call.code.contains("12"),
        "{label}: unexpected Python code in tool call: {:?}",
        call.code
    );

    let pass2 = collect_stream(
        engine,
        vec![
            user_msg,
            ChatMessage {
                role: Role::Assistant,
                content: parsed1.answer[call.start..call.end].to_string(),
            },
            ChatMessage {
                role: Role::User,
                content: format!(
                    "<tool_response>\nstdout:\n{EXACT_ANSWER}\nresult: {EXACT_ANSWER}\n</tool_response>"
                ),
            },
        ],
        params,
    )
    .await;
    let parsed2 = ParsedMessage::parse(&pass2);
    assert!(
        parsed2.answer.contains(EXACT_ANSWER),
        "{label}: expected exact tool result in Pass 2 answer, got raw: {pass2:?}"
    );
}

/// Checks both thinking-on and thinking-off replies from local Muse Glimmer weights.
#[tokio::test]
#[ignore = "requires LOCALCHAT_TEST_MUSE_GLIMMER_GGUF pointing to a Muse Glimmer GGUF file"]
async fn muse_glimmer_stream_handles_thinking_on_and_off() {
    let engine = LlamaCppEngine::new();
    let path = std::env::var_os("LOCALCHAT_TEST_MUSE_GLIMMER_GGUF").unwrap();
    engine
        .load_weights(gguf_target("Muse Glimmer", path))
        .await
        .unwrap();

    let reply_on = collect_stream(
        &engine,
        vec![ChatMessage {
            role: Role::User,
            content: "Reply with just the word hello.".to_string(),
        }],
        GenerationParams {
            temperature: 0.0,
            enable_thinking: true,
            enable_python: false,
            ..GenerationParams::default()
        },
    )
    .await;
    let parsed_on = ParsedMessage::parse(&reply_on);
    assert!(
        !parsed_on.answer.trim().is_empty(),
        "expected non-empty Muse Glimmer answer with thinking on, got raw: {reply_on:?}"
    );
    assert!(!parsed_on.answer.contains("<|message|>"));
    assert!(!parsed_on.answer.contains("<|eom|>"));
    assert!(!parsed_on.answer.contains("to=user"));

    let reply_off = collect_stream(
        &engine,
        vec![ChatMessage {
            role: Role::User,
            content: "Reply with just the word hello.".to_string(),
        }],
        GenerationParams {
            temperature: 0.0,
            enable_thinking: false,
            enable_python: false,
            ..GenerationParams::default()
        },
    )
    .await;
    let parsed_off = ParsedMessage::parse(&reply_off);
    assert!(
        parsed_off.thinking.is_none(),
        "expected no thinking block when thinking is disabled, got: {reply_off:?}"
    );
    assert!(
        !parsed_off.answer.trim().is_empty(),
        "expected non-empty Muse Glimmer answer with thinking off, got raw: {reply_off:?}"
    );
    assert!(!parsed_off.answer.contains("<|message|>"));
    assert!(!parsed_off.answer.contains("<|eom|>"));
    assert!(!parsed_off.answer.contains("to=user"));
}

#[tokio::test]
async fn llama_cpp_engine_starts_unloaded_and_rejects_invalid_targets() {
    let engine = LlamaCppEngine::new();
    let status = engine.status();
    assert_eq!(status.status, EngineStatus::Unloaded);
    assert_eq!(status.weights_name, "No weights loaded");

    let chat_err = engine.stream_chat(
        vec![ChatMessage {
            role: Role::User,
            content: "Hello".to_string(),
        }],
        GenerationParams::default(),
    );
    assert!(chat_err.is_err());

    let missing = engine
        .load_weights(gguf_target("Missing", "/nonexistent/weights.gguf"))
        .await;
    assert!(missing.is_err());
    assert_eq!(engine.status().status, EngineStatus::Unloaded);

    let dir = tempfile::tempdir().unwrap();
    let fake_gguf = dir.path().join("broken.gguf");
    std::fs::write(&fake_gguf, b"not-a-real-gguf-file").unwrap();
    let invalid = engine
        .load_weights(gguf_target("Broken (GGUF)", fake_gguf))
        .await;
    assert!(invalid.is_err());

    let failed_status = engine.status();
    assert_eq!(failed_status.status, EngineStatus::Failed);
    assert_eq!(failed_status.weights_name, "Broken (GGUF)");
    assert!(failed_status.error.is_some());

    // Invalid target path must not overwrite the previously recorded engine status.
    let missing_after_fail = engine
        .load_weights(gguf_target("Missing After Fail", "/nonexistent/other.gguf"))
        .await;
    assert!(missing_after_fail.is_err());
    assert_eq!(engine.status().weights_name, "Broken (GGUF)");
}

#[test]
fn chat_session_renders_and_parses_muse_glimmer_template() {
    const MUSE_GLIMMER_TEMPLATE: &str = r#"
{%- set reasoning_effort = reasoning_effort | default('xhigh', true) -%}
{%- set reasoning_effort_map = {'low': 8, 'medium': 32, 'high': 256, 'xhigh': 512} -%}
{%- if not (reasoning_effort is string and reasoning_effort in reasoning_effort_map) -%}
    {{- raise_exception('Unsupported reasoning_effort') -}}
{%- endif -%}
{{- bos_token -}}
{{- '<|start|>system<|message|>Reasoning strength: ' ~ reasoning_effort_map[reasoning_effort] ~ '.' -}}
{%- for message in messages -%}
    {%- if message['role'] == 'system' -%}
        {{- '\n\n' ~ message['content'] -}}
    {%- endif -%}
{%- endfor -%}
{{- '<|eot|>' -}}
{%- for message in messages -%}
    {%- if message['role'] == 'user' -%}
        {{- '<|start|>user<|message|>' ~ message['content'] ~ '<|eot|>' -}}
    {%- elif message['role'] == 'assistant' -%}
        {{- '<|start|>assistant to=user<|message|>' ~ message['content'] ~ '<|eot|>' -}}
    {%- endif -%}
{%- endfor -%}
{%- if add_generation_prompt -%}
    {{- '<|start|>assistant' -}}
{%- endif -%}
{#- <atem:function_calls> <|eom|> -#}
"#;

    let history = vec![
        ChatMessage {
            role: Role::User,
            content: "Who are you?".to_string(),
        },
        ChatMessage {
            role: Role::Assistant,
            content: "<think>old thought</think>\nI am an assistant.".to_string(),
        },
        ChatMessage {
            role: Role::User,
            content: "Say hi.".to_string(),
        },
    ];

    // Thinking enabled: renders Muse Glimmer markers, preserves `<|eom|>`, strips prior thinking,
    // and streams `to=self` as `<think>...</think>` followed by `to=user` as answer text.
    let mut session = ChatSession::new(
        Some(MUSE_GLIMMER_TEMPLATE),
        Some("<|begin_of_text|>"),
        Some("<|end_of_text|>"),
        &history,
        Some("Be concise."),
        true,
        false,
    )
    .unwrap();

    let prompt = session.prompt();
    assert!(prompt.starts_with("<|begin_of_text|><|start|>system<|message|>"));
    assert!(prompt.contains("Reasoning strength: 256."));
    assert!(prompt.contains("Be concise."));
    assert!(prompt.contains("<|start|>assistant to=user<|message|>I am an assistant.<|eot|>"));
    assert!(!prompt.contains("old thought"));
    assert!(prompt.ends_with("<|start|>assistant"));
    assert!(session.preserved_tokens().contains(&"<|eom|>"));

    let chunks = [
        " to=self",
        "<|message|>",
        "Let me ",
        "think.",
        "<|eom|>",
        "<|start|>",
        "assistant to=user",
        "<|message|>",
        "Hello ",
        "there!",
    ];
    let mut streamed = String::new();
    for chunk in chunks {
        if let Some(piece) = session.feed_formatted(chunk, -1).unwrap() {
            streamed.push_str(&piece);
        }
    }
    if let Some(tail) = session.finish_formatted().unwrap() {
        streamed.push_str(&tail);
    }

    let parsed = ParsedMessage::parse(&streamed);
    assert_eq!(parsed.thinking.as_deref(), Some("Let me think."));
    assert!(!parsed.thinking_open);
    assert_eq!(parsed.answer, "Hello there!");

    // Thinking disabled: selects lowest valid reasoning_effort (`low` -> 8) and omits private
    // reasoning from the formatted stream while still delivering the user-facing answer.
    let mut session_off = ChatSession::new(
        Some(MUSE_GLIMMER_TEMPLATE),
        Some("<|begin_of_text|>"),
        Some("<|end_of_text|>"),
        &history,
        None,
        false,
        false,
    )
    .unwrap();
    assert!(session_off.prompt().contains("Reasoning strength: 8."));

    let mut streamed_off = String::new();
    for chunk in chunks {
        if let Some(piece) = session_off.feed_formatted(chunk, -1).unwrap() {
            streamed_off.push_str(&piece);
        }
    }
    if let Some(tail) = session_off.finish_formatted().unwrap() {
        streamed_off.push_str(&tail);
    }
    let parsed_off = ParsedMessage::parse(&streamed_off);
    assert_eq!(parsed_off.thinking, None);
    assert_eq!(parsed_off.answer, "Hello there!");
}

#[test]
fn chat_session_handles_chatml_fallback_and_python_tool_sanitization() {
    let history_with_run = vec![
        ChatMessage {
            role: Role::User,
            content: "Compute 6*7".to_string(),
        },
        ChatMessage {
            role: Role::Assistant,
            content: "<python_run>{\"code\":\"6*7\",\"status\":\"completed\",\"stdout\":\"\",\"stderr\":\"\",\"result\":\"42\",\"duration_ms\":1,\"truncated\":false}</python_run>\nIt is 42.".to_string(),
        },
        ChatMessage {
            role: Role::User,
            content: "Double it".to_string(),
        },
    ];

    let mut session = ChatSession::new(
        None,
        None,
        None,
        &history_with_run,
        Some("Be concise."),
        false,
        true,
    )
    .unwrap();
    let prompt = session.prompt();
    assert!(prompt.contains("Be concise."));
    assert!(prompt.contains("\"name\": \"run_python\""));
    assert!(prompt.contains("result: 42"));
    assert!(!prompt.contains("<python_run>"));

    let mut streamed = String::new();
    for chunk in ["84", "."] {
        if let Some(piece) = session.feed_formatted(chunk, -1).unwrap() {
            streamed.push_str(&piece);
        }
    }
    if let Some(tail) = session.finish_formatted().unwrap() {
        streamed.push_str(&tail);
    }
    assert_eq!(streamed, "84.");
}

#[test]
fn chat_session_handles_muse_glimmer_native_python_tool_roundtrip() {
    const MUSE_GLIMMER_TOOLS_TEMPLATE: &str = r#"
{%- set tools = tools | default(none) -%}
{%- set reasoning_effort = reasoning_effort | default('xhigh', true) -%}
{%- set reasoning_effort_map = {'low': 8, 'medium': 32, 'high': 256, 'xhigh': 512} -%}
{{- bos_token -}}
{{- '<|start|>system<|message|>Reasoning strength: ' ~ reasoning_effort_map[reasoning_effort] ~ '.' -}}
{%- if tools -%}
    {{- '\n\n// Function schemas' -}}
    {%- for tool in tools -%}
        {%- set fn = tool.function if tool.function is defined else tool -%}
        {{- '\n{"name": ' ~ (fn.name | tojson) ~ ', "description": ' ~ (fn.description | tojson) ~ '}' -}}
    {%- endfor -%}
{%- endif -%}
{{- '<|eot|>' -}}
{%- for message in messages -%}
    {%- if message['role'] == 'user' -%}
        {{- '<|start|>user<|message|>' ~ message['content'] ~ '<|eot|>' -}}
    {%- elif message['role'] == 'tool' -%}
        {{- '<|start|>tool ' ~ message['name'] ~ '<|message|><tool_output name="' ~ message['name'] ~ '">\n' ~ message['content'] ~ '\n</tool_output><|eot|>' -}}
    {%- elif message['role'] == 'assistant' -%}
        {%- if message.get('tool_calls') -%}
            {%- for tc in message['tool_calls'] -%}
                {{- '<|start|>assistant to=' ~ tc.function.name ~ '<|message|><atem:function_calls>\n<atem:invoke name="' ~ tc.function.name ~ '">\n' -}}
                {%- for k, v in tc.function.arguments.items() -%}
                    {{- '<atem:parameter name="' ~ k ~ '">' ~ v ~ '</atem:parameter>\n' -}}
                {%- endfor -%}
                {{- '</atem:invoke>\n</atem:function_calls><|eot|>' -}}
            {%- endfor -%}
        {%- else -%}
            {{- '<|start|>assistant to=user<|message|>' ~ message['content'] ~ '<|eot|>' -}}
        {%- endif -%}
    {%- endif -%}
{%- endfor -%}
{%- if add_generation_prompt -%}
    {{- '<|start|>assistant' -}}
{%- endif -%}
{#- <|eom|> -#}
"#;

    // Pass 1: native tool definition is injected via `tools` (not fallback `<tools>` XML) and
    // Muse Glimmer's `<atem:function_calls>` output is parsed into canonical `<tool_call>` JSON.
    let pass1_messages = vec![ChatMessage {
        role: Role::User,
        content: "What is 232334^12?".to_string(),
    }];
    let mut session = ChatSession::new(
        Some(MUSE_GLIMMER_TOOLS_TEMPLATE),
        Some("<|begin_of_text|>"),
        Some("<|end_of_text|>"),
        &pass1_messages,
        None,
        true,
        true,
    )
    .unwrap();
    let prompt1 = session.prompt();
    assert!(prompt1.contains("// Function schemas"));
    assert!(prompt1.contains("\"name\": \"run_python\""));
    assert!(!prompt1.contains("<tools>"));
    assert!(session.grammar().is_some());
    assert!(!session.grammar_lazy());

    let tool_chunks = [
        " to=self",
        "<|message|>",
        "Need exact power.",
        "<|eom|>",
        "<|start|>",
        "assistant to=run_python",
        "<|message|>",
        "<atem:function_calls>\n<atem:invoke name=\"run_python\">\n",
        "<atem:parameter name=\"code\">232334**12</atem:parameter>\n",
        "</atem:invoke>\n</atem:function_calls>",
    ];
    let mut streamed = String::new();
    for chunk in tool_chunks {
        if let Some(piece) = session.feed_formatted(chunk, -1).unwrap() {
            streamed.push_str(&piece);
        }
    }
    if let Some(tail) = session.finish_formatted().unwrap() {
        streamed.push_str(&tail);
    }

    let parsed = ParsedMessage::parse(&streamed);
    assert_eq!(parsed.thinking.as_deref(), Some("Need exact power."));
    assert!(!parsed.thinking_open);
    let call = PythonToolCall::find_first(&parsed.answer)
        .unwrap_or_else(|| panic!("expected PythonToolCall in streamed output, got: {streamed:?}"));
    assert_eq!(call.code, "232334**12");

    // Pass 2: tool-loop's `<tool_call>` + `<tool_response>` messages translate into Muse Glimmer's
    // native `to=run_python` + `<|start|>tool run_python` turn format.
    let pass2_messages = vec![
        ChatMessage {
            role: Role::User,
            content: "What is 232334^12?".to_string(),
        },
        ChatMessage {
            role: Role::Assistant,
            content: parsed.answer.clone(),
        },
        ChatMessage {
            role: Role::User,
            content: "<tool_response>\nresult: 42\n</tool_response>".to_string(),
        },
    ];
    let session2 = ChatSession::new(
        Some(MUSE_GLIMMER_TOOLS_TEMPLATE),
        Some("<|begin_of_text|>"),
        Some("<|end_of_text|>"),
        &pass2_messages,
        None,
        true,
        true,
    )
    .unwrap();
    let prompt2 = session2.prompt();
    assert!(prompt2.contains("<|start|>assistant to=run_python<|message|><atem:function_calls>"));
    assert!(prompt2.contains("<atem:parameter name=\"code\">232334**12</atem:parameter>"));
    assert!(prompt2.contains("<|start|>tool run_python<|message|><tool_output name=\"run_python\">\nresult: 42\n</tool_output><|eot|>"));
}

/// Checks native Python tool calling and Pass-2 tool-response answering on local Muse Glimmer.
#[tokio::test]
#[ignore = "requires LOCALCHAT_TEST_MUSE_GLIMMER_GGUF pointing to a Muse Glimmer GGUF file"]
async fn muse_glimmer_stream_emits_native_python_tool_call() {
    let engine = LlamaCppEngine::new();
    let path = std::env::var_os("LOCALCHAT_TEST_MUSE_GLIMMER_GGUF").unwrap();
    engine
        .load_weights(gguf_target("Muse Glimmer", path))
        .await
        .unwrap();
    assert_live_python_tool_roundtrip(&engine, "Muse Glimmer", 0.0, true).await;
}

fn load_bundled_template(file_name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../third_party/llama-cpp-sys-2/llama.cpp/models/templates")
        .join(file_name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read bundled template {}: {err}", path.display()))
}

fn stream_session_chunks(session: &mut ChatSession, chunks: &[&str]) -> String {
    let mut out = String::new();
    for chunk in chunks {
        if let Some(piece) = session.feed_formatted(chunk, -1).unwrap() {
            out.push_str(&piece);
        }
    }
    if let Some(tail) = session.finish_formatted().unwrap() {
        out.push_str(&tail);
    }
    out
}

/// Verifies prompt rendering, thinking on/off parsing, native tool-call extraction, and Pass-2
/// tool-response translation across real upstream templates shipped with `llama.cpp`.
#[test]
fn chat_session_matrix_covers_native_models_thinking_and_tool_roundtrips() {
    struct ModelCase {
        name: &'static str,
        template_file: &'static str,
        bos: Option<&'static str>,
        eos: Option<&'static str>,
        answer_chunks_on: &'static [&'static str],
        answer_chunks_off: &'static [&'static str],
        expected_thinking: Option<&'static str>,
        tool_call_chunks: &'static [&'static str],
        expected_pass2_tool_markers: &'static [&'static str],
    }

    let cases = [
        ModelCase {
            name: "Muse Glimmer",
            template_file: "muse-glimmer.jinja",
            bos: Some("<|begin_of_text|>"),
            eos: Some("<|end_of_text|>"),
            answer_chunks_on: &[
                " to=self",
                "<|message|>",
                "Checking math.",
                "<|eom|>",
                "<|start|>",
                "assistant to=user",
                "<|message|>",
                "Hello!",
            ],
            answer_chunks_off: &[
                " to=self",
                "<|message|>",
                "Hidden thought.",
                "<|eom|>",
                "<|start|>",
                "assistant to=user",
                "<|message|>",
                "Hello!",
            ],
            expected_thinking: Some("Checking math."),
            tool_call_chunks: &[
                " to=self",
                "<|message|>",
                "Use python.",
                "<|eom|>",
                "<|start|>",
                "assistant to=run_python",
                "<|message|>",
                "<atem:function_calls>\n<atem:invoke name=\"run_python\">\n",
                "<atem:parameter name=\"code\">232334**12</atem:parameter>\n",
                "</atem:invoke>\n</atem:function_calls>",
            ],
            expected_pass2_tool_markers: &[
                "<|start|>assistant to=run_python<|message|><atem:function_calls>",
                "<|start|>tool run_python<|message|><tool_output name=\"run_python\">",
            ],
        },
        ModelCase {
            name: "Qwen4",
            template_file: "Qwen4-35B-A3B.jinja",
            bos: None,
            eos: Some("<|im_end|>"),
            answer_chunks_on: &["Checking math.", "</think>", "\nHello!"],
            answer_chunks_off: &["Hello!"],
            expected_thinking: Some("Checking math."),
            tool_call_chunks: &[
                "Use python.",
                "</think>",
                "\n<tool_call>\n<function=run_python>\n<parameter=code>\n232334**12\n</parameter>\n</function>\n</tool_call>",
            ],
            expected_pass2_tool_markers: &[
                "<function=run_python>",
                "<|im_start|>tool\nresult: 42\n<|im_end|>",
            ],
        },
        ModelCase {
            name: "Qwen3.5",
            template_file: "Qwen3.5-4B.jinja",
            bos: None,
            eos: Some("<|im_end|>"),
            answer_chunks_on: &["Checking math.", "</think>", "\nHello!"],
            answer_chunks_off: &["Hello!"],
            expected_thinking: Some("Checking math."),
            tool_call_chunks: &[
                "Use python.",
                "</think>",
                "\n<tool_call>\n<function=run_python>\n<parameter=code>\n232334**12\n</parameter>\n</function>\n</tool_call>",
            ],
            expected_pass2_tool_markers: &[
                "<function=run_python>",
                "<tool_response>\nresult: 42\n</tool_response>",
            ],
        },
        ModelCase {
            name: "Gemma 4",
            template_file: "google-gemma-4-31B-it.jinja",
            bos: Some("<bos>"),
            eos: Some("<eos>"),
            answer_chunks_on: &[
                "<|channel>",
                "thought\n",
                "Checking math.",
                "<channel|>",
                "Hello!",
            ],
            answer_chunks_off: &["Hello!"],
            expected_thinking: Some("Checking math."),
            tool_call_chunks: &[
                "<|channel>",
                "thought\n",
                "Use python.",
                "<channel|>",
                "<|tool_call>",
                "call:run_python{code:<|\"|>232334**12<|\"|>}",
                "<tool_call|>",
            ],
            expected_pass2_tool_markers: &["<|tool_call>call:run_python{", "result: 42"],
        },
        ModelCase {
            name: "Llama 3.1",
            template_file: "meta-llama-Llama-3.1-8B-Instruct.jinja",
            bos: Some("<|begin_of_text|>"),
            eos: Some("<|eot_id|>"),
            answer_chunks_on: &["Hello!"],
            answer_chunks_off: &["Hello!"],
            expected_thinking: None,
            tool_call_chunks: &[
                "{\"name\": \"run_python\", \"parameters\": {\"code\": \"232334**12\"}}",
            ],
            expected_pass2_tool_markers: &["\"name\": \"run_python\"", "result: 42"],
        },
    ];

    let user_turn = vec![ChatMessage {
        role: Role::User,
        content: "What is 232334^12?".to_string(),
    }];

    for case in cases {
        let tmpl = load_bundled_template(case.template_file);

        // 1. Thinking on: answer text is present and thinking matches expectation.
        let mut session_on = ChatSession::new(
            Some(&tmpl),
            case.bos,
            case.eos,
            &user_turn,
            Some("Be concise."),
            true,
            false,
        )
        .unwrap_or_else(|err| panic!("{}: thinking-on init failed: {err}", case.name));
        let streamed_on = stream_session_chunks(&mut session_on, case.answer_chunks_on);
        let parsed_on = ParsedMessage::parse(&streamed_on);
        assert_eq!(
            parsed_on.thinking.as_deref(),
            case.expected_thinking,
            "{}: thinking mismatch in {streamed_on:?}",
            case.name
        );
        assert!(
            !parsed_on.thinking_open,
            "{}: unclosed think tag",
            case.name
        );
        assert_eq!(
            parsed_on.answer.trim(),
            "Hello!",
            "{}: unexpected thinking-on answer in {streamed_on:?}",
            case.name
        );

        // 2. Thinking off: no reasoning block is emitted and answer text is intact.
        let mut session_off = ChatSession::new(
            Some(&tmpl),
            case.bos,
            case.eos,
            &user_turn,
            Some("Be concise."),
            false,
            false,
        )
        .unwrap_or_else(|err| panic!("{}: thinking-off init failed: {err}", case.name));
        if case.name == "Qwen4" {
            assert!(
                session_off
                    .prompt()
                    .contains("Reasoning effort is set to off."),
                "Qwen4 thinking-off prompt should keep Jinja mode and set effort=off, got:\n{}",
                session_off.prompt()
            );
        }
        let streamed_off = stream_session_chunks(&mut session_off, case.answer_chunks_off);
        let parsed_off = ParsedMessage::parse(&streamed_off);
        assert_eq!(
            parsed_off.thinking, None,
            "{}: thinking should be hidden when disabled, got {streamed_off:?}",
            case.name
        );
        assert_eq!(
            parsed_off.answer.trim(),
            "Hello!",
            "{}: unexpected thinking-off answer in {streamed_off:?}",
            case.name
        );

        // 3. Native Python tool call Pass 1: template receives `run_python` and parser extracts it.
        let mut tool_session = ChatSession::new(
            Some(&tmpl),
            case.bos,
            case.eos,
            &user_turn,
            None,
            true,
            true,
        )
        .unwrap_or_else(|err| panic!("{}: tool Pass-1 init failed: {err}", case.name));
        assert!(
            tool_session.prompt().contains("run_python"),
            "{}: Pass-1 prompt missing run_python tool definition",
            case.name
        );
        let tool_stream = stream_session_chunks(&mut tool_session, case.tool_call_chunks);
        let parsed_tool = ParsedMessage::parse(&tool_stream);
        let call = PythonToolCall::find_first(&parsed_tool.answer).unwrap_or_else(|| {
            panic!(
                "{}: expected PythonToolCall from native tool output, got {tool_stream:?}",
                case.name
            )
        });
        assert_eq!(
            call.code, "232334**12",
            "{}: extracted code mismatch",
            case.name
        );

        // 4. Native Python tool call Pass 2: `<tool_call>` + `<tool_response>` render natively.
        let pass2_history = vec![
            user_turn[0].clone(),
            ChatMessage {
                role: Role::Assistant,
                content: parsed_tool.answer[call.start..call.end].to_string(),
            },
            ChatMessage {
                role: Role::User,
                content: "<tool_response>\nresult: 42\n</tool_response>".to_string(),
            },
        ];
        let pass2_session = ChatSession::new(
            Some(&tmpl),
            case.bos,
            case.eos,
            &pass2_history,
            None,
            true,
            true,
        )
        .unwrap_or_else(|err| panic!("{}: tool Pass-2 init failed: {err}", case.name));
        let prompt2 = pass2_session.prompt();
        for marker in case.expected_pass2_tool_markers {
            assert!(
                prompt2.contains(marker),
                "{}: Pass-2 prompt missing expected marker {marker:?}\nprompt:\n{prompt2}",
                case.name
            );
        }
    }
}

#[tokio::test]
async fn llama_cpp_engine_unload_clears_failed_and_respects_activity_guard() {
    let engine = LlamaCppEngine::new();
    assert!(!engine.was_idle_unloaded());
    // Unloading when already unloaded is idempotent.
    assert_eq!(engine.unload_weights().await, Ok(()));
    assert_eq!(engine.status().status, EngineStatus::Unloaded);

    // Configuring idle timeout outside a Tokio runtime must never panic.
    std::thread::spawn(|| {
        let sync_engine = LlamaCppEngine::new();
        sync_engine.set_idle_unload(Some(Duration::from_millis(50)));
        sync_engine.set_idle_unload(None);
    })
    .join()
    .unwrap();

    // Load a corrupt file so the engine enters Failed state.
    let dir = tempfile::tempdir().unwrap();
    let fake_gguf = dir.path().join("broken.gguf");
    std::fs::write(&fake_gguf, b"not-a-real-gguf-file").unwrap();
    assert!(
        engine
            .load_weights(gguf_target("Broken (GGUF)", fake_gguf))
            .await
            .is_err()
    );
    assert_eq!(engine.status().status, EngineStatus::Failed);

    // Holding an ActivityGuard blocks unloading without altering state.
    let guard = engine.acquire_activity_guard();
    assert_eq!(engine.unload_weights().await, Err(UnloadError::Busy));
    assert_eq!(engine.status().status, EngineStatus::Failed);
    drop(guard);

    // Dropping the guard permits unload and clears Failed back to Unloaded.
    assert_eq!(engine.unload_weights().await, Ok(()));
    assert_eq!(engine.status().status, EngineStatus::Unloaded);
    assert!(!engine.was_idle_unloaded());
}

#[tokio::test]
async fn weights_lifecycle_manual_unload_busy_loading_and_idle_reaper() {
    struct TrackedWeights {
        name: String,
        max_ctx: u32,
        drops: Arc<AtomicUsize>,
    }
    impl Drop for TrackedWeights {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    let lifecycle = Arc::new(WeightsLifecycle::<TrackedWeights>::new());
    let drops = Arc::new(AtomicUsize::new(0));
    let load_one = |lc: Arc<WeightsLifecycle<TrackedWeights>>, label: &'static str| {
        let drops = Arc::clone(&drops);
        async move {
            lc.load(
                label.to_string(),
                || Ok(()),
                move || {
                    Ok(TrackedWeights {
                        name: label.to_string(),
                        max_ctx: 32_768,
                        drops,
                    })
                },
            )
            .await
            .unwrap()
        }
    };

    // 1. Load, reject unload while ActivityGuard or ready lease is held, then unload and drop T.
    load_one(Arc::clone(&lifecycle), "Model A").await;
    let ready_status = lifecycle.status(|w| (&w.name, Some(w.max_ctx)));
    assert_eq!(ready_status.status, EngineStatus::Ready);
    assert_eq!(ready_status.max_context_length, Some(32_768));
    assert_eq!(drops.load(Ordering::SeqCst), 0);

    let guard = lifecycle.acquire_activity_guard();
    assert_eq!(lifecycle.unload().await, Err(UnloadError::Busy));
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    drop(guard);

    let (ready_handle, ready_guard) = lifecycle.acquire_ready().unwrap();
    assert_eq!(lifecycle.unload().await, Err(UnloadError::Busy));
    drop(ready_handle);
    drop(ready_guard);

    assert_eq!(lifecycle.unload().await, Ok(()));
    let unloaded_status = lifecycle.status(|w| (&w.name, Some(w.max_ctx)));
    assert_eq!(unloaded_status.status, EngineStatus::Unloaded);
    assert_eq!(unloaded_status.max_context_length, None);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert!(!lifecycle.was_idle_unloaded());

    // 2. Concurrent unload while a load is running fails immediately with UnloadError::Loading.
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let lc_for_load = Arc::clone(&lifecycle);
    let drops_for_load = Arc::clone(&drops);
    let load_task = tokio::spawn(async move {
        lc_for_load
            .load(
                "Slow Model".to_string(),
                || Ok(()),
                move || {
                    let _ = started_tx.send(());
                    let _ = release_rx.recv();
                    Ok(TrackedWeights {
                        name: "Slow Model".to_string(),
                        max_ctx: 16_384,
                        drops: drops_for_load,
                    })
                },
            )
            .await
            .unwrap()
    });
    started_rx.await.unwrap();
    assert_eq!(
        lifecycle
            .status(|w| (&w.name, Some(w.max_ctx)))
            .max_context_length,
        None
    );
    assert_eq!(lifecycle.unload().await, Err(UnloadError::Loading));
    release_tx.send(()).unwrap();
    load_task.await.unwrap();
    let loaded_slow = lifecycle.status(|w| (&w.name, Some(w.max_ctx)));
    assert_eq!(loaded_slow.status, EngineStatus::Ready);
    assert_eq!(loaded_slow.max_context_length, Some(16_384));

    // 3. Idle timer respects ActivityGuard, fires after drop, drops T, and flags was_idle_unloaded.
    lifecycle.set_idle_unload(Some(Duration::from_millis(60)));
    let active = lifecycle.acquire_activity_guard();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        lifecycle.status(|w| (&w.name, Some(w.max_ctx))).status,
        EngineStatus::Ready
    );
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    drop(active);

    tokio::time::timeout(Duration::from_millis(500), async {
        while lifecycle.status(|w| (&w.name, Some(w.max_ctx))).status != EngineStatus::Unloaded
            || drops.load(Ordering::SeqCst) < 2
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("idle timer should unload and drop weights after activity guard drops");
    assert!(lifecycle.was_idle_unloaded());
    assert_eq!(drops.load(Ordering::SeqCst), 2);

    // Manual unload after idle unload clears the idle-unloaded flag.
    assert_eq!(lifecycle.unload().await, Ok(()));
    assert!(!lifecycle.was_idle_unloaded());

    // 4. Changing idle timeout resets the countdown from now instead of unloading immediately.
    load_one(Arc::clone(&lifecycle), "Model B").await;
    lifecycle.set_idle_unload(Some(Duration::from_millis(70)));
    tokio::time::sleep(Duration::from_millis(35)).await;
    lifecycle.set_idle_unload(Some(Duration::from_millis(140)));
    tokio::time::sleep(Duration::from_millis(65)).await;
    assert_eq!(
        lifecycle.status(|w| (&w.name, Some(w.max_ctx))).status,
        EngineStatus::Ready
    );

    tokio::time::timeout(Duration::from_millis(500), async {
        while lifecycle.status(|w| (&w.name, Some(w.max_ctx))).status != EngineStatus::Unloaded
            || drops.load(Ordering::SeqCst) < 3
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("reset idle timer should unload and drop weights after the new timeout");
    assert!(lifecycle.was_idle_unloaded());
    assert_eq!(drops.load(Ordering::SeqCst), 3);

    // 5. Setting idle timeout to None cancels any pending timer.
    load_one(Arc::clone(&lifecycle), "Model C").await;
    lifecycle.set_idle_unload(Some(Duration::from_millis(60)));
    lifecycle.set_idle_unload(None);
    tokio::time::sleep(Duration::from_millis(110)).await;
    assert_eq!(
        lifecycle.status(|w| (&w.name, Some(w.max_ctx))).status,
        EngineStatus::Ready
    );
    assert!(!lifecycle.was_idle_unloaded());
}

#[test]
fn context_window_budgets_trims_preserves_python_tools_and_sizes_allocations() {
    // 1. Resolution clamps to weights' n_ctx_train and reserves output headroom safely.
    let clamped = ContextWindow::resolve(65_536, 16_384, Some(4_096));
    assert_eq!(clamped.context_limit, 16_384);
    assert_eq!(clamped.weights_context_limit, 16_384);
    assert_eq!(clamped.reserved_output, 4_096);
    assert_eq!(clamped.prompt_budget, 12_288);

    let max_out = ContextWindow::resolve(8_192, 32_768, None);
    assert_eq!(max_out.context_limit, 8_192);
    assert_eq!(max_out.weights_context_limit, 32_768);
    assert_eq!(max_out.reserved_output, 2_048);
    assert_eq!(max_out.prompt_budget, 6_144);

    let tiny_max = ContextWindow::resolve(512, 512, None);
    assert_eq!(tiny_max.context_limit, 512);
    assert_eq!(tiny_max.reserved_output, 128);
    assert_eq!(tiny_max.prompt_budget, 384);

    // 2. Allocation grows in 256-token steps for finite caps and uses full limit for Max.
    assert_eq!(max_out.allocation_ctx(200, Some(512)), 768);
    assert_eq!(max_out.allocation_ctx(100, Some(128)), 512);
    assert_eq!(max_out.allocation_ctx(7_000, Some(4_096)), 8_192);
    assert_eq!(max_out.allocation_ctx(200, None), 8_192);
    assert_eq!(ContextWindow::batch_size(256), 256);
    assert_eq!(ContextWindow::batch_size(8_192), 512);

    // 3. Sliding-window selection drops the fewest leading complete user turns via binary search.
    let window = ContextWindow::resolve(1_024, 32_768, Some(512));
    assert_eq!(window.prompt_budget, 512);
    let msg = |role: Role, tokens: usize| ChatMessage {
        role,
        content: "x".repeat(tokens),
    };
    let count_slice = |slice: &[ChatMessage]| -> anyhow::Result<(usize, u32)> {
        let total: u32 = slice.iter().map(|m| m.content.len() as u32).sum();
        Ok((slice.len(), total))
    };

    let short = vec![
        msg(Role::User, 100),
        msg(Role::Assistant, 100),
        msg(Role::User, 100),
    ];
    let fast = window.select_window(&short, count_slice).unwrap();
    assert_eq!(fast.omitted_messages, 0);
    assert_eq!(fast.prompt_tokens, 300);

    let multi = vec![
        msg(Role::User, 200),
        msg(Role::Assistant, 200),
        msg(Role::User, 150),
        msg(Role::Assistant, 150),
        msg(Role::User, 150),
    ];
    let trimmed = window.select_window(&multi, count_slice).unwrap();
    assert_eq!(trimmed.omitted_messages, 2);
    assert_eq!(trimmed.rendered, 3);
    assert_eq!(trimmed.prompt_tokens, 450);

    // 4. Active Python <tool_call> + <tool_response> chain stays atomic with its triggering user turn.
    let with_tool = vec![
        msg(Role::User, 250),
        msg(Role::Assistant, 250),
        msg(Role::User, 120),
        ChatMessage {
            role: Role::Assistant,
            content: format!(
                "{TOOL_CALL_OPEN_TAG}{{\"name\":\"run_python\",\"arguments\":{{\"code\":\"print(1)\"}}}}{TOOL_CALL_CLOSE_TAG}"
            ),
        },
        ChatMessage {
            role: Role::User,
            content: format!("{TOOL_RESPONSE_OPEN_TAG}\n1\n{TOOL_RESPONSE_CLOSE_TAG}"),
        },
    ];
    let tool_sel = window.select_window(&with_tool, count_slice).unwrap();
    assert_eq!(tool_sel.omitted_messages, 2);
    assert_eq!(tool_sel.rendered, 3);

    // 5. Extreme single-turn overflow succeeds when >= 128 output tokens remain, else reports exact counts.
    let tight_single = vec![
        msg(Role::User, 200),
        msg(Role::Assistant, 200),
        msg(Role::User, 800),
    ];
    let allowed = window.select_window(&tight_single, count_slice).unwrap();
    assert_eq!(allowed.omitted_messages, 2);
    assert_eq!(allowed.prompt_tokens, 800);

    let too_big = vec![msg(Role::User, 950)];
    let err = window
        .select_window(&too_big, count_slice)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("950"),
        "expected prompt token count in `{err}`"
    );
    assert!(err.contains("1024"), "expected context limit in `{err}`");
    assert!(err.contains("32768"), "expected weights limit in `{err}`");
    assert!(
        err.contains("Settings"),
        "expected Settings hint in `{err}`"
    );

    let at_ceiling = ContextWindow::resolve(1_024, 1_024, Some(512));
    let ceiling_err = at_ceiling
        .select_window(&too_big, count_slice)
        .unwrap_err()
        .to_string();
    assert!(ceiling_err.contains("950"));
    assert!(!ceiling_err.contains("Increase Context length in Settings"));

    // 6. Stateless assistant-only messages fall back to trimming leading messages cleanly.
    let stateless = vec![
        msg(Role::Assistant, 300),
        msg(Role::Assistant, 300),
        msg(Role::Assistant, 200),
    ];
    let stateless_sel = window.select_window(&stateless, count_slice).unwrap();
    assert_eq!(stateless_sel.omitted_messages, 1);
    assert_eq!(stateless_sel.prompt_tokens, 500);

    assert_eq!(
        window.usage(450, 128, 2, true),
        ContextUsage {
            prompt_tokens: 450,
            output_tokens: 128,
            context_limit: 1_024,
            weights_context_limit: 32_768,
            omitted_messages: 2,
            hit_output_limit: true,
        }
    );
}

/// Verifies live GGUF load -> unload -> reload cycle releases weights cleanly and resumes chat.
#[tokio::test]
#[ignore = "requires LOCALCHAT_TEST_QWEN35_GGUF pointing to a local GGUF file"]
async fn live_gguf_load_unload_and_reload() {
    let engine = LlamaCppEngine::new();
    let path = std::env::var_os("LOCALCHAT_TEST_QWEN35_GGUF").unwrap();
    engine
        .load_weights(gguf_target("Qwen3.5", &path))
        .await
        .unwrap();
    assert_eq!(engine.status().status, EngineStatus::Ready);

    let first = collect_stream(
        &engine,
        vec![ChatMessage {
            role: Role::User,
            content: "Reply with hello.".to_string(),
        }],
        GenerationParams {
            temperature: 0.0,
            enable_thinking: false,
            enable_python: false,
            ..GenerationParams::default()
        },
    )
    .await;
    assert!(!first.trim().is_empty());

    engine.unload_weights().await.unwrap();
    assert_eq!(engine.status().status, EngineStatus::Unloaded);
    assert!(
        engine
            .stream_chat(
                vec![ChatMessage {
                    role: Role::User,
                    content: "Hello".to_string(),
                }],
                GenerationParams::default(),
            )
            .is_err()
    );

    engine
        .load_weights(gguf_target("Qwen3.5", &path))
        .await
        .unwrap();
    assert_eq!(engine.status().status, EngineStatus::Ready);
    let second = collect_stream(
        &engine,
        vec![ChatMessage {
            role: Role::User,
            content: "Reply with hello.".to_string(),
        }],
        GenerationParams {
            temperature: 0.0,
            enable_thinking: false,
            enable_python: false,
            ..GenerationParams::default()
        },
    )
    .await;
    assert!(!second.trim().is_empty());
}

/// Verifies live GGUF max_context_length reporting, ContextUsage streaming, output-token capping,
/// quantized KV cache support, and graceful sliding-window trimming on a small configured window.
#[tokio::test]
#[ignore = "requires LOCALCHAT_TEST_QWEN35_GGUF pointing to a local GGUF file"]
async fn live_gguf_context_settings_kv_quant_and_sliding_window() {
    let engine = LlamaCppEngine::new();
    let path = std::env::var_os("LOCALCHAT_TEST_QWEN35_GGUF").unwrap();
    engine
        .load_weights(gguf_target("Qwen3.5", &path))
        .await
        .unwrap();
    let status = engine.status();
    assert_eq!(status.status, EngineStatus::Ready);
    assert!(status.max_context_length.unwrap_or(0) >= 512);

    // 1. Output-token cap with Q8_0 KV cache emits initial + final ContextUsage events.
    let mut events = engine
        .stream_chat(
            vec![ChatMessage {
                role: Role::User,
                content: "Count slowly from 1 to 200 separated by commas.".to_string(),
            }],
            GenerationParams {
                temperature: 0.0,
                enable_thinking: false,
                enable_python: false,
                context_length: 2_048,
                max_output_tokens: Some(128),
                kv_cache_quant: KvCacheQuant::Q8_0,
                ..GenerationParams::default()
            },
        )
        .unwrap();
    let mut contexts = Vec::new();
    while let Some(ev) = events.next().await {
        match ev {
            StreamEvent::Context(usage) => contexts.push(usage),
            StreamEvent::Done => break,
            StreamEvent::Error(err) => panic!("unexpected live generation error: {err}"),
            _ => {}
        }
    }
    assert!(contexts.len() >= 2);
    assert_eq!(contexts[0].output_tokens, 0);
    let final_usage = *contexts.last().unwrap();
    assert!(final_usage.output_tokens <= 128);
    assert_eq!(final_usage.context_limit, 2_048);

    // 2. Long multi-turn history under a tight 512-token window trims cleanly with Q4_0 KV cache.
    let filler = "alpha beta gamma delta ".repeat(25);
    let long_history = vec![
        ChatMessage {
            role: Role::User,
            content: filler.clone(),
        },
        ChatMessage {
            role: Role::Assistant,
            content: filler.clone(),
        },
        ChatMessage {
            role: Role::User,
            content: filler.clone(),
        },
        ChatMessage {
            role: Role::Assistant,
            content: filler,
        },
        ChatMessage {
            role: Role::User,
            content: "Reply with OK.".to_string(),
        },
    ];
    let mut trimmed_events = engine
        .stream_chat(
            long_history,
            GenerationParams {
                temperature: 0.0,
                enable_thinking: false,
                enable_python: false,
                context_length: 512,
                max_output_tokens: Some(128),
                kv_cache_quant: KvCacheQuant::Q4_0,
                ..GenerationParams::default()
            },
        )
        .unwrap();
    let mut trimmed_usage = None;
    while let Some(ev) = trimmed_events.next().await {
        match ev {
            StreamEvent::Context(usage) => trimmed_usage = Some(usage),
            StreamEvent::Done => break,
            StreamEvent::Error(err) => panic!("expected graceful trim, got error: {err}"),
            _ => {}
        }
    }
    let usage = trimmed_usage.expect("expected ContextUsage event");
    assert!(usage.omitted_messages >= 2);
    assert!(usage.prompt_tokens + usage.output_tokens <= 512);
}

#[test]
fn prefix_cache_tracker_plans_reuse_sizing_checkpoints_scratch_and_caps() {
    // 1. Cold start geometric sizing, power-of-two growth, Settings shrink, and KV quant stability.
    let mut tracker = PrefixCacheTracker::<u32>::new();
    let w8k = ContextWindow::resolve(8_192, 32_768, Some(512));
    assert_eq!(
        tracker.reallocation_target(w8k, 100, Some(128), KvCacheQuant::F16),
        Some(512)
    );
    assert_eq!(
        tracker.reallocation_target(w8k, 400, Some(512), KvCacheQuant::F16),
        Some(1_024)
    );
    assert_eq!(
        tracker.reallocation_target(w8k, 700, Some(512), KvCacheQuant::F16),
        Some(2_048)
    );
    assert_eq!(
        tracker.reallocation_target(w8k, 200, None, KvCacheQuant::F16),
        Some(8_192)
    );

    // Non-256-multiple context_limit padded by llama.cpp (e.g. 1000 -> 1024) must reuse cleanly.
    let w1000 = ContextWindow::resolve(1_000, 32_768, Some(128));
    let target_1000 = tracker
        .reallocation_target(w1000, 800, Some(128), KvCacheQuant::Q8_0)
        .unwrap();
    assert_eq!(target_1000, 1_000);
    tracker.set_context(ContextPoolConfig {
        requested_n_ctx: target_1000,
        actual_n_ctx: 1_024,
        requested_kv_quant: KvCacheQuant::Q8_0,
        supports_scratch_seq: true,
    });
    assert_eq!(
        tracker.reallocation_target(w1000, 800, Some(128), KvCacheQuant::Q8_0),
        None
    );

    // Same requested_kv_quant (even if backend fell back to F16 internally) does not reallocate,
    // while changing kv_cache_quant or shrinking Settings context_length does.
    assert_eq!(
        tracker.reallocation_target(w1000, 800, Some(128), KvCacheQuant::F16),
        Some(1_000)
    );
    let w768 = ContextWindow::resolve(768, 32_768, Some(128));
    assert_eq!(
        tracker.reallocation_target(w768, 400, Some(128), KvCacheQuant::Q8_0),
        Some(768)
    );

    // Growth beyond actual_n_ctx triggers geometric reallocation and clears cached tokens/checkpoints.
    tracker.set_context(ContextPoolConfig {
        requested_n_ctx: 2_048,
        actual_n_ctx: 2_048,
        requested_kv_quant: KvCacheQuant::Q8_0,
        supports_scratch_seq: true,
    });
    assert_eq!(tracker.primary_len(), 0);
    assert_eq!(tracker.expected_primary_pos_max(), -1);
    assert_eq!(
        tracker.reallocation_target(w8k, 1_800, Some(512), KvCacheQuant::Q8_0),
        Some(4_096)
    );

    // 2. Prefix matching, golden N - 1 logits invariant, <think> stripping, Regenerate, and Edit.
    tracker.set_context(ContextPoolConfig {
        requested_n_ctx: 4_096,
        actual_n_ctx: 4_096,
        requested_kv_quant: KvCacheQuant::F16,
        supports_scratch_seq: true,
    });

    // Turn 1: prompt [1..=10], checkpoint at turn boundary 8, then generated [11..=15].
    let turn1_prompt: Vec<i32> = (1..=10).collect();
    let plan1 = tracker.plan_turn(w8k, &turn1_prompt, Some(512), true);
    assert_eq!(plan1.seq_id, 0);
    assert_eq!(plan1.max_reusable, 0);
    assert_eq!(plan1.best_checkpoint_pos, None);
    assert!(!plan1.clear_seq_on_exit);

    tracker.append_decoded_tokens(&turn1_prompt[..8]);
    assert!(tracker.record_checkpoint(8, 1_024, 108));
    assert!(tracker.has_checkpoint_at(8));
    tracker.append_decoded_tokens(&turn1_prompt[8..]);
    // Simulate generated <think> tokens [101, 102] + answer tokens [11, 12].
    tracker.append_decoded_tokens(&[101, 102, 11, 12]);
    assert_eq!(tracker.primary_len(), 14);
    assert_eq!(tracker.expected_primary_pos_max(), 13);

    // Exact-prompt Regenerate keeps at most N - 1 tokens so the last token always produces logits.
    let regen_exact = tracker.plan_turn(w8k, &turn1_prompt, Some(512), true);
    assert_eq!(regen_exact.max_reusable, 9);
    assert_eq!(regen_exact.best_checkpoint_pos, Some(8));

    // Exact 1-token prompt always has max_reusable == 0.
    let single_tok = tracker.plan_turn(w8k, &[1], Some(512), true);
    assert_eq!(single_tok.max_reusable, 0);

    // Turn 2 after <think> stripping: [1..=10, 11, 12, 20, 21] diverges at index 10 (after [1..=10]).
    let turn2_prompt = vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 20, 21];
    let plan2 = tracker.plan_turn(w8k, &turn2_prompt, Some(512), true);
    assert_eq!(plan2.max_reusable, 10);
    assert_eq!(plan2.best_checkpoint_pos, Some(8));

    // Simulate hybrid checkpoint restore back to 8, prefill 8..12, save checkpoint at 12, prefill 12..14.
    tracker.apply_rewind(8);
    assert_eq!(tracker.primary_len(), 8);
    assert_eq!(tracker.checkpoint_at(8), Some(&108));
    tracker.append_decoded_tokens(&turn2_prompt[8..12]);
    assert!(tracker.record_checkpoint(12, 1_024, 112));
    tracker.append_decoded_tokens(&turn2_prompt[12..]);
    tracker.append_decoded_tokens(&[30, 31]);
    assert_eq!(tracker.primary_len(), 16);

    // Edit/Fork back to Turn 1 diverges at index 9: restores checkpoint 8 and prunes checkpoint 12.
    let edited_turn1 = vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 99, 100];
    let plan_edit = tracker.plan_turn(w8k, &edited_turn1, Some(512), true);
    assert_eq!(plan_edit.max_reusable, 9);
    assert_eq!(plan_edit.best_checkpoint_pos, Some(8));
    tracker.apply_rewind(8);
    assert!(tracker.has_checkpoint_at(8));
    assert!(!tracker.has_checkpoint_at(12));

    // Sliding-window trim changes token 0: max_reusable == 0, no checkpoint matches.
    let trimmed_prompt = vec![50, 51, 52, 53];
    let plan_trim = tracker.plan_turn(w8k, &trimmed_prompt, Some(512), true);
    assert_eq!(plan_trim.max_reusable, 0);
    assert_eq!(plan_trim.best_checkpoint_pos, None);

    // 3. Scratch-lane (`cache_prompt == false`): coexistence vs pool-full eviction vs single-seq fallback.
    let router_prompt = vec![70, 71, 72];
    let scratch_fit = tracker.plan_turn(w8k, &router_prompt, Some(128), false);
    assert_eq!(scratch_fit.seq_id, 1);
    assert!(!scratch_fit.clear_primary_before_run);
    assert!(scratch_fit.clear_seq_on_exit);
    assert_eq!(tracker.primary_len(), 8);

    // Pool-full scratch pass requests clearing seq_id = 0 before running on seq_id = 1.
    tracker.set_context(ContextPoolConfig {
        requested_n_ctx: 512,
        actual_n_ctx: 512,
        requested_kv_quant: KvCacheQuant::F16,
        supports_scratch_seq: true,
    });
    let big_primary: Vec<i32> = (0..400).collect();
    tracker.append_decoded_tokens(&big_primary);
    let scratch_evict = tracker.plan_turn(w8k, &[1, 2, 3, 4, 5], Some(128), false);
    assert_eq!(scratch_evict.seq_id, 1);
    assert!(scratch_evict.clear_primary_before_run);
    assert!(scratch_evict.clear_seq_on_exit);

    // Single-sequence fallback (`supports_scratch_seq == false`) uses seq_id = 0 and clears before/after.
    tracker.set_context(ContextPoolConfig {
        requested_n_ctx: 4_096,
        actual_n_ctx: 4_096,
        requested_kv_quant: KvCacheQuant::F16,
        supports_scratch_seq: false,
    });
    tracker.append_decoded_tokens(&[1, 2, 3, 4]);
    let single_seq_scratch = tracker.plan_turn(w8k, &[9, 10], Some(128), false);
    assert_eq!(single_seq_scratch.seq_id, 0);
    assert!(single_seq_scratch.clear_primary_before_run);
    assert!(single_seq_scratch.clear_seq_on_exit);

    // 4. Cancel preserves cached tokens while decode error clears seq_id = 0 without dropping context.
    tracker.clear_primary();
    assert_eq!(tracker.primary_len(), 0);
    assert!(tracker.context().is_some());
    tracker.append_decoded_tokens(&[10, 20, 30, 40]);
    assert_eq!(tracker.primary_len(), 4);
    let after_cancel = tracker.plan_turn(w8k, &[10, 20, 30, 40, 50], Some(128), true);
    assert_eq!(after_cancel.max_reusable, 4);

    // 5. PartialCheckpointStore caps: 0-byte / >128 MiB rejected, duplicate replacement, 8-entry & 128 MiB FIFO.
    let mut store = PartialCheckpointStore::<u32>::new();
    assert!(!store.insert(10, 0, 1));
    assert!(!store.insert(10, PartialCheckpointStore::<u32>::MAX_BYTES + 1, 2));

    // Insert 9 small checkpoints -> oldest (pos 1) evicted, positions 2..=9 retained.
    for idx in 1..=9usize {
        assert!(store.insert(idx * 10, 1_024, idx as u32));
    }
    assert_eq!(store.get(10), None);
    for idx in 2..=9usize {
        assert_eq!(store.get(idx * 10), Some(&(idx as u32)));
    }
    assert_eq!(store.best_at_or_before(85).map(|cp| cp.pos), Some(80));

    // Byte cap (128 MiB): 3 x 50 MiB evicts oldest, leaving the newest two (100 MiB <= 128 MiB).
    store.clear();
    let fifty_mib = 50 * 1024 * 1024;
    assert!(store.insert(10, fifty_mib, 1));
    assert!(store.insert(20, fifty_mib, 2));
    // Replacing duplicate pos 20 with 40 MiB must not evict pos 10 (50 + 40 = 90 MiB <= 128 MiB).
    let forty_mib = 40 * 1024 * 1024;
    assert!(store.insert(20, forty_mib, 22));
    assert_eq!(store.get(10), Some(&1));
    assert_eq!(store.get(20), Some(&22));
    // Adding 50 MiB more (90 + 50 = 140 > 128 MiB) evicts oldest (pos 10), leaving pos 20 + pos 30.
    assert!(store.insert(30, fifty_mib, 3));
    assert_eq!(store.get(10), None);
    assert_eq!(store.get(20), Some(&22));
    assert_eq!(store.get(30), Some(&3));
    // Prune after pos 20 drops pos 30 and keeps pos 20.
    store.prune_after(20);
    assert_eq!(store.get(20), Some(&22));
    assert_eq!(store.get(30), None);
}

/// Verifies greedy (`temperature = 0.0`) output parity between warm KV-cache prefix reuse and
/// cold generation across multi-turn `<think>`-stripped chat, Regenerate, Python tool Pass 1 -> 2,
/// interleaved `cache_prompt = false` router calls, mid-stream cancellation, settings switches,
/// and unload/reload.
#[tokio::test]
#[ignore = "requires LOCALCHAT_TEST_QWEN35_GGUF pointing to a local GGUF file"]
async fn live_gguf_prefix_cache_parity_across_turns_tools_router_and_cancel() {
    let path = std::env::var_os("LOCALCHAT_TEST_QWEN35_GGUF").unwrap();
    let warm = LlamaCppEngine::new();
    let cold = LlamaCppEngine::new();
    warm.load_weights(gguf_target("Qwen3.5 Warm", &path))
        .await
        .unwrap();
    cold.load_weights(gguf_target("Qwen3.5 Cold", &path))
        .await
        .unwrap();

    let base_params = GenerationParams {
        temperature: 0.0,
        enable_thinking: true,
        enable_python: false,
        context_length: 2_048,
        max_output_tokens: Some(128),
        kv_cache_quant: KvCacheQuant::F16,
        cache_prompt: true,
        ..GenerationParams::default()
    };
    let cold_params = GenerationParams {
        cache_prompt: false,
        ..base_params.clone()
    };

    // 1. Multi-turn chat with thinking enabled (<think> stripped on Turn 2) + interleaved router call.
    let turn1 = vec![ChatMessage {
        role: Role::User,
        content: "Remember the codeword MANGO-42. Reply with only OK.".to_string(),
    }];
    let warm_t1 = collect_stream(&warm, turn1.clone(), base_params.clone()).await;
    let cold_t1 = collect_stream(&cold, turn1.clone(), cold_params.clone()).await;
    assert_eq!(warm_t1, cold_t1, "Turn 1 greedy output must match cold");

    // Exact-prompt Regenerate on warm engine must match Turn 1 (last-token logits invariant).
    let warm_regen = collect_stream(&warm, turn1.clone(), base_params.clone()).await;
    assert_eq!(warm_regen, cold_t1, "Regenerate must match Turn 1");

    // Interleaved uncached router call (`cache_prompt = false`) must not corrupt seq_id = 0.
    let router_reply = collect_stream(
        &warm,
        vec![ChatMessage {
            role: Role::User,
            content: "Reply with NO_TOOL.".to_string(),
        }],
        GenerationParams {
            temperature: 0.0,
            enable_thinking: false,
            enable_python: false,
            context_length: 2_048,
            max_output_tokens: Some(32),
            cache_prompt: false,
            ..GenerationParams::default()
        },
    )
    .await;
    assert!(!router_reply.trim().is_empty());

    let turn2 = vec![
        turn1[0].clone(),
        ChatMessage {
            role: Role::Assistant,
            content: warm_t1.clone(),
        },
        ChatMessage {
            role: Role::User,
            content: "What was the codeword? Reply with only the codeword.".to_string(),
        },
    ];
    let warm_t2 = collect_stream(&warm, turn2.clone(), base_params.clone()).await;
    let cold_t2 = collect_stream(&cold, turn2.clone(), cold_params.clone()).await;
    assert_eq!(
        warm_t2, cold_t2,
        "Turn 2 after <think> stripping + scratch router must match cold"
    );

    // 2. Mid-stream cancellation leaves KV cache valid for the following turn.
    let mut cancelled_stream = warm
        .stream_chat(
            vec![ChatMessage {
                role: Role::User,
                content: "Count from 1 to 100 slowly.".to_string(),
            }],
            GenerationParams {
                enable_thinking: false,
                ..base_params.clone()
            },
        )
        .unwrap();
    while let Some(ev) = cancelled_stream.next().await {
        if matches!(ev, StreamEvent::Token(_)) {
            break;
        }
    }
    drop(cancelled_stream);

    let after_cancel_warm = collect_stream(&warm, turn2.clone(), base_params.clone()).await;
    assert_eq!(
        after_cancel_warm, cold_t2,
        "Post-cancel generation must match cold"
    );

    // 3. Python tool Pass 1 -> Pass 2 parity.
    let tool_params = GenerationParams {
        temperature: 0.0,
        enable_thinking: false,
        enable_python: true,
        context_length: 2_048,
        max_output_tokens: Some(128),
        cache_prompt: true,
        ..GenerationParams::default()
    };
    let tool_user = ChatMessage {
        role: Role::User,
        content: "Use run_python to compute 17 * 19.".to_string(),
    };
    let pass1_warm = collect_stream(&warm, vec![tool_user.clone()], tool_params.clone()).await;
    let pass2_msgs = vec![
        tool_user,
        ChatMessage {
            role: Role::Assistant,
            content: pass1_warm,
        },
        ChatMessage {
            role: Role::User,
            content: "<tool_response>\nresult: 323\n</tool_response>".to_string(),
        },
    ];
    let pass2_warm = collect_stream(&warm, pass2_msgs.clone(), tool_params.clone()).await;
    let pass2_cold = collect_stream(
        &cold,
        pass2_msgs,
        GenerationParams {
            cache_prompt: false,
            ..tool_params
        },
    )
    .await;
    assert_eq!(pass2_warm, pass2_cold, "Tool Pass 2 must match cold");

    // 4. Multi-chunk (>512 tokens) Turn 1 -> Turn 2 -> Edit Turn 2 parity & warm TTFT check.
    let long_doc = "Project notes: database uses SQLite WAL mode with soft deletes. ".repeat(120);
    let long_turn1 = vec![ChatMessage {
        role: Role::User,
        content: format!("{long_doc}\nRemember the release tag ORION-99. Reply with OK."),
    }];
    let long_params = GenerationParams {
        temperature: 0.0,
        enable_thinking: true,
        enable_python: false,
        context_length: 4_096,
        max_output_tokens: Some(128),
        kv_cache_quant: KvCacheQuant::F16,
        cache_prompt: true,
        ..GenerationParams::default()
    };
    let long_t1_warm = collect_stream(&warm, long_turn1.clone(), long_params.clone()).await;
    let long_turn2 = vec![
        long_turn1[0].clone(),
        ChatMessage {
            role: Role::Assistant,
            content: long_t1_warm.clone(),
        },
        ChatMessage {
            role: Role::User,
            content: "What was the release tag? Reply with only the tag.".to_string(),
        },
    ];
    let warm_start = std::time::Instant::now();
    let long_t2_warm = collect_stream(&warm, long_turn2.clone(), long_params.clone()).await;
    let warm_elapsed = warm_start.elapsed();

    let cold_start = std::time::Instant::now();
    let long_t2_cold = collect_stream(
        &cold,
        long_turn2,
        GenerationParams {
            cache_prompt: false,
            ..long_params.clone()
        },
    )
    .await;
    let cold_elapsed = cold_start.elapsed();
    eprintln!("multi-chunk Turn 2 elapsed: warm={warm_elapsed:?}, cold={cold_elapsed:?}");
    assert_eq!(
        long_t2_warm, long_t2_cold,
        "Multi-chunk Turn 2 warm checkpoint restore must match cold"
    );

    // Edit Turn 2 back to Turn 1's checkpoint (tests multi-checkpoint lookup + pruning).
    let edited_turn2 = vec![
        long_turn1[0].clone(),
        ChatMessage {
            role: Role::Assistant,
            content: long_t1_warm,
        },
        ChatMessage {
            role: Role::User,
            content: "What database mode is mentioned in the project notes? Reply briefly."
                .to_string(),
        },
    ];
    let edited_warm = collect_stream(&warm, edited_turn2.clone(), long_params.clone()).await;
    let edited_cold = collect_stream(
        &cold,
        edited_turn2,
        GenerationParams {
            cache_prompt: false,
            ..long_params
        },
    )
    .await;
    assert_eq!(
        edited_warm, edited_cold,
        "Edited Turn 2 multi-checkpoint restore must match cold"
    );

    // 5. Context size & kv_cache_quant switches + unload/reload succeed cleanly.
    let q8_reply = collect_stream(
        &warm,
        turn1.clone(),
        GenerationParams {
            kv_cache_quant: KvCacheQuant::Q8_0,
            context_length: 4_096,
            enable_thinking: false,
            ..base_params.clone()
        },
    )
    .await;
    assert!(!q8_reply.trim().is_empty());

    let shrunk_reply = collect_stream(
        &warm,
        turn1.clone(),
        GenerationParams {
            kv_cache_quant: KvCacheQuant::F16,
            context_length: 1_024,
            enable_thinking: false,
            ..base_params
        },
    )
    .await;
    assert!(!shrunk_reply.trim().is_empty());

    warm.unload_weights().await.unwrap();
    assert_eq!(warm.status().status, EngineStatus::Unloaded);
    warm.load_weights(gguf_target("Qwen3.5 Warm Reloaded", &path))
        .await
        .unwrap();
    let reloaded_reply = collect_stream(&warm, turn1, cold_params).await;
    assert_eq!(reloaded_reply, cold_t1);
}
