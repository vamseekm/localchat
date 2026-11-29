# Weights Lifecycle and Startup Restore Flow

Covers weight discovery, downloads, cancellation, deletion, loading, and startup auto-restore across `crates/ui`, `crates/api`, `crates/weights`, `crates/inference`, `crates/storage`, and `crates/backend`.

## 1. Catalog and Cache Inspection
- `GET /api/weights` queries `WeightStore` (`crates/weights`), which checks the shared Hugging Face Hub cache (`HF_HUB_CACHE` / `$HF_HOME/hub` / `~/.cache/huggingface/hub`) without making network calls for already-cached GGUF snapshots.
- On startup, `WeightStore` cleans up leftover `.incomplete` download files.

## 2. Download, Progress Polling, and Cancel
1. Clicking **Download** calls `POST /api/weights/{id}/download`, starting an async `hf-hub 1.0` (Xet/HTTP) download job in `WeightStore`.
2. While any weight has an active download state, `crates/ui` polls `GET /api/weights` every `400 ms` and shows a subtle indicator dot on the `Weights` tab.
3. Clicking **Cancel** calls `POST /api/weights/{id}/cancel`, aborting the transfer and removing `.incomplete` files.

## 3. Load Active Weights
1. Clicking **Use in chat** calls `POST /api/weights/{id}/load`.
2. `WeightStore` resolves the cached `.gguf` file into `ResolvedWeights`.
3. `LlamaCppEngine` (`crates/inference`) validates the target file path first, releases any previously loaded weights, and loads the new GGUF file with Metal GPU offload.
4. `crates/api` persists `active_weight_id` in `crates/storage` (`settings`).

## 4. Delete
1. `DELETE /api/weights/{id}` blocks deletion only when the entry is `Ready`, `Loading`, or actively downloading (allowing `Failed` weights to be deleted), and removes snapshot pointers and unreferenced blobs from the HF cache via `WeightStore`.
2. `crates/api` clears stale `active_weight_id` in `crates/storage` if the deleted weight was saved as active.

## 5. Startup Auto-Restore
- `crates/backend` starts `ApiServer::build_with_restore` (`crates/api/src/server.rs`) and spawns the returned `StartupTask`.
- When `settings.auto_load_last_weights` is enabled and `settings.active_weight_id` is in the catalog and cached locally, the background task loads those weights into `LlamaCppEngine` automatically. Missing or removed IDs are ignored cleanly.
