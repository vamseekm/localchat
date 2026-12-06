# UI Guide

## Guideline: Quiet UI (No Unnecessary or Explanatory Labels)
Owned by [`../preferences/quiet-ui.md`](../preferences/quiet-ui.md) and enforced across `web/src/routes/`:

Every piece of visible text must earn its place in one of four categories:
1. **Real content**: chat messages, conversation titles, date buckets (`Today`, `Yesterday`, `Earlier`), model card specs and README text, precision/size/repo rows, and the SQLite database file path.
2. **Direct actions and self-explanatory controls**: `+ New chat`, `Send`, `Stop`, `Think`, `Open Weights`, `Download`, `Pause`, `Resume`, `Cancel`, `Use in chat`, `Delete`, `Save`, `Reset`, `Auto-load last weights`, `Enable thinking`, `System prompt`, `Temperature`, `Top-p`.
3. **Live progress and brief mutation feedback**: active download progress bars (`downloaded / total · %` and `speed · ETA`), paused download progress bars (`downloaded / total · %` and `Paused` with muted `#949494` fill), `Thinking...`, `Saving...`, `Saved`, `Unsaved`, and active-download dot on `Weights`.
4. **Unexpected errors**: inline `error_banner` messages when the backend is offline, weights fail to load, a download fails, or an API call fails.

Do not add:
- **Ambient status pills** for normal or idle state (such as `Model · Ready`, `No weights loaded`, or `Checking backend...` in the top bar).
- **Footer counters, zero-state messages, or internal plumbing labels** (`0 saved chats`, `Local DB`, `same-origin`, `0 conversations · 0 messages`, `1 downloading · 2 downloaded`, `No saved chats yet.`).
- **Explanatory subtitles, helper sentences, or micro text below controls** (`Enter to send · Saved automatically`, `Saved on this device`, `Applied to new replies`, `Higher is more varied`, `Optional`, or disk paths under page headings).
- **Redundant tags or repeated state text** (`[GGUF]` chips when all weights are GGUF, `[Downloading]` chips next to a progress bar, `Active in chat` next to `Active`, `Ready to load` next to `Use in chat`, an `Action` column header above buttons, or repeating the active sort label inside a list header).
- **Obvious role or chrome labels** (`You`, `Assistant`, `Streaming reply...`, `Sort by`, thinking word counts, or `Show full` / `Show less` on thinking headers).

## Theme: Neutral Dark Charcoal
Owned by `web/src/app.css` and user preference [`../preferences/theme.md`](../preferences/theme.md):
- Cards, the composer, and switch tracks use a 6 px corner radius. Controls use 4 px and progress bars use 2 px. Switch knobs and status dots are circular.
- Font: bundled IBM Plex Sans (`web/static/fonts/`, Regular and SemiBold only).
- Canvas background: `#111111` (`BG_CANVAS`)
- Surface (top bar, sidebar rail, user card, weights/settings cards, composer): `#181818` (`BG_SURFACE`)
- Elevated surface (active sidebar item, hover states, error banner): `#222222` (`BG_ELEVATED`)
- Stop button / secondary control surface: `#2b2b2b` (`BG_STOP`)
- Borders: `#2e2e2e` (`BORDER_SUBTLE`), `#404040` (`BORDER_STRONG`)
- Text: `#ececec` (`TEXT_PRIMARY`), `#cfcfcf` (`TEXT_SECONDARY`), `#949494` (`TEXT_MUTED`)
- Primary action (`Send`, `Save`, `Download`, `Use in chat`): `#ececec` background with `#111111` text
- Live active / saved indicator dot: `#6ee7b7` (`STATUS_READY`); inactive dot: `#949494` (`STATUS_OFFLINE`)

## Pattern: Collapsible Conversation Sidebar + `Chat | Weights | Settings` (Option A)
Used by `web/src/routes/`:
- **When to use**: Multi-conversation local LLM chat with persisted backend history, Hugging Face weights management, and local settings shared identically on native macOS desktop and WebAssembly browser panes.
- **Structure**:
  1. Fixed `52 px` top bar (`web/src/routes/+layout.svelte`): Chat sidebar toggle button (`30x30 px`), `lchat` title, and segmented `Chat | Weights | Settings` switcher (with subtle active-download dot on `Weights`). No top-right status pill.
  2. **Chat page + Collapsible Sidebar** (`web/src/routes/chat/[[id]]/+page.svelte`):
     - Desktop (`>= 760 px`): `248 px` collapsible left sidebar (`#181818`, `1 px` right border `#2e2e2e`, `12 px` padding) with `+ New chat`, date-grouped saved conversations (`Today`, `Yesterday`, `Earlier`), and inline rename (`Edit`) and delete (`Del`) controls on the active row. No sidebar footer or empty-list filler. Right pane holds the centered `max-width: 720 px` message thread (`20 px` horizontal inset, `20 px` gap) and bottom composer (the text input + `Think` + `Send` / `Stop`, plus one quiet clickable loaded-weights line directly below the input box while weights are ready or loading). User prompts render inside `#181818` cards; assistant replies render directly on `#111111` canvas without `You` / `Assistant` headers. Empty ready threads stay blank; unloaded empty threads show only `Open Weights`. Offline or load-failed states appear inline via `error_banner`.
     - Narrow (`< 760 px`): Sidebar auto-collapses into a compact top title bar (`+ New` button + clickable title) and opens as a `268 px` left overlay drawer with backdrop dismiss so messages retain full width (`14 px` horizontal inset).
  3. **Weights page** (`web/src/routes/weights/+page.svelte`): Scrollable view (`id("weights-scroll")`, centered `max-width: 960 px`, `20 px` horizontal inset, `28 px` vertical padding) with a plain `Weights` heading, Hugging Face search bar (the text input with inline `Clear` and `Search` button), sort bar (`Downloads`, `Trending`, `Likes`, `Recent`), Split View search panel (left model list, right Model Card + single merged precision list), and `Your weights` `#181818` model cards (`#2e2e2e` border, `6 px` radius, `16 px` padding) grouping quantizations as compact `#111111` variant rows inside one card per model (ordered with active downloads first, then paused downloads, then active/downloaded models, then remaining starter models). Each model header shows the model name, factual metadata (`format_weight_metadata`, omitting `GGUF`), and shared repo when all variants share one; each variant row shows quantization, size, optional repo, action controls (`Pause` + `Cancel` while downloading; `Resume` + `Cancel` while paused), and an active progress bar (`#ececec` fill, `downloaded / total · %` left, `speed · ETA` right), paused progress bar (`#949494` fill, `downloaded / total · %` left, `Paused` right), or error banner when applicable.
  4. **Settings page** (`web/src/routes/settings/+page.svelte`): Single-column scrollable settings view (`id("settings-scroll")`, centered `max-width: 720 px`, matching the Weights card system) with a plain `Settings` heading and three `#181818` cards:
     - **Startup**: `Auto-load last weights` toggle, plus a `Last active` inset row shown only when a weight is saved.
     - **Generation**: `Enable thinking` toggle (default on, synced with the chat composer `Think` toggle), `System prompt` (the text input), wrapping `Temperature` (`0.0 - 2.0`, `±0.10` stepper) and `Top-p` (`0.1 - 1.0`, `±0.05` stepper) controls, `Save`, `Reset`, and transient `Saved` / `Unsaved` / `Saving...` indicator.
     - **Storage**: Read-only `Database` SQLite file path.

