use std::str::FromStr;

use garde::Validate;
use protocol::{
    ChatMessage, ChatRequest, Conversation, ConversationSummary, CreateConversationRequest,
    DEFAULT_CONVERSATION_TITLE, DEFAULT_ENABLE_THINKING, EngineStatus, GenerationParams,
    HealthResponse, ParsedMessage, Role, SendConversationMessageRequest, Settings, SettingsPatch,
    StoredMessage, StreamEvent, TEMPERATURE_MAX, TEMPERATURE_MIN, THINK_CLOSE_TAG, THINK_OPEN_TAG,
    TOP_P_MAX, TOP_P_MIN, UpdateConversationRequest, WeightDownloadState, WeightHealthResponse,
    WeightRecord, WeightsFormat, WeightsResponse, sse::decode_sse_data_line,
};

#[test]
fn health_and_weight_health_responses_round_trip_json() {
    let server_health = HealthResponse::ok();
    let encoded_health = serde_json::to_string(&server_health).unwrap();
    let decoded_health: HealthResponse = serde_json::from_str(&encoded_health).unwrap();
    assert_eq!(decoded_health, server_health);
    assert_eq!(decoded_health.status, "ok");

    let ready = WeightHealthResponse {
        status: EngineStatus::Ready,
        weights_name: "local-weights.gguf".to_string(),
        error: None,
    };
    let encoded = serde_json::to_string(&ready).unwrap();
    let decoded: WeightHealthResponse = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, ready);
}

#[test]
fn chat_request_round_trips_json() {
    let req = ChatRequest {
        messages: vec![
            ChatMessage {
                role: Role::User,
                content: "Hello".to_string(),
            },
            ChatMessage {
                role: Role::Assistant,
                content: "Hi there".to_string(),
            },
        ],
    };
    let encoded = serde_json::to_string(&req).unwrap();
    let decoded: ChatRequest = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, req);
}

#[test]
fn stream_event_sse_decodes_frames_and_ignores_blanks() {
    for event in [
        StreamEvent::Token("hello ".to_string()),
        StreamEvent::Done,
        StreamEvent::Error("runner offline".to_string()),
    ] {
        let line = format!("data: {}", serde_json::to_string(&event).unwrap());
        assert_eq!(decode_sse_data_line(&line), Ok(Some(event)));
    }

    assert_eq!(decode_sse_data_line(""), Ok(None));
    assert_eq!(decode_sse_data_line(": keepalive"), Ok(None));
    assert!(decode_sse_data_line("data: {not-json").is_err());
}

#[test]
fn weights_response_and_download_states_round_trip_json() {
    let resp = WeightsResponse {
        weights_dir: "/tmp/lchat/weights".to_string(),
        weights: vec![
            WeightRecord {
                id: "qwen3.5-0.8b-gguf-q4_k_m".to_string(),
                name: "Qwen3.5 0.8B (GGUF)".to_string(),
                format: WeightsFormat::Gguf,
                parameters: "0.8B".to_string(),
                quantization: "Q4_K_M".to_string(),
                license: "Apache 2.0".to_string(),
                repo: "unsloth/Qwen3.5-0.8B-GGUF".to_string(),
                files: vec!["Qwen3.5-0.8B-Q4_K_M.gguf".to_string()],
                size_bytes: 532_517_120,
                download: WeightDownloadState::Downloading {
                    downloaded_bytes: 1024,
                    total_bytes: Some(532_517_120),
                    bytes_per_sec: 512,
                },
                active: false,
            },
            WeightRecord {
                id: "qwen3.6-35b-a3b-gguf-ud-q4_k_m".to_string(),
                name: "Qwen3.6 35B A3B 4-bit (GGUF)".to_string(),
                format: WeightsFormat::Gguf,
                parameters: "35B-A3B".to_string(),
                quantization: "UD-Q4_K_M".to_string(),
                license: "Apache 2.0".to_string(),
                repo: "unsloth/Qwen3.6-35B-A3B-GGUF".to_string(),
                files: vec!["Qwen3.6-35B-A3B-UD-Q4_K_M.gguf".to_string()],
                size_bytes: 22_134_528_992,
                download: WeightDownloadState::Failed {
                    message: "network error".to_string(),
                },
                active: false,
            },
        ],
    };
    let encoded = serde_json::to_string(&resp).unwrap();
    let decoded: WeightsResponse = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, resp);
    assert_eq!(WeightsFormat::Gguf.label(), "GGUF");
    assert!(serde_json::from_str::<WeightsFormat>("\"mlx\"").is_err());
}

