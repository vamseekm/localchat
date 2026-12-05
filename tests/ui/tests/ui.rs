use protocol::{
    Conversation, ConversationSummary, DEFAULT_TEMPERATURE, DEFAULT_TOP_P, EngineStatus,
    HubWeightCard, HubWeightFilesResponse, HubWeightGroup, HubWeightSearchResponse, HubWeightSort,
    HubWeightSource, HubWeightVariant, Role, Settings, StoredMessage, StreamEvent,
    WeightDownloadState, WeightHealthResponse, WeightRecord, WeightVariant, WeightsFormat,
    WeightsResponse,
};
use ui::{
    client::{SseChunkParser, endpoint_url},
    input::prompt_key_bindings,
    state::{
        ActivePage, AppRoute, ChatState, ComposerWeightsLabel, ConnectionState, ConversationsState,
        GroupDetailState, HubSearchStatus, LoadStatus, SettingsSaveState, SettingsState,
        ToggleSettingField, WeightAction, WeightSummary, WeightsSearchState, WeightsState,
        card_source_repo, download_progress_percent, format_bytes, format_compact_count,
        format_context_length, format_eta, format_group_publishers, format_speed,
        format_weight_metadata, primary_group_repo, thinking_tail_preview,
    },
};

/// Builds a [`ConversationSummary`] fixture with equal `created_at` and `updated_at` timestamps.
fn summary(id: &str, title: &str, message_count: u64, ts: i64) -> ConversationSummary {
    ConversationSummary {
        id: id.into(),
        title: title.into(),
        weight_id: None,
        message_count,
        created_at: ts,
        updated_at: ts,
    }
}

/// Builds a grouped [`WeightRecord`] fixture containing one active-downloading [`WeightVariant`].
fn dl_record(id: &str, name: &str, quant: &str, size: u64, done: u64, bps: u64) -> WeightRecord {
    WeightRecord {
        id: format!("model--{id}"),
        name: name.into(),
        format: WeightsFormat::Gguf,
        parameters: "0.8B".into(),
        license: "Apache 2.0".into(),
        variants: vec![WeightVariant {
            id: id.into(),
            quantization: quant.into(),
            repo: format!("org/{id}"),
            files: vec![format!("{id}.gguf")],
            size_bytes: size,
            download: WeightDownloadState::Downloading {
                downloaded_bytes: done,
                total_bytes: Some(size),
                bytes_per_sec: bps,
            },
            active: false,
        }],
    }
}

/// Builds a [`HubWeightSource`] fixture for grouped search tests.
fn source(repo: &str, author: &str, downloads: u64, likes: u64) -> HubWeightSource {
    HubWeightSource {
        repo: repo.into(),
        author: author.into(),
        downloads,
        likes,
        gated: false,
        private: false,
        license: None,
        last_modified: None,
    }
}

/// Builds a [`HubWeightGroup`] fixture with summed downloads and max likes.
fn group(
    id: &str,
    name: &str,
    base: Option<&str>,
    sources: Vec<HubWeightSource>,
) -> HubWeightGroup {
    HubWeightGroup {
        id: id.into(),
        display_name: name.into(),
        base_repo: base.map(Into::into),
        total_downloads: sources.iter().map(|s| s.downloads).sum(),
        max_likes: sources.iter().map(|s| s.likes).max().unwrap_or(0),
        last_modified: None,
        sources,
    }
}

/// Builds a `NotDownloaded` [`HubWeightVariant`] fixture.
fn variant(id: &str, repo: &str, quant: &str, size_bytes: u64) -> HubWeightVariant {
    HubWeightVariant {
        weight_id: id.into(),
        repo: repo.into(),
        quantization: quant.into(),
        files: vec![format!("{id}.gguf")],
        size_bytes,
        download: WeightDownloadState::NotDownloaded,
    }
}

