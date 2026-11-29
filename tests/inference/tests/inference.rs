use std::path::PathBuf;

use inference::{InferenceEngine, LlamaCppEngine, WeightsTarget};
use protocol::{ChatMessage, EngineStatus, GenerationParams, Role, WeightsFormat};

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
        .load_weights(WeightsTarget {
            name: "Missing".to_string(),
            format: WeightsFormat::Gguf,
            path: PathBuf::from("/nonexistent/weights.gguf"),
        })
        .await;
    assert!(missing.is_err());
    assert_eq!(engine.status().status, EngineStatus::Unloaded);

    let dir = tempfile::tempdir().unwrap();
    let fake_gguf = dir.path().join("broken.gguf");
    std::fs::write(&fake_gguf, b"not-a-real-gguf-file").unwrap();
    let invalid = engine
        .load_weights(WeightsTarget {
            name: "Broken (GGUF)".to_string(),
            format: WeightsFormat::Gguf,
            path: fake_gguf,
        })
        .await;
    assert!(invalid.is_err());

    let failed_status = engine.status();
    assert_eq!(failed_status.status, EngineStatus::Failed);
    assert_eq!(failed_status.weights_name, "Broken (GGUF)");
    assert!(failed_status.error.is_some());

    // Invalid target path must not overwrite the previously recorded engine status.
    let missing_after_fail = engine
        .load_weights(WeightsTarget {
            name: "Missing After Fail".to_string(),
            format: WeightsFormat::Gguf,
            path: PathBuf::from("/nonexistent/other.gguf"),
        })
        .await;
    assert!(missing_after_fail.is_err());
    assert_eq!(engine.status().weights_name, "Broken (GGUF)");
}
