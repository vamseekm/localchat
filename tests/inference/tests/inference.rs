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

    let missing_gguf = engine
        .load_weights(WeightsTarget {
            name: "Missing (GGUF)".to_string(),
            format: WeightsFormat::Gguf,
            path: PathBuf::from("/nonexistent/weights.gguf"),
        })
        .await;
    assert!(missing_gguf.is_err());

    let missing = engine
        .load_weights(WeightsTarget {
            name: "Missing (MLX)".to_string(),
            format: WeightsFormat::Mlx,
            path: PathBuf::from("/nonexistent/mlx-dir"),
        })
        .await;
    assert!(missing.is_err());

    let dir = tempfile::tempdir().unwrap();
    let corrupt_gguf = dir.path().join("broken.gguf");
    std::fs::write(&corrupt_gguf, b"not-a-real-gguf-file").unwrap();
    let invalid_gguf = engine
        .load_weights(WeightsTarget {
            name: "Broken (GGUF)".to_string(),
            format: WeightsFormat::Gguf,
            path: corrupt_gguf,
        })
        .await;
    let invalid_gguf_err = invalid_gguf.unwrap_err().to_string();
    assert!(
        invalid_gguf_err.contains("oxinfer"),
        "expected oxinfer to attempt loading GGUF target, got: {invalid_gguf_err}"
    );
    assert_eq!(engine.status().status, EngineStatus::Failed);
    assert_eq!(engine.status().weights_name, "Broken (GGUF)");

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

fn write_minimal_gguf_header(path: &std::path::Path, architecture: &str) {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"GGUF");
    buf.extend_from_slice(&3u32.to_le_bytes()); // version 3
    buf.extend_from_slice(&0u64.to_le_bytes()); // tensor_count
    buf.extend_from_slice(&3u64.to_le_bytes()); // kv_count

    // Leading scalar and string KV entries before `general.architecture` verify header skipping.
    let qver_key = b"general.quantization_version";
    buf.extend_from_slice(&(qver_key.len() as u64).to_le_bytes());
    buf.extend_from_slice(qver_key);
    buf.extend_from_slice(&4u32.to_le_bytes()); // GGUF_TYPE_UINT32
    buf.extend_from_slice(&2u32.to_le_bytes());

    let name_key = b"general.name";
    buf.extend_from_slice(&(name_key.len() as u64).to_le_bytes());
    buf.extend_from_slice(name_key);
    buf.extend_from_slice(&8u32.to_le_bytes()); // GGUF_TYPE_STRING
    let name_val = b"synthetic-fixture";
    buf.extend_from_slice(&(name_val.len() as u64).to_le_bytes());
    buf.extend_from_slice(name_val);

    let key = b"general.architecture";
    buf.extend_from_slice(&(key.len() as u64).to_le_bytes());
    buf.extend_from_slice(key);
    buf.extend_from_slice(&8u32.to_le_bytes()); // GGUF_TYPE_STRING
    buf.extend_from_slice(&(architecture.len() as u64).to_le_bytes());
    buf.extend_from_slice(architecture.as_bytes());
    std::fs::write(path, buf).unwrap();
}

#[tokio::test]
async fn engine_router_routes_inkling2_loop_gguf_to_oxinfer_and_qwen35moe_to_llama_cpp() {
    let router = EngineRouter::new();
    let dir = tempfile::tempdir().unwrap();

    let inkling_gguf = dir.path().join("inkling.gguf");
    write_minimal_gguf_header(&inkling_gguf, "inkling2_loop");
    let inkling_err = router
        .load_weights(WeightsTarget {
            name: "Inkling 2 Mini 4-bit (GGUF)".to_string(),
            format: WeightsFormat::Gguf,
            path: inkling_gguf,
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(
        inkling_err.contains("oxinfer"),
        "expected inkling2_loop GGUF to route to oxinfer, got: {inkling_err}"
    );
    assert_eq!(router.status().weights_name, "Inkling 2 Mini 4-bit (GGUF)");

    let qwen_gguf = dir.path().join("qwen35moe.gguf");
    write_minimal_gguf_header(&qwen_gguf, "qwen35moe");
    let qwen_err = router
        .load_weights(WeightsTarget {
            name: "Qwen3.6 35B A3B 4-bit (GGUF)".to_string(),
            format: WeightsFormat::Gguf,
            path: qwen_gguf,
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(
        !qwen_err.contains("oxinfer"),
        "expected qwen35moe GGUF to route to llama.cpp, got: {qwen_err}"
    );
    assert_eq!(router.status().weights_name, "Qwen3.6 35B A3B 4-bit (GGUF)");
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