#[test]
fn weights_status_surfaces_connection_error_only_on_failure_or_offline() {
    let mut state = ChatState::default();
    assert_eq!(state.connection_error(), None);

    use ConnectionState as CS;
    use EngineStatus as ES;
    let (w, b) = ("local-weights.gguf", "broken.gguf");
    let mut check = |resp, conn, expected_error: Option<&str>| {
        state.apply_weights_status(resp);
        assert_eq!(state.connection, conn);
        assert_eq!(state.connection_error().as_deref(), expected_error);
    };
    let ok = |status, name: &str, err: Option<&str>| {
        Ok(WeightHealthResponse {
            status,
            weights_name: name.into(),
            error: err.map(Into::into),
        })
    };
    check(
        ok(ES::Ready, w, None),
        CS::Ready {
            weights_name: w.into(),
        },
        None,
    );
    check(
        ok(ES::Unloaded, "No weights loaded", Some("Download")),
        CS::NoWeights,
        None,
    );
    check(
        ok(ES::Loading, w, Some("Loading...")),
        CS::Loading {
            weights_name: w.into(),
        },
        None,
    );
    check(
        ok(ES::Failed, b, Some("invalid gguf")),
        CS::LoadFailed {
            weights_name: b.into(),
            reason: "invalid gguf".into(),
        },
        Some("Failed to load broken.gguf: invalid gguf"),
    );
    check(
        Err("connection refused".into()),
        CS::Offline {
            reason: "connection refused".into(),
        },
        Some("Backend offline: connection refused"),
    );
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
    state.apply_stream_event(StreamEvent::Token("Hello".into()));
    state.apply_stream_event(StreamEvent::Token(" world".into()));
    assert_eq!(state.messages[1].content, "Hello world");
    assert!(state.streaming);

    state.apply_stream_event(StreamEvent::Done);
    assert!(!state.streaming);
    assert!(state.error.is_none());

    state.begin_send("Next");
    state.apply_stream_event(StreamEvent::Error("runner crashed".into()));
    assert!(!state.streaming);
    assert_eq!(state.messages.len(), 3);
    assert_eq!(state.error.as_deref(), Some("runner crashed"));

    let qwen = "Qwen3.5 0.8B (GGUF)";
    state.hydrate_conversation(&Conversation {
        id: "c1".into(),
        title: "Saved thread".into(),
        weight_id: None,
        created_at: 1,
        updated_at: 2,
        messages: vec![StoredMessage {
            id: 1,
            role: Role::Assistant,
            content: "Restored reply".into(),
            weights_name: Some(qwen.into()),
            created_at: 2,
        }],
    });
    assert_eq!(state.messages.len(), 1);
    assert_eq!(state.messages[0].weights_name.as_deref(), Some(qwen));
    assert!(state.error.is_none());
}

