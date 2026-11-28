use protocol::{
    ChatMessage, ChatRequest, EngineStatus, HealthResponse, Role, StreamEvent, WeightDownloadState,
    WeightRecord, WeightsFormat, WeightsResponse, sse::decode_sse_data_line,
};

#[test]
fn health_response_round_trips_json() {
    let ready = HealthResponse {
        status: EngineStatus::Ready,
        weights_name: "local-weights.gguf".to_string(),
        error: None,
    };
    let encoded = serde_json::to_string(&ready).unwrap();
    let decoded: HealthResponse = serde_json::from_str(&encoded).unwrap();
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
                id: "qwen3.5-0.8b-mlx-4bit".to_string(),
                name: "Qwen3.5 0.8B (MLX)".to_string(),
                format: WeightsFormat::Mlx,
                parameters: "0.8B".to_string(),
                quantization: "4-bit".to_string(),
                license: "Apache 2.0".to_string(),
                repo: "mlx-community/Qwen3.5-0.8B-MLX-4bit".to_string(),
                files: vec!["config.json".to_string(), "model.safetensors".to_string()],
                size_bytes: 645_302_309,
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
}
