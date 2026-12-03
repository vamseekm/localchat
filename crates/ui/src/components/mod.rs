//! Reusable GPUI UI primitives shared across `lchat` screens (layout stacks, text labels, cards,
//! buttons, segmented controls, error banners, status dots, pill switches, and numeric steppers).

mod primitives;

pub(crate) use primitives::{
    ClickExt, DivExt, StepperConfig, active_badge, bold_label, compact_button, error_banner,
    hstack, inset_row, metadata_chip, muted_label, outline_button, page_header,
    page_scroll_container, pill_switch, primary_button, secondary_button, segmented_button,
    segmented_group, status_dot, stepper_row, surface_card, text_label, titled_block, vstack,
};
