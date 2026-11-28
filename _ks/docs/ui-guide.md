# UI Guide

## Theme: Neutral Dark Charcoal
Owned by `crates/ui/src/theme.rs` and user preference `_ks/docs/preferences/theme.md`:
- Canvas background: `#111111` (`BG_CANVAS`)
- Surface (top bar, user card, composer): `#181818` (`BG_SURFACE`)
- Elevated surface (status pill, hover states, error banner): `#222222` (`BG_ELEVATED`)
- Stop button surface: `#2b2b2b` (`BG_STOP`)
- Borders: `#2e2e2e` (`BORDER_SUBTLE`), `#404040` (`BORDER_STRONG`)
- Text: `#ececec` (`TEXT_PRIMARY`), `#cfcfcf` (`TEXT_SECONDARY`), `#949494` (`TEXT_MUTED`)
- Primary action (`Send`): `#ececec` background with `#111111` text
- Live ready indicator dot: `#6ee7b7` (`STATUS_READY`); offline/checking dot: `#949494` (`STATUS_OFFLINE`)

## Pattern: Single-Column Centered Chat & Weights (Option A)
Used by `crates/ui/src/views/` (`ChatView`):
- **When to use**: Single-session local LLM chat and Hugging Face weights catalog rendered identically on desktop windows and narrow browser panes without layout-switching chrome.
- **Structure**:
  1. Fixed 52px top bar (`lchat` title, segmented `Chat | Weights` toggle with subtle active-download dot, right-aligned live status pill with 6px dot, and contextual `Clear` button on Chat).
  2. **Chat page**: Flex-1 scrollable message canvas (`id("chat-scroll")`, centered `max-width: 720px`, 20px horizontal inset, 20px vertical gap). Empty state includes an `Open Weights` button when no weights are loaded. Bottom composer bar (`max-width: 720px`) holds `PromptInput` (`crates/ui/src/input.rs`) and `Send` / `Stop`.
  3. **Weights page**: Flex-1 scrollable catalog (`id("weights-scroll")`, centered `max-width: 720px`, 20px horizontal inset, 28px vertical padding) with page heading, cache folder line, and `#181818` weights cards (`#2e2e2e` border, 10px radius, 16px padding). Cards wrap actions cleanly at narrow widths and show neutral monochrome progress (`#2b2b2b` track, `#ececec` fill), `Download`, `Cancel`, `Use in chat`, `Delete`, `Active`, or `Retry` states.
- **Keyboard & interaction**:
  - `PromptInput` receives focus on startup, on click, and when switching back to `Chat`.
  - `Enter` submits non-blank prompts and clears the input; empty/whitespace prompts and concurrent sends while streaming are ignored.
  - `Stop` aborts the active HTTP stream immediately (`AbortGuard`) and preserves partial tokens.
  - `Clear` aborts any active stream and resets messages and errors.
  - `Weights` downloads start only when the user clicks `Download` or `Retry`, and poll `GET /api/weights` every 400 ms only while a download is active.
