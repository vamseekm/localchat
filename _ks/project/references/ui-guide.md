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
- Cards and the floating composer use a `12px` corner radius (`--card-radius`, `--composer-radius`). Controls, rows, and inputs use `8px` (`--control-radius`), switch tracks use `11px` (`--switch-radius`), and custom progress bars use `3px`. Switch knobs and status dots are circular (`50%`).
- Font: bundled IBM Plex Sans (`web/static/fonts/`, Regular `400` and SemiBold/Bold `600-700` only) with four type scales (`22px` title, `15.5px` heading, `14px` body, `12.5px` metadata).
- Canvas background: `#111111` (`--canvas`)
- Surface (sidebar rail, user message card, weights/settings cards, composer, search field): `#181818` (`--surface`)
- Elevated surface (active nav tab, active sidebar item, hover states, secondary controls, progress track): `#222222` (`--elevated`)
- Selected/hover control surface: `#2b2b2b` (`--selected`)
- Subtle focus/input hairlines (used only on text inputs and the floating composer, never as heavy boxed grids): `rgba(255, 255, 255, 0.07)` (`--hairline`), `rgba(255, 255, 255, 0.18)` (`--hairline-focus`)
- Text: `#ececec` (`--text`), `#9a9a9a` (`--muted`)
- Primary action (`Send`, `Save`, `Download`, `Resume`, `Use in chat`, `Open Weights`): `#ececec` background with `#111111` bold text
- Live active / saved / thinking / download indicator dot: `#6ee7b7` (`--live`); inactive dot: `#9a9a9a` (`--muted`)

## Pattern: Open-Canvas Collapsible Sidebar + Borderless Top Navigation (Option A)
Used by `web/src/routes/`:
- **When to use**: Multi-conversation local LLM chat with persisted backend history, Hugging Face weights management, and local settings shared identically on desktop and narrow browser views.
- **Structure**:
  1. Borderless `54px` top bar (`web/src/routes/+layout.svelte`) blending into the `#111111` canvas: left-aligned sidebar toggle icon button (`32x32px`) and `lchat` title, and right-aligned borderless `Chat | Weights | Settings` navigation links (`#222222` active surface, `#6ee7b7` download dot on `Weights`). No top-right status pill or bottom divider.
  2. **Chat page + Collapsible Sidebar** (`web/src/routes/chat/[[id]]/+page.svelte`):
     - Desktop (`>= 760px`): `260px` collapsible `#181818` left sidebar (`12px` top-right corner radius, tonal separation without a hard border) with tonal `New chat` button, date-grouped saved conversations (`Today`, `Yesterday`, `Earlier`), and inline icon-only rename (`aria-label="Rename conversation"`) and delete (`aria-label="Delete conversation"`) actions on the active row. No sidebar footer or empty-list filler. Right pane holds the centered `max-width: 740px` message thread (`28px` vertical gap) and floating two-row bottom composer (`textarea` on top, `Think` toggle and `Send` / `Stop` on the bottom bar, with no full-width footer divider) plus one quiet clickable loaded-weights link directly below the composer while weights are ready or loading. User prompts render as compact right-aligned borderless `#181818` cards (`max-width: 76%` desktop, `86%` narrow); assistant replies render directly on the `#111111` canvas without `You` / `Assistant` headers. Empty ready threads stay blank; unloaded empty threads center a primary `Open Weights` action. Offline or load-failed states appear inline via `[role=alert]`.
     - Narrow (`< 760px`): Sidebar auto-collapses behind a borderless top strip (clickable conversation title + `+ New`) and opens as a left overlay drawer (`min(276px, 85%)`) with backdrop and `Escape` dismiss so messages retain full width (`14px` horizontal inset).
  3. **Weights page** (`web/src/routes/weights/+page.svelte`): Scrollable view (centered `max-width: 920px`) with a `22px` bold `Weights` heading, borderless `#181818` Hugging Face search bar (with search icon, inline `Clear`, and primary `Search` button), borderless sort tabs (`Downloads`, `Trending`, `Likes`, `Recent`), Split View search panel (left model list, right Model Card + single merged precision list), and `Your weights` borderless `#181818` model cards (`12px` radius) grouping quantizations as `#111111` inset rows (`8px` radius, ordered with active downloads first, then paused downloads, then active/downloaded models, then remaining starter models). Each variant row shows tabular quantization and size, optional repo, live `Active` dot or direct actions (`Pause` + `Cancel`, `Resume` + `Cancel`, `Use in chat` + `Delete`, or `Download`), and a custom accessible `role="progressbar"` track (`4px` height, `#222222` track, `#ececec` active fill or `#9a9a9a` paused fill).
  4. **Settings page** (`web/src/routes/settings/+page.svelte`): Single-column scrollable settings view (centered `max-width: 720px`, matching the Weights card system) with a `22px` bold `Settings` heading and three borderless `#181818` cards:
     - **Startup**: `Auto-load last weights` smooth switch (`38x22px`), plus a `#111111` `Last active` inset row shown only when a weight is saved.
     - **Generation**: `Enable thinking` switch (default on, synced with the chat composer `Think` toggle), `System prompt` input, wrapping `Temperature` (`0.0 - 2.0`, `±0.10` stepper) and `Top-p` (`0.1 - 1.0`, `±0.05` stepper) inset rows, `Save`, `Reset`, and transient `Saved` / `Unsaved` / `Saving...` indicator.
     - **Storage**: Read-only `Database` SQLite file path.

## Pattern: Minimal Left-Rail Thinking Disclosure + Composer `Think` Toggle
Used by `web/src/routes/chat/[[id]]/+page.svelte` and `web/src/lib/chat/Reply.svelte`:
- **When to use**: Displaying optional model reasoning (`<think>...</think>`) on assistant replies without adding heavy boxed chrome to the chat thread, while allowing one-click per-turn thinking control.
- **How it works**:
  - `protocol::ParsedMessage::parse` separates thinking text from the final answer and hides empty `<think></think>` blocks completely (including legacy saved turns).
  - Non-empty thinking blocks (both live streaming and saved) show only the last 3 visual lines by default (`web/src/lib/chat/Reply.svelte`) beside a `2px` left rail (`#222222`, or `#2b2b2b` while live streaming, `14px` left padding, `12.5px` `#9a9a9a` text).
  - When earlier lines are omitted, clicking the chevron `Thinking` header or the truncated preview expands to the full thinking text; clicking again returns to the compact 3-line tail view.
  - A compact `Think` toggle (`32px` height, `#6ee7b7` dot when active) sits on the left of the composer action bar opposite `Send` / `Stop` and persists immediately via `PATCH /api/settings` without overwriting unsaved Settings form edits.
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
