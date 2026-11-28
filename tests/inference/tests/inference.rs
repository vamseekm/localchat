use std::path::PathBuf;

use inference::{EngineRouter, InferenceEngine, LlamaCppEngine, OxinferEngine, WeightsTarget};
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

    let wrong_format = engine
        .load_weights(WeightsTarget {
            name: "Wrong".to_string(),
            format: WeightsFormat::Mlx,
            path: PathBuf::from("/nonexistent/mlx"),
        })
        .await;
    assert!(wrong_format.is_err());

    let missing = engine
        .load_weights(WeightsTarget {
            name: "Missing".to_string(),
            format: WeightsFormat::Gguf,
            path: PathBuf::from("/nonexistent/weights.gguf"),
        })
        .await;
    assert!(missing.is_err());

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
}

#[tokio::test]
async fn oxinfer_engine_starts_unloaded_and_rejects_invalid_mlx_targets() {
    let engine = OxinferEngine::new();
    let status = engine.status();
    assert_eq!(status.status, EngineStatus::Unloaded);
    assert_eq!(status.weights_name, "No weights loaded");

    let wrong_format = engine
        .load_weights(WeightsTarget {
            name: "Wrong".to_string(),
            format: WeightsFormat::Gguf,
            path: PathBuf::from("/nonexistent/weights.gguf"),
        })
        .await;
    assert!(wrong_format.is_err());

    let missing = engine
        .load_weights(WeightsTarget {
            name: "Missing (MLX)".to_string(),
            format: WeightsFormat::Mlx,
            path: PathBuf::from("/nonexistent/mlx-dir"),
        })
        .await;
    assert!(missing.is_err());

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.json"), b"{not-json").unwrap();
    let invalid = engine
        .load_weights(WeightsTarget {
            name: "Broken (MLX)".to_string(),
            format: WeightsFormat::Mlx,
            path: dir.path().to_path_buf(),
        })
        .await;
    assert!(invalid.is_err());

    let failed_status = engine.status();
    assert_eq!(failed_status.status, EngineStatus::Failed);
    assert_eq!(failed_status.weights_name, "Broken (MLX)");
    assert!(failed_status.error.is_some());
}

#[tokio::test]
async fn engine_router_dispatches_gguf_and_mlx_targets() {
    let router = EngineRouter::new();
    assert_eq!(router.status().status, EngineStatus::Unloaded);
    assert_eq!(router.status().weights_name, "No weights loaded");

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.json"), b"{bad").unwrap();
    let mlx_err = router
        .load_weights(WeightsTarget {
            name: "Router MLX".to_string(),
            format: WeightsFormat::Mlx,
            path: dir.path().to_path_buf(),
        })
        .await;
    assert!(mlx_err.is_err());
    assert_eq!(router.status().weights_name, "Router MLX");

    let fake_gguf = dir.path().join("broken.gguf");
    std::fs::write(&fake_gguf, b"invalid").unwrap();
    let gguf_err = router
        .load_weights(WeightsTarget {
            name: "Router GGUF".to_string(),
            format: WeightsFormat::Gguf,
            path: fake_gguf,
        })
        .await;
    assert!(gguf_err.is_err());
    assert_eq!(router.status().weights_name, "Router GGUF");

    // Invalid target path on another format must not unload or replace the current active engine.
    let missing_mlx = router
        .load_weights(WeightsTarget {
            name: "Missing MLX".to_string(),
            format: WeightsFormat::Mlx,
            path: PathBuf::from("/nonexistent/mlx-dir"),
        })
        .await;
    assert!(missing_mlx.is_err());
    assert_eq!(router.status().weights_name, "Router GGUF");
}
