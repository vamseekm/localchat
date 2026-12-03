# Quiet UI Preference

- **Scope**: `crates/ui` (shared native macOS desktop and browser WebAssembly GPUI views)
- **Source**: User request and Option A approval in `lch-17` ("no unnecessary labels on the ui (explanatory), like model loaded on the top right or 0 chats in the bottom left, etc... or same-origin, etc... check the whole ui and make it a ui guideline.")
- **Preference**:
  - Keep the interface quiet and self-evident. Every visible label must serve one of four purposes: real content, a direct action, live progress, or an unexpected error.
  - Do not add permanent status pills or badges for normal, idle, or loaded state (for example, `Model · Ready`, `No weights loaded`, or `Checking backend...` in the top bar). Show backend offline or load-failure errors inline only when something breaks.
  - Do not add footer counters, zero-state filler text, or internal implementation labels (for example, `0 saved chats`, `Local DB`, `same-origin`, `0 conversations · 0 messages`, `1 downloading · 2 downloaded`, or `No saved chats yet.`).
  - Do not add explanatory subtitles, helper sentences, or micro text below headings, cards, toggles, inputs, or empty states (for example, `Enter to send · Saved automatically`, `Saved on this device`, `Higher is more varied`, `Optional`, or `Applied to new replies`).
  - Do not repeat state or format across tags and subtitles (for example, `[GGUF]` chips when all weights are GGUF, `[Downloading]` chips beside a live progress bar, `Active in chat` beside `Active`, `Ready to load` beside `Use in chat`, an `Action` column header above buttons, or repeating the active sort label inside list headers).
  - Omit obvious chrome labels when layout already communicates ownership (for example, `You`, `Assistant`, `Streaming reply...`, `Sort by`, thinking word counts, and `Show full` / `Show less` on thinking toggles).
