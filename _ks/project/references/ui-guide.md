# UI Guide

## Theme: Neutral Dark Charcoal
Owned by `crates/ui/src/theme.rs` and user preference [`../preferences/theme.md`](../preferences/theme.md):
- Canvas background: `#111111` (`BG_CANVAS`)
- Surface (top bar, sidebar rail, user card, weights/settings cards, composer): `#181818` (`BG_SURFACE`)
- Elevated surface (status pill, active sidebar item, hover states, error banner): `#222222` (`BG_ELEVATED`)
- Stop button / subtle pill surface: `#2b2b2b` (`BG_STOP`)
- Borders: `#2e2e2e` (`BORDER_SUBTLE`), `#404040` (`BORDER_STRONG`)
- Text: `#ececec` (`TEXT_PRIMARY`), `#cfcfcf` (`TEXT_SECONDARY`), `#949494` (`TEXT_MUTED`)
- Primary action (`Send`, `Save changes`, `Download`, `Use in chat`): `#ececec` background with `#111111` text
- Live ready / saved indicator dot: `#6ee7b7` (`STATUS_READY`); offline/checking dot: `#949494` (`STATUS_OFFLINE`)

## Pattern: Collapsible Conversation Sidebar + `Chat | Weights | Settings` (Option A)
Used by `crates/ui/src/screens/` (`AppShell`):
- **When to use**: Multi-conversation local LLM chat with persisted backend history, Hugging Face weights management, and local settings shared identically on native macOS desktop and WebAssembly browser panes.
- **Structure**:
  1. Fixed `52 px` top bar (`crates/ui/src/screens/topbar.rs`): Chat sidebar toggle button (`30×30 px`), `lchat` title, segmented `Chat | Weights | Settings` switcher (with subtle active-download dot on `Weights`), and right-aligned live status pill (full label on desktop; compact `Ready` / `Unloaded` / `Offline` below `560 px`).
  2. **Chat page + Collapsible Sidebar** (`crates/ui/src/screens/chat/sidebar.rs`, `crates/ui/src/screens/chat/view.rs`):
     - Desktop (`>= 760 px`): `248 px` collapsible left sidebar (`#181818`, `1 px` right border `#2e2e2e`, `12 px` padding) with `+ New chat`, date-grouped saved conversations (`Today`, `Yesterday`, `Earlier`), inline rename (`Edit`) and delete (`Del`) controls on the active row, and a `Local DB` count footer. Right pane holds the centered `max-width: 720 px` message thread (`20 px` horizontal inset, `20 px` gap) and bottom composer (`PromptInput` + `Send` / `Stop`).
     - Narrow (`< 760 px`): Sidebar auto-collapses into a compact top title bar (`+ New` button + clickable title) and opens as a `268 px` left overlay drawer with backdrop dismiss so messages retain full width (`14 px` horizontal inset).
  3. **Weights page** (`crates/ui/src/screens/weights/view.rs`): Scrollable view (`id("weights-scroll")`, centered `max-width: 960 px`, `20 px` horizontal inset, `28 px` vertical padding) with a Hugging Face GGUF search bar (`PromptInput` with inline `Clear` and `Search` button), sort bar (`Downloads`, `Trending`, `Likes`, `Recent`), Split View search panel (left model list, right Model Card + single merged precision list), and `Your weights` `#181818` model cards (`#2e2e2e` border, `10 px` radius, `16 px` padding) grouping quantizations as compact `#111111` variant rows inside one card per model (ordered with active downloads first, then active/downloaded models, then remaining starter models).
  4. **Settings page** (`crates/ui/src/screens/settings/view.rs`): Single-column scrollable settings view (`id("settings-scroll")`, centered `max-width: 720 px`, matching the Weights card system) with three `#181818` cards:
     - **Startup weights**: Auto-load last active weights toggle + saved active weights status row.
     - **Generation defaults**: `Enable thinking` toggle (default on, synced with the chat composer `Think` pill), optional `System prompt` (`PromptInput`), wrapping `Temperature` (`0.0–2.0`, `±0.10` stepper) and `Top-p` (`0.1–1.0`, `±0.05` stepper) controls, `Save changes`, `Reset defaults`, and inline `Saved` / `Unsaved changes` indicator.
     - **Local storage**: Read-only SQLite database file path and saved conversation/message counts.

