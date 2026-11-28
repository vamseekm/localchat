use protocol::{
    Conversation, ConversationSummary, DEFAULT_TEMPERATURE, DEFAULT_TOP_P, EngineStatus,
    WeightHealthResponse, Role, Settings, StoredMessage, StreamEvent, WeightDownloadState, WeightRecord,
    WeightsFormat, WeightsResponse,
};
use ui::{
    client::{SseChunkParser, endpoint_url},
    input::prompt_key_bindings,
    state::{
        ChatState, ConnectionState, ConversationsState, LoadStatus, SettingsSaveState,
        SettingsState, ToggleSettingField, WeightAction, WeightSummary, WeightsState,
        download_progress_percent, format_bytes, format_speed, thinking_tail_preview,
    },
};

#[test]
fn weights_status_updates_connection_state_and_status_label() {
    let mut state = ChatState::default();
    assert_eq!(state.status_label(), "Checking backend...");
    assert_eq!(state.compact_status_label(), "Checking");

    state.apply_weights_status(Ok(WeightHealthResponse {
        status: EngineStatus::Ready,
        weights_name: "local-weights.gguf".to_string(),
        error: None,
    }));
    assert_eq!(
        state.connection,
        ConnectionState::Ready {
            weights_name: "local-weights.gguf".to_string()
        }
    );
    assert_eq!(state.status_label(), "local-weights.gguf · Ready");
    assert_eq!(state.compact_status_label(), "Ready");

    state.apply_weights_status(Ok(WeightHealthResponse {
        status: EngineStatus::Unloaded,
        weights_name: "No weights loaded".to_string(),
        error: Some("Download weights on the Weights page to run locally.".to_string()),
    }));
    assert_eq!(state.connection, ConnectionState::NoWeights);
    assert_eq!(state.status_label(), "No weights loaded");
    assert_eq!(state.compact_status_label(), "Unloaded");

    state.apply_weights_status(Ok(WeightHealthResponse {
        status: EngineStatus::Loading,
        weights_name: "local-weights.gguf".to_string(),
        error: Some("Loading weights...".to_string()),
    }));
    assert_eq!(state.status_label(), "Loading weights...");

    state.apply_weights_status(Ok(WeightHealthResponse {
        status: EngineStatus::Failed,
        weights_name: "broken.gguf".to_string(),
        error: Some("invalid gguf".to_string()),
    }));
    assert_eq!(
        state.connection,
        ConnectionState::LoadFailed {
            weights_name: "broken.gguf".to_string(),
            reason: "invalid gguf".to_string(),
        }
    );
    assert_eq!(state.status_label(), "broken.gguf · Failed");
    assert_eq!(state.compact_status_label(), "Failed");

    state.apply_weights_status(Err("connection refused".to_string()));
    assert_eq!(
        state.connection,
        ConnectionState::Offline {
            reason: "connection refused".to_string()
        }
    );
    assert_eq!(state.status_label(), "Backend offline");
    assert_eq!(state.compact_status_label(), "Offline");
}

#[test]
fn begin_send_rejects_blank_and_concurrent_requests() {
    let mut state = ChatState::default();
    assert!(state.begin_send("   \n\t ").is_none());
    assert!(state.messages.is_empty());

    let req = state.begin_send("  Hello Rust  ").expect("request created");
    assert!(state.streaming);
    assert_eq!(req.content, "Hello Rust");
    assert_eq!(state.messages.len(), 2);
    assert_eq!(state.messages[0].role, Role::User);
    assert_eq!(state.messages[0].content, "Hello Rust");
    assert_eq!(state.messages[1].role, Role::Assistant);
    assert_eq!(state.messages[1].content, "");

    assert!(state.begin_send("Second while busy").is_none());
}

