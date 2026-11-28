use gpui::{Context, Div, FontWeight, MouseButton, Stateful, div, prelude::*, px, relative, rgb};
use protocol::{WeightDownloadState, WeightRecord};

use crate::{
    state::{download_progress_percent, download_progress_ratio, format_bytes, format_speed},
    theme,
};

use super::ChatView;

impl ChatView {
    /// Renders the scrollable single-column Weights page displaying cache directory, catalog error
    /// banner if present, loading placeholder, and one card per Hugging Face catalog weights entry.
    pub(super) fn render_weights_body(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        // Page heading plus resolved Hugging Face cache directory line.
        let mut header = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(18.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .child("Weights"),
            )
            .child(
                div()
                    .text_size(px(13.5))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("Download GGUF or MLX weights from Hugging Face to run locally."),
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
            col = col.child(
                div()
                    .w_full()
                    .bg(rgb(theme::BG_ELEVATED))
                    .border_1()
                    .border_color(rgb(theme::BORDER_STRONG))
                    .rounded(px(8.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .text_size(px(13.0))
                    .text_color(rgb(theme::TEXT_SECONDARY))
                    .child(format!("Error: {error}")),
            );
        }

        // Render either the initial loading indicator or one card per catalog weights entry.
        if !self.weights.loaded {
            col = col.child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("Loading weights catalog..."),
            );
        } else {
            for (idx, weight) in self.weights.weights.iter().enumerate() {
                col = col.child(self.render_weight_card(idx, weight, cx));
            }
        }

        div()
            .id("weights-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .px(px(20.0))
            .py(px(28.0))
            .child(col)
    }

    /// Renders one weights catalog card showing metadata chips, download/active status, action
    /// buttons (`Download`, `Retry`, `Cancel`, `Use in chat`, `Delete`), live progress bar while
    /// downloading, and any failure banner.
    fn render_weight_card(
        &self,
        idx: usize,
        weight: &WeightRecord,
        cx: &mut Context<Self>,
    ) -> Div {
        let weight_id = weight.id.clone();
        let is_switching = self
            .weights
            .switching_weight_id
            .as_deref()
            .is_some_and(|id| id == weight.id);

        // Build metadata chips and cache/repo subtitle for this weights entry.
        let chip = |text: String| {
            div()
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .bg(rgb(theme::BG_ELEVATED))
                .border_1()
                .border_color(rgb(theme::BORDER_SUBTLE))
                .text_size(px(11.5))
                .text_color(rgb(theme::TEXT_SECONDARY))
                .child(text)
        };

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
                .child(chip(format_label.to_string()))
                .child(chip("Downloading".to_string()));
        } else {
            name_row = name_row
                .child(chip(format_label.to_string()))
                .child(chip(weight.parameters.clone()))
                .child(chip(weight.quantization.clone()))
                .child(chip(format_bytes(weight.size_bytes)))
                .child(chip(weight.license.clone()));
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
                .child(
                    div()
                        .size(px(6.0))
                        .rounded_full()
                        .bg(rgb(theme::STATUS_READY)),
                )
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

        // Choose primary and secondary action buttons from the entry's download and active state.
        let mut actions = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .flex_shrink_0();

        match &weight.download {
            WeightDownloadState::NotDownloaded | WeightDownloadState::Failed { .. } => {
                let label = if matches!(weight.download, WeightDownloadState::Failed { .. }) {
                    "Retry"
                } else {
                    "Download"
                };
                let id_for_click = weight_id.clone();
                actions = actions.child(
                    div()
                        .id(("weight-download-btn", idx))
                        .h(px(34.0))
                        .px(px(14.0))
                        .rounded(px(8.0))
                        .bg(rgb(theme::PRIMARY_BUTTON_BG))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::PRIMARY_BUTTON_TEXT))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme::TEXT_SECONDARY)))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.start_download(id_for_click.clone(), cx)
                            }),
                        )
                        .child(label),
                );
            }
            WeightDownloadState::Downloading { .. } => {
                let id_for_click = weight_id.clone();
                actions = actions.child(
                    div()
                        .id(("weight-cancel-btn", idx))
                        .h(px(34.0))
                        .px(px(14.0))
                        .rounded(px(8.0))
                        .bg(rgb(theme::BG_STOP))
                        .border_1()
                        .border_color(rgb(theme::BORDER_STRONG))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme::BORDER_STRONG)))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.cancel_download(id_for_click.clone(), cx)
                            }),
                        )
                        .child("Cancel"),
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
                            .child(
                                div()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(rgb(theme::STATUS_READY)),
                            )
                            .child("Active"),
                    );
                } else {
                    let id_for_load = weight_id.clone();
                    actions = actions.child(
                        div()
                            .id(("weight-load-btn", idx))
                            .h(px(34.0))
                            .px(px(14.0))
                            .rounded(px(8.0))
                            .bg(rgb(theme::PRIMARY_BUTTON_BG))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::PRIMARY_BUTTON_TEXT))
                            .cursor_pointer()
                            .hover(|style| style.bg(rgb(theme::TEXT_SECONDARY)))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    if this.weights.switching_weight_id.is_none() {
                                        this.load_weight(id_for_load.clone(), cx);
                                    }
                                }),
                            )
                            .child(if is_switching {
                                "Loading..."
                            } else {
                                "Use in chat"
                            }),
                    );
                    let id_for_delete = weight_id.clone();
                    actions = actions.child(
                        div()
                            .id(("weight-delete-btn", idx))
                            .h(px(34.0))
                            .px(px(11.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(rgb(theme::BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::TEXT_MUTED))
                            .cursor_pointer()
                            .hover(|style| {
                                style
                                    .bg(rgb(theme::BG_ELEVATED))
                                    .text_color(rgb(theme::TEXT_PRIMARY))
                            })
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.delete_weight(id_for_delete.clone(), cx)
                                }),
                            )
                            .child("Delete"),
                    );
                }
            }
        }

        let mut card = div()
            .w_full()
            .bg(rgb(theme::BG_SURFACE))
            .border_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .rounded(px(10.0))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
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
                    .child(actions),
            );

        // Append the live download progress bar or failure banner beneath the card header when active.
        if let WeightDownloadState::Downloading {
            downloaded_bytes,
            total_bytes,
            bytes_per_sec,
        } = &weight.download
        {
            let ratio = download_progress_ratio(*downloaded_bytes, *total_bytes, weight.size_bytes);
            let pct = download_progress_percent(*downloaded_bytes, *total_bytes, weight.size_bytes);
            let total_label = format_bytes(total_bytes.unwrap_or(weight.size_bytes));
            card = card.child(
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
                                format_bytes(*downloaded_bytes),
                                total_label,
                                pct
                            ))
                            .child(format_speed(*bytes_per_sec)),
                    ),
            );
        }

        if let WeightDownloadState::Failed { message } = &weight.download {
            card = card.child(
                div()
                    .w_full()
                    .bg(rgb(theme::BG_ELEVATED))
                    .border_1()
                    .border_color(rgb(theme::BORDER_STRONG))
                    .rounded(px(8.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(px(12.5))
                    .text_color(rgb(theme::TEXT_SECONDARY))
                    .child(message.clone()),
            );
        }

        card
    }
}