## Pattern: Minimal Left-Rail Thinking Disclosure + Composer `Think` Toggle
Used by `web/src/routes/chat/[[id]]/+page.svelte` and `web/src/lib/chat/Reply.svelte`:
- **When to use**: Displaying optional model reasoning (`<think>...</think>`) on assistant replies without adding heavy boxed chrome to the chat thread, while allowing one-click per-turn thinking control.
- **How it works**:
  - `protocol::ParsedMessage::parse` separates thinking text from the final answer and hides empty `<think></think>` blocks completely (including legacy saved turns).
  - Non-empty thinking blocks (both live streaming and saved) show only the last 3 visual lines by default (`web/src/lib/chat/Reply.svelte`) beside a `2 px` left rail (`#2e2e2e`, or `#404040` while live streaming, `12 px` left padding, `12.5 px` `#949494` text).
  - When earlier lines are omitted, clicking the header (`+ Thinking`) or the truncated preview expands to the full thinking text (`− Thinking`); clicking again returns to the compact 3-line tail view.
  - A compact `Think` toggle (`30 px` height, `#6ee7b7` dot when active) sits left of `Send` / `Stop` in the composer and persists immediately via `PATCH /api/settings` without overwriting unsaved Settings form edits.
- **Keyboard, async state, and interaction**:
  - Initial fetches track loading, ready, and error states so first-load failures show clear unavailable/error text instead of infinite `Loading...` indicators.
  - Read refreshes and user mutations use separate task slots with request generation checks and double-submit guards so switching tabs never cancels in-flight weight loads or settings saves.
  - the text input receives focus on startup (Chat composer on `/chat` or `/chat/{id}`, Weights search input on `/weights`), on click, after creating or selecting a conversation, and when switching back to `Chat` or `Weights`.
  - Browser URLs map 1:1 to pages and conversations (`/chat`, `/chat/{id}`, `/weights`, `/settings`), normalizing `/` and trailing slashes via `replaceState`, pushing in-app navigation via `pushState`, and restoring page/chat state on reload and browser Back/Forward (`popstate`).
  - `Enter` submits non-blank prompts (auto-creating a saved conversation when none exists), saves inline conversation renames, or saves Settings when focused in the system prompt field; `Escape` cancels inline rename.
  - `Stop` aborts the active SSE stream immediately (`AbortController`) while preserving partial tokens both in UI and in SQLite.
  - Switching conversations aborts any active stream cleanly before hydrating the target thread so tokens never bleed across conversations.
  - `Weights` downloads poll `GET /api/weights` every `400 ms` only while a download is active.

## Pattern: Hugging Face Split View with Model Card and Merged Precision List
Used by `web/src/routes/weights/+page.svelte` and `web/src/lib/weights/Hub.svelte`:
- **When to use**: Searching remote Hugging Face GGUF models, sorting by popularity or recency, reading the model card, and picking any available bit precision from one merged list without separate uploader tabs.
- **How it works**:
  - Top search bar (`weights_search_input` + `Search` button; `Enter` submits, `Escape` or `Clear` resets to idle) and sort switcher (`Downloads`, `Trending`, `Likes`, `Recent`) query `GET /api/weights/search`, merging uploaders by normalized model name.
  - Desktop (`>= 760 px`) renders a side-by-side `#181818` Split View (`272 px` left model list showing model name, primary repo, and GGUF publisher summary beside the right detail pane). Narrow (`< 760 px`) stacks into a model list or selected detail pane with a `Back` button.
  - The detail pane shows the model title, canonical repo and merged GGUF publishers, the cleaned Hugging Face **Model card** (source repo in the header, compact factual specs, plus collapsible plain-text README excerpt) above one merged **Precisions** list (`IQ2_XXS` through `BF16`/`F16`/`F32`, deduplicated across uploaders and sorted by byte size) showing each row's publishing `owner/repo` alongside the filename (desktop) or under the precision label (narrow) with direct per-row `Download`, `Pause`, `Resume`, `Use in chat`, or `Active` actions synced live during 400 ms polling.