#[test]
fn streaming_appends_tokens_hydrates_and_handles_errors() {
    let mut state = ChatState::default();
    state.begin_send("Hi");

    state.apply_stream_event(StreamEvent::Token("Hello".to_string()));
    state.apply_stream_event(StreamEvent::Token(" world".to_string()));
    assert_eq!(state.messages[1].content, "Hello world");
    assert!(state.streaming);

    state.apply_stream_event(StreamEvent::Done);
    assert!(!state.streaming);
    assert!(state.error.is_none());

    state.begin_send("Next");
    state.apply_stream_event(StreamEvent::Error("runner crashed".to_string()));
    assert!(!state.streaming);
    // Empty assistant placeholder is dropped cleanly on immediate error.
    assert_eq!(state.messages.len(), 3);
    assert_eq!(state.error.as_deref(), Some("runner crashed"));

    state.hydrate_conversation(&Conversation {
        id: "c1".to_string(),
        title: "Saved thread".to_string(),
        weight_id: None,
        created_at: 1,
        updated_at: 2,
        messages: vec![StoredMessage {
            id: 1,
            role: Role::Assistant,
            content: "Restored reply".to_string(),
            weights_name: Some("Qwen3.5 0.8B (GGUF)".to_string()),
            created_at: 2,
        }],
    });
    assert_eq!(state.messages.len(), 1);
    assert_eq!(
        state.messages[0].weights_name.as_deref(),
        Some("Qwen3.5 0.8B (GGUF)")
    );
    assert!(state.error.is_none());
}

#[test]
fn stop_and_clear_reset_state_cleanly() {
    let mut state = ChatState::default();
    state.begin_send("Write code");
    state.apply_stream_event(StreamEvent::Token("fn ".to_string()));

    state.stop_streaming();
    assert!(!state.streaming);
    assert_eq!(state.messages[1].content, "fn ");

    state.clear();
    assert!(state.messages.is_empty());
    assert!(!state.streaming);
    assert!(state.error.is_none());
}

#[test]
fn conversations_state_groups_by_day_upserts_and_removes() {
    const DAY_MS: i64 = 86_400_000;
    let now_ms = 20_000 * DAY_MS + 12 * 3_600_000;

    let mut convs = ConversationsState::default();
    assert_eq!(convs.load_status, LoadStatus::Loading);
    convs.apply_list(Err("backend offline".to_string()));
    assert_eq!(convs.load_status, LoadStatus::Failed);
    assert_eq!(convs.error.as_deref(), Some("backend offline"));

    convs.apply_list(Ok(vec![
        ConversationSummary {
            id: "today-1".to_string(),
            title: "Today chat".to_string(),
            weight_id: None,
            message_count: 2,
            created_at: now_ms - 1_000,
            updated_at: now_ms - 1_000,
        },
        ConversationSummary {
            id: "yest-1".to_string(),
            title: "Yesterday chat".to_string(),
            weight_id: None,
            message_count: 4,
            created_at: now_ms - DAY_MS,
            updated_at: now_ms - DAY_MS,
        },
        ConversationSummary {
            id: "old-1".to_string(),
            title: "Older chat".to_string(),
            weight_id: None,
            message_count: 1,
            created_at: now_ms - 5 * DAY_MS,
            updated_at: now_ms - 5 * DAY_MS,
        },
    ]));

    assert_eq!(convs.load_status, LoadStatus::Loaded);
    let groups = convs.grouped_items(now_ms);
    assert_eq!(groups.len(), 3);
    assert_eq!(groups[0].label, "Today");
    assert_eq!(groups[1].label, "Yesterday");
    assert_eq!(groups[2].label, "Earlier");

    convs.active_id = Some("today-1".to_string());
    assert_eq!(convs.active_title(), "Today chat");
    convs.remove("today-1");
    assert_eq!(convs.active_id, None);
    assert_eq!(convs.active_title(), "New chat");
    assert_eq!(convs.items.len(), 2);
}

