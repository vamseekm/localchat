# Chat Streaming and Thinking Flow

Covers end-to-end message submission, thinking control, SSE streaming, cancellation, and persistence across `web/`, `crates/api`, `crates/storage`, `crates/protocol`, and `crates/inference`.

## 1. User Sends a Prompt
1. The composer submits non-blank text on `Enter` or `Send` (`web/src/routes/chat/[[id]]/+page.svelte`).
2. If no conversation is active, the UI creates one with `POST /api/conversations`. New chat and first send each reuse their creation key when a reply is lost.
3. The UI opens an SSE stream to `POST /api/conversations/{id}/messages` after conversation selection. Stop before dispatch keeps the prompt in the composer. The stream uses a cancellable `AbortController` (`web/src/lib/chat/protocol.js`).

## 2. API Validation and Persistence
1. `ValidatedJson<SendConversationMessageRequest>` validates the payload with `garde` (`crates/api/src/handlers/api/conversations/_id/messages/post.rs`).
2. `crates/storage` persists the user turn, auto-titles `"New chat"` threads from the first user message, and loads saved conversation history plus singleton `settings` (`system_prompt`, `temperature`, `top_p`, `enable_thinking`).

## 3. Inference, Online Research, and Thinking Handling
1. When `settings.enable_web_search` is enabled (on by default) and weights are ready, `crates/tools` (`ToolRegistry` with `WebSearchTool` backed by `crates/research`) exposes tools on demand: the model decides whether to emit `TOOL: <name> | <arg>` / `SEARCH: <query>` or answer directly (`NO_TOOL`). Only when invoked does `WebSearchTool` search DuckDuckGo HTML (with official DuckDuckGo Instant Answer and Wikipedia fallbacks on anti-bot challenges), fetch top pages with SSRF guards and HTML text extraction, check for one follow-up call, emit `StreamEvent::ResearchStatus` and `StreamEvent::Sources`, and stream the grounded reply.
2. `LlamaCppEngine` runs generation for the active GGUF weights.
3. `LlamaCppEngine` strips prior-turn `<think>...</think>` blocks from prompt history and honors `GenerationParams::enable_thinking` by prefilling or skipping `<think>`.
4. `crates/inference/src/llama_cpp.rs` preserves Qwen4's `<think>` and `</think>` control tokens when it converts generated tokens to text. A reply that stops before the closing tag keeps its open thinking block.
5. Tokens, live research status, and cited sources stream back as `StreamEvent` SSE frames (`crates/api/src/sse.rs`, `crates/protocol/src/sse.rs`). `PersistingStream` saves both reply text and cited `WebSource` items to SQLite. The Qwen4 stream test in `tests/inference/tests/inference.rs` uses local weights to check the boundary between thinking and the answer.

## 4. UI Rendering, Cancellation, and Completion
1. The browser parser in `web/src/lib/chat/protocol.js` splits `<think>...</think>` text from the final answer and hides empty `<think></think>` blocks.
2. Non-empty thinking renders beside a minimal left rail showing the last 3 visual lines by default, expandable on click.
3. Toggling the composer `Think` button updates `enable_thinking` immediately via `PATCH /api/settings` through the same request queue that Settings uses for reads and writes.
4. Stop releases the draft immediately. The shared settings queue skips a canceled selection before it starts. Once a selection request starts, the queue waits for its response before a retry or navigation can read or write settings. A successful write confirms the selected chat even when the original send was canceled. Browser route tests in `web/e2e/chat.spec.ts` cover this order and reload.
5. A chat route gets a ticket before it sends its selection. Opening a chat by ID gets a fresh ticket, even when it is already selected. Opening `/chat` restores the saved chat. SQLite checks the ticket before it saves the choice. After a lost response, Send reuses the same ticket and chat. After HTTP 409, the next explicit Send gets a fresh ticket and submits the current draft. Retry keeps the live draft through read failures and while it resolves the destination. It clears the draft if the resolved conversation changes, including a switch to or from an empty chat. Ordinary navigation starts with an empty draft. The embedded tests in `web/e2e/selection-reload.spec.ts` cover requests that reach SQLite after a reload or after another tab selects a chat.
6. Clicking `Stop` or switching conversations aborts the active stream via `AbortController`; the backend cancels generation on disconnect and persists any non-empty partial assistant reply to SQLite so history stays consistent across reloads.