## Pattern: Minimal Left-Rail Thinking Disclosure + Composer `Think` Pill (Option A)
Used by `crates/ui/src/screens/chat/view.rs` and `crates/ui/src/state/thinking.rs`:
- **When to use**: Displaying optional model reasoning (`<think>...</think>`) on assistant replies without adding heavy boxed chrome to the chat thread, while allowing one-click per-turn thinking control.
- **How it works**:
  - `protocol::ParsedMessage::parse` separates thinking text from the final answer and hides empty `<think></think>` blocks completely (including legacy saved turns).
  - Non-empty thinking blocks (both live streaming and saved) show only the last 3 visual lines by default (`thinking_tail_preview`, prefixed with `… ` when earlier lines are omitted) beside a `2 px` left rail (`#2e2e2e`, or `#404040` while live streaming, `12 px` left padding, `12.5 px` `#949494` text).
  - When earlier lines are omitted, clicking the header (`+ Thinking · N words · Show full`) or the truncated preview expands to the full thinking text (`− Thinking · N words · Show less`); clicking again returns to the compact 3-line tail view.
  - A compact `Think` pill (`30 px` height, `#6ee7b7` dot when active) sits left of `Send` / `Stop` in the composer and persists immediately via `PATCH /api/settings` without overwriting unsaved Settings form edits.
- **Keyboard, async state, and interaction**:
  - Initial fetches track explicit `LoadStatus` (`Loading`, `Loaded`, `Failed`) so first-load failures show clear unavailable/error text instead of infinite `"Loading..."` indicators.
  - Read refreshes and user mutations use separate task slots with request generation checks and double-submit guards so switching tabs never cancels in-flight weight loads or settings saves.
  - `PromptInput` receives focus on startup (Chat composer on `/chat` or `/chat/{id}`, Weights search input on `/weights`), on click, after creating or selecting a conversation, and when switching back to `Chat` or `Weights`.
  - Browser URLs map 1:1 to pages and conversations (`/chat`, `/chat/{id}`, `/weights`, `/settings`), normalizing `/` and trailing slashes via `replaceState`, pushing in-app navigation via `pushState`, and restoring page/chat state on reload and browser Back/Forward (`popstate`).
  - `Enter` submits non-blank prompts (auto-creating a saved conversation when none exists), saves inline conversation renames, or saves Settings when focused in the system prompt field; `Escape` cancels inline rename.
  - `Stop` aborts the active SSE stream immediately (`AbortGuard`) while preserving partial tokens both in UI and in SQLite.
  - Switching conversations aborts any active stream cleanly before hydrating the target thread so tokens never bleed across conversations.
  - `Weights` downloads poll `GET /api/weights` every `400 ms` only while a download is active.

## Pattern: Hugging Face Split View with Model Card and Merged Precision List
Used by `crates/ui/src/screens/weights/{actions.rs,view.rs}` and `crates/ui/src/state/weights.rs`:
- **When to use**: Searching remote Hugging Face GGUF models, sorting by popularity or recency, reading the model card, and picking any available bit precision from one merged list without separate uploader tabs.
- **How it works**:
  - Top search bar (`weights_search_input` + `Search` button; `Enter` submits, `Escape` or `Clear` resets to idle) and sort switcher (`Downloads`, `Trending`, `Likes`, `Recent`) query `GET /api/weights/search`, merging uploaders by normalized model name.
  - Desktop (`>= 760 px`) renders a side-by-side `#181818` Split View (`272 px` left model list showing model name, primary repo, and GGUF publisher summary beside the right detail pane). Narrow (`< 760 px`) stacks into a model list or selected detail pane with a `Back to models` button.
  - The detail pane shows the model title, canonical repo and merged GGUF publishers, the cleaned Hugging Face **Model card** (source repo in the header, structured GGUF architecture, parameter count, context length, license, update date, plus collapsible plain-text README excerpt) above one merged **Precisions** list (`IQ2_XXS` through `BF16`/`F16`/`F32`, deduplicated across uploaders and sorted by byte size) showing each row's publishing `owner/repo` alongside the filename (desktop) or under the precision label (narrow) with direct per-row `Download`, `Cancel`, `Use in chat`, or `Active` actions synced live during 400 ms polling.
