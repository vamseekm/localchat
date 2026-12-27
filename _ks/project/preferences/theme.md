# Theme Preference

- **Scope**: `web/` (desktop and narrow browser views)
- **Source**: User request in `lch-2` ("use neutral dark theme."), corner rounding in `lch-21` / `lch-22`, and Option A matte neumorphic calibration in `lch-34`
- **Preference**:
  - Use a unified matte neutral dark charcoal palette (`#191919` canvas and extruded surface, `#161616` recessed inset wells, `#151515` deep code/table headers, `#202020` elevated controls and hovers, `#262626` selected/hover controls) with zero blue tint (`R=G=B`).
  - Rely on soft paired matte outer and inset shadows (`--shadow-rail`, `--shadow-raise-lg`, `--shadow-raise-md`, `--shadow-primary`, `--shadow-inset-md`, `--shadow-inset-sm`, `--shadow-knob`, `--shadow-switch-on`) rather than surface gradients, one-sided top catchlight borders, heavy 3D keycap bevels, or boxed dividers.
  - Keep quiet utility controls (sidebar collapse/drawer toggle, reply copy button, inactive composer toggles, weights switcher trigger, and quiet link buttons) flat and transparent at rest.
  - Use neutral high-contrast controls (`#ececec` primary button with `#111111` bold text; neutral dark `#202020` secondary/stop buttons) and reserve color only for the small `6px` live status dot (`#6ee7b7`).
  - Keep the UI weights-agnostic in visual branding across all GGUF weights.
  - Use smooth gentle rounding throughout Chat, Weights, and Settings (`13px` cards and floating composer, `9px` controls and rows, `11px` switch tracks, `50%` knobs and dots).
