use std::str::FromStr;

use garde::Validate;
use protocol::{
    AttachmentKind, AttachmentSummary, CONTEXT_LENGTH_MAX, CONTEXT_LENGTH_MIN,
    CONVERSATION_SEARCH_DEFAULT_LIMIT, CONVERSATION_SEARCH_MAX_LIMIT,
    CONVERSATION_SEARCH_MAX_QUERY_CHARS, ChatMessage, ChatRequest, ContextUsage, Conversation,
    ConversationExporter, ConversationSearchHit, ConversationSearchMatchKind,
    ConversationSearchResponse, ConversationSummary, CreateConversationRequest,
    CreateMcpServerRequest, CreatePromptPresetRequest, DEFAULT_CONTEXT_LENGTH,
    DEFAULT_CONVERSATION_TITLE, DEFAULT_ENABLE_THINKING, DEFAULT_ENABLE_WEB_SEARCH,
    DEFAULT_MAX_OUTPUT_TOKENS, DownloadHubVisionRequest, DownloadHubWeightRequest,
    EditConversationMessageRequest, EngineStatus, ExportConversationQuery, ExportFormat,
    ExportMode, ForkConversationRequest, GenerationParams, HealthResponse, HostMemory,
    HubAuxiliaryFile, HubAuxiliaryRole, HubWeightCard, HubWeightFilesResponse, HubWeightRepo,
    HubWeightSearchResponse, HubWeightSort, HubWeightVariant, IDLE_UNLOAD_MINUTES_MAX,
    IDLE_UNLOAD_MINUTES_MIN, InferenceEvent, InferenceImage, InferenceMessage, KvCacheQuant,
    LinkLocalWeightRequest, LinkedLocalWeight, MAX_OUTPUT_TOKENS_MAX, MAX_OUTPUT_TOKENS_MIN,
    MCP_CALL_CLOSE_TAG, MCP_CALL_OPEN_TAG, MCP_DEFAULT_TIMEOUT_SECS, MCP_MAX_ARG_BYTES,
    MCP_MAX_ARGS, MCP_MAX_COMMAND_BYTES, MCP_MAX_ENV_VALUE_BYTES, MCP_MAX_ENV_VARS,
    MCP_MAX_TIMEOUT_SECS, MCP_MIN_TIMEOUT_SECS, MCP_SERVER_NAME_MAX_CHARS, McpCallRecord,
    McpCallStatus, McpEnvPatch, McpServerStatus, McpServerView, McpToolInfo, MemoryFit,
    MemoryFitLevel, MemoryKind, OPENAI_MAX_STOP_SEQUENCES, OpenAiAssistantMessage,
    OpenAiChatChoice, OpenAiChatChunkChoice, OpenAiChatCompletionChunk,
    OpenAiChatCompletionRequest, OpenAiChatCompletionResponse, OpenAiChatDelta, OpenAiChatMessage,
    OpenAiChatRole, OpenAiContentPart, OpenAiErrorResponse, OpenAiFunctionCall,
    OpenAiFunctionCallDelta, OpenAiMessageContent, OpenAiModelListResponse, OpenAiModelObject,
    OpenAiStop, OpenAiStreamOptions, OpenAiTool, OpenAiToolCall, OpenAiToolCallDelta,
    OpenAiToolChoice, OpenAiToolFunction, OpenAiUsage, PROMPT_PRESET_NAME_MAX_CHARS,
    PYTHON_RUN_CLOSE_TAG, PYTHON_RUN_OPEN_TAG, PYTHON_TOOL_NAME, ParsedMessage, PromptPreset,
    PythonRunRecord, RegenerateReplyRequest, ReplySegment, ResearchPhase, ResearchStatus, Role,
    SandboxRunStatus, SearchConversationsQuery, SearchTextSpan, SendConversationMessageRequest,
    Settings, SettingsPatch, StoredMessage, StreamEvent, TEMPERATURE_MAX, TEMPERATURE_MIN,
    THINK_CLOSE_TAG, THINK_OPEN_TAG, TOOL_CALL_CLOSE_TAG, TOOL_CALL_OPEN_TAG, TOP_P_MAX, TOP_P_MIN,
    ToolActivityStatus, ToolCall, ToolDefinition, UpdateConversationRequest,
    UpdateMcpServerRequest, UpdatePromptPresetRequest, VisionSidecar, WEB_SEARCH_TOOL_NAME,
    WebSource, WeightDownloadState, WeightHealthResponse, WeightRecord, WeightSource,
    WeightVariant, WeightsFormat, WeightsResponse, sse::decode_sse_data_line,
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
        max_context_length: Some(32_768),
        supports_vision: true,
    };
    let encoded = serde_json::to_string(&ready).unwrap();
    assert!(encoded.contains(r#""max_context_length":32768"#));
    assert!(encoded.contains(r#""supports_vision":true"#));
    let decoded: WeightHealthResponse = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, ready);

    let unloaded = WeightHealthResponse {
        status: EngineStatus::Unloaded,
        weights_name: "No weights loaded".to_string(),
        error: None,
        max_context_length: None,
        supports_vision: false,
    };
    let encoded_unloaded = serde_json::to_string(&unloaded).unwrap();
    assert!(!encoded_unloaded.contains("max_context_length"));
    let legacy: WeightHealthResponse = serde_json::from_str(
        r#"{"status":"unloaded","weights_name":"No weights loaded","error":null}"#,
    )
    .unwrap();
    assert_eq!(legacy, unloaded);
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
        StreamEvent::ResearchStatus(ResearchStatus {
            phase: ResearchPhase::Searching,
            detail: "rust 2024".to_string(),
        }),
        StreamEvent::Sources(vec![WebSource {
            title: "Rust Docs".to_string(),
            url: "https://doc.rust-lang.org".to_string(),
            snippet: Some("Official documentation".to_string()),
        }]),
        StreamEvent::Context(ContextUsage {
            prompt_tokens: 6_420,
            output_tokens: 1_096,
            context_limit: 8_192,
            weights_context_limit: 32_768,
            omitted_messages: 4,
            hit_output_limit: true,
        }),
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
        weights_dir: "/tmp/localchat/weights".to_string(),
        host_memory: Some(HostMemory {
            kind: MemoryKind::Unified,
            total_ram_bytes: 38_654_705_664,
            gpu_memory_bytes: Some(28_991_029_248),
            usable_bytes: 28_991_029_248,
        }),
        weights: vec![WeightRecord {
            id: "qwen3.5-0.8b".to_string(),
            name: "Qwen3.5 0.8B".to_string(),
            format: WeightsFormat::Gguf,
            parameters: "0.8B".to_string(),
            license: "Apache 2.0".to_string(),
            variants: vec![
                WeightVariant {
                    id: "qwen3.5-0.8b-gguf-q4_k_m".to_string(),
                    quantization: "Q4_K_M".to_string(),
                    repo: "unsloth/Qwen3.5-0.8B-GGUF".to_string(),
                    files: vec!["Qwen3.5-0.8B-Q4_K_M.gguf".to_string()],
                    size_bytes: 532_517_120,
                    download: WeightDownloadState::Downloading {
                        downloaded_bytes: 1024,
                        total_bytes: Some(532_517_120),
                        bytes_per_sec: 512,
                    },
                    active: false,
                    fit: Some(MemoryFit {
                        level: MemoryFitLevel::Fits,
                        estimated_bytes: 1_430_000_000,
                        weights_bytes: 532_517_120,
                        vision_bytes: 0,
                        kv_overhead_bytes: 897_482_880,
                        budget_bytes: 28_991_029_248,
                    }),
                    source: WeightSource::Hub,
                    local_path: None,
                    supports_vision: true,
                    vision_size_bytes: Some(420_000_000),
                    vision_quantization: Some("F16".to_string()),
                    vision_id: Some("hf-mmproj--qwen35--12345678".to_string()),
                    vision_path: None,
                    vision_missing: false,
                },
                WeightVariant {
                    id: "qwen3.5-0.8b-gguf-q8_0".to_string(),
                    quantization: "Q8_0".to_string(),
                    repo: "unsloth/Qwen3.5-0.8B-GGUF".to_string(),
                    files: vec!["Qwen3.5-0.8B-Q8_0.gguf".to_string()],
                    size_bytes: 811_843_840,
                    download: WeightDownloadState::Failed {
                        message: "network error".to_string(),
                    },
                    active: false,
                    fit: None,
                    source: WeightSource::Hub,
                    local_path: None,
                    supports_vision: false,
                    vision_size_bytes: None,
                    vision_quantization: None,
                    vision_id: None,
                    vision_path: None,
                    vision_missing: false,
                },
                WeightVariant {
                    id: "qwen4-35b-a3b-gguf-q4_k".to_string(),
                    quantization: "Q4_K".to_string(),
                    repo: "ggml-org/Qwen4-35B-A3B-GGUF".to_string(),
                    files: vec![
                        "Qwen4-35B-A3B-Q4_K-00001-of-00003.gguf".to_string(),
                        "Qwen4-35B-A3B-Q4_K-00002-of-00003.gguf".to_string(),
                        "Qwen4-35B-A3B-Q4_K-00003-of-00003.gguf".to_string(),
                    ],
                    size_bytes: 32_897_838_496,
                    download: WeightDownloadState::Paused {
                        downloaded_bytes: 4_800_000_000,
                        total_bytes: Some(32_897_838_496),
                    },
                    active: false,
                    fit: Some(MemoryFit {
                        level: MemoryFitLevel::TooLarge,
                        estimated_bytes: 37_000_000_000,
                        weights_bytes: 32_897_838_496,
                        vision_bytes: 0,
                        kv_overhead_bytes: 4_102_161_504,
                        budget_bytes: 28_991_029_248,
                    }),
                    source: WeightSource::Hub,
                    local_path: None,
                    supports_vision: false,
                    vision_size_bytes: None,
                    vision_quantization: None,
                    vision_id: None,
                    vision_path: None,
                    vision_missing: false,
                },
                WeightVariant {
                    id: "qwen4-35b-a3b-gguf-q8_0".to_string(),
                    quantization: "Q8_0".to_string(),
                    repo: "ggml-org/Qwen4-35B-A3B-GGUF".to_string(),
                    files: vec![
                        "Qwen4-35B-A3B-Q8_0-00001-of-00003.gguf".to_string(),
                        "Qwen4-35B-A3B-Q8_0-00002-of-00003.gguf".to_string(),
                        "Qwen4-35B-A3B-Q8_0-00003-of-00003.gguf".to_string(),
                    ],
                    size_bytes: 49_003_965_856,
                    download: WeightDownloadState::Queued {
                        position: 1,
                        downloaded_bytes: 0,
                        total_bytes: Some(49_003_965_856),
                    },
                    active: false,
                    fit: None,
                    source: WeightSource::Hub,
                    local_path: None,
                    supports_vision: false,
                    vision_size_bytes: None,
                    vision_quantization: None,
                    vision_id: None,
                    vision_path: None,
                    vision_missing: false,
                },
            ],
        }],
        vision_sidecars: vec![VisionSidecar {
            id: "hf-mmproj--qwen35--12345678".to_string(),
            repo: "unsloth/Qwen3.5-0.8B-GGUF".to_string(),
            model_name: "Qwen3.5 0.8B".to_string(),
            quantization: "F16".to_string(),
            files: vec!["mmproj-F16.gguf".to_string()],
            size_bytes: 420_000_000,
            download: WeightDownloadState::Downloaded {
                size_bytes: 420_000_000,
            },
            in_use: true,
        }],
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
    assert_eq!(patch.idle_unload_minutes, None);
    assert_eq!(patch.system_prompt, Some(None));
    assert_eq!(patch.temperature, Some(0.4));
    assert_eq!(patch.top_p, None);

    let reencoded = serde_json::to_string(&patch).unwrap();
    let round_tripped: SettingsPatch = serde_json::from_str(&reencoded).unwrap();
    assert_eq!(round_tripped, patch);

    let clear_idle: SettingsPatch =
        serde_json::from_str(r#"{"idle_unload_minutes": null}"#).unwrap();
    assert_eq!(clear_idle.idle_unload_minutes, Some(None));
    assert!(clear_idle.validate().is_ok());

    let set_idle: SettingsPatch = serde_json::from_str(r#"{"idle_unload_minutes": 15}"#).unwrap();
    assert_eq!(set_idle.idle_unload_minutes, Some(Some(15)));
    assert!(set_idle.validate().is_ok());

    assert_eq!(patch.context_length, None);
    assert_eq!(patch.max_output_tokens, None);
    assert_eq!(patch.kv_cache_quant, None);

    let clear_output: SettingsPatch = serde_json::from_str(
        r#"{"max_output_tokens": null, "context_length": 32768, "kv_cache_quant": "q8_0"}"#,
    )
    .unwrap();
    assert_eq!(clear_output.context_length, Some(32_768));
    assert_eq!(clear_output.max_output_tokens, Some(None));
    assert_eq!(clear_output.kv_cache_quant, Some(KvCacheQuant::Q8_0));
    assert!(clear_output.validate().is_ok());

    let set_output: SettingsPatch =
        serde_json::from_str(r#"{"max_output_tokens": 2048, "kv_cache_quant": "q4_0"}"#).unwrap();
    assert_eq!(set_output.max_output_tokens, Some(Some(2_048)));
    assert_eq!(set_output.kv_cache_quant, Some(KvCacheQuant::Q4_0));
    assert!(set_output.validate().is_ok());

    for (variant, wire) in [
        (KvCacheQuant::F16, "f16"),
        (KvCacheQuant::Q8_0, "q8_0"),
        (KvCacheQuant::Q4_0, "q4_0"),
    ] {
        assert_eq!(variant.as_str(), wire);
        assert_eq!(
            serde_json::to_string(&variant).unwrap(),
            format!("\"{wire}\"")
        );
        assert_eq!(KvCacheQuant::from_str(wire).unwrap(), variant);
        assert_eq!(
            KvCacheQuant::from_str(&wire.to_uppercase()).unwrap(),
            variant
        );
    }
    assert!(KvCacheQuant::from_str("q2_k").is_err());
}

#[test]
fn settings_and_conversations_round_trip_json() {
    let settings = Settings {
        active_weight_id: Some("qwen3.5-0.8b-gguf-q4_k_m".to_string()),
        auto_load_last_weights: true,
        idle_unload_minutes: Some(15),
        active_conversation_id: Some("conv-1".to_string()),
        system_prompt: Some("Be concise.".to_string()),
        temperature: 0.7,
        top_p: 0.9,
        enable_thinking: false,
        enable_web_search: true,
        enable_python: false,
        context_length: 32_768,
        max_output_tokens: Some(2_048),
        kv_cache_quant: KvCacheQuant::Q8_0,
        openai_api_enabled: true,
        openai_api_require_key: true,
        openai_api_key: Some("lc-deadbeef".to_string()),
        openai_api_base_url: Some("http://127.0.0.1:8080/v1".to_string()),
        storage_path: "/tmp/localchat.db".to_string(),
        conversation_count: 1,
        message_count: 2,
    };
    const { assert!(IDLE_UNLOAD_MINUTES_MIN == 1) };
    const { assert!(IDLE_UNLOAD_MINUTES_MAX == 1440) };
    const { assert!(CONTEXT_LENGTH_MIN == 512) };
    const { assert!(CONTEXT_LENGTH_MAX == 262_144) };
    const { assert!(DEFAULT_CONTEXT_LENGTH == 8_192) };
    const { assert!(MAX_OUTPUT_TOKENS_MIN == 128) };
    const { assert!(MAX_OUTPUT_TOKENS_MAX == 65_536) };
    const { assert!(matches!(DEFAULT_MAX_OUTPUT_TOKENS, Some(4_096))) };
    const { assert!(DEFAULT_ENABLE_THINKING) };
    const { assert!(DEFAULT_ENABLE_WEB_SEARCH) };
    const { assert!(protocol::DEFAULT_ENABLE_PYTHON) };
    assert!(GenerationParams::default().enable_thinking);
    assert!(GenerationParams::default().tools.is_empty());
    assert!(GenerationParams::default().cache_prompt);
    assert_eq!(
        GenerationParams::default().context_length,
        DEFAULT_CONTEXT_LENGTH
    );
    assert_eq!(
        GenerationParams::default().max_output_tokens,
        DEFAULT_MAX_OUTPUT_TOKENS
    );
    assert_eq!(
        GenerationParams::default().kv_cache_quant,
        KvCacheQuant::F16
    );
    assert_eq!(
        settings.generation_params(),
        GenerationParams {
            temperature: 0.7,
            top_p: 0.9,
            system_prompt: Some("Be concise.".to_string()),
            enable_thinking: false,
            tools: Vec::new(),
            context_length: 32_768,
            max_output_tokens: Some(2_048),
            kv_cache_quant: KvCacheQuant::Q8_0,
            cache_prompt: true,
            stop_sequences: Vec::new(),
            seed: None,
        }
    );
    let legacy_params: GenerationParams =
        serde_json::from_str(r#"{"temperature":0.5,"top_p":0.95,"system_prompt":null}"#).unwrap();
    assert!(legacy_params.cache_prompt);
    assert!(legacy_params.tools.is_empty());
    let encoded_default_params = serde_json::to_string(&GenerationParams::default()).unwrap();
    assert!(!encoded_default_params.contains("\"tools\""));
    let uncached_params: GenerationParams = serde_json::from_str(
        r#"{"temperature":0.1,"top_p":0.9,"system_prompt":null,"cache_prompt":false}"#,
    )
    .unwrap();
    assert!(!uncached_params.cache_prompt);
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
        prompt_preset_id: None,
        system_prompt: Some("Reply as a Rust reviewer.".to_string()),
        created_at: 1_700_000_000_000,
        updated_at: 1_700_000_005_000,
        messages: vec![StoredMessage {
            id: 1,
            role: Role::Assistant,
            content: "Enable WAL mode.".to_string(),
            weights_name: Some("Qwen3.5 0.8B (GGUF)".to_string()),
            sources: vec![WebSource {
                title: "SQLite WAL".to_string(),
                url: "https://www.sqlite.org/wal.html".to_string(),
                snippet: None,
            }],
            attachments: Vec::new(),
            created_at: 1_700_000_001_000,
        }],
    };
    let encoded_conv = serde_json::to_string(&conv).unwrap();
    assert_eq!(
        serde_json::from_str::<Conversation>(&encoded_conv).unwrap(),
        conv
    );

    // Legacy conversation JSON without prompt fields deserializes cleanly via #[serde(default)].
    let legacy_conv: Conversation = serde_json::from_str(
        r#"{"id":"conv-legacy","title":"Old","weight_id":null,"created_at":1,"updated_at":2,"messages":[]}"#,
    )
    .unwrap();
    assert_eq!(legacy_conv.prompt_preset_id, None);
    assert_eq!(legacy_conv.system_prompt, None);

    let preset = PromptPreset {
        id: "preset-1".to_string(),
        name: "Code reviewer".to_string(),
        prompt: "Review code for correctness and clarity.".to_string(),
        created_at: 1_700_000_000_000,
        updated_at: 1_700_000_001_000,
    };
    let encoded_preset = serde_json::to_string(&preset).unwrap();
    assert_eq!(
        serde_json::from_str::<PromptPreset>(&encoded_preset).unwrap(),
        preset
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

    assert!(CreateConversationRequest::default().validate().is_ok());
    assert!(
        CreateConversationRequest {
            prompt_preset_id: Some("   ".to_string()),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        UpdateConversationRequest {
            title: Some("  \t ".to_string()),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        UpdateConversationRequest {
            title: Some("Renamed".to_string()),
            ..Default::default()
        }
        .validate()
        .is_ok()
    );
    assert!(
        UpdateConversationRequest {
            prompt_preset_id: Some(Some("   ".to_string())),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    let clear_prompt: UpdateConversationRequest =
        serde_json::from_str(r#"{"prompt_preset_id": null, "system_prompt": null}"#).unwrap();
    assert_eq!(clear_prompt.title, None);
    assert_eq!(clear_prompt.prompt_preset_id, Some(None));
    assert_eq!(clear_prompt.system_prompt, Some(None));
    assert!(clear_prompt.validate().is_ok());

    let title_only: UpdateConversationRequest =
        serde_json::from_str(r#"{"title": "Keep prompt"}"#).unwrap();
    assert_eq!(title_only.title.as_deref(), Some("Keep prompt"));
    assert_eq!(title_only.prompt_preset_id, None);
    assert_eq!(title_only.system_prompt, None);
    assert!(title_only.validate().is_ok());

    const { assert!(PROMPT_PRESET_NAME_MAX_CHARS == 80) };
    assert!(
        CreatePromptPresetRequest {
            name: "   ".to_string(),
            prompt: "Be concise.".to_string(),
        }
        .validate()
        .is_err()
    );
    assert!(
        CreatePromptPresetRequest {
            name: "a".repeat(PROMPT_PRESET_NAME_MAX_CHARS + 1),
            prompt: "Be concise.".to_string(),
        }
        .validate()
        .is_err()
    );
    assert!(
        CreatePromptPresetRequest {
            name: format!("  {}  ", "é".repeat(PROMPT_PRESET_NAME_MAX_CHARS)),
            prompt: "Be concise.".to_string(),
        }
        .validate()
        .is_ok()
    );
    assert!(
        CreatePromptPresetRequest {
            name: "Concise".to_string(),
            prompt: " \n\t ".to_string(),
        }
        .validate()
        .is_err()
    );
    assert!(
        UpdatePromptPresetRequest {
            name: Some("   ".to_string()),
            prompt: None,
        }
        .validate()
        .is_err()
    );
    assert!(
        UpdatePromptPresetRequest {
            name: Some("x".repeat(PROMPT_PRESET_NAME_MAX_CHARS + 1)),
            prompt: None,
        }
        .validate()
        .is_err()
    );
    assert!(
        UpdatePromptPresetRequest {
            name: None,
            prompt: Some("   ".to_string()),
        }
        .validate()
        .is_err()
    );
    assert!(
        UpdatePromptPresetRequest {
            name: Some("Editor".to_string()),
            prompt: Some("Edit cleanly.".to_string()),
        }
        .validate()
        .is_ok()
    );
    assert!(
        SendConversationMessageRequest {
            content: "   ".to_string(),
            attachment_ids: Vec::new(),
        }
        .validate()
        .is_err()
    );
    assert!(
        SendConversationMessageRequest {
            content: "Hi".to_string(),
            attachment_ids: Vec::new(),
        }
        .validate()
        .is_ok()
    );
    assert!(
        SendConversationMessageRequest {
            content: String::new(),
            attachment_ids: vec!["att-1".to_string()],
        }
        .validate()
        .is_ok()
    );
    assert!(
        SendConversationMessageRequest {
            content: "Hi".to_string(),
            attachment_ids: vec!["att-1".to_string(), "att-1".to_string()],
        }
        .validate()
        .is_err()
    );
    assert!(
        SendConversationMessageRequest {
            content: "Hi".to_string(),
            attachment_ids: vec!["   ".to_string()],
        }
        .validate()
        .is_err()
    );
    assert!(
        SendConversationMessageRequest {
            content: "Hi".to_string(),
            attachment_ids: (1..=6).map(|i| format!("att-{i}")).collect(),
        }
        .validate()
        .is_err()
    );

    let default_regen = RegenerateReplyRequest::default();
    assert_eq!(default_regen.expected_message_id, None);
    assert!(default_regen.validate().is_ok());
    assert_eq!(serde_json::to_string(&default_regen).unwrap(), "{}");
    assert_eq!(
        serde_json::from_str::<RegenerateReplyRequest>("{}").unwrap(),
        default_regen
    );

    let keyed_regen = RegenerateReplyRequest {
        expected_message_id: Some(42),
    };
    assert!(keyed_regen.validate().is_ok());
    let encoded_regen = serde_json::to_string(&keyed_regen).unwrap();
    assert_eq!(
        serde_json::from_str::<RegenerateReplyRequest>(&encoded_regen).unwrap(),
        keyed_regen
    );
    assert!(
        RegenerateReplyRequest {
            expected_message_id: Some(0),
        }
        .validate()
        .is_err()
    );
    assert!(
        RegenerateReplyRequest {
            expected_message_id: Some(-5),
        }
        .validate()
        .is_err()
    );

    let plain_edit = EditConversationMessageRequest {
        content: "Revised prompt".to_string(),
        expected_last_message_id: None,
        attachment_ids: None,
    };
    assert!(plain_edit.validate().is_ok());
    let encoded_plain_edit = serde_json::to_string(&plain_edit).unwrap();
    assert_eq!(encoded_plain_edit, r#"{"content":"Revised prompt"}"#);
    assert_eq!(
        serde_json::from_str::<EditConversationMessageRequest>(&encoded_plain_edit).unwrap(),
        plain_edit
    );

    let keyed_edit = EditConversationMessageRequest {
        content: "Revised prompt".to_string(),
        expected_last_message_id: Some(42),
        attachment_ids: None,
    };
    assert!(keyed_edit.validate().is_ok());
    let encoded_keyed_edit = serde_json::to_string(&keyed_edit).unwrap();
    assert_eq!(
        serde_json::from_str::<EditConversationMessageRequest>(&encoded_keyed_edit).unwrap(),
        keyed_edit
    );
    assert!(
        EditConversationMessageRequest {
            content: "   \t\n ".to_string(),
            expected_last_message_id: Some(1),
            attachment_ids: None,
        }
        .validate()
        .is_err()
    );
    assert!(
        EditConversationMessageRequest {
            content: String::new(),
            expected_last_message_id: Some(1),
            attachment_ids: Some(vec!["att-1".to_string()]),
        }
        .validate()
        .is_ok()
    );
    assert!(
        EditConversationMessageRequest {
            content: "   ".to_string(),
            expected_last_message_id: Some(1),
            attachment_ids: Some(Vec::new()),
        }
        .validate()
        .is_err()
    );
    assert!(
        EditConversationMessageRequest {
            content: "Valid".to_string(),
            expected_last_message_id: Some(0),
            attachment_ids: None,
        }
        .validate()
        .is_err()
    );
    assert!(
        EditConversationMessageRequest {
            content: "Valid".to_string(),
            expected_last_message_id: Some(-3),
            attachment_ids: None,
        }
        .validate()
        .is_err()
    );

    let default_fork = ForkConversationRequest {
        message_id: 7,
        title: None,
    };
    assert!(default_fork.validate().is_ok());
    assert_eq!(
        serde_json::to_string(&default_fork).unwrap(),
        r#"{"message_id":7}"#
    );
    assert_eq!(
        serde_json::from_str::<ForkConversationRequest>(r#"{"message_id":7}"#).unwrap(),
        default_fork
    );

    let titled_fork = ForkConversationRequest {
        message_id: 7,
        title: Some("Branch A".to_string()),
    };
    assert!(titled_fork.validate().is_ok());
    let encoded_fork = serde_json::to_string(&titled_fork).unwrap();
    assert_eq!(
        serde_json::from_str::<ForkConversationRequest>(&encoded_fork).unwrap(),
        titled_fork
    );
    assert!(
        ForkConversationRequest {
            message_id: 0,
            title: None,
        }
        .validate()
        .is_err()
    );
    assert!(
        ForkConversationRequest {
            message_id: -3,
            title: None,
        }
        .validate()
        .is_err()
    );
    assert!(
        ForkConversationRequest {
            message_id: 1,
            title: Some("   \t ".to_string()),
        }
        .validate()
        .is_err()
    );
    assert!(
        ForkConversationRequest {
            message_id: 1,
            title: Some(String::new()),
        }
        .validate()
        .is_err()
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
            idle_unload_minutes: Some(Some(IDLE_UNLOAD_MINUTES_MIN)),
            ..Default::default()
        }
        .validate()
        .is_ok()
    );
    assert!(
        SettingsPatch {
            idle_unload_minutes: Some(Some(IDLE_UNLOAD_MINUTES_MAX)),
            ..Default::default()
        }
        .validate()
        .is_ok()
    );
    assert!(
        SettingsPatch {
            idle_unload_minutes: Some(None),
            ..Default::default()
        }
        .validate()
        .is_ok()
    );
    assert!(
        SettingsPatch {
            idle_unload_minutes: Some(Some(0)),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        SettingsPatch {
            idle_unload_minutes: Some(Some(IDLE_UNLOAD_MINUTES_MAX + 1)),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        SettingsPatch {
            context_length: Some(CONTEXT_LENGTH_MIN),
            max_output_tokens: Some(Some(MAX_OUTPUT_TOKENS_MIN)),
            ..Default::default()
        }
        .validate()
        .is_ok()
    );
    assert!(
        SettingsPatch {
            context_length: Some(CONTEXT_LENGTH_MAX),
            max_output_tokens: Some(Some(MAX_OUTPUT_TOKENS_MAX)),
            ..Default::default()
        }
        .validate()
        .is_ok()
    );
    assert!(
        SettingsPatch {
            max_output_tokens: Some(None),
            ..Default::default()
        }
        .validate()
        .is_ok()
    );
    for invalid in [
        SettingsPatch {
            context_length: Some(CONTEXT_LENGTH_MIN - 1),
            ..Default::default()
        },
        SettingsPatch {
            context_length: Some(CONTEXT_LENGTH_MAX + 1),
            ..Default::default()
        },
        SettingsPatch {
            max_output_tokens: Some(Some(MAX_OUTPUT_TOKENS_MIN - 1)),
            ..Default::default()
        },
        SettingsPatch {
            max_output_tokens: Some(Some(MAX_OUTPUT_TOKENS_MAX + 1)),
            ..Default::default()
        },
    ] {
        assert!(invalid.validate().is_err());
    }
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
    assert_eq!(
        ParsedMessage::strip_thinking(
            "<think>pass 1 reasoning</think>\nChecking...\n<think>pass 2 reasoning</think>\nFinal answer"
        ),
        "Checking...\n\nFinal answer"
    );
    assert_eq!(
        ParsedMessage::strip_thinking(
            "<think>pass 1</think>Part A<think>pass 2</think>Part B<think>trailing unclosed"
        ),
        "Part A\n\nPart B"
    );
    assert_eq!(
        ParsedMessage::strip_thinking(
            "Orphaned thought</think>\nVisible 1\n<think>second thought</think>\nVisible 2"
        ),
        "Visible 1\n\nVisible 2"
    );
    assert_eq!(
        ParsedMessage::strip_thinking("<think>only 1</think><think>only 2</think>"),
        ""
    );
    assert_eq!(
        ParsedMessage::strip_thinking("Leading answer\n<think>unclosed tail"),
        "Leading answer"
    );
}

#[test]
fn structured_tool_contracts_and_inference_messages_round_trip() {
    assert_eq!(WEB_SEARCH_TOOL_NAME, "web_search");
    assert_eq!(PYTHON_TOOL_NAME, "run_python");
    assert_eq!(TOOL_CALL_OPEN_TAG, "<tool_call>");
    assert_eq!(TOOL_CALL_CLOSE_TAG, "</tool_call>");

    let def = ToolDefinition {
        name: WEB_SEARCH_TOOL_NAME.to_string(),
        description: "Search the web.".to_string(),
        parameters_json: r#"{"type":"object","properties":{"query":{"type":"string"}}}"#
            .to_string(),
    };
    let encoded_def = serde_json::to_string(&def).unwrap();
    assert_eq!(
        serde_json::from_str::<ToolDefinition>(&encoded_def).unwrap(),
        def
    );

    let call_without_id: ToolCall =
        serde_json::from_str(r#"{"name":"web_search","arguments":"{\"query\":\"rust\"}"}"#)
            .unwrap();
    assert_eq!(call_without_id.id, "");
    assert_eq!(call_without_id.name, "web_search");

    let call = ToolCall {
        id: "call_1".to_string(),
        name: PYTHON_TOOL_NAME.to_string(),
        arguments: r#"{"code":"print(42)"}"#.to_string(),
    };
    let encoded_call = serde_json::to_string(&call).unwrap();
    assert_eq!(
        serde_json::from_str::<ToolCall>(&encoded_call).unwrap(),
        call
    );

    let user_chat = ChatMessage {
        role: Role::User,
        content: "Compute 6*7".to_string(),
    };
    let assistant_chat = ChatMessage {
        role: Role::Assistant,
        content: "42".to_string(),
    };
    assert_eq!(
        InferenceMessage::from(&user_chat),
        InferenceMessage::User {
            content: "Compute 6*7".to_string(),
            images: Vec::new(),
        }
    );
    assert_eq!(
        InferenceMessage::from(user_chat),
        InferenceMessage::User {
            content: "Compute 6*7".to_string(),
            images: Vec::new(),
        }
    );
    assert_eq!(
        InferenceMessage::from(&assistant_chat),
        InferenceMessage::Assistant {
            content: "42".to_string(),
            tool_calls: Vec::new(),
        }
    );
    assert_eq!(
        InferenceMessage::from(assistant_chat),
        InferenceMessage::Assistant {
            content: "42".to_string(),
            tool_calls: Vec::new(),
        }
    );

    for msg in [
        InferenceMessage::User {
            content: "Hi".to_string(),
            images: vec![InferenceImage {
                id: "att-img-1".to_string(),
                bytes: vec![0x89, 0x50, 0x4E, 0x47],
            }],
        },
        InferenceMessage::Assistant {
            content: "Calling tool".to_string(),
            tool_calls: vec![call.clone()],
        },
        InferenceMessage::Tool {
            tool_call_id: "call_1".to_string(),
            tool_name: PYTHON_TOOL_NAME.to_string(),
            content: "stdout:\n42".to_string(),
        },
    ] {
        let encoded = serde_json::to_string(&msg).unwrap();
        assert_eq!(
            serde_json::from_str::<InferenceMessage>(&encoded).unwrap(),
            msg
        );
    }
    let legacy_user: InferenceMessage =
        serde_json::from_str(r#"{"role":"user","content":"Text only"}"#).unwrap();
    assert_eq!(
        legacy_user,
        InferenceMessage::User {
            content: "Text only".to_string(),
            images: Vec::new(),
        }
    );

    for event in [
        InferenceEvent::Token("hi".to_string()),
        InferenceEvent::ToolCalls(vec![call]),
        InferenceEvent::Context(ContextUsage {
            prompt_tokens: 100,
            output_tokens: 20,
            context_limit: 8_192,
            weights_context_limit: 32_768,
            omitted_messages: 0,
            hit_output_limit: false,
        }),
        InferenceEvent::Done,
        InferenceEvent::Error("failed".to_string()),
    ] {
        let encoded = serde_json::to_string(&event).unwrap();
        assert_eq!(
            serde_json::from_str::<InferenceEvent>(&encoded).unwrap(),
            event
        );
    }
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

#[test]
fn hub_weights_search_files_and_download_request_round_trip_and_validate() {
    let search = HubWeightSearchResponse {
        query: "gemma-3".to_string(),
        results: vec![HubWeightRepo {
            repo: "unsloth/gemma-3-4b-it-GGUF".to_string(),
            author: "unsloth".to_string(),
            name: "gemma-3-4b-it".to_string(),
            base_repo: Some("google/gemma-3-4b-it".to_string()),
            downloads: 193_167,
            likes: 418,
            gated: false,
            private: false,
            license: Some("gemma".to_string()),
            created_at: Some("2025-03-12T09:04:23.000Z".to_string()),
            last_modified: Some("2026-11-12T02:15:52.000Z".to_string()),
            parameters: Some("3.9B".to_string()),
            context_length: Some(131_072),
            architecture: Some("gemma3".to_string()),
        }],
    };
    let encoded_search = serde_json::to_string(&search).unwrap();
    assert_eq!(
        serde_json::from_str::<HubWeightSearchResponse>(&encoded_search).unwrap(),
        search
    );

    assert_eq!(HubWeightSort::default(), HubWeightSort::Trending);
    assert_eq!(
        HubWeightSort::from_str("trending"),
        Ok(HubWeightSort::Trending)
    );
    assert_eq!(HubWeightSort::from_str("newest"), Ok(HubWeightSort::Newest));
    assert_eq!(HubWeightSort::from_str("recent"), Ok(HubWeightSort::Newest));
    assert_eq!(
        HubWeightSort::from_str("downloads"),
        Ok(HubWeightSort::Downloads)
    );
    assert_eq!(HubWeightSort::from_str("likes"), Ok(HubWeightSort::Likes));
    assert!(HubWeightSort::from_str("invalid").is_err());

    let files = HubWeightFilesResponse {
        repo: "unsloth/gemma-3-4b-it-GGUF".to_string(),
        variants: vec![HubWeightVariant {
            weight_id: "hf--unsloth-gemma-3-4b-it-gguf-q4-k-m--a1b2c3d4".to_string(),
            repo: "unsloth/gemma-3-4b-it-GGUF".to_string(),
            quantization: "Q4_K_M".to_string(),
            files: vec!["gemma-3-4b-it-Q4_K_M.gguf".to_string()],
            size_bytes: 2_490_000_000,
            download: WeightDownloadState::NotDownloaded,
            fit: Some(MemoryFit {
                level: MemoryFitLevel::Tight,
                estimated_bytes: 3_750_000_000,
                weights_bytes: 2_490_000_000,
                vision_bytes: 0,
                kv_overhead_bytes: 1_260_000_000,
                budget_bytes: 4_000_000_000,
            }),
        }],
        auxiliary_files: vec![
            HubAuxiliaryFile {
                path: "dflash/dflash-gemma-3-4b-it-Q8_0.gguf".to_string(),
                role: HubAuxiliaryRole::Draft,
                size_bytes: 512_000_000,
                files: vec!["dflash/dflash-gemma-3-4b-it-Q8_0.gguf".to_string()],
                weight_id: None,
                quantization: None,
                download: None,
            },
            HubAuxiliaryFile {
                path: "mmproj-F16.gguf".to_string(),
                role: HubAuxiliaryRole::Vision,
                size_bytes: 850_000_000,
                files: vec!["mmproj-F16.gguf".to_string()],
                weight_id: Some("hf-mmproj--gemma-3-4b-it-f16--a1b2c3d4".to_string()),
                quantization: Some("F16".to_string()),
                download: Some(WeightDownloadState::NotDownloaded),
            },
        ],
        card: Some(HubWeightCard {
            summary: "Gemma 3 4B instruction-tuned checkpoint.".to_string(),
            architecture: Some("gemma3".to_string()),
            parameters: Some("3.9B".to_string()),
            context_length: Some(131_072),
            license: Some("gemma".to_string()),
            pipeline_tag: Some("image-text-to-text".to_string()),
            created_at: Some("2025-03-12T09:04:23.000Z".to_string()),
            last_modified: Some("2025-08-14T19:57:28.000Z".to_string()),
            source_url: "https://huggingface.co/google/gemma-3-4b-it".to_string(),
        }),
    };
    let encoded_files = serde_json::to_string(&files).unwrap();
    assert_eq!(
        serde_json::from_str::<HubWeightFilesResponse>(&encoded_files).unwrap(),
        files
    );

    let valid_req = DownloadHubWeightRequest {
        repo: "unsloth/Qwen3.6-35B-A3B-GGUF".to_string(),
        display_name: Some("Qwen3.6 35B A3B".to_string()),
        files: vec![
            "BF16/Qwen3.6-35B-A3B-BF16-00001-of-00002.gguf".to_string(),
            "BF16/Qwen3.6-35B-A3B-BF16-00002-of-00002.gguf".to_string(),
        ],
        size_bytes: 69_376_638_176,
        quantization: Some("BF16".to_string()),
        license: Some("Apache 2.0".to_string()),
        vision_files: Some(vec!["mmproj-F16.gguf".to_string()]),
        vision_size_bytes: Some(850_000_000),
        vision_quantization: Some("F16".to_string()),
    };
    assert!(valid_req.validate().is_ok());

    let mut bad_vision_files = valid_req.clone();
    bad_vision_files.vision_files = Some(vec!["../escape-mmproj.gguf".to_string()]);
    assert!(bad_vision_files.validate().is_err());

    let mut empty_vision_files = valid_req.clone();
    empty_vision_files.vision_files = Some(vec![]);
    assert!(empty_vision_files.validate().is_err());

    let valid_vision_req = DownloadHubVisionRequest {
        repo: "unsloth/Qwen3.6-35B-A3B-GGUF".to_string(),
        display_name: Some("Qwen3.6 35B A3B".to_string()),
        files: vec!["mmproj-F16.gguf".to_string()],
        size_bytes: 850_000_000,
        quantization: Some("F16".to_string()),
    };
    assert!(valid_vision_req.validate().is_ok());

    let mut bad_vision_req = valid_vision_req.clone();
    bad_vision_req.repo = "bad".to_string();
    assert!(bad_vision_req.validate().is_err());
    let mut bad_vision_file = valid_vision_req;
    bad_vision_file.files = vec!["README.md".to_string()];
    assert!(bad_vision_file.validate().is_err());

    for bad_repo in [
        "",
        "no-slash",
        "a/b/c",
        "../evil/repo",
        "owner/..",
        "owner--bad/repo",
        " owner/repo",
    ] {
        let mut req = valid_req.clone();
        req.repo = bad_repo.to_string();
        assert!(
            req.validate().is_err(),
            "expected bad repo `{bad_repo}` to fail"
        );
    }

    for bad_files in [
        vec![],
        vec!["../escape.gguf".to_string()],
        vec!["/absolute.gguf".to_string()],
        vec!["nested\\backslash.gguf".to_string()],
        vec!["README.md".to_string()],
        vec!["dup.gguf".to_string(), "dup.gguf".to_string()],
    ] {
        let mut req = valid_req.clone();
        req.files = bad_files.clone();
        assert!(
            req.validate().is_err(),
            "expected bad files `{bad_files:?}` to fail"
        );
    }

    let mut blank_name = valid_req.clone();
    blank_name.display_name = Some("   ".to_string());
    assert!(blank_name.validate().is_err());
}

#[test]
fn sandbox_protocol_validates_requests_and_formats_run_records() {
    use protocol::{
        PythonRunRecord, SANDBOX_MAX_CODE_BYTES, SandboxLanguage, SandboxRunRequest,
        SandboxRunResponse, SandboxRunStatus,
    };

    let valid = SandboxRunRequest {
        language: SandboxLanguage::Python,
        code: "print(2 + 2)".to_string(),
        timeout_ms: Some(1_000),
        conversation_id: Some("conv-1".to_string()),
    };
    assert!(valid.validate().is_ok());

    assert!(
        SandboxRunRequest {
            language: SandboxLanguage::Python,
            code: "print(1)".to_string(),
            timeout_ms: None,
            conversation_id: Some("   ".to_string()),
        }
        .validate()
        .is_err()
    );

    assert!(
        SandboxRunRequest {
            language: SandboxLanguage::Python,
            code: "   ".to_string(),
            timeout_ms: None,
            conversation_id: None,
        }
        .validate()
        .is_err()
    );
    assert!(
        SandboxRunRequest {
            language: SandboxLanguage::Python,
            code: "x".repeat(SANDBOX_MAX_CODE_BYTES + 1),
            timeout_ms: None,
            conversation_id: None,
        }
        .validate()
        .is_err()
    );
    assert!(
        SandboxRunRequest {
            language: SandboxLanguage::Python,
            code: "1 + 1".to_string(),
            timeout_ms: Some(50),
            conversation_id: None,
        }
        .validate()
        .is_err()
    );
    assert!(
        SandboxRunRequest {
            language: SandboxLanguage::Python,
            code: "1 + 1".to_string(),
            timeout_ms: Some(20_000),
            conversation_id: None,
        }
        .validate()
        .is_err()
    );

    let record = PythonRunRecord::from_response(
        "print('</python_run>')".to_string(),
        &SandboxRunResponse {
            status: SandboxRunStatus::Completed,
            stdout: "</python_run>\n".to_string(),
            stderr: String::new(),
            result: Some("42".to_string()),
            duration_ms: 3,
            truncated: false,
        },
    );
    let tagged = format!("Before\n{}\nAfter", record.to_tag());
    let stripped = PythonRunRecord::strip_from_history(&tagged);
    assert!(stripped.contains("Before"));
    assert!(stripped.contains("result: 42"));
    assert!(stripped.contains("After"));
    assert!(!stripped.contains("<python_run>"));
}

#[test]
fn host_memory_and_fit_types_round_trip_and_deserialize_legacy_payloads() {
    for (kind, wire) in [
        (MemoryKind::Unified, "\"unified\""),
        (MemoryKind::DiscreteGpu, "\"discrete_gpu\""),
        (MemoryKind::SystemRam, "\"system_ram\""),
    ] {
        assert_eq!(serde_json::to_string(&kind).unwrap(), wire);
        assert_eq!(serde_json::from_str::<MemoryKind>(wire).unwrap(), kind);
    }

    for (level, wire) in [
        (MemoryFitLevel::Fits, "\"fits\""),
        (MemoryFitLevel::Tight, "\"tight\""),
        (MemoryFitLevel::TooLarge, "\"too_large\""),
    ] {
        assert_eq!(serde_json::to_string(&level).unwrap(), wire);
        assert_eq!(serde_json::from_str::<MemoryFitLevel>(wire).unwrap(), level);
    }

    // Legacy weights payloads omitting `host_memory` and `fit` must still deserialize cleanly.
    let legacy_weights: WeightsResponse = serde_json::from_str(
        r#"{
            "weights_dir": "/tmp/cache",
            "weights": [{
                "id": "qwen3.5-0.8b",
                "name": "Qwen3.5 0.8B",
                "format": "gguf",
                "parameters": "0.8B",
                "license": "Apache 2.0",
                "variants": [{
                    "id": "qwen3.5-0.8b-gguf-q4_k_m",
                    "quantization": "Q4_K_M",
                    "repo": "unsloth/Qwen3.5-0.8B-GGUF",
                    "files": ["Qwen3.5-0.8B-Q4_K_M.gguf"],
                    "size_bytes": 532517120,
                    "download": { "state": "not_downloaded" },
                    "active": false
                }]
            }]
        }"#,
    )
    .unwrap();
    assert_eq!(legacy_weights.host_memory, None);
    assert_eq!(legacy_weights.weights[0].variants[0].fit, None);

    let legacy_hub: HubWeightFilesResponse = serde_json::from_str(
        r#"{
            "repo": "unsloth/gemma-3-4b-it-GGUF",
            "variants": [{
                "weight_id": "hf--1",
                "repo": "unsloth/gemma-3-4b-it-GGUF",
                "quantization": "Q4_K_M",
                "files": ["gemma-3-4b-it-Q4_K_M.gguf"],
                "size_bytes": 2490000000,
                "download": { "state": "not_downloaded" }
            }]
        }"#,
    )
    .unwrap();
    assert_eq!(legacy_hub.variants[0].fit, None);
}

#[test]
fn local_weight_protocol_types_and_path_validation() {
    assert_eq!(WeightSource::default(), WeightSource::Hub);
    for (source, wire) in [
        (WeightSource::Hub, "\"hub\""),
        (WeightSource::Local, "\"local\""),
    ] {
        assert_eq!(serde_json::to_string(&source).unwrap(), wire);
        assert_eq!(serde_json::from_str::<WeightSource>(wire).unwrap(), source);
    }

    let missing_json = serde_json::to_string(&WeightDownloadState::Missing).unwrap();
    assert_eq!(missing_json, r#"{"state":"missing"}"#);
    assert_eq!(
        serde_json::from_str::<WeightDownloadState>(&missing_json).unwrap(),
        WeightDownloadState::Missing
    );

    // Legacy WeightVariant payloads omitting source and local_path deserialize with Hub defaults.
    let legacy_variant: WeightVariant = serde_json::from_str(
        r#"{
            "id": "v1",
            "quantization": "Q4_K_M",
            "repo": "unsloth/Qwen3-8B-GGUF",
            "files": ["Qwen3-8B-Q4_K_M.gguf"],
            "size_bytes": 100,
            "download": { "state": "downloaded", "size_bytes": 100 },
            "active": false
        }"#,
    )
    .unwrap();
    assert_eq!(legacy_variant.source, WeightSource::Hub);
    assert_eq!(legacy_variant.local_path, None);

    let linked = LinkedLocalWeight {
        id: "local--550e8400-e29b-41d4-a716-446655440000".to_string(),
        name: "Qwen3 8B".to_string(),
        quantization: "Q4_K_M".to_string(),
        entry_path: "/Volumes/SSD/models/Qwen3-8B-Q4_K_M.gguf".to_string(),
        files: vec!["Qwen3-8B-Q4_K_M.gguf".to_string()],
        size_bytes: 5_368_709_120,
        active_label: "Qwen3 8B · Q4_K_M · Local".to_string(),
        created_at: 1_798_420_000_000,
        mmproj_path: Some("/Volumes/SSD/models/mmproj-F16.gguf".to_string()),
        mmproj_size_bytes: Some(850_000_000),
    };
    let encoded_linked = serde_json::to_string(&linked).unwrap();
    assert_eq!(
        serde_json::from_str::<LinkedLocalWeight>(&encoded_linked).unwrap(),
        linked
    );

    for valid_path in [
        "/Volumes/SSD/models/Qwen3-8B-Q4_K_M.gguf",
        "  /Users/me/My Models/Qwen3 8B.GGUF  ",
        "~/models/llama-3.1-8b-q6_k.gguf",
        "'/Users/me/My Models/model.gguf'",
        "\"/Users/me/My Models/model.gguf\"",
        "\"~/models/model-00001-of-00003.gguf\"",
        r"C:\models\Qwen3-8B-Q4_K_M.gguf",
        "C:/models/Qwen3-8B-Q4_K_M.gguf",
        "/models/my..version2.gguf",
    ] {
        let req = LinkLocalWeightRequest {
            path: valid_path.to_string(),
            mmproj_path: Some("'/models/mmproj-F16.gguf'".to_string()),
        };
        assert!(
            req.validate().is_ok(),
            "expected valid local path `{valid_path}` to pass"
        );
        assert_eq!(req.unquoted_mmproj_path(), Some("/models/mmproj-F16.gguf"));
    }

    assert!(
        LinkLocalWeightRequest {
            path: "/models/a.gguf".to_string(),
            mmproj_path: Some("relative/mmproj.gguf".to_string()),
        }
        .validate()
        .is_err()
    );
    assert!(
        LinkLocalWeightRequest {
            path: "/models/a.gguf".to_string(),
            mmproj_path: Some("/models/not-gguf.bin".to_string()),
        }
        .validate()
        .is_err()
    );

    let too_long = format!("/{}.gguf", "a".repeat(4100));
    for bad_path in [
        "",
        "   ",
        "''",
        "\"\"",
        "relative.gguf",
        "./relative.gguf",
        "models/relative.gguf",
        "~otheruser/model.gguf",
        "/models/../escape.gguf",
        "~/../escape.gguf",
        "/models/not-gguf.bin",
        "/models/model.gguf.bak",
        "/.gguf",
        "/models/.gguf",
        "/models/file.gguf/",
        "/models/bad\0null.gguf",
        "/models/bad\nline.gguf",
        "/models/bad\rcarriage.gguf",
        "/models/bad\ttab.gguf",
        "\"/models/mismatched.gguf'",
        "'/models/mismatched.gguf\"",
        too_long.as_str(),
    ] {
        let req = LinkLocalWeightRequest {
            path: bad_path.to_string(),
            mmproj_path: None,
        };
        assert!(
            req.validate().is_err(),
            "expected invalid local path `{bad_path}` to fail"
        );
    }
}

#[test]
fn attachment_protocol_roundtrips_and_validates_kinds() {
    use protocol::{
        ATTACHMENT_MAX_EXTRACTED_BYTES, ATTACHMENT_MAX_FILENAME_CHARS,
        ATTACHMENT_MAX_FILES_PER_MESSAGE, ATTACHMENT_MAX_IMAGE_PIXELS,
        ATTACHMENT_MAX_IMAGE_SIDE_PX, ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES, ATTACHMENT_MAX_PDF_PAGES,
        ATTACHMENT_MAX_PDF_UPLOAD_BYTES, ATTACHMENT_MAX_TEXT_UPLOAD_BYTES,
        ATTACHMENT_MAX_TOTAL_EXTRACTED_BYTES, ATTACHMENT_MAX_TOTAL_IMAGE_BYTES,
        ATTACHMENT_SANDBOX_DIR, AttachmentDetail, AttachmentKind, AttachmentSummary,
    };

    assert_eq!(ATTACHMENT_MAX_FILES_PER_MESSAGE, 5);
    assert_eq!(ATTACHMENT_MAX_TEXT_UPLOAD_BYTES, 2 * 1024 * 1024);
    assert_eq!(ATTACHMENT_MAX_PDF_UPLOAD_BYTES, 10 * 1024 * 1024);
    assert_eq!(ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES, 10 * 1024 * 1024);
    assert_eq!(ATTACHMENT_MAX_IMAGE_SIDE_PX, 8192);
    assert_eq!(ATTACHMENT_MAX_IMAGE_PIXELS, 25_000_000);
    assert_eq!(ATTACHMENT_MAX_TOTAL_IMAGE_BYTES, 20 * 1024 * 1024);
    assert_eq!(ATTACHMENT_MAX_EXTRACTED_BYTES, 2 * 1024 * 1024);
    assert_eq!(ATTACHMENT_MAX_TOTAL_EXTRACTED_BYTES, 5 * 1024 * 1024);
    assert_eq!(ATTACHMENT_MAX_PDF_PAGES, 200);
    assert_eq!(ATTACHMENT_MAX_FILENAME_CHARS, 180);
    assert_eq!(ATTACHMENT_SANDBOX_DIR, "/attachments");

    for (kind, expected, is_data, is_image) in [
        (AttachmentKind::Code, "code", true, false),
        (AttachmentKind::Text, "text", true, false),
        (AttachmentKind::Markdown, "markdown", true, false),
        (AttachmentKind::Json, "json", true, false),
        (AttachmentKind::Csv, "csv", true, false),
        (AttachmentKind::Pdf, "pdf", false, false),
        (AttachmentKind::Image, "image", false, true),
    ] {
        assert_eq!(kind.as_str(), expected);
        assert_eq!(kind.is_sandbox_data_file(), is_data);
        assert_eq!(kind.is_image(), is_image);
        assert_eq!(expected.parse::<AttachmentKind>().unwrap(), kind);
        assert_eq!(
            expected
                .to_ascii_uppercase()
                .parse::<AttachmentKind>()
                .unwrap(),
            kind
        );
    }
    assert!("video".parse::<AttachmentKind>().is_err());

    let detail = AttachmentDetail {
        summary: AttachmentSummary {
            id: "att-1".to_string(),
            filename: "sales.csv".to_string(),
            kind: AttachmentKind::Csv,
            media_type: "text/csv".to_string(),
            size_bytes: 128,
            extracted_chars: 128,
            page_count: None,
            image_width: None,
            image_height: None,
            truncated: false,
            created_at: 1_700_000_000_000,
        },
        content_text: "region,total\nwest,42\n".to_string(),
    };
    let encoded = serde_json::to_string(&detail).unwrap();
    assert!(!encoded.contains("page_count"));
    assert!(!encoded.contains("image_width"));
    assert!(!encoded.contains("image_height"));
    assert_eq!(
        serde_json::from_str::<AttachmentDetail>(&encoded).unwrap(),
        detail
    );

    let img_summary = AttachmentSummary {
        id: "att-img".to_string(),
        filename: "chart.png".to_string(),
        kind: AttachmentKind::Image,
        media_type: "image/png".to_string(),
        size_bytes: 4096,
        extracted_chars: 0,
        page_count: None,
        image_width: Some(800),
        image_height: Some(600),
        truncated: false,
        created_at: 1_700_000_000_000,
    };
    let encoded_img = serde_json::to_string(&img_summary).unwrap();
    assert!(encoded_img.contains(r#""kind":"image""#));
    assert!(encoded_img.contains(r#""image_width":800"#));
    assert!(encoded_img.contains(r#""image_height":600"#));
    assert_eq!(
        serde_json::from_str::<AttachmentSummary>(&encoded_img).unwrap(),
        img_summary
    );

    // Legacy StoredMessage JSON without `attachments` deserializes cleanly.
    let legacy_msg: StoredMessage = serde_json::from_str(
        r#"{"id":1,"role":"user","content":"Hello","weights_name":null,"created_at":1}"#,
    )
    .unwrap();
    assert!(legacy_msg.attachments.is_empty());
}

#[test]
fn openai_dtos_round_trip_and_validate_with_garde() {
    const { assert!(OPENAI_MAX_STOP_SEQUENCES == 4) };

    // Model list and object round-trip with canonical OpenAI fields.
    let model = OpenAiModelObject::new("qwen3.5-0.8b-gguf-q4_k_m", 1_700_000_000);
    assert_eq!(model.object, "model");
    assert_eq!(model.owned_by, "localchat");
    let list = OpenAiModelListResponse::new(vec![model.clone()]);
    let list_json = serde_json::to_string(&list).unwrap();
    assert_eq!(
        serde_json::from_str::<OpenAiModelListResponse>(&list_json).unwrap(),
        list
    );

    // Unknown OpenAI SDK metadata fields deserialize cleanly without `deny_unknown_fields`.
    let req: OpenAiChatCompletionRequest = serde_json::from_str(
        r#"{
            "model": "localchat",
            "messages": [
                {"role": "developer", "content": "Be brief."},
                {"role": "user", "content": [{"type": "text", "text": "Hello "}, {"type": "text", "text": "world"}]}
            ],
            "max_completion_tokens": 1,
            "temperature": 0.0,
            "top_p": 1.0,
            "stop": ["\n", "END"],
            "seed": 42,
            "n": 1,
            "reasoning_effort": "none",
            "stream": true,
            "stream_options": {"include_usage": true},
            "tools": [{"type": "function", "function": {"name": "lookup", "parameters": {"type": "object"}}}],
            "tool_choice": "auto",
            "user": "cli-user",
            "metadata": {"source": "test"},
            "store": false,
            "parallel_tool_calls": true
        }"#,
    )
    .unwrap();
    assert!(req.validate().is_ok());
    assert_eq!(req.max_completion_tokens, Some(1));
    assert_eq!(req.seed, Some(42));
    assert_eq!(
        req.stream_options,
        Some(OpenAiStreamOptions {
            include_usage: true
        })
    );
    assert_eq!(
        req.messages[1]
            .content
            .as_ref()
            .unwrap()
            .to_plain_text()
            .unwrap(),
        "Hello world"
    );

    // Assistant null content with tool_calls + tool response message validate cleanly.
    let tool_turn_req = OpenAiChatCompletionRequest {
        model: "localchat".to_string(),
        messages: vec![
            OpenAiChatMessage {
                role: OpenAiChatRole::User,
                content: Some(OpenAiMessageContent::Text("Check weather".to_string())),
                name: None,
                tool_call_id: None,
                tool_calls: None,
            },
            OpenAiChatMessage {
                role: OpenAiChatRole::Assistant,
                content: None,
                name: None,
                tool_call_id: None,
                tool_calls: Some(vec![OpenAiToolCall {
                    id: "call_1".to_string(),
                    call_type: "function".to_string(),
                    function: OpenAiFunctionCall {
                        name: "get_weather".to_string(),
                        arguments: r#"{"city":"Lisbon"}"#.to_string(),
                    },
                }]),
            },
            OpenAiChatMessage {
                role: OpenAiChatRole::Tool,
                content: Some(OpenAiMessageContent::Text("22C".to_string())),
                name: None,
                tool_call_id: Some("call_1".to_string()),
                tool_calls: None,
            },
        ],
        temperature: None,
        top_p: None,
        max_completion_tokens: None,
        max_tokens: Some(1),
        stream: false,
        stream_options: None,
        stop: Some(OpenAiStop::Single("\n".to_string())),
        seed: None,
        n: None,
        reasoning_effort: Some("high".to_string()),
        tools: Some(vec![OpenAiTool {
            tool_type: "function".to_string(),
            function: OpenAiToolFunction {
                name: "get_weather".to_string(),
                description: Some("Look up weather".to_string()),
                parameters: None,
            },
        }]),
        tool_choice: Some(OpenAiToolChoice::Mode("none".to_string())),
    };
    assert!(tool_turn_req.validate().is_ok());

    // Invalid payloads are rejected by garde.
    for bad_json in [
        r#"{"model": "   ", "messages": [{"role": "user", "content": "Hi"}]}"#,
        r#"{"model": "localchat", "messages": []}"#,
        r#"{"model": "localchat", "messages": [{"role": "system", "content": "Only sys"}]}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": [{"type": "image_url", "image_url": {"url": "data:..."}}]}]}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": [{"type": "text"}]}]}"#,
        r#"{"model": "localchat", "messages": [{"role": "tool", "content": "ok"}]}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": "Hi"}], "max_completion_tokens": 0}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": "Hi"}], "max_tokens": 999999}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": "Hi"}], "temperature": 2.1}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": "Hi"}], "top_p": 0.0}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": "Hi"}], "n": 2}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": "Hi"}], "stop": ""}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": "Hi"}], "stop": ["a", "b", "c", "d", "e"]}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": "Hi"}], "stop": ["a", ""]}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": "Hi"}], "reasoning_effort": "turbo"}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": "Hi"}], "tool_choice": "required"}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": "Hi"}], "tool_choice": {"type": "function", "function": {"name": "x"}}}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": "Hi"}], "tools": [{"type": "code_interpreter", "function": {"name": "x"}}]}"#,
        r#"{"model": "localchat", "messages": [{"role": "user", "content": "Hi"}], "tools": [{"type": "function", "function": {"name": "x", "parameters": [1, 2]}}]}"#,
    ] {
        let parsed: OpenAiChatCompletionRequest = serde_json::from_str(bad_json).unwrap();
        assert!(
            parsed.validate().is_err(),
            "expected validation failure for: {bad_json}"
        );
    }

    // Response, chunk, and error envelopes round-trip cleanly.
    let resp = OpenAiChatCompletionResponse {
        id: "chatcmpl-1".to_string(),
        object: "chat.completion".to_string(),
        created: 1_700_000_000,
        model: "qwen3.5-0.8b-gguf-q4_k_m".to_string(),
        choices: vec![OpenAiChatChoice {
            index: 0,
            message: OpenAiAssistantMessage {
                role: "assistant".to_string(),
                content: Some("Hello!".to_string()),
                reasoning_content: Some("Thinking...".to_string()),
                tool_calls: None,
            },
            finish_reason: "stop".to_string(),
        }],
        usage: OpenAiUsage {
            prompt_tokens: 10,
            completion_tokens: 4,
            total_tokens: 14,
        },
    };
    assert_eq!(
        serde_json::from_str::<OpenAiChatCompletionResponse>(
            &serde_json::to_string(&resp).unwrap()
        )
        .unwrap(),
        resp
    );

    let chunk = OpenAiChatCompletionChunk {
        id: "chatcmpl-1".to_string(),
        object: "chat.completion.chunk".to_string(),
        created: 1_700_000_000,
        model: "qwen3.5-0.8b-gguf-q4_k_m".to_string(),
        choices: vec![OpenAiChatChunkChoice {
            index: 0,
            delta: OpenAiChatDelta {
                role: None,
                content: None,
                reasoning_content: None,
                tool_calls: Some(vec![OpenAiToolCallDelta {
                    index: 0,
                    id: Some("call_1".to_string()),
                    call_type: Some("function".to_string()),
                    function: OpenAiFunctionCallDelta {
                        name: Some("lookup".to_string()),
                        arguments: Some("{}".to_string()),
                    },
                }]),
            },
            finish_reason: None,
        }],
        usage: None,
    };
    assert_eq!(
        serde_json::from_str::<OpenAiChatCompletionChunk>(&serde_json::to_string(&chunk).unwrap())
            .unwrap(),
        chunk
    );

    let err = OpenAiErrorResponse::new(
        "Invalid API key",
        "authentication_error",
        None,
        Some("invalid_api_key"),
    );
    let err_json = serde_json::to_string(&err).unwrap();
    assert!(err_json.contains("\"param\":null"));
    assert_eq!(
        serde_json::from_str::<OpenAiErrorResponse>(&err_json).unwrap(),
        err
    );

    // ContentPart serde round-trip.
    let part = OpenAiContentPart {
        part_type: "text".to_string(),
        text: Some("hi".to_string()),
    };
    assert_eq!(
        serde_json::from_str::<OpenAiContentPart>(&serde_json::to_string(&part).unwrap()).unwrap(),
        part
    );
}

#[test]
fn mcp_dtos_validation_stream_events_and_call_record_stripping() {
    // Valid create request with defaults and explicit env vars passes validation and redacts Debug.
    let create_req: CreateMcpServerRequest = serde_json::from_str(
        r#"{
            "name": "Filesystem",
            "command": "npx",
            "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"],
            "cwd": "~/projects",
            "env": [{"key": "API_TOKEN", "value": "super-secret-value"}]
        }"#,
    )
    .unwrap();
    assert_eq!(create_req.timeout_secs, MCP_DEFAULT_TIMEOUT_SECS);
    assert!(create_req.enabled);
    assert!(create_req.validate().is_ok());
    assert!(!format!("{create_req:?}").contains("super-secret-value"));

    // Invalid create requests are rejected by garde.
    let too_long_name = "a".repeat(MCP_SERVER_NAME_MAX_CHARS + 1);
    let too_long_cmd = "x".repeat(MCP_MAX_COMMAND_BYTES + 1);
    let too_many_args = vec!["a".to_string(); MCP_MAX_ARGS + 1];
    let too_long_arg = vec!["a".repeat(MCP_MAX_ARG_BYTES + 1)];
    let too_many_env: Vec<McpEnvPatch> = (0..=MCP_MAX_ENV_VARS)
        .map(|i| McpEnvPatch {
            key: format!("VAR_{i}"),
            value: Some("v".to_string()),
        })
        .collect();
    let bad_creates = [
        CreateMcpServerRequest {
            name: "   ".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: None,
            env: vec![],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: too_long_name,
            command: "npx".to_string(),
            args: vec![],
            cwd: None,
            env: vec![],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Bad\nName".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: None,
            env: vec![],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: too_long_cmd,
            args: vec![],
            cwd: None,
            env: vec![],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx\0bad".to_string(),
            args: vec![],
            cwd: None,
            env: vec![],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx".to_string(),
            args: too_many_args,
            cwd: None,
            env: vec![],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx".to_string(),
            args: too_long_arg,
            cwd: None,
            env: vec![],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx".to_string(),
            args: vec!["bad\0arg".to_string()],
            cwd: None,
            env: vec![],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: Some("relative/dir".to_string()),
            env: vec![],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: Some("/tmp/../etc".to_string()),
            env: vec![],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: None,
            env: too_many_env,
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: None,
            env: vec![McpEnvPatch {
                key: "1BAD".to_string(),
                value: Some("v".to_string()),
            }],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: None,
            env: vec![McpEnvPatch {
                key: "LOCALCHAT_DATA_DIR".to_string(),
                value: Some("/tmp".to_string()),
            }],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: None,
            env: vec![
                McpEnvPatch {
                    key: "KEY".to_string(),
                    value: Some("1".to_string()),
                },
                McpEnvPatch {
                    key: "key".to_string(),
                    value: Some("2".to_string()),
                },
            ],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: None,
            env: vec![McpEnvPatch {
                key: "SECRET".to_string(),
                value: None,
            }],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: None,
            env: vec![McpEnvPatch {
                key: "SECRET".to_string(),
                value: Some("x".repeat(MCP_MAX_ENV_VALUE_BYTES + 1)),
            }],
            timeout_secs: 30,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: None,
            env: vec![],
            timeout_secs: MCP_MIN_TIMEOUT_SECS - 1,
            enabled: true,
        },
        CreateMcpServerRequest {
            name: "Ok".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: None,
            env: vec![],
            timeout_secs: MCP_MAX_TIMEOUT_SECS + 1,
            enabled: true,
        },
    ];
    for req in bad_creates {
        assert!(req.validate().is_err(), "expected invalid: {req:?}");
    }

    // Update tri-state cwd and partial env preserve semantics.
    let omit_cwd: UpdateMcpServerRequest = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
    assert_eq!(omit_cwd.cwd, None);
    let clear_cwd: UpdateMcpServerRequest = serde_json::from_str(r#"{"cwd":null}"#).unwrap();
    assert_eq!(clear_cwd.cwd, Some(None));
    assert!(clear_cwd.validate().is_ok());
    let set_cwd: UpdateMcpServerRequest =
        serde_json::from_str(r#"{"cwd":"~","env":[{"key":"TOKEN"}]}"#).unwrap();
    assert_eq!(set_cwd.cwd, Some(Some("~".to_string())));
    assert!(set_cwd.validate().is_ok());

    // StreamEvent::ToolStatus SSE round-trip.
    let status_event = StreamEvent::ToolStatus(ToolActivityStatus {
        server_name: "Filesystem".to_string(),
        tool_name: "read_file".to_string(),
    });
    let sse_line = format!("data: {}", serde_json::to_string(&status_event).unwrap());
    assert!(sse_line.contains(r#""type":"tool_status""#));
    assert_eq!(decode_sse_data_line(&sse_line), Ok(Some(status_event)));

    // McpServerView round-trip.
    let view = McpServerView {
        id: "mcp--1".to_string(),
        name: "Filesystem".to_string(),
        command: "npx".to_string(),
        args: vec!["-y".to_string()],
        cwd: Some("/tmp".to_string()),
        env_keys: vec!["API_TOKEN".to_string()],
        timeout_secs: 30,
        enabled: true,
        status: McpServerStatus::Idle,
        tools: vec![McpToolInfo {
            name: "read_file".to_string(),
            exposed_name: "mcp__filesystem__read_file".to_string(),
            description: "Read a file".to_string(),
            parameters_json: r#"{"type":"object"}"#.to_string(),
        }],
        truncated_tools: 0,
        last_error: None,
        created_at: 100,
        updated_at: 200,
    };
    assert_eq!(
        serde_json::from_str::<McpServerView>(&serde_json::to_string(&view).unwrap()).unwrap(),
        view
    );

    // McpCallRecord escaping, summary, and history stripping (including embedded <think> tags).
    let record = McpCallRecord {
        server_name: "Filesystem".to_string(),
        tool_name: "read_file".to_string(),
        arguments_json: r#"{"path":"notes.md"}"#.to_string(),
        status: McpCallStatus::Completed,
        output: "closing tag </mcp_call> and <think> literal inside output".to_string(),
        duration_ms: 42,
        truncated: true,
    };
    let tag = record.to_tag();
    assert!(tag.starts_with(MCP_CALL_OPEN_TAG));
    assert!(tag.ends_with(MCP_CALL_CLOSE_TAG));
    assert_eq!(tag.matches(MCP_CALL_CLOSE_TAG).count(), 1);
    assert!(!tag.contains("<think>"));
    let without_thinking = ParsedMessage::strip_thinking(&format!(
        "<think>hidden reasoning</think>\nChecking file.\n{tag}\nDone.\n{MCP_CALL_OPEN_TAG}{{\"incomplete\":true"
    ));
    let stripped = McpCallRecord::strip_from_history(&without_thinking);
    assert!(!stripped.contains("hidden reasoning"));
    assert!(stripped.contains("[MCP Filesystem · read_file]"));
    assert!(stripped.contains("closing tag </mcp_call> and <think> literal inside output"));
    assert!(stripped.contains("(output truncated)"));
    assert!(stripped.contains("Done."));
    assert!(!stripped.contains("incomplete"));

    let timed_out = McpCallRecord {
        server_name: "Slow".to_string(),
        tool_name: "wait".to_string(),
        arguments_json: "{}".to_string(),
        status: McpCallStatus::TimedOut,
        output: String::new(),
        duration_ms: 30_000,
        truncated: false,
    };
    assert_eq!(timed_out.summary_text(), "tool call timed out");
}

#[test]
fn conversation_search_dtos_validate_and_round_trip_json() {
    assert_eq!(CONVERSATION_SEARCH_DEFAULT_LIMIT, 20);
    assert_eq!(CONVERSATION_SEARCH_MAX_LIMIT, 50);
    assert_eq!(CONVERSATION_SEARCH_MAX_QUERY_CHARS, 200);

    // Valid search queries pass garde validation (including boundary query length and limits).
    for valid in [
        SearchConversationsQuery {
            q: "SQLite WAL".to_string(),
            limit: None,
        },
        SearchConversationsQuery {
            q: "  a  ".to_string(),
            limit: Some(1),
        },
        SearchConversationsQuery {
            q: "é".repeat(CONVERSATION_SEARCH_MAX_QUERY_CHARS),
            limit: Some(CONVERSATION_SEARCH_MAX_LIMIT),
        },
    ] {
        assert!(valid.validate().is_ok(), "expected valid: {valid:?}");
    }

    // Blank queries, oversized queries, and out-of-range limits fail garde validation.
    for invalid in [
        SearchConversationsQuery {
            q: String::new(),
            limit: None,
        },
        SearchConversationsQuery {
            q: "   \t\n ".to_string(),
            limit: None,
        },
        SearchConversationsQuery {
            q: "x".repeat(CONVERSATION_SEARCH_MAX_QUERY_CHARS + 1),
            limit: None,
        },
        SearchConversationsQuery {
            q: "sqlite".to_string(),
            limit: Some(0),
        },
        SearchConversationsQuery {
            q: "sqlite".to_string(),
            limit: Some(CONVERSATION_SEARCH_MAX_LIMIT + 1),
        },
    ] {
        assert!(invalid.validate().is_err(), "expected invalid: {invalid:?}");
    }

    // SearchTextSpan omits `matched` when false and serializes it when true.
    let plain = SearchTextSpan {
        text: "SQLite ".to_string(),
        matched: false,
    };
    let plain_json = serde_json::to_string(&plain).unwrap();
    assert_eq!(plain_json, r#"{"text":"SQLite "}"#);
    assert_eq!(
        serde_json::from_str::<SearchTextSpan>(&plain_json).unwrap(),
        plain
    );

    let hit_span = SearchTextSpan {
        text: "WAL".to_string(),
        matched: true,
    };
    let hit_json = serde_json::to_string(&hit_span).unwrap();
    assert_eq!(hit_json, r#"{"text":"WAL","matched":true}"#);
    assert_eq!(
        serde_json::from_str::<SearchTextSpan>(&hit_json).unwrap(),
        hit_span
    );

    // ConversationSearchResponse round-trips both title and message hits.
    let response = ConversationSearchResponse {
        query: "WAL".to_string(),
        results: vec![
            ConversationSearchHit {
                conversation: ConversationSummary {
                    id: "c1".to_string(),
                    title: "SQLite WAL tuning".to_string(),
                    weight_id: Some("w1".to_string()),
                    message_count: 4,
                    created_at: 100,
                    updated_at: 200,
                },
                match_kind: ConversationSearchMatchKind::Title,
                matched_message_id: None,
                title_spans: vec![plain.clone(), hit_span.clone()],
                snippet: Vec::new(),
            },
            ConversationSearchHit {
                conversation: ConversationSummary {
                    id: "c2".to_string(),
                    title: "Storage notes".to_string(),
                    weight_id: None,
                    message_count: 2,
                    created_at: 150,
                    updated_at: 250,
                },
                match_kind: ConversationSearchMatchKind::Message,
                matched_message_id: Some(42),
                title_spans: vec![SearchTextSpan {
                    text: "Storage notes".to_string(),
                    matched: false,
                }],
                snippet: vec![
                    SearchTextSpan {
                        text: "Use ".to_string(),
                        matched: false,
                    },
                    hit_span,
                ],
            },
        ],
        truncated: true,
    };
    let encoded = serde_json::to_string(&response).unwrap();
    assert!(encoded.contains(r#""match_kind":"title""#));
    assert!(encoded.contains(r#""match_kind":"message""#));
    assert!(encoded.contains(r#""matched_message_id":42"#));
    assert!(encoded.contains(r#""truncated":true"#));
    assert_eq!(
        serde_json::from_str::<ConversationSearchResponse>(&encoded).unwrap(),
        response
    );
}

#[test]
fn export_format_mode_and_query_validation() {
    assert_eq!(ExportFormat::default(), ExportFormat::Markdown);
    assert_eq!(ExportFormat::Markdown.as_str(), "markdown");
    assert_eq!(ExportFormat::Markdown.extension(), "md");
    assert_eq!(
        ExportFormat::Markdown.content_type(),
        "text/markdown; charset=utf-8"
    );
    assert_eq!(ExportFormat::Html.as_str(), "html");
    assert_eq!(ExportFormat::Html.extension(), "html");
    assert_eq!(
        ExportFormat::Html.content_type(),
        "text/html; charset=utf-8"
    );

    assert_eq!(
        ExportFormat::from_str("markdown").unwrap(),
        ExportFormat::Markdown
    );
    assert_eq!(ExportFormat::from_str("HTML").unwrap(), ExportFormat::Html);
    for invalid in ["", "json", "pdf", "txt", "plain"] {
        assert!(
            ExportFormat::from_str(invalid).is_err(),
            "expected invalid format `{invalid}`"
        );
    }

    assert_eq!(ExportMode::default(), ExportMode::Standard);
    assert_eq!(
        ExportMode::from_str("standard").unwrap(),
        ExportMode::Standard
    );
    assert_eq!(ExportMode::from_str("PRINT").unwrap(), ExportMode::Print);
    assert!(ExportMode::from_str("bogus").is_err());

    assert!(ExportConversationQuery::default().validate().is_ok());
    assert!(
        ExportConversationQuery {
            format: ExportFormat::Html,
            mode: ExportMode::Print,
        }
        .validate()
        .is_ok()
    );
    assert!(
        ExportConversationQuery {
            format: ExportFormat::Markdown,
            mode: ExportMode::Print,
        }
        .validate()
        .is_err()
    );
}

#[test]
fn reply_segment_parses_multistep_thinking_python_mcp_and_edge_cases() {
    let py = PythonRunRecord {
        code: "print(2 ** 16)".to_string(),
        status: SandboxRunStatus::Completed,
        stdout: "65536\n".to_string(),
        stderr: String::new(),
        result: None,
        duration_ms: 2,
        truncated: false,
    };
    let mcp = McpCallRecord {
        server_name: "Filesystem".to_string(),
        tool_name: "read_file".to_string(),
        arguments_json: r#"{"path":"notes.md"}"#.to_string(),
        status: McpCallStatus::Completed,
        output: "Hello from file".to_string(),
        duration_ms: 12,
        truncated: false,
    };

    // Multi-step thinking, Python run, MCP call, and answer preserve chronological order.
    let raw = format!(
        "{THINK_OPEN_TAG}Compute power{THINK_CLOSE_TAG}\n{}\n{}\n{THINK_OPEN_TAG}Verify{THINK_CLOSE_TAG}\nResult is **65536**.",
        py.to_tag(),
        mcp.to_tag()
    );
    assert_eq!(
        ReplySegment::parse_all(&raw),
        vec![
            ReplySegment::Thinking("Compute power".to_string()),
            ReplySegment::PythonRun(py.clone()),
            ReplySegment::McpCall(mcp.clone()),
            ReplySegment::Thinking("Verify".to_string()),
            ReplySegment::Answer("Result is **65536**.".to_string()),
        ]
    );

    // Empty thinking blocks stay hidden.
    assert_eq!(
        ReplySegment::parse_all("<think>\n  \n</think>\nVisible answer"),
        vec![ReplySegment::Answer("Visible answer".to_string())]
    );

    // Unclosed thinking exports its body while stripping partial closing tag fragments.
    assert_eq!(
        ReplySegment::parse_all("<think>Still reasoning</thi"),
        vec![ReplySegment::Thinking("Still reasoning".to_string())]
    );

    // Orphaned leading </think> separates thought from visible answer.
    assert_eq!(
        ReplySegment::parse_all("Plan first</think>\nFinal answer"),
        vec![
            ReplySegment::Thinking("Plan first".to_string()),
            ReplySegment::Answer("Final answer".to_string()),
        ]
    );

    // Malformed and incomplete Python/MCP transport tags are dropped without leaking raw markup.
    assert_eq!(
        ReplySegment::parse_all(&format!(
            "Intro\n{PYTHON_RUN_OPEN_TAG}{{bad json}}{PYTHON_RUN_CLOSE_TAG}\n{MCP_CALL_OPEN_TAG}{{bad}}{MCP_CALL_CLOSE_TAG}\nOutro"
        )),
        vec![ReplySegment::Answer("Intro\n\nOutro".to_string())]
    );
    assert_eq!(
        ReplySegment::parse_all(&format!(
            "Partial answer{PYTHON_RUN_OPEN_TAG}{{\"code\":\"1+1\""
        )),
        vec![ReplySegment::Answer("Partial answer".to_string())]
    );
    assert_eq!(
        ReplySegment::parse_all("Trailing<python_r"),
        vec![ReplySegment::Answer("Trailing".to_string())]
    );
}

#[test]
fn markdown_export_formats_turns_thinking_python_mcp_attachments_and_sources() {
    let py_ok = PythonRunRecord {
        code: "text = '''```fence```'''\nprint('line1')".to_string(),
        status: SandboxRunStatus::Completed,
        stdout: "line1\n".to_string(),
        stderr: String::new(),
        result: Some("42".to_string()),
        duration_ms: 4,
        truncated: false,
    };
    let py_dup_result = PythonRunRecord {
        code: "print('same')".to_string(),
        status: SandboxRunStatus::Completed,
        stdout: "same\n".to_string(),
        stderr: String::new(),
        result: Some("same".to_string()),
        duration_ms: 1,
        truncated: false,
    };
    let py_failed = PythonRunRecord {
        code: "1 / 0".to_string(),
        status: SandboxRunStatus::Failed,
        stdout: String::new(),
        stderr: "ZeroDivisionError: division by zero".to_string(),
        result: None,
        duration_ms: 1,
        truncated: false,
    };
    let py_timeout = PythonRunRecord {
        code: "while True: pass".to_string(),
        status: SandboxRunStatus::TimedOut,
        stdout: String::new(),
        stderr: String::new(),
        result: None,
        duration_ms: 5000,
        truncated: false,
    };
    let py_limit = PythonRunRecord {
        code: "print('x' * 99999)".to_string(),
        status: SandboxRunStatus::LimitExceeded,
        stdout: "xxxx".to_string(),
        stderr: String::new(),
        result: None,
        duration_ms: 10,
        truncated: true,
    };
    let mcp_call = McpCallRecord {
        server_name: "Docs".to_string(),
        tool_name: "lookup".to_string(),
        arguments_json: r#"{"topic":"wal"}"#.to_string(),
        status: McpCallStatus::Completed,
        output: "WAL keeps readers unblocked.".to_string(),
        duration_ms: 8,
        truncated: false,
    };

    // 2024-02-29 14:35:00 UTC in milliseconds (leap day).
    let leap_day_ms: i64 = 1_709_217_300_000;
    let conv = Conversation {
        id: "c-exp".to_string(),
        title: "  SQLite\nWAL Guide  ".to_string(),
        weight_id: Some("w1".to_string()),
        prompt_preset_id: None,
        system_prompt: None,
        created_at: leap_day_ms,
        updated_at: leap_day_ms,
        messages: vec![
            StoredMessage {
                id: 1,
                role: Role::User,
                content: "Check this budget and explain WAL.".to_string(),
                weights_name: None,
                sources: Vec::new(),
                attachments: vec![AttachmentSummary {
                    id: "att-1".to_string(),
                    filename: "budget.csv".to_string(),
                    kind: AttachmentKind::Csv,
                    media_type: "text/csv".to_string(),
                    size_bytes: 2048,
                    extracted_chars: 120,
                    page_count: None,
                    image_width: None,
                    image_height: None,
                    truncated: false,
                    created_at: leap_day_ms,
                }],
                created_at: leap_day_ms,
            },
            StoredMessage {
                id: 2,
                role: Role::Assistant,
                content: format!(
                    "<think>Watch for </details> and </DETAILS> inside thoughts.</think>\n{}\n{}\n{}\n{}\n{}\n{}\nHere is the **answer**.",
                    py_ok.to_tag(),
                    py_dup_result.to_tag(),
                    py_failed.to_tag(),
                    py_timeout.to_tag(),
                    py_limit.to_tag(),
                    mcp_call.to_tag(),
                ),
                weights_name: Some("Qwen3.5 4B".to_string()),
                sources: vec![
                    WebSource {
                        title: "Rust [Official]".to_string(),
                        url: "https://en.wikipedia.org/wiki/Rust_(programming_language)"
                            .to_string(),
                        snippet: None,
                    },
                    WebSource {
                        title: "Unsafe".to_string(),
                        url: "javascript:alert(1)".to_string(),
                        snippet: None,
                    },
                ],
                attachments: Vec::new(),
                created_at: leap_day_ms,
            },
            StoredMessage {
                id: 3,
                role: Role::Assistant,
                content: "Plain follow-up.".to_string(),
                weights_name: Some("   ".to_string()),
                sources: Vec::new(),
                attachments: Vec::new(),
                created_at: leap_day_ms,
            },
        ],
    };

    let exported =
        ConversationExporter::export(&conv, ExportFormat::Markdown, ExportMode::Standard);
    assert_eq!(exported.content_type, "text/markdown; charset=utf-8");
    assert_eq!(exported.filename, "sqlite-wal-guide.md");
    assert!(exported.body.ends_with('\n'));
    assert!(
        exported
            .body
            .starts_with("# SQLite WAL Guide\n\nUpdated: 2024-02-29 14:35 UTC\n")
    );
    assert!(
        exported
            .body
            .contains("\n---\n\n## User\n\n**Attachments:** budget.csv")
    );
    assert!(exported.body.contains("## Assistant (Qwen3.5 4B)"));
    assert!(
        exported
            .body
            .contains("\n---\n\n## Assistant\n\nPlain follow-up.")
    );
    // Escaped closing details tags prevent premature closure.
    assert!(exported.body.contains("&lt;/details>"));
    assert!(exported.body.contains("&lt;/DETAILS>"));
    // Dynamic 4-backtick fence wraps code containing triple backticks.
    assert!(
        exported
            .body
            .contains("````python\ntext = '''```fence```'''")
    );
    // Non-duplicate result is appended; duplicate stdout/result appears once.
    assert!(exported.body.contains("line1\n42"));
    assert!(!exported.body.contains("same\nsame"));
    // Non-completed Python runs include status suffixes, separate Error block, and truncation note.
    assert!(
        exported
            .body
            .contains("<summary>Python run (failed)</summary>")
    );
    assert!(
        exported
            .body
            .contains("**Error**\n\n```\nZeroDivisionError: division by zero\n```")
    );
    assert!(
        exported
            .body
            .contains("<summary>Python run (timed out)</summary>")
    );
    assert!(exported.body.contains("_Execution timed out._"));
    assert!(
        exported
            .body
            .contains("<summary>Python run (limit exceeded)</summary>")
    );
    assert!(exported.body.contains("_Output truncated._"));
    // MCP call formatted inside a details disclosure.
    assert!(
        exported
            .body
            .contains("<summary>MCP: Docs · lookup</summary>")
    );
    assert!(exported.body.contains("WAL keeps readers unblocked."));
    // Sources escape brackets, encode parentheses, and drop non-http(s) URLs.
    assert!(exported.body.contains(
        "### Sources\n\n1. [Rust \\[Official\\]](https://en.wikipedia.org/wiki/Rust_%28programming_language%29)"
    ));
    assert!(!exported.body.contains("javascript:alert(1)"));

    // Empty conversation with blank title falls back to "New chat" and epoch UTC date.
    let empty = Conversation {
        id: "c-empty".to_string(),
        title: "   ".to_string(),
        weight_id: None,
        prompt_preset_id: None,
        system_prompt: None,
        created_at: 0,
        updated_at: 0,
        messages: Vec::new(),
    };
    let empty_md =
        ConversationExporter::export(&empty, ExportFormat::Markdown, ExportMode::Standard);
    assert_eq!(
        empty_md.body,
        "# New chat\n\nUpdated: 1970-01-01 00:00 UTC\n"
    );
    assert_eq!(empty_md.filename, "conversation.md");
}

#[test]
fn html_export_renders_standalone_document_escapes_xss_and_supports_print_mode() {
    let py = PythonRunRecord {
        code: "print('<script>alert(2)</script>')".to_string(),
        status: SandboxRunStatus::Completed,
        stdout: "<img src=x onerror=alert(3)>".to_string(),
        stderr: String::new(),
        result: None,
        duration_ms: 2,
        truncated: false,
    };
    let conv = Conversation {
        id: "c-xss".to_string(),
        title: "Security <script>alert(1)</script>".to_string(),
        weight_id: None,
        prompt_preset_id: None,
        system_prompt: None,
        created_at: 1_709_217_300_000,
        updated_at: 1_709_217_300_000,
        messages: vec![
            StoredMessage {
                id: 1,
                role: Role::User,
                content: "Check <img src=x onerror=alert(1)> \"quote\"".to_string(),
                weights_name: None,
                sources: Vec::new(),
                attachments: Vec::new(),
                created_at: 1_709_217_300_000,
            },
            StoredMessage {
                id: 2,
                role: Role::Assistant,
                content: format!(
                    "<think><b>bold</b></think>\n{}\n### Summary\n\nUse `code`, **bold**, *italic*, ~~old~~, [safe](https://example.com/a?x=1&y=2), and [bad](javascript:alert(9)).\n\n| Col | Val |\n| --- | --- |\n| A | 1 |\n\n> Quoted line\n\n- Item one\n- Item two\n\n```rust\nlet x = \"<tag>\";\n```",
                    py.to_tag()
                ),
                weights_name: Some("Model <1>".to_string()),
                sources: vec![
                    WebSource {
                        title: "Example <Doc>".to_string(),
                        url: "https://example.com/doc".to_string(),
                        snippet: None,
                    },
                    WebSource {
                        title: "Bad Link".to_string(),
                        url: "javascript:alert(4)".to_string(),
                        snippet: None,
                    },
                ],
                attachments: Vec::new(),
                created_at: 1_709_217_300_000,
            },
        ],
    };

    let standard = ConversationExporter::export(&conv, ExportFormat::Html, ExportMode::Standard);
    assert_eq!(standard.content_type, "text/html; charset=utf-8");
    assert!(
        standard
            .body
            .starts_with("<!DOCTYPE html>\n<html lang=\"en\">")
    );
    assert!(standard.body.contains("<meta charset=\"utf-8\">"));
    assert!(standard.body.contains("prefers-color-scheme: dark"));
    assert!(standard.body.contains("@media print"));
    // Zero raw HTML/script/javascript href injection.
    assert!(!standard.body.contains("<script>"));
    assert!(!standard.body.contains("<img src=x"));
    assert!(!standard.body.contains("href=\"javascript:"));
    assert!(
        standard
            .body
            .contains("&lt;script&gt;alert(1)&lt;/script&gt;")
    );
    assert!(standard.body.contains("&lt;img src=x onerror=alert(1)&gt;"));
    // Rendered Markdown elements and safe links.
    assert!(standard.body.contains("<strong>bold</strong>"));
    assert!(standard.body.contains("<em>italic</em>"));
    assert!(standard.body.contains("<del>old</del>"));
    assert!(standard.body.contains("<code>code</code>"));
    assert!(standard.body.contains("<table>"));
    assert!(standard.body.contains("<blockquote>"));
    assert!(standard.body.contains("<ul>"));
    assert!(
        standard
            .body
            .contains("href=\"https://example.com/a?x=1&amp;y=2\"")
    );
    assert!(standard.body.contains("href=\"https://example.com/doc\""));
    assert!(standard.body.contains("source-url"));
    // Standard HTML keeps disclosures collapsed by default.
    assert!(standard.body.contains("<details class=\"disclosure\">"));
    assert!(
        !standard
            .body
            .contains("<details class=\"disclosure\" open>")
    );

    // Print mode sets data-print="true" and expands disclosures for print/PDF engines.
    let print = ConversationExporter::export(&conv, ExportFormat::Html, ExportMode::Print);
    assert!(
        print
            .body
            .starts_with("<!DOCTYPE html>\n<html lang=\"en\" data-print=\"true\">")
    );
    assert!(print.body.contains("<details class=\"disclosure\" open>"));
    assert!(!print.body.contains("<script>"));
}

#[test]
fn export_filename_sanitizes_unicode_traversal_reserved_names_and_length() {
    let make = |title: &str, format: ExportFormat| {
        let conv = Conversation {
            id: "c1".to_string(),
            title: title.to_string(),
            weight_id: None,
            prompt_preset_id: None,
            system_prompt: None,
            created_at: 0,
            updated_at: 0,
            messages: Vec::new(),
        };
        ConversationExporter::export(&conv, format, ExportMode::Standard)
    };

    let ascii = make("SQLite WAL mode", ExportFormat::Markdown);
    assert_eq!(ascii.filename, "sqlite-wal-mode.md");
    assert_eq!(
        ascii.content_disposition,
        "attachment; filename=\"sqlite-wal-mode.md\"; filename*=UTF-8''sqlite-wal-mode.md"
    );

    let html = make("SQLite WAL mode", ExportFormat::Html);
    assert_eq!(html.filename, "sqlite-wal-mode.html");
    assert_eq!(
        html.content_disposition,
        "attachment; filename=\"sqlite-wal-mode.html\"; filename*=UTF-8''sqlite-wal-mode.html"
    );

    // Path traversal, leading dots, and header-injection control characters are stripped.
    let traversal = make("../../.secret\r\nSet-Cookie: bad", ExportFormat::Markdown);
    assert!(!traversal.filename.contains('/'));
    assert!(!traversal.filename.contains('\\'));
    assert!(!traversal.filename.starts_with('.'));
    assert!(!traversal.content_disposition.contains('\r'));
    assert!(!traversal.content_disposition.contains('\n'));
    assert_eq!(traversal.filename, "secret-set-cookie-bad.md");

    // Windows reserved device names fall back to "conversation".
    for reserved in ["CON", "prn", "Aux", "nul", "COM1", "com9", "LPT1", "lpt9"] {
        let out = make(reserved, ExportFormat::Markdown);
        assert_eq!(out.filename, "conversation.md", "reserved `{reserved}`");
    }

    // Long titles cap the stem to at most 64 characters without a trailing dash.
    let long = make(&"abcdefghij-".repeat(12), ExportFormat::Markdown);
    let stem = long.filename.strip_suffix(".md").unwrap();
    assert!(stem.len() <= 64);
    assert!(!stem.ends_with('-'));

    // Unicode titles provide an ASCII fallback in `filename` and RFC 5987 UTF-8 in `filename*`.
    let jp = make("東京旅行ガイド", ExportFormat::Markdown);
    assert!(
        jp.content_disposition
            .contains("filename=\"conversation.md\"")
    );
    assert!(
        jp.content_disposition
            .contains("filename*=UTF-8''%E6%9D%B1")
    );
    assert_eq!(jp.filename, "東京旅行ガイド.md");

    // Punctuation-only titles fall back to "conversation".
    let punct = make("   ...///...   ", ExportFormat::Html);
    assert_eq!(punct.filename, "conversation.html");
}
