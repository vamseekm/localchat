# Theme Preference

- **Scope**: `crates/ui` (shared desktop and browser GPUI views)
- **Source**: User request in `lch-2` ("use neutral dark theme.")
- **Preference**:
  - Use a neutral dark charcoal palette (`#111111`, `#181818`, `#222222`, `#2b2b2b`, `#2e2e2e`, `#404040`) with no blue tint.
  - Use neutral high-contrast controls (`#ececec` primary button with `#111111` text; neutral dark `#2b2b2b` stop button) and reserve color only for the small live status dot (`#6ee7b7`).
  - Keep the UI and examples weights-agnostic; display only the user-supplied `.gguf` filename.
