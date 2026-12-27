# UI Guide

## Guideline: Quiet UI (No Unnecessary or Explanatory Labels)
Owned by [`../preferences/quiet-ui.md`](../preferences/quiet-ui.md) and enforced across `web/src/routes/`:

Every piece of visible text must earn its place in one of four categories:
1. **Real content**: chat messages, conversation titles, date buckets (`Today`, `Yesterday`, `Earlier`), model card specs and README text, precision/size/repo rows, and the SQLite database file path.
2. **Direct actions and self-explanatory controls**: `New chat`, `Filter chats...`, `Send`, `Stop`, `Think`, `Web`, `Python`, `Run`, `Clear`, `Copy`, `Copied`, `Edit`, `Regenerate`, `Fork`, `Manage weights`, `Unload weights`, `Open Weights`, `Download`, `Pause`, `Resume`, `Cancel`, `Use in chat`, `Unload`, `Delete`, `Save`, `Reset`, `Auto-load last weights`, `Idle auto-unload` (`Off`, `5m`, `15m`, `30m`, `1h`), `Enable thinking`, `Enable web search`, `Enable Python`, `System prompt`, `Temperature`, `Top-p`.
3. **Live progress and brief mutation feedback**: active download progress bars (`downloaded / total · %` and `speed · ETA`), paused download progress bars (`downloaded / total · %` and `Paused` with muted `#9a9a9a` fill), `Thinking...`, `Searching: ...`, `Reading: ...`, `Saving...`, `Saved`, `Unsaved`, and active-download dot on `Weights`.
4. **Unexpected errors**: inline `[role="alert"]` messages when the backend is offline, weights fail to load, a download fails, or an API call fails.

Do not add:
- **Ambient status pills** for normal or idle state (such as `Model · Ready`, `No weights loaded`, or `Checking backend...` in the top bar).
- **Footer counters, zero-state messages, or internal plumbing labels** (`0 saved chats`, `Local DB`, `same-origin`, `0 conversations · 0 messages`, `1 downloading · 2 downloaded`, or `No saved chats yet.`).
- **Explanatory subtitles, helper sentences, or micro text below controls** (`Enter to send · Saved automatically`, `Saved on this device`, `Applied to new replies`, `Higher is more varied`, `Optional`, or disk paths under page headings).
- **Redundant tags or repeated state text** (`[GGUF]` chips when all weights are GGUF, `[Downloading]` chips next to a progress bar, `Active in chat` next to `Active`, `Ready to load` next to `Use in chat`, an `Action` column header above buttons, or repeating the active sort label inside a list header).
- **Obvious role or chrome labels** (`You`, `Assistant`, `Streaming reply...`, `Sort by`, thinking word counts, or `Show full` / `Show less` on thinking headers).

## Theme: Neutral Dark Charcoal (Unified Matte Neumorphism)
Owned by `web/src/app.css` and user preference [`../preferences/theme.md`](../preferences/theme.md):
- Cards, code blocks, popovers, and the floating composer use a `13px` corner radius (`--card-radius`, `--composer-radius`). Controls, rows, and inputs use `9px` (`--control-radius`), switch tracks use `11px` (`--switch-radius`), and custom progress bars and range rails use `3px`. Switch knobs, range thumbs, and status dots are circular (`50%`).
- Font: bundled IBM Plex Sans (`web/static/fonts/`, Regular `400` and SemiBold/Bold `600-700` only) with four type scales (`22px` title, `15.5px` heading, `14px` body, `12.5px` metadata). Monospace (`--font-mono`) is used strictly inside rendered Markdown code blocks and inline code.
- Canvas and extruded matte surface: `#191919` (`--canvas`, `--surface`) for the workspace rail, user message card, floating composer, weights local strip, expanded repo cards, weights popover, and settings cards.
- Recessed inset well surface: `#161616` (`--surface-inset`) for inputs (`Filter chats...`, `Search Hugging Face`, inline rename, `System prompt`), active nav/row/toggle/sort selections, code blocks, tables, inline code, `Temperature`/`Top-p` slider boxes, Hub quantization cells, disclosure panels, progress tracks, and off switch tracks.
- Deep tonal surface: `#151515` (`--surface-deep`) for code block headers/outputs, table headers, and range slider tracks.
- Elevated surface: `#202020` (`--elevated`) for raised secondary buttons, hover states on flat utility controls, and thinking/blockquote rails.
- Selected/hover control surface: `#262626` (`--selected`) for hover states on elevated buttons and active streaming thinking rail.
- Soft paired matte shadows (no surface gradients, no one-sided catchlight borders, no glossy 3D bevels):
  - `--shadow-rail`: extruded left rail drop shadow (`z-index: 2` over stage).
  - `--shadow-raise-lg`: large extruded surfaces (composer, Settings cards, Weights local strip, expanded repo cards, upward weights popover combined with drop shadow).
  - `--shadow-raise-md`: medium extruded controls (user message bubble, `New chat`, mobile `+`, jump-to-bottom, secondary action buttons, Settings `Reset`/`Copy`/`−`/`+` steppers, source links).
  - `--shadow-primary`: calm drop shadow on `#ececec` primary actions.
  - `--shadow-inset-md` / `--shadow-inset-sm`: recessed depth on inputs, wells, active toggles/rows/tabs, code blocks, tables, and tracks.
  - `--shadow-knob` / `--shadow-switch-on`: tactile relief on switch knobs, range thumbs, and active switch tracks.
