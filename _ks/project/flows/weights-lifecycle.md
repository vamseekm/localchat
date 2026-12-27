# Weights Lifecycle and Startup Restore Flow

Covers weight discovery, downloads, cancellation, deletion, loading, and startup auto-restore across `web/`, `crates/api`, `crates/weights`, `crates/inference`, `crates/storage`, and `crates/backend`.

## 1. Catalog, Cache Discovery, and Hugging Face Search
- `GET /api/weights` queries `WeightStore` (`crates/weights`), which checks the shared Hugging Face Hub cache (`HF_HUB_CACHE` / `$HF_HOME/hub` / `~/.cache/huggingface/hub`) without making network calls for already-cached GGUF snapshots and auto-discovers both completed custom GGUF snapshots and resumable `.incomplete.resume` partial downloads (single-file and multi-shard) outside the built-in catalog so interrupted downloads reappear at the top of the installed weights strip after an app restart.
- `GET /api/weights/search?q=<query>&sort=<trending|newest|downloads|likes>&limit=<n>` queries Hugging Face GGUF repositories (honoring `HF_ENDPOINT` and `HF_TOKEN`) and returns flat repository records ordered by sort mode.
- `GET /api/weights/search/files?repos=<r1,r2>&base_repo=<owner/name>` concurrently fetches loadable `.gguf` precision variants and classified auxiliary sidecars (`draft`, `vision`, `calibration`, `adapter`), grouping complete split shards and sorting by byte size alongside the cleaned Hugging Face model card (`base_repo` README with automatic fallback to primary GGUF repo README).
- On startup, `WeightStore` cleans up bare unresumable `.incomplete` download files across built-in and cached repositories while preserving valid resumable `.incomplete` + `.incomplete.resume` pairs (including variant metadata written on setup and after every chunk) so interrupted Xet downloads surface as `Paused` and resume cleanly on restart.

## 2. Download Queue, Progress Polling, Pause, Resume, and Cancel
1. Clicking **Download** (or **Resume** on a paused row) on a starter or rediscovered local row calls `POST /api/weights/{id}/download`; clicking **Download** or **Resume** on a searched Hugging Face precision calls `POST /api/weights/download` with a `garde`-validated `DownloadHubWeightRequest`, registering the dynamic entry (or reusing a matching built-in ID). `WeightStore` runs one active download at a time and appends additional requests to a persisted FIFO queue (`<cache_dir>/.localchat-download-queue.json`), reporting `Queued { position, downloaded_bytes, total_bytes }` while waiting and automatically promoting the next queued item when the active download completes, fails, pauses, or cancels.
2. While any weight is `downloading` or `queued`, `web/` polls `GET /api/weights` every `400 ms`, sorts active downloads then FIFO queued rows (`#1`, `#2`, ...) then paused rows at the top of the installed weights strip, renders smooth packet-level byte progress, percentage, transfer speed, and ETA (`transferProgress`), syncs live statuses into cached search precision tiles, and shows a subtle indicator dot on the `Weights` tab.
3. Clicking **Pause** calls `POST /api/weights/{id}/pause`, removing the weight from the persisted queue (so manually paused downloads do not auto-resume on restart), stopping an active job's owned `XetRuntime` sockets immediately while keeping `.incomplete` + `.incomplete.resume` blobs on disk, and promoting the next queued download if it held the active slot.
4. Clicking **Cancel** calls `POST /api/weights/{id}/cancel`, stopping an active transfer or removing a queued item, removing that variant's `.incomplete*` files without clobbering sibling downloads in the same repository (plus bare unmatched `.incomplete` files when idle), dropping uncached custom entries from the dynamic list, and promoting the next queued download if it held the active slot.

## 3. Load Active Weights
1. Clicking **Use in chat** calls `POST /api/weights/{id}/load`.
2. `WeightStore` resolves the cached `.gguf` file into `ResolvedWeights`.
3. `LlamaCppEngine` (`crates/inference`) validates the target file path first, releases any previously loaded weights, and loads the new GGUF file with Metal GPU offload.
4. `crates/api` persists `active_weight_id` in `crates/storage` (`settings`).

## 4. Unload Active Weights (On-Demand) and Idle Auto-Unload
1. Clicking **Unload** on Weights or **Unload weights** in the Chat switcher popover calls `POST /api/weights/unload`.
2. `LlamaCppEngine` (`crates/inference`) rejects with `409 Conflict` if a chat stream / `ActivityGuard` turn lease is active (`UnloadError::Busy`) or a load is in progress (`UnloadError::Loading`). Otherwise it transitions `Ready` / `Failed` -> `Unloaded`, cancels any pending idle timer, clears the `idle_unloaded` flag, and drops `LlamaModel` on `spawn_blocking` before returning `200 OK`.
3. `crates/api` clears `active_weight_id` in `crates/storage` while keeping `auto_load_last_weights` untouched, and returns the updated `WeightsResponse` (so the weight can immediately be reloaded or deleted).
4. **Idle auto-unload**: Selecting a timeout in Settings (`Idle auto-unload`: `Off`, `5m`, `15m`, `30m`, `1h`) saves `idle_unload_minutes` via `PATCH /api/settings` and calls `InferenceEngine::set_idle_unload`. When weights stay `Ready` with zero active leases for the configured timeout, the reaper drops `LlamaModel` off-thread, transitions to `Unloaded` with `was_idle_unloaded() == true`, and keeps `settings.active_weight_id` intact.
5. **Automatic reload on next chat turn**: When a user sends a chat message (`POST /api/conversations/{id}/messages` or `POST /api/chat`) after an idle unload, `AppState::ensure_weights_ready_for_chat` automatically reloads the saved cached `active_weight_id` while holding a turn `ActivityGuard`. Manual unloads clear `active_weight_id` and `idle_unloaded`, so they never auto-reload.

## 5. Delete
1. `DELETE /api/weights/{id}` blocks deletion when the entry is `Ready`, `Loading`, actively downloading, or queued (allowing `Failed` or unloaded weights to be deleted), and removes snapshot pointers and unreferenced blobs from the HF cache via `WeightStore`.
2. `crates/api` clears stale `active_weight_id` in `crates/storage` if the deleted weight was saved as active.

## 6. Startup Auto-Restore and Queue Auto-Resume
- `crates/backend` starts `ApiServer::build_with_restore` (`crates/api/src/server.rs`) and spawns the returned `StartupTask`.
- `StartupTask` first calls `WeightStore::resume_queued_downloads()`, automatically resuming any active or queued downloads persisted in `.localchat-download-queue.json` in exact FIFO order (from saved `.incomplete.resume` byte ranges when present) while leaving manually paused weights in `Paused`.
- `restore_saved_weights` applies persisted `settings.idle_unload_minutes` to the inference engine even when `settings.auto_load_last_weights` is disabled. When `settings.auto_load_last_weights` is enabled and `settings.active_weight_id` is in the catalog and cached locally, it also loads those weights into `LlamaCppEngine` automatically. Missing or removed IDs are ignored cleanly.
