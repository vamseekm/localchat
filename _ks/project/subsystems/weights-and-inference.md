# Weights and Inference Subsystems

Source paths: `crates/weights/src/`, `crates/inference/src/`.
Mirror tests: `tests/weights/tests/weights.rs`, `tests/inference/tests/inference.rs`.

## `crates/weights`
Local GGUF and MLX weights domain crate powered by `hf-hub 1.0` (with Xet chunk-deduplicated transfers) and zero HTTP server coupling.
- `src/lib.rs` (facade) exports `CatalogWeight`, `ResolvedWeights`, `WeightError`, and `WeightStore`.
- Internal modules: `catalog.rs`, `error.rs`, `resolved.rs`, `download_job.rs` (`DownloadJobState` enum carrying both `AbortHandle` and an isolated owned `XetSession`), `progress.rs`, `downloader.rs`, `xet.rs` (per-job owned `XetSession` with high-performance scaling + 64 MB minimum fetch window, concurrent `HEAD` probing, batched `XetDownloadStreamGroup` + `XetUnorderedDownloadStream` positional writes, rolling 10s speed window, RAII `OwnedXetSessionGuard`), `store.rs` (atomic `AtomicU64` job generations).
- Uses the shared Hugging Face Hub cache (`HF_HUB_CACHE` / `$HF_HOME/hub` / `~/.cache/huggingface/hub`) via `WeightStore::default()`, and honors `HF_TOKEN` and `HF_ENDPOINT`.
- Supports single-file GGUF and single/multi-shard MLX checkpoints across the built-in catalog:
  - `Qwen3.5 0.8B` (`unsloth/Qwen3.5-0.8B-GGUF` `Q4_K_M`, `mlx-community/Qwen3.5-0.8B-MLX-4bit`)
  - `Qwen3.6 35B A3B` (`unsloth/Qwen3.6-35B-A3B-GGUF` `UD-Q4_K_M` and `Q8_0`, `mlx-community/Qwen3.6-35B-A3B-4bit` 4 shards)
  - `Inkling 2 Mini` (`unsloth/Inkling-2-Mini-GGUF` `UD-Q4_K_M` and `UD-Q8_K_XL`, `mlx-community/Inkling-2-Mini-4bit` 4 shards)
- Reuses pre-existing cached snapshots and individual cached blobs without re-downloading.
- Batches all Xet-advertised files for an entry into one isolated owned `XetSession` (`XetDownloadStreamGroup` + `XetUnorderedDownloadStream`), streams out-of-order chunks directly to disk offsets for smooth live speed without head-of-line stalls, falls back to `hf-hub` for non-Xet HTTP files, tears down the job's owned Xet runtime immediately on cancel or task drop (`XetSession::sigint_abort`, killing every in-flight socket without affecting sibling downloads), deletes `.incomplete` files on cancel/failure/delete only when no sibling entry from the same repository is actively downloading (plus on startup), and removes snapshot pointers plus unreferenced blobs on delete.

## `crates/inference`
Embedded in-process inference crate with zero HTTP server or storage coupling.
- `src/lib.rs` (facade) exports `InferenceEngine`, `WeightsTarget`, `BoxFuture`, `EngineRouter`, `LlamaCppEngine`, and `OxinferEngine`.
- Internal modules: `gguf.rs` (bounded GGUF header `general.architecture` reader), `interface.rs`, `state.rs` (shared `WeightsLifecycle<T>` and `validate_target`), `llama_cpp.rs`, `oxinfer.rs`, `router.rs`, `prompt.rs`, `utf8.rs`.
- **`LlamaCppEngine`**:
  - Uses `llama-cpp-2` `0.1.161` with Apple `metal` feature on macOS and native `qwen35`/`qwen35moe` support.
  - Runs GGUF weights with full Metal GPU offload, GGUF chat templates (ChatML fallback), explicit Qwen-style `<think>` prompt prefill or skip controlled by `GenerationParams::enable_thinking`, prior-turn `<think>` stripping, persisted `GenerationParams` (`temperature`, `top_p`, `enable_thinking`, optional `system_prompt`), and UTF-8-safe streaming with disconnect cancellation.
- **`OxinferEngine`**:
  - Uses pure-Rust `oxinfer` `0.0.24` (`gpu` feature with runtime Metal kernels on macOS).
  - Runs both MLX safetensors checkpoints (`config.json`, `tokenizer.json`, single or sharded `.safetensors`) and `inkling2`/`inkling2_loop` GGUF files, initializes with shared `DEFAULT_TEMPERATURE`/`DEFAULT_TOP_P`, applies persisted `GenerationParams` (including `enable_thinking`), wraps `delta.thinking` tokens in `<think>...</think>` to match GGUF output, strips prior-turn `<think>` blocks, supports `Flow::Stop` cancellation, and reuses KV prefixes across turns.
  - Note: `oxinfer` `0.0.24` converts affine 8-bit MLX checkpoints to 4-bit in memory (`Quant::stored` forces `Quant::Q4` when `files.is_mlx()`), so true 8-bit support is provided via GGUF (`Q8_0` / `UD-Q8_K_XL`).
- **`EngineRouter`**:
  - Validates target paths before unloading any active engine, routes `WeightsFormat::Mlx` and `inkling2`/`inkling2_loop` GGUF files (detected via `gguf.rs`) to `OxinferEngine`, routes all other `WeightsFormat::Gguf` files to `LlamaCppEngine`, and unloads the inactive engine on every switch to free unified memory.
