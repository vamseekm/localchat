//! Reusable GPUI UI primitives shared across `lchat` screens (cards, buttons, error banners,
//! status dots, pill switches, numeric steppers, and centered page containers).

mod primitives;

pub(crate) use primitives::{
    StepperConfig, error_banner, metadata_chip, outline_button, page_header, page_scroll_container,
    pill_switch, primary_button, secondary_button, status_dot, stepper_row, surface_card,
};