#[test]
fn stop_and_clear_reset_state_cleanly() {
    let mut state = ChatState::default();
    state.begin_send("Write code");
    state.apply_stream_event(StreamEvent::Token("fn ".into()));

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
    let now = 20_000 * DAY_MS + 12 * 3_600_000;

    let mut convs = ConversationsState::default();
    assert_eq!(convs.load_status, LoadStatus::Loading);
    convs.apply_list(Err("backend offline".into()));
    assert_eq!(convs.load_status, LoadStatus::Failed);
    assert_eq!(convs.error.as_deref(), Some("backend offline"));

    convs.apply_list(Ok(vec![
        summary("today-1", "Today chat", 2, now - 1_000),
        summary("yest-1", "Yesterday chat", 4, now - DAY_MS),
        summary("old-1", "Older chat", 1, now - 5 * DAY_MS),
    ]));
    assert_eq!(convs.load_status, LoadStatus::Loaded);
    let labels: Vec<&str> = convs.grouped_items(now).iter().map(|g| g.label).collect();
    assert_eq!(labels, vec!["Today", "Yesterday", "Earlier"]);

    convs.active_id = Some("today-1".into());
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

    settings.apply_response(Err("offline".into()), false);
    assert_eq!(settings.load_status, LoadStatus::Failed);
    assert_eq!(settings.error.as_deref(), Some("offline"));

    let saved = Settings {
        active_weight_id: Some("qwen3.5-0.8b-gguf-q4_k_m".into()),
        auto_load_last_weights: true,
        active_conversation_id: None,
        system_prompt: Some("Be direct.".into()),
        temperature: 0.7,
        top_p: 0.9,
        enable_thinking: true,
        storage_path: "/tmp/lchat.db".into(),
        conversation_count: 3,
        message_count: 12,
    };
    settings.apply_response(Ok(saved.clone()), false);
    assert_eq!(settings.load_status, LoadStatus::Loaded);
    assert_eq!(settings.save_state, SettingsSaveState::Clean);

    settings.step_temperature(5.0);
    assert!((settings.temperature - 2.0).abs() < 1e-6);
    settings.step_top_p(-5.0);
    assert!((settings.top_p - 0.1).abs() < 1e-6);
    assert_eq!(settings.save_state, SettingsSaveState::Dirty);

    // Immediate toggle patch preserves unsaved temperature/top_p edits while Dirty.
    let mut toggled = saved;
    toggled.enable_thinking = false;
    settings.apply_toggle_response(Ok(toggled), ToggleSettingField::EnableThinking);
    assert!(!settings.enable_thinking);
    assert!((settings.temperature - 2.0).abs() < 1e-6);
    assert!((settings.top_p - 0.1).abs() < 1e-6);
    assert_eq!(settings.save_state, SettingsSaveState::Dirty);

    // Failed toggle restores last saved toggle value and surfaces error without dropping draft.
    let auto_load = ToggleSettingField::AutoLoadLastWeights;
    assert!(!settings.begin_toggle(auto_load));
    settings.apply_toggle_response(Err("save failed".into()), auto_load);
    assert!(settings.auto_load_last_weights);
    assert_eq!(settings.error.as_deref(), Some("save failed"));
    assert_eq!(settings.save_state, SettingsSaveState::Dirty);

    assert!(!settings.begin_toggle(auto_load));
    assert!(!settings.auto_load_last_weights);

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
    state.apply_stream_event(StreamEvent::Token("<think>\nThinking live...".into()));
    assert!(!state.messages[1].thinking_expanded);

    state.toggle_message_thinking(1);
    assert!(state.messages[1].thinking_expanded);
    state.toggle_message_thinking(1);
    assert!(!state.messages[1].thinking_expanded);

    state.apply_stream_event(StreamEvent::Token("\n</think>\n\nHello!".into()));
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

    let jp = "思考ステップ一二三四五六七八九十思考ステップ一二三四五六七八九十";
    let unicode = thinking_tail_preview(jp, 2, 8);
    assert!(unicode.truncated);
    assert!(unicode.text.starts_with("… "));
}