#[test]
fn settings_patch_distinguishes_omitted_null_and_present_values() {
    let patch: SettingsPatch =
        serde_json::from_str(r#"{"system_prompt": null, "temperature": 0.4}"#).unwrap();
    assert_eq!(patch.active_weight_id, None);
    assert_eq!(patch.active_conversation_id, None);
    assert_eq!(patch.system_prompt, Some(None));
    assert_eq!(patch.temperature, Some(0.4));
    assert_eq!(patch.top_p, None);

    let reencoded = serde_json::to_string(&patch).unwrap();
    let round_tripped: SettingsPatch = serde_json::from_str(&reencoded).unwrap();
    assert_eq!(round_tripped, patch);
}

#[test]
fn settings_and_conversations_round_trip_json() {
    let settings = Settings {
        active_weight_id: Some("qwen3.5-0.8b-gguf-q4_k_m".to_string()),
        auto_load_last_weights: true,
        active_conversation_id: Some("conv-1".to_string()),
        system_prompt: Some("Be concise.".to_string()),
        temperature: 0.7,
        top_p: 0.9,
        enable_thinking: false,
        storage_path: "/tmp/lchat.db".to_string(),
        conversation_count: 1,
        message_count: 2,
    };
    assert!(DEFAULT_ENABLE_THINKING);
    assert!(GenerationParams::default().enable_thinking);
    assert_eq!(
        settings.generation_params(),
        GenerationParams {
            temperature: 0.7,
            top_p: 0.9,
            system_prompt: Some("Be concise.".to_string()),
            enable_thinking: false,
        }
    );
    let encoded_settings = serde_json::to_string(&settings).unwrap();
    assert_eq!(
        serde_json::from_str::<Settings>(&encoded_settings).unwrap(),
        settings
    );

    let summary = ConversationSummary {
        id: "conv-1".to_string(),
        title: "SQLite WAL checklist".to_string(),
        weight_id: Some("qwen3.5-0.8b-gguf-q4_k_m".to_string()),
        message_count: 2,
        created_at: 1_700_000_000_000,
        updated_at: 1_700_000_005_000,
    };
    let encoded_summary = serde_json::to_string(&summary).unwrap();
    assert_eq!(
        serde_json::from_str::<ConversationSummary>(&encoded_summary).unwrap(),
        summary
    );

    let conv = Conversation {
        id: "conv-1".to_string(),
        title: "SQLite WAL checklist".to_string(),
        weight_id: Some("qwen3.5-0.8b-gguf-q4_k_m".to_string()),
        created_at: 1_700_000_000_000,
        updated_at: 1_700_000_005_000,
        messages: vec![StoredMessage {
            id: 1,
            role: Role::Assistant,
            content: "Enable WAL mode.".to_string(),
            weights_name: Some("Qwen3.5 0.8B (GGUF)".to_string()),
            created_at: 1_700_000_001_000,
        }],
    };
    let encoded_conv = serde_json::to_string(&conv).unwrap();
    assert_eq!(
        serde_json::from_str::<Conversation>(&encoded_conv).unwrap(),
        conv
    );
}

#[test]
fn garde_validates_all_inbound_io_request_payloads() {
    assert!(ChatRequest { messages: vec![] }.validate().is_err());
    assert!(
        ChatRequest {
            messages: vec![ChatMessage {
                role: Role::User,
                content: "   ".to_string(),
            }],
        }
        .validate()
        .is_err()
    );
    assert!(
        ChatRequest {
            messages: vec![ChatMessage {
                role: Role::User,
                content: "Hello".to_string(),
            }],
        }
        .validate()
        .is_ok()
    );

    assert!(CreateConversationRequest { title: None }.validate().is_ok());
    assert!(
        UpdateConversationRequest {
            title: "  \t ".to_string(),
        }
        .validate()
        .is_err()
    );
    assert!(
        UpdateConversationRequest {
            title: "Renamed".to_string(),
        }
        .validate()
        .is_ok()
    );
    assert!(
        SendConversationMessageRequest {
            content: "   ".to_string(),
        }
        .validate()
        .is_err()
    );
    assert!(
        SendConversationMessageRequest {
            content: "Hi".to_string(),
        }
        .validate()
        .is_ok()
    );

    assert!(
        SettingsPatch {
            temperature: Some(f32::NAN),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        SettingsPatch {
            temperature: Some(2.1),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        SettingsPatch {
            top_p: Some(0.0),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        SettingsPatch {
            temperature: Some(0.7),
            top_p: Some(0.9),
            enable_thinking: Some(false),
            ..Default::default()
        }
        .validate()
        .is_ok()
    );
}

#[test]
fn parsed_message_splits_hides_empty_and_handles_streaming_think_blocks() {
    let plain = ParsedMessage::parse("Hello there!");
    assert_eq!(plain.thinking, None);
    assert_eq!(plain.answer, "Hello there!");
    assert!(!plain.thinking_open);
    assert_eq!(plain.thinking_word_count(), 0);

    let empty_think = ParsedMessage::parse("<think>\n\n</think>\n\nHello! How can I help?");
    assert_eq!(empty_think.thinking, None);
    assert_eq!(empty_think.answer, "Hello! How can I help?");
    assert!(!empty_think.thinking_open);

    let full = ParsedMessage::parse(
        "<think>\nCheck the user question carefully.\n</think>\n\nHere is the answer.",
    );
    assert_eq!(
        full.thinking.as_deref(),
        Some("Check the user question carefully.")
    );
    assert_eq!(full.answer, "Here is the answer.");
    assert!(!full.thinking_open);
    assert_eq!(full.thinking_word_count(), 5);

    let streaming_open = ParsedMessage::parse("<think>\nWorking through steps...");
    assert_eq!(
        streaming_open.thinking.as_deref(),
        Some("Working through steps...")
    );
    assert_eq!(streaming_open.answer, "");
    assert!(streaming_open.thinking_open);

    let partial_open_tag = ParsedMessage::parse("<thi");
    assert_eq!(partial_open_tag.thinking, None);
    assert_eq!(partial_open_tag.answer, "");
    assert!(partial_open_tag.thinking_open);

    let partial_close_tag = ParsedMessage::parse("<think>\nStep one</thi");
    assert_eq!(partial_close_tag.thinking.as_deref(), Some("Step one"));
    assert_eq!(partial_close_tag.answer, "");
    assert!(partial_close_tag.thinking_open);

    let orphaned_close = ParsedMessage::parse("Step one\n</think>\n\nFinal answer");
    assert_eq!(orphaned_close.thinking.as_deref(), Some("Step one"));
    assert_eq!(orphaned_close.answer, "Final answer");
    assert!(!orphaned_close.thinking_open);

    assert_eq!(
        ParsedMessage::strip_thinking("<think>\nSecret\n</think>\n\nVisible reply"),
        "Visible reply"
    );
    assert_eq!(
        ParsedMessage::strip_thinking("<think>\n\n</think>\n\nPlain"),
        "Plain"
    );
}

#[test]
fn canonical_role_conversions_and_shared_constants_match_wire_contract() {
    assert_eq!(Role::User.as_str(), "user");
    assert_eq!(Role::Assistant.as_str(), "assistant");
    assert_eq!(Role::from_str("user"), Ok(Role::User));
    assert_eq!(Role::from_str("assistant"), Ok(Role::Assistant));
    assert!(Role::from_str("system").is_err());

    assert_eq!(DEFAULT_CONVERSATION_TITLE, "New chat");
    assert_eq!(THINK_OPEN_TAG, "<think>");
    assert_eq!(THINK_CLOSE_TAG, "</think>");
    assert_eq!(TEMPERATURE_MIN, 0.0);
    assert_eq!(TEMPERATURE_MAX, 2.0);
    assert_eq!(TOP_P_MIN, 0.0);
    assert_eq!(TOP_P_MAX, 1.0);
}
