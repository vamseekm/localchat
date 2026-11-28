# UI Subsystem (`crates/ui`)

Source paths: `crates/ui/src/`, `crates/ui/assets/`, `crates/ui/index.html`.
Mirror tests: `tests/ui/tests/ui.rs`.
Design and interaction reference: [`../references/ui-guide.md`](../references/ui-guide.md).

## Ownership and Exports
- Shared GPUI frontend compiled for both native macOS desktop and browser WebAssembly (`wasm32-unknown-unknown`).
- `src/lib.rs` (facade) exports `LchatApp` plus public modules `client`, `input`, and `state`.
- Depends only on `protocol` (never `storage`, `weights`, `inference`, `api`, or `backend`).

## Module Layout
- `src/app.rs` and `src/main.rs`: starts `gpui_platform::application()` on native and `gpui_platform::single_threaded_web()` with `gpui_platform::web_init()` on `wasm32`. Registers bundled SIL OFL-1.1 IBM Plex Sans fonts (`crates/ui/assets/fonts/`) on `wasm32`.
- `src/theme.rs`: neutral dark charcoal palette tokens owned by [`../preferences/theme.md`](../preferences/theme.md).
- `src/state.rs`: target-independent UI state (`ActivePage`, `ChatState`, `ConnectionState`, `ConversationsState`, `DisplayMessage`, `SettingsState`, `WeightsState`, `current_unix_ms`, byte/speed/progress formatters, and `thinking_tail_preview`).
- `src/client/` (`mod.rs` facade; `sse.rs`, `native.rs`, `wasm.rs`): cross-target HTTP JSON and SSE streaming client sharing `SseChunkParser`:
  - Native: `reqwest` on a 2-thread Tokio runtime (`LCHAT_BACKEND` / CLI URL defaulting to `http://127.0.0.1:8080`).
  - Browser (`wasm32`): `web-sys` `fetch` + `ReadableStream` + `AbortController` against same-origin `/api/*`.
- `src/input.rs`: minimal `EntityInputHandler` text input (`PromptInput`) supporting typing, `set_text`, cursor movement, selection, clipboard, `Enter` submit, and `Escape` cancel.
- `src/views/` (`mod.rs` facade; `shell.rs`, `topbar.rs`, `sidebar.rs`, `chat.rs`, `weights.rs`, `settings.rs`): exports only `ChatView` for the top bar, collapsible conversation sidebar (`< 760 px` overlay drawer), chat thread, Weights page, and Settings page.