#[test]
fn weights_state_tracks_active_downloads_and_formats_progress() {
    let mut weights = WeightsState::default();
    assert_eq!(weights.load_status, LoadStatus::Loading);
    assert!(!weights.has_active_downloads());
    weights.apply_response(Err("initial offline".into()));
    assert_eq!(weights.load_status, LoadStatus::Failed);

    let id = "qwen3.5-0.8b-gguf-q4_k_m";
    let name = "Qwen3.5 0.8B";
    let size = 532_517_120;
    let done = 223_657_190;
    let bps = 19_293_798;
    weights.apply_response(Ok(WeightsResponse {
        weights_dir: "/weights".into(),
        weights: vec![dl_record(id, name, "Q4_K_M", size, done, bps)],
    }));

    assert_eq!(weights.load_status, LoadStatus::Loaded);
    let expected = WeightSummary {
        name: "Qwen3.5 0.8B · Q4_K_M".into(),
        cached: false,
    };
    assert_eq!(weights.describe_weight(id), Some(expected));
    assert!(weights.begin_action(id, WeightAction::Loading));
    assert!(!weights.begin_action(id, WeightAction::Deleting));
    assert!(!weights.begin_action("other-weight", WeightAction::Loading));
    assert!(weights.is_loading_any());
    weights.finish_action(id);
    assert!(!weights.is_loading_any());

    assert!(weights.has_active_downloads());
    assert_eq!(weights.weights_dir, "/weights");
    assert!(weights.error.is_none());
    assert_eq!(format_bytes(size), "508 MB");
    assert_eq!(format_bytes(1_610_612_736), "1.5 GB");
    assert_eq!(format_speed(bps), "18.4 MB/s");
    assert_eq!(download_progress_percent(done, Some(size), size), 42);
    assert_eq!(download_progress_percent(100, Some(0), 0), 0);
    assert_eq!(format_eta(done, Some(size), size, 0), None);
    assert_eq!(format_eta(size, Some(size), size, bps), None);
    assert_eq!(
        format_eta(done, Some(size), size, bps),
        Some("<1m left".into())
    );
    assert_eq!(
        format_eta(0, Some(14 * 60 * 1_000_000), 0, 1_000_000),
        Some("14m left".into())
    );
    assert_eq!(
        format_eta(0, Some(126 * 60 * 1_000_000), 0, 1_000_000),
        Some("2h 06m left".into())
    );
    assert!(weights.begin_action(id, WeightAction::Pausing));
    assert_eq!(weights.pending_action(id), Some(WeightAction::Pausing));
    weights.finish_action(id);

    // Paused downloads do not keep active polling running.
    let mut paused_model = dl_record(id, name, "Q4_K_M", size, done, bps);
    paused_model.variants[0].download = WeightDownloadState::Paused {
        downloaded_bytes: done,
        total_bytes: Some(size),
    };
    weights.apply_response(Ok(WeightsResponse {
        weights_dir: "/weights".into(),
        weights: vec![paused_model],
    }));
    assert!(!weights.has_active_downloads());

    weights.apply_response(Err("backend offline".into()));
    assert_eq!(weights.load_status, LoadStatus::Loaded);
    assert_eq!(weights.error.as_deref(), Some("backend offline"));

    // Grouped model card metadata omits redundant GGUF format labels.
    let mut model = dl_record(id, name, "Q4_K_M", size, done, bps);
    assert_eq!(format_weight_metadata(&model), "0.8B · Apache 2.0");
    model.parameters.clear();
    assert_eq!(format_weight_metadata(&model), "Apache 2.0");
}

