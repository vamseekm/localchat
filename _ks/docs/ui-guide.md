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

## Pattern: Single-Column Centered Chat (Option A)
Used by `crates/ui/src/view.rs` (`ChatView`):
- **When to use**: Single-session local LLM chat rendered identically on desktop windows and narrow browser panes without layout-switching chrome.
- **Structure**:
  1. Fixed 52px top bar (`lchat` title, live status pill with 6px dot and loaded `.gguf` filename, right-aligned `Clear` button).
  2. Flex-1 scrollable message canvas (`id("chat-scroll")`, centered `max-width: 720px`, 20px horizontal inset, 20px vertical gap). User turns render inside a `#181818` bordered card; model turns render as open wrapped text under a `Model` header.
  3. Bottom composer bar (`max-width: 720px`) holding `PromptInput` (`crates/ui/src/input.rs`) and a primary `Send` button that toggles to monochrome `Stop` while streaming.
- **Keyboard & interaction**:
  - `PromptInput` receives focus on startup and on click.
  - `Enter` submits non-blank prompts and clears the input; empty/whitespace prompts and concurrent sends while streaming are ignored.
  - `Stop` aborts the active HTTP stream immediately (`AbortGuard`) and preserves partial tokens.
  - `Clear` aborts any active stream and resets messages and errors.
