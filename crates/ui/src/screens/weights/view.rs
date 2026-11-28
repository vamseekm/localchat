use gpui::{Context, Div, FontWeight, MouseButton, Stateful, div, prelude::*, px, relative, rgb};
use protocol::{WeightDownloadState, WeightRecord};

use crate::{
    components::{
        error_banner, metadata_chip, outline_button, page_header, page_scroll_container,
        primary_button, secondary_button, status_dot, surface_card,
    },
    state::{
        LoadStatus, WeightAction, download_progress_percent, download_progress_ratio, format_bytes,
        format_speed,
    },
    theme,
};

use super::super::AppShell;

impl AppShell {
    /// Renders the scrollable single-column Weights page displaying cache directory, catalog error
    /// banner if present, loading placeholder, and one card per Hugging Face catalog weights entry.
    pub(in crate::screens) fn render_weights_body(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut header = page_header(
            "Weights",
            "Download GGUF or MLX weights from Hugging Face to run locally.",
        );
        if !self.weights.weights_dir.is_empty() {
            header = header.child(
                div()
                    .pt(px(2.0))
                    .text_size(px(12.0))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(format!("Saved to {}", self.weights.weights_dir)),
            );
        }

        let mut col = div()
            .w_full()
            .max_w(px(720.0))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(header);

        if let Some(error) = &self.weights.error {
            col = col.child(error_banner(format!("Error: {error}")));
        }

        // Render explicit loading, failed-initial-load, or loaded catalog states.
        match self.weights.load_status {
            LoadStatus::Loading => {
                col = col.child(
                    div()
                        .text_size(px(13.0))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("Loading weights catalog..."),
                );
            }
            LoadStatus::Failed => {
                col = col.child(
                    div()
                        .text_size(px(13.0))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("Unable to load weights catalog."),
                );
            }
            LoadStatus::Loaded => {
                for (idx, weight) in self.weights.weights.iter().enumerate() {
                    col = col.child(self.render_weight_card(idx, weight, cx));
                }
            }
        }

        page_scroll_container("weights-scroll", col)
    }

    /// Renders one weights catalog card showing metadata chips, download/active status, action
    /// buttons, live progress bar while downloading, and any failure banner.
    fn render_weight_card(
        &self,
        idx: usize,
        weight: &WeightRecord,
        cx: &mut Context<Self>,
    ) -> Div {
        let pending = self.weights.pending_action(&weight.id);

        let mut name_row = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .child(weight.name.clone()),
            );

        let format_label = weight.format.label();
        if matches!(weight.download, WeightDownloadState::Downloading { .. }) {
            name_row = name_row
                .child(metadata_chip(format_label))
                .child(metadata_chip("Downloading"));
        } else {
            name_row = name_row
                .child(metadata_chip(format_label))
                .child(metadata_chip(weight.parameters.clone()))
                .child(metadata_chip(weight.quantization.clone()))
                .child(metadata_chip(format_bytes(weight.size_bytes)))
                .child(metadata_chip(weight.license.clone()));
        }

        let files_summary = match weight.files.as_slice() {
            [single] => single.clone(),
            many => format!("{} files", many.len()),
        };
        let subtitle = match &weight.download {
            WeightDownloadState::Downloaded { size_bytes } => div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .text_size(px(12.5))
                .text_color(rgb(theme::TEXT_SECONDARY))
                .child(status_dot(theme::STATUS_READY, 6.0))
                .child(if weight.active {
                    format!("Downloaded ({}) · Active in chat", format_bytes(*size_bytes))
                } else {
                    format!("Downloaded ({}) · Ready to load", format_bytes(*size_bytes))
                }),
            _ => div()
                .text_size(px(12.5))
                .text_color(rgb(theme::TEXT_MUTED))
                .child(format!("{} · {}", weight.repo, files_summary)),
        };