#[test]
fn weights_search_state_manages_sort_split_view_model_card_and_live_sync() {
    let mut search = WeightsSearchState::default();
    assert_eq!(search.status, HubSearchStatus::Idle);
    assert_eq!(search.sort, HubWeightSort::Downloads);
    assert_eq!(format_compact_count(418), "418");
    assert_eq!(format_compact_count(354_200), "354.2K");
    assert_eq!(format_compact_count(2_340_000), "2.3M");
    assert_eq!(format_context_length(131_072), "128K");
    assert_eq!(format_context_length(32_768), "32K");

    search.begin_search("gemma-3".into());
    assert_eq!(search.status, HubSearchStatus::Searching);

    let gid = "google/gemma-3-4b-it";
    let unsloth = "unsloth/gemma-3-4b-it-GGUF";
    let ggml = "ggml-org/gemma-3-4b-it-GGUF";
    let first = search.apply_search_result(Ok(HubWeightSearchResponse {
        query: "gemma-3".into(),
        results: vec![group(
            gid,
            "Gemma 3 4B IT",
            Some(gid),
            vec![
                source(unsloth, "unsloth", 193_167, 418),
                source(ggml, "ggml-org", 161_033, 210),
            ],
        )],
    }));
    assert_eq!(search.status, HubSearchStatus::Loaded);
    assert_eq!(first.as_ref().map(|g| g.id.as_str()), Some(gid));
    assert_eq!(search.selected_group_id.as_deref(), Some(gid));
    let selected = search.selected_group().expect("top group selected");
    assert_eq!(primary_group_repo(selected), Some(gid));
    assert_eq!(format_group_publishers(selected, 1), "unsloth +1");
    assert_eq!(format_group_publishers(selected, 4), "unsloth, ggml-org");

    let bart = "bartowski/gemma-3-1b-GGUF";
    let no_base = group(
        "gemma 3 1b",
        "Gemma 3 1B",
        None,
        vec![
            source(bart, "bartowski", 700, 10),
            source("bartowski/gemma-3-1b-alt-GGUF", "bartowski", 300, 4),
        ],
    );
    assert_eq!(primary_group_repo(&no_base), Some(bart));
    assert_eq!(format_group_publishers(&no_base, 2), "bartowski");
    let card_url = "https://huggingface.co/google/gemma-3-4b-it/";
    assert_eq!(card_source_repo(card_url), Some(gid));
    assert_eq!(card_source_repo("https://example.com/other"), None);

    search.begin_group_detail(gid);
    let loading_detail = search.group_detail(gid);
    assert!(matches!(loading_detail, Some(GroupDetailState::Loading)));

    search.apply_group_detail(
        gid,
        Ok(HubWeightFilesResponse {
            repo: unsloth.into(),
            variants: vec![
                variant("hf--gemma-q4", unsloth, "Q4_K_M", 2_500_000_000),
                variant("hf--gemma-f16", ggml, "F16", 7_800_000_000),
            ],
            card: Some(HubWeightCard {
                summary: "Gemma 3 4B instruction-tuned checkpoint.".into(),
                architecture: Some("gemma3".into()),
                parameters: Some("3.9B".into()),
                context_length: Some(131_072),
                license: Some("gemma".into()),
                pipeline_tag: None,
                last_modified: None,
                source_url: format!("https://huggingface.co/{gid}"),
            }),
        }),
    );

    let rec = dl_record(
        "hf--gemma-f16",
        "Gemma 3 4B IT",
        "F16",
        7_800_000_000,
        1_000_000_000,
        50_000_000,
    );
    search.sync_from_weights(&[rec]);
    let Some(GroupDetailState::Loaded { variants, card }) = search.group_detail(gid) else {
        panic!("expected loaded merged detail");
    };
    assert_eq!(variants.len(), 2);
    let dl = &variants[1].download;
    assert!(matches!(dl, WeightDownloadState::Downloading { .. }));
    let arch = card.as_ref().and_then(|c| c.architecture.as_deref());
    assert_eq!(arch, Some("gemma3"));

    assert!(!search.card_expanded);
    search.toggle_card_expanded();
    assert!(search.card_expanded);
    assert!(search.set_sort(HubWeightSort::Likes));
    assert!(!search.set_sort(HubWeightSort::Likes));
    search.clear_selection();
    assert!(search.selected_group_id.is_none());

    search.clear();
    assert_eq!(search.status, HubSearchStatus::Idle);
    assert_eq!(search.sort, HubWeightSort::Likes);
    assert!(search.results.is_empty());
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
            Ok(StreamEvent::Token("hel".into())),
            Ok(StreamEvent::Token("lo".into())),
            Ok(StreamEvent::Done),
        ]
    );
}

#[test]
fn builds_same_origin_and_absolute_endpoint_urls() {
    let status = "/api/weights/status";
    assert_eq!(endpoint_url("", status), status);
    assert_eq!(endpoint_url("", "api/weights/status"), status);
    let full = endpoint_url("http://127.0.0.1:8080/", "/api/chat");
    assert_eq!(full, "http://127.0.0.1:8080/api/chat");
}

