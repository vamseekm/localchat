# Chat Streaming and Thinking Flow

Covers end-to-end message submission, thinking control, SSE streaming, cancellation, and persistence across `crates/ui`, `crates/api`, `crates/storage`, `crates/protocol`, and `crates/inference`.

## 1. User Sends a Prompt
1. `PromptInput` submits non-blank text on `Enter` or `Send` (`crates/ui/src/screens/chat/actions.rs`).
2. If no conversation is active, the UI creates one via `POST /api/conversations` first.
3. The UI opens an SSE stream to `POST /api/conversations/{id}/messages` with a cancellable `AbortGuard` (`crates/ui/src/client/`).

## 2. API Validation and Persistence
1. `ValidatedJson<SendConversationMessageRequest>` validates the payload with `garde` (`crates/api/src/handlers/api/conversations/_id/messages/post.rs`).
2. `crates/storage` persists the user turn, auto-titles `"New chat"` threads from the first user message, and loads saved conversation history plus singleton `settings` (`system_prompt`, `temperature`, `top_p`, `enable_thinking`).

## 3. Inference and Thinking Handling
1. `EngineRouter` routes generation to the active engine (`LlamaCppEngine` for GGUF or `OxinferEngine` for MLX).
2. Both engines strip prior-turn `<think>...</think>` blocks from prompt history and honor `GenerationParams::enable_thinking` (GGUF prefills/skips `<think>`; MLX wraps `delta.thinking` in `<think>...</think>` so wire output matches).
3. Tokens stream back as `StreamEvent` SSE frames (`crates/api/src/sse.rs`, `crates/protocol/src/sse.rs`).

## 4. UI Rendering, Cancellation, and Completion
1. `protocol::ParsedMessage::parse` splits `<think>...</think>` text from the final answer and hides empty `<think></think>` blocks.
2. Non-empty thinking renders beside a minimal left rail showing the last 3 visual lines by default (`thinking_tail_preview`), expandable on click.
3. Toggling the composer `Think` pill updates `enable_thinking` immediately via `PATCH /api/settings` and stays synced with the Settings page.
4. Clicking `Stop` or switching conversations aborts the active stream via `AbortGuard`; the backend cancels generation (`Flow::Stop` / disconnect cancel) and persists any non-empty partial assistant reply to SQLite so history stays consistent across reloads.