#[test]
fn settings_state_steps_clamps_resets_and_builds_patch() {
    let mut settings = SettingsState::default();
    assert_eq!(settings.load_status, LoadStatus::Loading);
    assert_eq!(settings.save_state, SettingsSaveState::Clean);
    assert!(settings.enable_thinking);

    // Initial fetch error moves out of Loading into Failed so UI does not stay stuck loading.
    settings.apply_response(Err("offline".to_string()), false);
    assert_eq!(settings.load_status, LoadStatus::Failed);
    assert_eq!(settings.error.as_deref(), Some("offline"));

    let initial_saved = Settings {
        active_weight_id: Some("qwen3.5-0.8b-gguf-q4_k_m".to_string()),
        auto_load_last_weights: true,
        active_conversation_id: None,
        system_prompt: Some("Be direct.".to_string()),
        temperature: 0.7,
        top_p: 0.9,
        enable_thinking: true,
        storage_path: "/tmp/lchat.db".to_string(),
        conversation_count: 3,
        message_count: 12,
    };
    settings.apply_response(Ok(initial_saved.clone()), false);
    assert_eq!(settings.load_status, LoadStatus::Loaded);
    assert_eq!(settings.save_state, SettingsSaveState::Clean);
    assert!(settings.enable_thinking);

    settings.step_temperature(5.0);
    assert!((settings.temperature - 2.0).abs() < 1e-6);
    settings.step_top_p(-5.0);
    assert!((settings.top_p - 0.1).abs() < 1e-6);
    assert_eq!(settings.save_state, SettingsSaveState::Dirty);

    // Immediate toggle patch must preserve unsaved temperature and top_p edits while Dirty.
    let mut toggled_saved = initial_saved.clone();
    toggled_saved.enable_thinking = false;
    settings.apply_toggle_response(Ok(toggled_saved), ToggleSettingField::EnableThinking);
    assert!(!settings.enable_thinking);
    assert!((settings.temperature - 2.0).abs() < 1e-6);
    assert!((settings.top_p - 0.1).abs() < 1e-6);
    assert_eq!(settings.save_state, SettingsSaveState::Dirty);

    // Failed toggle restores last saved toggle value and surfaces error without dropping draft.
    settings.toggle_auto_load();
    settings.apply_toggle_response(
        Err("save failed".to_string()),
        ToggleSettingField::AutoLoadLastWeights,
    );
    assert!(settings.auto_load_last_weights);
    assert_eq!(settings.error.as_deref(), Some("save failed"));
    assert_eq!(settings.save_state, SettingsSaveState::Dirty);

    settings.toggle_auto_load();
    assert!(!settings.auto_load_last_weights);
    assert_eq!(settings.save_state, SettingsSaveState::Dirty);

    let patch = settings.build_patch("   ");
    assert_eq!(patch.auto_load_last_weights, Some(false));
    assert_eq!(patch.system_prompt, Some(None));
    assert_eq!(patch.temperature, Some(2.0));
    assert_eq!(patch.top_p, Some(0.1));
    assert_eq!(patch.enable_thinking, Some(false));

    settings.reset_defaults();
    assert!(settings.auto_load_last_weights);
    assert!(settings.enable_thinking);
    assert!((settings.temperature - DEFAULT_TEMPERATURE).abs() < 1e-6);
    assert!((settings.top_p - DEFAULT_TOP_P).abs() < 1e-6);
}

#[test]
fn chat_state_defaults_thinking_to_tail_preview_and_toggles_full_view() {
    let mut state = ChatState::default();
    state.begin_send("who are you ?");
    state.apply_stream_event(StreamEvent::Token("<think>\nThinking live...".to_string()));
    assert!(!state.messages[1].thinking_expanded);

    // User can expand to full thinking during streaming and collapse back to tail preview.
    state.toggle_message_thinking(1);
    assert!(state.messages[1].thinking_expanded);
    state.toggle_message_thinking(1);
    assert!(!state.messages[1].thinking_expanded);

    state.apply_stream_event(StreamEvent::Token("\n</think>\n\nHello!".to_string()));
    state.apply_stream_event(StreamEvent::Done);
    assert!(!state.messages[1].thinking_expanded);

    state.toggle_message_thinking(1);
    assert!(state.messages[1].thinking_expanded);
}