#[test]
fn app_route_parses_normalizes_and_formats_page_and_chat_urls() {
    let chat = |id: Option<&str>| AppRoute::Chat {
        conversation_id: id.map(Into::into),
    };
    for (input, expected, canonicalize) in [
        ("/", chat(None), true),
        ("/chat", chat(None), false),
        ("/chat/", chat(None), true),
        ("/chat/abc-123", chat(Some("abc-123")), false),
        ("/CHAT/Conv-XYZ/", chat(Some("Conv-XYZ")), true),
        ("/weights", AppRoute::Weights, false),
        ("/Weights/", AppRoute::Weights, true),
        ("/settings", AppRoute::Settings, false),
        ("/settings?tab=1#top", AppRoute::Settings, false),
        ("/unknown/path", chat(None), true),
        ("/chat/abc/extra", chat(None), true),
    ] {
        let parsed = AppRoute::from_path(input);
        assert_eq!(parsed, (expected, canonicalize), "for {input}");
    }

    use ActivePage::{Chat, Settings as S, Weights as W};
    let cid = Some("conv-42");
    for (page, id, path, exp_id, title) in [
        (Chat, cid, "/chat/conv-42", cid, "Chat - lchat"),
        (Chat, None, "/chat", None, "Chat - lchat"),
        (W, Some("ignored"), "/weights", None, "Weights - lchat"),
        (S, None, "/settings", None, "Settings - lchat"),
    ] {
        let route = AppRoute::for_page(page, id);
        assert_eq!(route.path(), path);
        assert_eq!(route.page(), page);
        assert_eq!(route.conversation_id(), exp_id);
        assert_eq!(route.document_title(), title);
    }
}

#[test]
fn all_prompt_keybindings_parse_cleanly() {
    assert_eq!(prompt_key_bindings().len(), 18);
}

#[test]
fn macos_ui_manifest_enables_font_kit_and_runtime_shaders() {
    let manifest = include_str!("../../../crates/ui/Cargo.toml");
    let macos_section = manifest
        .split("[target.'cfg(target_os = \"macos\")'.dependencies]")
        .nth(1)
        .expect("crates/ui/Cargo.toml must define macOS dependencies");
    let macos_section = macos_section.split("\n[").next().unwrap_or(macos_section);
    assert!(
        macos_section.contains("\"runtime_shaders\""),
        "macOS gpui_platform must enable runtime_shaders"
    );
    assert!(
        macos_section.contains("\"font-kit\""),
        "macOS gpui_platform must enable font-kit so text renders in desktop mode"
    );
}

#[test]
fn composer_weights_label_shows_ready_and_loading_states_only() {
    let mut state = ChatState::default();
    assert_eq!(state.composer_weights_label(), None);

    state.connection = ConnectionState::NoWeights;
    assert_eq!(state.composer_weights_label(), None);

    state.connection = ConnectionState::Loading {
        weights_name: "Qwen3.5-0.8B-Q4_K_M".into(),
    };
    assert_eq!(
        state.composer_weights_label(),
        Some(ComposerWeightsLabel {
            text: "Loading Qwen3.5-0.8B-Q4_K_M...".into(),
            ready: false,
        })
    );

    state.connection = ConnectionState::Ready {
        weights_name: "Qwen3.5-0.8B-Q4_K_M".into(),
    };
    assert_eq!(
        state.composer_weights_label(),
        Some(ComposerWeightsLabel {
            text: "Qwen3.5-0.8B-Q4_K_M".into(),
            ready: true,
        })
    );

    state.connection = ConnectionState::Ready {
        weights_name: "   ".into(),
    };
    assert_eq!(state.composer_weights_label(), None);

    state.connection = ConnectionState::LoadFailed {
        weights_name: "broken.gguf".into(),
        reason: "invalid file".into(),
    };
    assert_eq!(state.composer_weights_label(), None);

    state.connection = ConnectionState::Offline {
        reason: "connection refused".into(),
    };
    assert_eq!(state.composer_weights_label(), None);
}
