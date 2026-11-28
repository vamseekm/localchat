# Weights and Inference Subsystems

Source paths: `crates/weights/src/`, `crates/inference/src/`.
Mirror tests: `tests/weights/tests/weights.rs`, `tests/inference/tests/inference.rs`.

## `crates/weights`
Local GGUF and MLX weights domain crate powered by `hf-hub 1.0` (with Xet chunk-deduplicated transfers) and zero HTTP server coupling.
- `src/lib.rs` (facade) exports `CatalogWeight`, `ResolvedWeights`, `WeightError`, and `WeightStore`.
- Internal modules: `catalog.rs`, `error.rs`, `resolved.rs`, `download_job.rs` (`DownloadJobState` enum), `progress.rs`, `downloader.rs`, `store.rs` (atomic `AtomicU64` job generations).
- Uses the shared Hugging Face Hub cache (`HF_HUB_CACHE` / `$HF_HOME/hub` / `~/.cache/huggingface/hub`) via `WeightStore::default()`, and honors `HF_TOKEN` and `HF_ENDPOINT`.
- Supports both single-file GGUF (`unsloth/Qwen3.5-0.8B-GGUF`) and multi-file MLX checkpoints (`mlx-community/Qwen3.5-0.8B-MLX-4bit`).
- Reuses pre-existing cached snapshots without network calls.
- Streams live cumulative Xet/HTTP download progress, deletes `.incomplete` files on cancel and startup, and removes snapshot pointers plus unreferenced blobs on delete.

## `crates/inference`
Embedded in-process inference crate with zero HTTP server or storage coupling.
- `src/lib.rs` (facade) exports `InferenceEngine`, `WeightsTarget`, `BoxFuture`, `EngineRouter`, `LlamaCppEngine`, and `OxinferEngine`.
- Internal modules: `interface.rs`, `state.rs` (shared `WeightsLifecycle<T>` and `validate_target`), `llama_cpp.rs`, `oxinfer.rs`, `router.rs`, `prompt.rs`, `utf8.rs`.
- **`LlamaCppEngine`**:
  - Uses `llama-cpp-2` `0.1.161` with Apple `metal` feature on macOS and native `qwen35` support.
  - Runs GGUF weights with full Metal GPU offload, GGUF chat templates (ChatML fallback), explicit Qwen-style `<think>` prompt prefill or skip controlled by `GenerationParams::enable_thinking`, prior-turn `<think>` stripping, persisted `GenerationParams` (`temperature`, `top_p`, `enable_thinking`, optional `system_prompt`), and UTF-8-safe streaming with disconnect cancellation.
- **`OxinferEngine`**:
  - Uses pure-Rust `oxinfer` `0.0.24` (`gpu` feature with runtime Metal kernels on macOS).
  - Runs MLX safetensors checkpoints (`config.json`, `tokenizer.json`, `model.safetensors`), initializes with shared `DEFAULT_TEMPERATURE`/`DEFAULT_TOP_P`, applies persisted `GenerationParams` (including `enable_thinking`), wraps `delta.thinking` tokens in `<think>...</think>` to match GGUF output, strips prior-turn `<think>` blocks, supports `Flow::Stop` cancellation, and reuses KV prefixes across turns.
- **`EngineRouter`**:
  - Validates target paths before unloading any active engine, dispatches `WeightsFormat::Gguf` to `LlamaCppEngine` and `WeightsFormat::Mlx` to `OxinferEngine`, and unloads the inactive engine on every switch to free unified memory.