        let mut card = surface_card(12.0).child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_start()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(240.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(name_row)
                        .child(subtitle),
                )
                .child(self.render_weight_actions(idx, weight, pending, cx)),
        );

        // Append the live download progress bar or failure banner beneath the card header when active.
        if let WeightDownloadState::Downloading {
            downloaded_bytes,
            total_bytes,
            bytes_per_sec,
        } = &weight.download
        {
            card = card.child(render_download_progress(
                *downloaded_bytes,
                *total_bytes,
                weight.size_bytes,
                *bytes_per_sec,
            ));
        }

        if let WeightDownloadState::Failed { message } = &weight.download {
            card = card.child(error_banner(message.clone()));
        }

        card
    }

    /// Renders the primary and secondary action buttons for one weights catalog card.
    fn render_weight_actions(
        &self,
        idx: usize,
        weight: &WeightRecord,
        pending: Option<WeightAction>,
        cx: &mut Context<Self>,
    ) -> Div {
        let weight_id = weight.id.clone();
        let mut actions = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .flex_shrink_0();

        match &weight.download {
            WeightDownloadState::NotDownloaded | WeightDownloadState::Failed { .. } => {
                let label = if pending == Some(WeightAction::Downloading) {
                    "Starting..."
                } else if matches!(weight.download, WeightDownloadState::Failed { .. }) {
                    "Retry"
                } else {
                    "Download"
                };
                actions = actions.child(
                    primary_button(("weight-download-btn", idx), label).on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.start_download(weight_id.clone(), cx)
                        }),
                    ),
                );
            }
            WeightDownloadState::Downloading { .. } => {
                let label = if pending == Some(WeightAction::Cancelling) {
                    "Cancelling..."
                } else {
                    "Cancel"
                };
                actions = actions.child(
                    secondary_button(("weight-cancel-btn", idx))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.cancel_download(weight_id.clone(), cx)
                            }),
                        )
                        .child(label),
                );
            }
            WeightDownloadState::Downloaded { .. } => {
                if weight.active {
                    actions = actions.child(
                        div()
                            .h(px(34.0))
                            .px(px(12.0))
                            .rounded(px(8.0))
                            .bg(rgb(theme::BG_ELEVATED))
                            .border_1()
                            .border_color(rgb(theme::BORDER_SUBTLE))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child(status_dot(theme::STATUS_READY, 6.0))
                            .child("Active"),
                    );
                } else {
                    let id_for_load = weight_id.clone();
                    let load_label = if pending == Some(WeightAction::Loading) {
                        "Loading..."
                    } else {
                        "Use in chat"
                    };
                    let delete_label = if pending == Some(WeightAction::Deleting) {
                        "Deleting..."
                    } else {
                        "Delete"
                    };
                    actions = actions
                        .child(
                            primary_button(("weight-load-btn", idx), load_label).on_mouse_up(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.load_weight(id_for_load.clone(), cx);
                                }),
                            ),
                        )
                        .child(
                            outline_button(("weight-delete-btn", idx), delete_label, 11.0)
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.delete_weight(weight_id.clone(), cx)
                                    }),
                                ),
                        );
                }
            }
        }

        actions
    }
}

/// Renders the live download progress bar, byte counters, percentage, and transfer rate.
fn render_download_progress(
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    fallback_total: u64,
    bytes_per_sec: u64,
) -> Div {
    let ratio = download_progress_ratio(downloaded_bytes, total_bytes, fallback_total);
    let pct = download_progress_percent(downloaded_bytes, total_bytes, fallback_total);
    let total_label = format_bytes(total_bytes.unwrap_or(fallback_total));

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .w_full()
                .h(px(6.0))
                .rounded_full()
                .bg(rgb(theme::BG_STOP))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(ratio))
                        .rounded_full()
                        .bg(rgb(theme::TEXT_PRIMARY)),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .justify_between()
                .text_size(px(12.0))
                .text_color(rgb(theme::TEXT_MUTED))
                .child(format!(
                    "{} / {} · {}%",
                    format_bytes(downloaded_bytes),
                    total_label,
                    pct
                ))
                .child(format_speed(bytes_per_sec)),
        )
}