#[test]
fn thinking_tail_preview_keeps_last_few_lines_for_multiline_and_wrapped_paragraphs() {
    let short = thinking_tail_preview("Short thought.", 3, 48);
    assert!(!short.truncated);
    assert_eq!(short.text, "Short thought.");

    let multiline = thinking_tail_preview("line 1\nline 2\nline 3\nline 4\nline 5", 3, 48);
    assert!(multiline.truncated);
    assert_eq!(multiline.text, "… line 3\nline 4\nline 5");

    let long_paragraph = "Okay, the user is asking who I am. They want a clear answer. \
        I am Qwen3.5 developed by Tongyi Lab. Let me keep the explanation friendly and direct. \
        Make sure not to add extra information unless necessary. Keep it concise and polite.";
    let wrapped = thinking_tail_preview(long_paragraph, 3, 46);
    assert!(wrapped.truncated);
    assert!(wrapped.text.starts_with("… "));
    assert!(wrapped.text.ends_with("Keep it concise and polite."));
    assert!(!wrapped.text.contains("Okay, the user is asking"));

    let unicode = thinking_tail_preview("思考ステップ一二三四五六七八九十思考ステップ一二三四五六七八九十", 2, 8);
    assert!(unicode.truncated);
    assert!(unicode.text.starts_with("… "));
}

#[test]
fn weights_state_tracks_active_downloads_and_formats_progress() {
    let mut weights = WeightsState::default();
    assert_eq!(weights.load_status, LoadStatus::Loading);
    assert!(!weights.has_active_downloads());
    weights.apply_response(Err("initial offline".to_string()));
    assert_eq!(weights.load_status, LoadStatus::Failed);

    weights.apply_response(Ok(WeightsResponse {
        weights_dir: "/weights".to_string(),
        weights: vec![WeightRecord {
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
                downloaded_bytes: 223_657_190,
                total_bytes: Some(532_517_120),
                bytes_per_sec: 19_293_798,
            },
            active: false,
        }],
    }));

    assert_eq!(weights.load_status, LoadStatus::Loaded);
    assert_eq!(
        weights.describe_weight("qwen3.5-0.8b-gguf-q4_k_m"),
        Some(WeightSummary {
            name: "Qwen3.5 0.8B (GGUF)".to_string(),
            cached: false,
        })
    );
    assert!(weights.begin_action("qwen3.5-0.8b-gguf-q4_k_m", WeightAction::Loading));
    assert!(!weights.begin_action("qwen3.5-0.8b-gguf-q4_k_m", WeightAction::Deleting));
    assert!(!weights.begin_action("other-weight", WeightAction::Loading));
    assert!(weights.is_loading_any());
    weights.finish_action("qwen3.5-0.8b-gguf-q4_k_m");
    assert!(!weights.is_loading_any());

    assert!(weights.has_active_downloads());
    assert_eq!(weights.weights_dir, "/weights");
    assert!(weights.error.is_none());

    assert_eq!(format_bytes(532_517_120), "508 MB");
    assert_eq!(format_bytes(1_610_612_736), "1.5 GB");
    assert_eq!(format_speed(19_293_798), "18.4 MB/s");
    assert_eq!(
        download_progress_percent(223_657_190, Some(532_517_120), 532_517_120),
        42
    );
    assert_eq!(download_progress_percent(100, Some(0), 0), 0);

    weights.apply_response(Err("backend offline".to_string()));
    assert_eq!(weights.load_status, LoadStatus::Loaded);
    assert_eq!(weights.error.as_deref(), Some("backend offline"));
}

#[test]
fn parses_split_sse_chunks_across_boundaries() {
    let combined = concat!(
        "data: {\"type\":\"token\",\"data\":\"hel\"}\n\n",
        "data: {\"type\":\"token\",\"data\":\"lo\"}\n\n",
        "data: {\"type\":\"done\"}\n\n",
    );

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
    assert_eq!(endpoint_url("", "/api/weights/status"), "api/weights/status");
    assert_eq!(
        endpoint_url("http://127.0.0.1:8080/", "/api/chat"),
        "http://127.0.0.1:8080/api/chat"
    );
}

#[test]
fn all_prompt_keybindings_parse_cleanly() {
    assert_eq!(prompt_key_bindings().len(), 18);
}
