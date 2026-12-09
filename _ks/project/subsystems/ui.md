# SvelteKit web interface

The browser loads one static SvelteKit app. It calls the Rust server through same-origin HTTP requests. Each feature owns its screen, state, and tests.

## Navigation and styling

- `web/src/routes/+layout.svelte` renders the full-height left workspace rail on desktop (collapsible to a `52px` icon rail), a single `48px` header and slide-over drawer on narrow views, and starts the download monitor. Opening the root URL redirects to Chat. Direct links and browser history use SvelteKit routes.
- `web/src/lib/shared/shell.ts` owns workspace rail visibility, the `< 760px` viewport store, route rail slots (`ShellSlots`), and the active download indicator. The rail starts open at widths of `760px` and above.
- `web/src/lib/shared/clipboard.ts` provides clipboard copy helpers shared by Chat and Settings.
- `web/src/app.css` defines shared neutral dark charcoal tokens (`--canvas`, `--surface-deep`, `--surface`, `--elevated`, `--selected`), fonts, four type scales, and corner sizes. See the [interface guide](../references/ui-guide.md) for screen layouts.
- `web/src/lib/shared/api.js` sends same-origin JSON requests and reports response errors. Tests live in `web/tests/shared/`.

## Screens

- `web/src/routes/chat/[[id]]/+page.svelte` mounts the conversation controls (`New chat`, `Filter chats...`, date-grouped threads with icon-only rename/delete actions) into the shared rail slot, centers the composer on empty chats, provides an inline weights switcher popover backed by the shared catalog queue, manages a jump-to-bottom control, and cancels active streams during navigation. `web/src/lib/chat/protocol.js` decodes streamed UTF-8 and separates thinking from the answer. `web/src/lib/chat/markdown.js` parses streaming-safe Markdown into structured blocks without raw HTML injection. `Reply.svelte` renders formatted Markdown blocks with per-block and per-reply `Copy` actions plus a selectable 3-line fade-clipped thinking disclosure. Unit tests live in `web/tests/chat/`.
- `web/src/routes/weights/+page.svelte` displays the local catalog in aligned cards. `web/src/lib/weights/Hub.svelte` owns Hugging Face search in a two-tone split view with structured four-column model card specs. `monitor.ts` refreshes the catalog, tracks active downloads, and serializes mutations. `VariantRow.svelte` renders CSS Grid tabular precision rows with actions and custom progress bars. `web/tests/weights/` checks action requests and formatting.
- `web/src/routes/settings/+page.svelte` reads and patches server settings. Switches save immediately. Generation field edits (multi-line system prompt, synced Temperature and Top-p range sliders and steppers) save together. Storage includes a `Copy` button for the SQLite database path. `web/src/lib/settings/editor.js` defines numeric step behavior. Tests live in `web/tests/settings/`.
