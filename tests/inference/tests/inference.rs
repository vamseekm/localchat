use std::path::PathBuf;

use futures::StreamExt;
use inference::{FormattedPrompt, InferenceEngine, LlamaCppEngine, WeightsTarget};
use protocol::{
    ChatMessage, EngineStatus, GenerationParams, ParsedMessage, Role, StreamEvent, WeightsFormat,
};

fn gguf_target(name: &str, path: impl Into<PathBuf>) -> WeightsTarget {
    WeightsTarget {
        name: name.to_string(),
        format: WeightsFormat::Gguf,
        path: path.into(),
    }
}

/// Checks the thinking boundary in a complete reply from local Qwen4 weights.
#[tokio::test]
#[ignore = "requires LCHAT_TEST_QWEN4_GGUF pointing to the first Qwen4 GGUF shard"]
async fn qwen4_stream_separates_thinking_from_answer() {
    let engine = LlamaCppEngine::new();
    let path = std::env::var_os("LCHAT_TEST_QWEN4_GGUF").unwrap();
    engine
        .load_weights(gguf_target("Qwen4", path))
        .await
        .unwrap();
    let mut events = engine
        .stream_chat(
            vec![ChatMessage {
                role: Role::User,
                content: "Say hello.".to_string(),
            }],
            GenerationParams {
                temperature: 0.0,
                ..GenerationParams::default()
            },
        )
        .unwrap();

    let mut reply = String::new();
    loop {
        match events.next().await.expect("stream ended before Done") {
            StreamEvent::Token(text) => reply.push_str(&text),
            StreamEvent::ResearchStatus(_) | StreamEvent::Sources(_) => {}
            StreamEvent::Done => break,
            StreamEvent::Error(error) => panic!("{error}"),
        }
    }
    let parsed = ParsedMessage::parse(&reply);
    assert!(parsed.thinking.is_some());
    assert!(
        !parsed.thinking_open,
        "completed reply lost its closing tag"
    );
    assert!(!parsed.answer.trim().is_empty());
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
fn formatted_prompt_handles_qwen4_qwen35_and_standard_templates() {
    const QWEN4_TEMPLATE: &str = "\
        {%- set enable_thinking = enable_thinking | default(none) -%}\
        {%- set reasoning_effort = reasoning_effort | default(none) -%}\
        {{- '<|im_start|>system\\n' + 'Reasoning effort is set to ' + effort + '.<|im_end|>\\n' -}}\
        <think></think>";
    const QWEN35_TEMPLATE: &str =
        "{%- if enable_thinking -%}<think>\n{%- else -%}<think>\n\n</think>\n\n{%- endif -%}";

    let history = vec![
        ChatMessage {
            role: Role::User,
            content: "First question".to_string(),
        },
        ChatMessage {
            role: Role::Assistant,
            content: "<think>scratchpad</think>\nFirst answer".to_string(),
        },
        ChatMessage {
            role: Role::User,
            content: "Second question".to_string(),
        },
    ];

    // Qwen4 with thinking enabled: effort header, separate user system prompt, stripped history
    // wrapped in <think></think>, <think> opener, and zero extra presence penalty.
    let qwen4_on = FormattedPrompt::render(
        Some(QWEN4_TEMPLATE),
        None,
        &history,
        Some("Be concise."),
        true,
        false,
    );
    assert_eq!(
        qwen4_on.prompt,
        "<|im_start|>system\nReasoning effort is set to high.<|im_end|>\n\
         <|im_start|>system\nBe concise.<|im_end|>\n\
         <|im_start|>user\nFirst question<|im_end|>\n\
         <|im_start|>assistant\n<think></think>First answer<|im_end|>\n\
         <|im_start|>user\nSecond question<|im_end|>\n\
         <|im_start|>assistant\n<think>"
    );
    assert_eq!(qwen4_on.thinking_open_prefix, Some("<think>"));
    assert_eq!(qwen4_on.presence_penalty, 0.0);

    // Qwen4 with thinking disabled: effort set to off, closed <think></think>, and 1.5 presence penalty.
    let qwen4_off =
        FormattedPrompt::render(Some(QWEN4_TEMPLATE), None, &history, None, false, false);
    assert_eq!(
        qwen4_off.prompt,
        "<|im_start|>system\nReasoning effort is set to off.<|im_end|>\n\
         <|im_start|>user\nFirst question<|im_end|>\n\
         <|im_start|>assistant\n<think></think>First answer<|im_end|>\n\
         <|im_start|>user\nSecond question<|im_end|>\n\
         <|im_start|>assistant\n<think></think>"
    );
    assert_eq!(qwen4_off.thinking_open_prefix, None);
    assert_eq!(qwen4_off.presence_penalty, 1.5);

    // Qwen4 with embedded Python enabled injects the run_python tool schema and summarizes prior
    // `<python_run>` blocks cleanly.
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
    let qwen4_python = FormattedPrompt::render(
        Some(QWEN4_TEMPLATE),
        None,
        &history_with_run,
        Some("Be concise."),
        true,
        true,
    );
    assert!(qwen4_python.prompt.contains("Be concise."));
    assert!(qwen4_python.prompt.contains("\"name\": \"run_python\""));
    assert!(qwen4_python.prompt.contains("<function=run_python>"));
    assert!(qwen4_python.prompt.contains("<parameter=code>"));
    assert!(qwen4_python.prompt.contains("result: 42"));
    assert!(!qwen4_python.prompt.contains("<python_run>"));

    // Qwen4 formats `<tool_response>` follow-up turns in its native `<|im_start|>tool` role.
    let qwen4_followup = FormattedPrompt::render(
        Some(QWEN4_TEMPLATE),
        None,
        &[
            ChatMessage {
                role: Role::User,
                content: "Compute 334343^5".to_string(),
            },
            ChatMessage {
                role: Role::Assistant,
                content: "<tool_call>\n<function=run_python>\n<parameter=code>\nprint(334343**5)\n</parameter>\n</function>\n</tool_call>".to_string(),
            },
            ChatMessage {
                role: Role::User,
                content: "<tool_response>\nstdout:\n4179088855741086200450174843\n</tool_response>"
                    .to_string(),
            },
        ],
        None,
        true,
        true,
    );
    assert!(
        qwen4_followup
            .prompt
            .contains("<|im_start|>tool\nstdout:\n4179088855741086200450174843\n<|im_end|>\n")
    );
    assert!(!qwen4_followup.prompt.contains("<tool_response>"));

    // Standard templates advertise JSON tool syntax when embedded Python is enabled.
    let standard_python = FormattedPrompt::render(None, None, &history, None, false, true);
    assert!(
        standard_python
            .prompt
            .contains("{\"name\": \"run_python\", \"arguments\": {\"code\": \"<python code>\"}}")
    );

    // Qwen3.5 thinking on/off behavior stays unchanged.
    let qwen35_on =
        FormattedPrompt::render(Some(QWEN35_TEMPLATE), None, &history, None, true, false);
    assert!(
        qwen35_on
            .prompt
            .ends_with("<|im_start|>assistant\n<think>\n")
    );
    assert_eq!(qwen35_on.thinking_open_prefix, Some("<think>\n"));
    assert_eq!(qwen35_on.presence_penalty, 1.5);

    let qwen35_off =
        FormattedPrompt::render(Some(QWEN35_TEMPLATE), None, &history, None, false, false);
    assert!(
        qwen35_off
            .prompt
            .ends_with("<|im_start|>assistant\n<think>\n\n</think>\n\n")
    );
    assert_eq!(qwen35_off.thinking_open_prefix, None);
    assert_eq!(qwen35_off.presence_penalty, 0.0);

    // Standard templates preserve the base prompt verbatim without thinking metadata.
    let standard = FormattedPrompt::render(
        Some("{{ bos_token }}{{ messages }}"),
        Some("BASE_PROMPT".to_string()),
        &history,
        None,
        true,
        false,
    );
    assert_eq!(standard.prompt, "BASE_PROMPT");
    assert_eq!(standard.thinking_open_prefix, None);
    assert_eq!(standard.presence_penalty, 0.0);
}
