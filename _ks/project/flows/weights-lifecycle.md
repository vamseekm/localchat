# Weights Lifecycle and Startup Restore Flow

Covers weight discovery, downloads, cancellation, deletion, loading, and startup auto-restore across `crates/ui`, `crates/api`, `crates/weights`, `crates/inference`, `crates/storage`, and `crates/backend`.

## 1. Catalog, Cache Discovery, and Hugging Face Search
- `GET /api/weights` queries `WeightStore` (`crates/weights`), which checks the shared Hugging Face Hub cache (`HF_HUB_CACHE` / `$HF_HOME/hub` / `~/.cache/huggingface/hub`) without making network calls for already-cached GGUF snapshots and auto-discovers cached custom GGUF checkpoints outside the built-in catalog.
- `GET /api/weights/search?q=<query>&sort=<downloads|trending|likes|recent>&limit=<n>` queries Hugging Face GGUF repositories (honoring `HF_ENDPOINT` and `HF_TOKEN`), merges uploaders by normalized model name, and sorts results by downloads, trending, likes, or update time.
- `GET /api/weights/search/files?repos=<r1,r2>&base_repo=<owner/name>` concurrently fetches and merges loadable `.gguf` precision variants across uploaders into one deduplicated list (excluding `mmproj`/`imatrix`/`mtp`, grouping complete split shards, preferring locally cached/downloading entries, and sorting by byte size) alongside the cleaned Hugging Face model card (`base_repo` README with automatic fallback to primary GGUF repo README).
- On startup, `WeightStore` cleans up bare unresumable `.incomplete` download files across built-in and cached repositories while preserving valid resumable `.incomplete` + `.incomplete.resume` pairs so interrupted Xet downloads can resume on retry.

## 2. Download, Progress Polling, Pause, Resume, and Cancel
1. Clicking **Download** (or **Resume** on a paused row) on a starter card calls `POST /api/weights/{id}/download`; clicking **Download** or **Resume** on a searched Hugging Face precision calls `POST /api/weights/download` with a `garde`-validated `DownloadHubWeightRequest`, registering the dynamic entry (or reusing a matching built-in ID) and starting or resuming an async Xet/HTTP download job in `WeightStore`.
2. While any weight has an active download state, `crates/ui` polls `GET /api/weights` every `400 ms`, renders smooth packet-level byte progress, percentage, transfer speed, and ETA (`format_eta`), syncs live statuses into cached search precision tiles, and shows a subtle indicator dot on the `Weights` tab.
3. Clicking **Pause** calls `POST /api/weights/{id}/pause`, stopping the active job's owned `XetRuntime` sockets immediately while keeping `.incomplete` + `.incomplete.resume` blobs on disk so `GET /api/weights` reports `Paused { downloaded_bytes, total_bytes }` across pauses and server restarts.
4. Clicking **Cancel** calls `POST /api/weights/{id}/cancel`, aborting any active transfer, deleting `.incomplete*` files to free disk space, and dropping uncached custom entries from the dynamic list.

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
