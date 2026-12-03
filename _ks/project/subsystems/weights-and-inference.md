# Weights and Inference Subsystems

Source paths: `crates/weights/src/`, `crates/inference/src/`.
Mirror tests: `tests/weights/tests/weights.rs`, `tests/inference/tests/inference.rs`.

## `crates/weights`
Local GGUF weights domain crate powered by `hf-hub 1.0` (with Xet chunk-deduplicated transfers) and zero HTTP server coupling.
- `src/lib.rs` (facade) exports `CatalogWeight`, `ResolvedWeights`, `WeightError`, and `WeightStore`.
- Internal modules: `catalog.rs`, `error.rs` (`InvalidInput`, `NotFound`, `Conflict`, `Upstream`, `Internal`), `hub.rs` (Hugging Face GGUF search with sort options, URL normalization, cross-uploader model merging, polymorphic `gated` decoding, concurrent multi-repo `.gguf` merging, `mmproj`/`imatrix` exclusion, split-shard grouping, precision extraction, cleaned Model Card README + GGUF metadata extraction, deterministic `hf--<slug>--<hash8>` IDs), `resolved.rs`, `download_job.rs` (`DownloadJobState` enum carrying both `AbortHandle` and an isolated owned `XetSession`), `progress.rs`, `downloader.rs`, `xet.rs` (per-job owned `XetSession` with high-performance scaling + 64 MB minimum fetch window, concurrent `HEAD` probing, batched `XetDownloadStreamGroup` + `XetUnorderedDownloadStream` positional writes, rolling 10s speed window, RAII `OwnedXetSessionGuard`), `store.rs` (atomic `AtomicU64` job generations, built-in catalog plus dynamic Hugging Face entries auto-discovered from `cache_dir` on startup and snapshot).
- Uses the shared Hugging Face Hub cache (`HF_HUB_CACHE` / `$HF_HOME/hub` / `~/.cache/huggingface/hub`) via `WeightStore::default()`, and honors `HF_TOKEN` and `HF_ENDPOINT`.
- Supports single-file and multi-shard split GGUF checkpoints across both the built-in starter catalog and any searched Hugging Face GGUF repository:
  - `Qwen3.5 0.8B` (`unsloth/Qwen3.5-0.8B-GGUF` `Q4_K_M`)
  - `Qwen3.6 35B A3B` (`unsloth/Qwen3.6-35B-A3B-GGUF` `UD-Q4_K_M` and `Q8_0`)
  - `Inkling 2 Mini` (`unsloth/Inkling-2-Mini-GGUF` `UD-Q4_K_M` and `UD-Q8_K_XL`)
- Reuses pre-existing cached snapshots and individual cached blobs without re-downloading.
- Batches Xet-advertised files for an entry into one isolated owned `XetSession` (`XetDownloadStreamGroup` + `XetUnorderedDownloadStream`), streams out-of-order chunks directly to disk offsets for smooth live speed without head-of-line stalls, falls back to `hf-hub` for non-Xet HTTP files, tears down the job's owned Xet runtime immediately on cancel or task drop (`XetSession::sigint_abort`, killing every in-flight socket without affecting sibling downloads), deletes `.incomplete` files on cancel/failure/delete only when no sibling entry from the same repository is actively downloading (plus on startup), and removes snapshot pointers plus unreferenced blobs on delete.

## `crates/inference`
Embedded in-process GGUF inference crate with zero HTTP server or storage coupling.
- `src/lib.rs` (facade) exports `InferenceEngine`, `WeightsTarget`, `BoxFuture`, and `LlamaCppEngine`.
- Internal modules: `interface.rs`, `state.rs` (shared `WeightsLifecycle<T>` and GGUF `validate_target`), `llama_cpp.rs`, `prompt.rs`, `utf8.rs`.
- **`LlamaCppEngine`**:
  - Uses `llama-cpp-2` pinned to `utilityai/llama-cpp-rs#1202` (`ocavue-forks/llama-cpp-rs` rev `125e89165384bdb52c1ba37aa026e9cf3410bc4d`, vendoring `llama.cpp v1.1.0`) with Apple `metal` feature on macOS for native `qwen35`/`qwen35moe` and `inkling2`/`inkling2_loop` GGUF support.
  - Runs GGUF weights with full Metal GPU offload, GGUF chat templates (ChatML fallback), explicit Qwen-style `<think>` prompt prefill or skip controlled by `GenerationParams::enable_thinking`, prior-turn `<think>` stripping, persisted `GenerationParams` (`temperature`, `top_p`, `enable_thinking`, optional `system_prompt`), and UTF-8-safe streaming with disconnect cancellation.
  - Validates target `.gguf` file paths before unloading any active weights so invalid load requests preserve working state.