- Quiet utility buttons (`.toggle`, `.copy-btn`, inactive `.think`, `.weights-trigger`, `.link-btn`, unselected `.sort button`) stay flat and transparent at rest without shadows.
- Subtle uniform focus/divider hairlines: `rgba(255, 255, 255, 0.055)` (`--hairline`), `rgba(255, 255, 255, 0.17)` (`--hairline-focus`, appended as `inset 0 0 0 1px var(--hairline-focus)` on focused inset inputs and the composer).
- Text: `#ececec` (`--text`), `#9a9a9a` (`--muted`)
- Primary action (`Send`, `Save`, `Download`, `Resume`, `Use in chat`, `Open Weights`): `#ececec` background with `#111111` (`--on-primary`) bold text
- Live active / saved / thinking / download indicator dot: `#6ee7b7` (`--live`); inactive dot: `#9a9a9a` (`--muted`)

## Pattern: Unified Full-Height Workspace Rail + Seamless Canvas (Option A)
Used by `web/src/routes/`:
- **When to use**: Multi-conversation local LLM chat with persisted backend history, Hugging Face weights management, and local settings shared identically on desktop and narrow browser views without top-bar clutter or horizontal brand jumps.
- **Structure**:
  1. **Unified Workspace Rail** (`web/src/routes/+layout.svelte`):
     - Desktop (`>= 760px`): Full-height `264px` `#191919` extruded left rail (`14px` inner padding, `--shadow-rail`) holding `localchat` + flat collapse button at top and `Chat`, `Weights` (with `#6ee7b7` download dot), and `Settings` links directly below, keeping navigation fixed across every route. Collapses cleanly into a `52px` slim icon rail so all routes stay reachable with one click and never overlap content. No desktop top header bar.
     - Narrow (`< 760px`): Rail auto-collapses behind one single `48px` borderless top bar (`Toggle sidebar` button with download dot, current chat title or page title, and quick `+` new chat action on Chat) and opens as a left overlay drawer (`min(280px, 85vw)`) with backdrop and `Escape` dismiss.
  2. **Chat Screen** (`web/src/routes/chat/[[id]]/+page.svelte` and `web/src/lib/chat/Reply.svelte`):
     - Mounts `New chat`, inline conversation filter (`Filter chats...`, shown when conversations exist), and date-grouped saved threads (`Today`, `Yesterday`, `Earlier`) into the shared left rail (`.rail-body { overflow: visible }`, `.conversations { overflow: auto; padding: 3px 2px; }` to avoid shadow clipping), with icon-only rename (`aria-label="Rename conversation"`) and delete (`aria-label="Delete conversation"`) actions on the active or hovered row.
     - Empty ready or unloaded conversations center the floating composer optically in the canvas (with primary `Open Weights` directly above only when unloaded with zero downloaded weights, and no `[role="alert"]` for normal unloaded status). Non-empty threads scroll in a centered `max-width: 740px` column (`24px` vertical gap) above the bottom-docked composer with a quiet `Scroll to bottom` button when scrolled up.
     - User prompts render as compact right-aligned extruded `#191919` cards (`max-width: 76%` desktop, `86%` narrow) with quiet flat `Edit` and `Fork` actions right-aligned below each resting card. Clicking `Edit` opens a full-width single-surface inline `.edit-card` matching `.composer` (`--surface`, `--composer-radius`, `--shadow-raise-lg` with `--hairline-focus`, transparent auto-sizing `<textarea>`, `Cancel`, and `Send`), dims downstream turns (`opacity: 0.38`) with `inert`, and keeps the bottom composer draft and controls usable. Assistant replies render live research status, ordered thinking disclosures, collapsed left-rail `Python` `<python_run>` disclosures (with concise output preview and expandable code/output card), XSS-free Markdown (`web/src/lib/chat/markdown.js`: headings, paragraphs, inline styles, safe HTTP/HTTPS links, lists, blockquotes, recessed tables, and recessed fenced code blocks with `Copy` plus quiet `Run`/`Stop` and `#151515` header/output panes on completed Python blocks), cited `Sources` links when present, and quiet flat `Copy`, `Regenerate`, and `Fork` buttons below completed replies (`Regenerate` appears only on the latest assistant reply preceded by a user turn, including replies stopped during thinking with no answer text yet; `Fork` clones the thread into a new conversation, prefilling the composer when forking from a user turn).
     - The floating two-row composer pairs `Think`, `Web`, and `Python` toggles on the left with an interactive **Weights Switcher** trigger (`Qwen3 8B · Q4_K_M` or `Select weights` when downloaded weights exist) and `Send` / `Stop` on the right (wrapping cleanly into two rows below `760px`: toggles on row 1, weights switcher + `Send` aligned right on row 2). Clicking the weights trigger opens an upward popover cleanly above the composer (`bottom: calc(100% + 8px)`) to switch between downloaded local weights via `POST /api/weights/{id}/load`, unload active weights via `Unload weights` (`POST /api/weights/unload`, shown when ready and disabled while streaming), or open `/weights`.
  3. **Weights Screen** (`web/src/routes/weights/+page.svelte`, `Hub.svelte`, `VariantRow.svelte`):
     - Centered `max-width: 960px` canvas with `22px` bold `Weights` heading, a compact extruded `#191919` local weights strip at top (showing active weights with `Active` dot + `Unload` inline, plus downloaded, downloading, paused, or failed local weights, or starter entries when empty), and the live Hugging Face repository table directly below.
     - The Hub toolbar pairs the recessed search input with inline sort tabs (`Trending`, `Newest`, `Downloads`, `Likes`), loading live GGUF repositories on open. Each flat row represents one real repository (`Repository`, `Scale`, `Published` age highlighting releases under 30 days in primary text, and `Downloads`). Clicking a row expands its exact GGUF quantizations in place inside an extruded card with a 2-column grid of recessed cells (1-column below `760px`) and calm tonal `Download` / `Unload` actions, plus quiet inline disclosures for `Model card`, `Other files (N)` (`Draft`, `Vision`, `Calibration`, `Adapter`), and `Hugging Face ↗`, with custom recessed accessible `role="progressbar"` tracks (`4px` height).
  4. **Settings Screen** (`web/src/routes/settings/+page.svelte`):
     - Centered `max-width: 700px` single-column canvas with `22px` bold `Settings` heading and three extruded `#191919` cards:
       - **Weights**: `Auto-load last weights` switch (`38x22px`), `Idle auto-unload` inline recessed preset buttons (`Off`, `5m`, `15m`, `30m`, `1h`, saving immediately without disturbing unsaved Generation edits), and aligned `Last active` row when set.
       - **Generation**: `Enable thinking`, `Enable web search`, and `Enable Python` switches, multi-line auto-sizing recessed `System prompt` textarea (`Cmd/Ctrl+Enter` saves), wrapping `Temperature` (`0.0 - 2.0`, `±0.10`) and `Top-p` (`0.1 - 1.0`, `±0.05`) `#161616` recessed control boxes pairing neutral range sliders with `−`/`+` steppers and tabular `<output>` readouts, plus `Save`, `Reset`, and transient `Saved` / `Unsaved` / `Saving...` feedback.
       - **Storage**: Read-only `Database` SQLite file path paired with a quick `Copy` button.

