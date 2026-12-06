# SvelteKit web interface

The browser loads one static SvelteKit app. It calls the Rust server through same-origin HTTP requests. Each feature owns its screen, state, and tests.

## Navigation and styling

- `web/src/routes/+layout.svelte` renders the header and page links and starts the download monitor. Opening the root URL redirects to Chat. Direct links and browser history use SvelteKit routes.
- `web/src/lib/shared/shell.ts` controls sidebar visibility and the download indicator. The sidebar starts open at widths of 760 px and above.
- `web/src/app.css` defines shared colors, fonts, and corner sizes. See the [interface guide](../references/ui-guide.md) for screen layouts.
- `web/src/lib/shared/api.js` sends same-origin JSON requests and reports response errors. Tests live in `web/tests/shared/`.

## Screens

- `web/src/routes/chat/[[id]]/+page.svelte` restores the selected conversation, manages the sidebar and composer, and cancels active streams during navigation. `web/src/lib/chat/protocol.js` decodes streamed UTF-8 and separates thinking from the answer. `Reply.svelte` shows the last three rendered lines of thinking until expanded. Browser protocol tests in `web/tests/chat/` check the Rust parser examples.
- `web/src/routes/weights/+page.svelte` displays the local catalog. `web/src/lib/weights/Hub.svelte` owns Hub search and group details. `monitor.ts` refreshes the catalog, tracks active downloads, and serializes mutations. `VariantRow.svelte` renders actions and progress. `web/tests/weights/` checks action requests.
- `web/src/routes/settings/+page.svelte` reads and patches server settings. Switches save immediately. Generation field edits save together. `web/src/lib/settings/editor.js` defines numeric step behavior. Tests live in `web/tests/settings/`.
