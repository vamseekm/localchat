use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use futures::StreamExt;
use inference::{
    ChatSession, ContextWindow, InferenceEngine, LlamaCppEngine, UnloadError, WeightsLifecycle,
    WeightsTarget,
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
