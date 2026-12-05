# UI Subsystem (`crates/ui`)

Source paths: `crates/ui/src/`, `crates/ui/assets/`, `crates/ui/index.html`.
Mirror tests: `tests/ui/tests/ui.rs`.
Design and interaction reference: [`../references/ui-guide.md`](../references/ui-guide.md).

## Ownership and Exports
- Shared GPUI frontend compiled for both native macOS desktop and browser WebAssembly (`wasm32-unknown-unknown`).
- `src/lib.rs` (facade) exports `LchatApp` plus public modules `client`, `input`, and `state`.
- Depends only on `protocol` (never `storage`, `weights`, `inference`, `api`, or `backend`).

## Module Layout
- `src/app.rs`, `src/main.rs`, and `src/browser.rs`: starts `gpui_platform::application()` on native and `gpui_platform::single_threaded_web()` with `gpui_platform::web_init()` on `wasm32`. Registers bundled SIL OFL-1.1 IBM Plex Sans fonts (`crates/ui/assets/fonts/`) on `wasm32`. `browser.rs` syncs `window.location.pathname`, `history.pushState`/`replaceState`, `document.title`, and `popstate` listeners on `wasm32` (no-op on native).
- `src/theme.rs`: neutral dark charcoal palette tokens owned by [`../preferences/theme.md`](../preferences/theme.md).
- `src/client/` (`mod.rs` facade): cross-target HTTP JSON and SSE streaming client:
  - `endpoints.rs`: single shared definition of all 17 typed API calls (including Hugging Face GGUF search, repo precision listing, and custom download).
  - `sse.rs`: `SseChunkParser`, `endpoint_url`, and shared SSE byte-forwarding/tail-flushing helpers.
  - `native.rs`: `reqwest` + 2-thread Tokio runtime transport and `AbortGuard` (`LCHAT_BACKEND` / CLI URL defaulting to `http://127.0.0.1:8080`).
  - `wasm.rs`: browser `fetch` + `ReadableStream` + `AbortController` transport and `AbortGuard` against same-origin `/api/*`.
- `src/state/` (`mod.rs` facade): target-independent UI state split by domain:
  - `navigation.rs`: `ActivePage`, `AppRoute` (`/chat`, `/chat/{id}`, `/weights`, `/settings` parser, canonicalizer, and document titles), `LoadStatus` (`Loading`, `Loaded`, `Failed`).
  - `chat.rs`: `ChatState`, `ComposerWeightsLabel`, `ConnectionState`, `DisplayMessage`.
  - `thinking.rs`: `ThinkingPreview`, `thinking_tail_preview`.
  - `conversations.rs`: `ConversationsState`, `ConversationGroup`, `current_unix_ms`.
  - `weights.rs`: `WeightsState`, `WeightAction`, `WeightSummary`, `WeightsSearchState`, `HubSearchStatus`, `GroupDetailState`, `format_bytes`, `format_compact_count`, `format_context_length`, `format_speed`, `format_weight_metadata`, `download_progress_ratio`, `download_progress_percent`.
  - `settings.rs`: `SettingsState`, `SettingsSaveState`, `ToggleSettingField`.
- `src/input/` (`mod.rs` facade; `editing.rs`, `ime.rs`, `element.rs`): minimal `EntityInputHandler` text input (`PromptInput`) supporting typing, `set_text`, cursor movement, selection, clipboard, `Enter` submit, and `Escape` cancel.
- `src/components/` (`mod.rs` facade; `primitives.rs`): reusable GPUI building blocks (cards, buttons, error banners, status dots, pill switches, `StepperConfig` numeric steppers, and centered page scroll containers).
- `src/screens/` (`mod.rs` facade): exports `AppShell` and groups each screen's actions and rendering together:
  - `shell.rs`: thin `AppShell` owning shared state, inputs, browser URL routing (`/chat`, `/chat/{id}`, `/weights`, `/settings` with `popstate` sync), page switching, startup restore, weights-status polling (`GET /api/weights/status`), separate read/mutation task slots with request generation guards, and top-level `Render`.
  - `topbar.rs`: top navigation bar, sidebar toggle, brand title, and `Chat | Weights | Settings` segmented switcher (no ambient status pill).
  - `chat/` (`mod.rs`, `actions.rs`, `view.rs`, `sidebar.rs`): generation-guarded chat streaming, conversation CRUD with double-submit guards, collapsible history sidebar (`< 760 px` overlay drawer, no footer), quiet message thread with inline connection errors, thinking disclosure, and footerless composer.
  - `weights/` (`mod.rs`, `actions.rs`, `view.rs`): Hugging Face GGUF search with sort (`Downloads`, `Trending`, `Likes`, `Recent`), Split View master-detail layout with cleaned Model Card and one merged precisions list across uploaders, per-variant guarded download/cancel/delete/load actions, 400 ms download polling synced into search rows, and quiet grouped `Your weights` model cards with inline quantization variant rows.
  - `settings/` (`mod.rs`, `actions.rs`, `view.rs`): settings persistence actions (preserving unsaved form edits across immediate toggles) and quiet Startup, Generation, and Storage cards.