## Pattern: Selectable Left-Rail Thinking Disclosure + Composer `Think` Toggle
Used by `web/src/routes/chat/[[id]]/+page.svelte` and `web/src/lib/chat/Reply.svelte`:
- **When to use**: Displaying optional model reasoning (`<think>...</think>`) on assistant replies without adding heavy boxed chrome, while keeping thinking text selectable and copyable.
- **How it works**:
  - `parseReply` separates thinking text from the final answer and hides empty `<think></think>` blocks completely.
  - Non-empty thinking renders a disclosure `<button>` header (`Thinking...` with `#6ee7b7` dot while live, chevron + `Thinking` when clipped) above a selectable `#9a9a9a` body beside a `2px` left rail (`#202020`, or `#262626` while streaming).
  - When earlier lines are clipped to the last 3 visual lines (`max-height: 60px`), a soft top `#191919` fade mask indicates hidden lines; clicking the header or the collapsed preview (without an active text selection) expands to the full thinking text, and clicking the header again collapses back.
  - The composer `Think` toggle persists immediately via `PATCH /api/settings` through the shared serialization queue without overwriting unsaved Settings edits.
- **Keyboard, async state, and interaction**:
  - Initial fetches track loading, ready, and error states so failures show clear inline alerts and `Retry` rather than infinite spinners.
  - Text inputs receive focus on startup (`Message` on `/chat` or `/chat/{id}`, `Search Hugging Face` on `/weights`), after creating or selecting a conversation, and after canceling inline renames or popovers with `Escape`.
  - Browser URLs map 1:1 to pages and conversations (`/chat`, `/chat/{id}`, `/weights`, `/settings`), restoring state across reloads and Back/Forward history.
  - `Enter` submits non-blank chat prompts, inline message edits, and inline renames (`Shift+Enter` adds a newline in Chat and inline message edits; `Cmd/Ctrl+Enter` saves Settings from `System prompt`); `Escape` closes the weights switcher popover, cancels inline message edits and inline renames, clears chat/Hub filters, or dismisses the narrow drawer.
  - `Stop` aborts the active SSE stream immediately while preserving partial tokens in UI and SQLite; switching conversations aborts any active stream cleanly before loading the target thread.
  - `Weights` downloads poll `GET /api/weights` every `400 ms` only while a download is active.
