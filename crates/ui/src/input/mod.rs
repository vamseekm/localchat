//! Minimal single-line GPUI text input widget ([`PromptInput`]) with grapheme-aware cursor
//! movement, selection, clipboard support, platform IME integration, and `Enter` / `Escape` events.

mod editing;
mod element;
mod ime;

pub use editing::{PromptInput, PromptInputEvent, bind_keys, prompt_key_bindings};
