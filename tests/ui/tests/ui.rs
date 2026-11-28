use protocol::{
    EngineStatus, HealthResponse, Role, StreamEvent, WeightDownloadState, WeightRecord,
    WeightsFormat, WeightsResponse,
};
use ui::{
    client::{SseChunkParser, endpoint_url},
    input::prompt_key_bindings,
    state::{
        ChatState, ConnectionState, WeightsState, download_progress_percent, format_bytes,
        format_speed,
    },
};

#[test]
fn health_updates_connection_state_and_status_label() {
    let mut state = ChatState::default();
    assert_eq!(state.status_label(), "Checking backend...");

    state.apply_health(Ok(HealthResponse {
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

    state.apply_health(Ok(HealthResponse {
        status: EngineStatus::Unloaded,
        weights_name: "No weights loaded".to_string(),
        error: Some("Download weights on the Weights page to run locally.".to_string()),
    }));
    assert_eq!(state.connection, ConnectionState::NoWeights);
    assert_eq!(state.status_label(), "No weights loaded");

    state.apply_health(Ok(HealthResponse {
        status: EngineStatus::Loading,
        weights_name: "local-weights.gguf".to_string(),
        error: Some("Loading weights...".to_string()),
    }));
    assert_eq!(state.status_label(), "Loading weights...");

    state.apply_health(Err("connection refused".to_string()));
    assert_eq!(
        state.connection,
        ConnectionState::Offline {
            reason: "connection refused".to_string()
        }
    );
    assert_eq!(state.status_label(), "Backend offline");
}

#[test]
fn begin_send_rejects_blank_and_concurrent_requests() {
    let mut state = ChatState::default();
    assert!(state.begin_send("   \n\t ").is_none());
    assert!(state.messages.is_empty());

    let req = state.begin_send("  Hello Rust  ").expect("request created");
    assert!(state.streaming);
    assert_eq!(req.messages.len(), 1);
    assert_eq!(req.messages[0].role, Role::User);
    assert_eq!(req.messages[0].content, "Hello Rust");
    assert_eq!(state.messages.len(), 2);
    assert_eq!(state.messages[1].role, Role::Assistant);
    assert_eq!(state.messages[1].content, "");

    assert!(state.begin_send("Second while busy").is_none());
}

#[test]
fn streaming_appends_tokens_and_finishes_or_errors() {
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
    assert_eq!(state.error.as_deref(), Some("runner crashed"));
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
fn weights_state_tracks_active_downloads_and_formats_progress() {
    let mut weights = WeightsState::default();
    assert!(!weights.has_active_downloads());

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
    assert_eq!(endpoint_url("", "/api/health"), "api/health");
    assert_eq!(
        endpoint_url("http://127.0.0.1:8080/", "/api/chat"),
        "http://127.0.0.1:8080/api/chat"
    );
}

#[test]
fn all_prompt_keybindings_parse_cleanly() {
    assert_eq!(prompt_key_bindings().len(), 17);
}
