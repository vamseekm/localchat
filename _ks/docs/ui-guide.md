# UI Guide

## Theme: Neutral Dark Charcoal
Owned by `crates/ui/src/theme.rs` and user preference `_ks/docs/preferences/theme.md`:
- Canvas background: `#111111` (`BG_CANVAS`)
- Surface (top bar, sidebar rail, user card, weights/settings cards, composer): `#181818` (`BG_SURFACE`)
- Elevated surface (status pill, active sidebar item, hover states, error banner): `#222222` (`BG_ELEVATED`)
- Stop button / subtle pill surface: `#2b2b2b` (`BG_STOP`)
- Borders: `#2e2e2e` (`BORDER_SUBTLE`), `#404040` (`BORDER_STRONG`)
- Text: `#ececec` (`TEXT_PRIMARY`), `#cfcfcf` (`TEXT_SECONDARY`), `#949494` (`TEXT_MUTED`)
- Primary action (`Send`, `Save changes`, `Download`, `Use in chat`): `#ececec` background with `#111111` text
- Live ready / saved indicator dot: `#6ee7b7` (`STATUS_READY`); offline/checking dot: `#949494` (`STATUS_OFFLINE`)

## Pattern: Collapsible Conversation Sidebar + `Chat | Weights | Settings` (Option A)
Used by `crates/ui/src/views/` (`ChatView`):
- **When to use**: Multi-conversation local LLM chat with persisted backend history, Hugging Face weights management, and local settings shared identically on native macOS desktop and WebAssembly browser panes.
- **Structure**:
  1. Fixed `52 px` top bar (`crates/ui/src/views/topbar.rs`): Chat sidebar toggle button (`30×30 px`), `lchat` title, segmented `Chat | Weights | Settings` switcher (with subtle active-download dot on `Weights`), and right-aligned live status pill (full label on desktop; compact `Ready` / `Unloaded` / `Offline` below `560 px`).
  2. **Chat page + Collapsible Sidebar** (`crates/ui/src/views/sidebar.rs`, `crates/ui/src/views/chat.rs`):
     - Desktop (`>= 760 px`): `248 px` collapsible left sidebar (`#181818`, `1 px` right border `#2e2e2e`, `12 px` padding) with `+ New chat`, date-grouped saved conversations (`Today`, `Yesterday`, `Earlier`), inline rename (`Edit`) and delete (`Del`) controls on the active row, and a `Local DB` count footer. Right pane holds the centered `max-width: 720 px` message thread (`20 px` horizontal inset, `20 px` gap) and bottom composer (`PromptInput` + `Send` / `Stop`).
     - Narrow (`< 760 px`): Sidebar auto-collapses into a compact top title bar (`+ New` button + clickable title) and opens as a `268 px` left overlay drawer with backdrop dismiss so messages retain full width (`14 px` horizontal inset).
  3. **Weights page** (`crates/ui/src/views/weights.rs`): Single-column scrollable catalog (`id("weights-scroll")`, centered `max-width: 720 px`, `20 px` horizontal inset, `28 px` vertical padding) with `#181818` cards (`#2e2e2e` border, `10 px` radius, `16 px` padding).
  4. **Settings page** (`crates/ui/src/views/settings.rs`): Single-column scrollable settings view (`id("settings-scroll")`, centered `max-width: 720 px`, matching the Weights card system) with three `#181818` cards:
     - **Startup weights**: Auto-load last active weights toggle + saved active weights status row.
     - **Generation defaults**: Optional `System prompt` (`PromptInput`), wrapping `Temperature` (`0.0–2.0`, `±0.10` stepper) and `Top-p` (`0.1–1.0`, `±0.05` stepper) controls, `Save changes`, `Reset defaults`, and inline `Saved` / `Unsaved changes` indicator.
     - **Local storage**: Read-only SQLite database file path and saved conversation/message counts.
- **Keyboard & interaction**:
  - `PromptInput` receives focus on startup, on click, after creating or selecting a conversation, and when switching back to `Chat`.
  - `Enter` submits non-blank prompts (auto-creating a saved conversation when none exists), saves inline conversation renames, or saves Settings when focused in the system prompt field; `Escape` cancels inline rename.
  - `Stop` aborts the active SSE stream immediately (`AbortGuard`) while preserving partial tokens both in UI and in SQLite.
  - Switching conversations aborts any active stream cleanly before hydrating the target thread so tokens never bleed across conversations.
  - `Weights` downloads poll `GET /api/weights` every `400 ms` only while a download is active.
