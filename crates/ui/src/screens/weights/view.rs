use gpui::{Context, Div, FontWeight, MouseButton, Stateful, div, prelude::*, px, relative, rgb};
use protocol::{
    HubWeightCard, HubWeightGroup, HubWeightSort, HubWeightVariant, WeightDownloadState,
    WeightRecord,
};

use crate::{
    components::{
        error_banner, metadata_chip, outline_button, page_header, page_scroll_container,
        primary_button, secondary_button, status_dot, surface_card,
    },
    state::{
        GroupDetailState, HubSearchStatus, LoadStatus, WeightAction, card_source_repo,
        download_progress_percent, download_progress_ratio, format_bytes, format_compact_count,
        format_context_length, format_group_publishers, format_speed, primary_group_repo,
    },
    theme,
};

use super::super::AppShell;

const MODEL_CARD_PREVIEW_CHARS: usize = 300;
const SORT_OPTIONS: [HubWeightSort; 4] = [
    HubWeightSort::Downloads,
    HubWeightSort::Trending,
    HubWeightSort::Likes,
    HubWeightSort::Recent,
];

impl AppShell {
    /// Renders the scrollable Weights page containing the Hugging Face search bar, sort controls,
    /// Split View (model list + model card + merged precision list), and `Your weights` cards.
    pub(in crate::screens) fn render_weights_body(
        &self,
        narrow: bool,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut header = page_header(
            "Weights",
            "Search Hugging Face models, inspect model cards, and pick any available GGUF precision.",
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
            .max_w(px(960.0))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(header)
            .child(self.render_search_and_sort(compact, cx));

        if let Some(search_block) = self.render_split_search_results(narrow, compact, cx) {
            col = col.child(search_block);
        }

        if let Some(error) = &self.weights.error {
            col = col.child(error_banner(format!("Error: {error}")));
        }

        // Render explicit loading, failed-initial-load, or loaded local/starter weights states.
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
                col = col.child(self.render_your_weights_section(cx));
            }
        }

        page_scroll_container("weights-scroll", col)
    }

    /// Renders the Hugging Face search input, primary Search button, and sort selector
    /// (`Downloads`, `Trending`, `Likes`, `Recent`).
    fn render_search_and_sort(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let has_input = !self.weights_search_input.read(cx).text().trim().is_empty()
            || self.weights_search.status != HubSearchStatus::Idle;
        let searching = self.weights_search.status == HubSearchStatus::Searching;

        let mut input_shell = div()
            .flex_1()
            .min_w(if compact { px(240.0) } else { px(260.0) })
            .min_h(px(36.0))
            .px(px(12.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .bg(rgb(theme::BG_SURFACE))
            .border_1()
            .border_color(rgb(theme::BORDER_STRONG))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_1().min_w_0().child(self.weights_search_input.clone()));

        if has_input {
            input_shell = input_shell.child(
                div()
                    .id("weights-search-clear")
                    .px(px(4.0))
                    .py(px(2.0))
                    .text_size(px(12.0))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(theme::TEXT_PRIMARY)))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.clear_weights_search(window, cx)),
                    )
                    .child("Clear"),
            );
        }

        let search_btn = primary_button(
            "weights-search-submit",
            if searching { "Searching..." } else { "Search" },
        )
        .h(px(36.0))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| this.submit_weights_search(window, cx)),
        );

        let mut search_row = div().w_full().flex().gap(px(8.0));
        if compact {
            search_row = search_row
                .flex_col()
                .items_start()
                .child(input_shell.w_full())
                .child(search_btn);
        } else {
            search_row = search_row
                .flex_row()
                .items_center()
                .child(input_shell)
                .child(search_btn);
        }

        let mut sort_group = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(8.0))
            .bg(rgb(theme::BG_SURFACE))
            .border_1()
            .border_color(rgb(theme::BORDER_SUBTLE));

        for (idx, option) in SORT_OPTIONS.iter().copied().enumerate() {
            let active = self.weights_search.sort == option;
            let mut btn = div()
                .id(("weights-sort-btn", idx))
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| this.set_weights_sort(option, cx)),
                )
                .child(option.label());
            if active {
                btn = btn
                    .bg(rgb(theme::BG_ELEVATED))
                    .text_color(rgb(theme::TEXT_PRIMARY));
            } else {
                btn = btn
                    .text_color(rgb(theme::TEXT_MUTED))
                    .hover(|s| s.text_color(rgb(theme::TEXT_SECONDARY)));
            }
            sort_group = sort_group.child(btn);
        }

        let sort_row = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("Sort by"),
            )
            .child(sort_group);

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(search_row)
            .child(sort_row)
    }

    /// Renders the Split View master-detail search panel (side-by-side on desktop, back-nav stack
    /// on narrow viewports) showing merged model names, the model card, and one unified precision
    /// list across all uploaders.
    fn render_split_search_results(
        &self,
        narrow: bool,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        match &self.weights_search.status {
            HubSearchStatus::Idle => None,
            HubSearchStatus::Searching => Some(
                surface_card(8.0).child(
                    div()
                        .text_size(px(13.0))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("Searching Hugging Face..."),
                ),
            ),
            HubSearchStatus::Failed(err) => Some(error_banner(err.clone())),
            HubSearchStatus::Loaded => {
                if self.weights_search.results.is_empty() {
                    return Some(
                        surface_card(8.0).child(
                            div()
                                .text_size(px(13.0))
                                .text_color(rgb(theme::TEXT_MUTED))
                                .child(format!(
                                    "No GGUF models found for \"{}\".",
                                    self.weights_search.query
                                )),
                        ),
                    );
                }

                let frame = div()
                    .w_full()
                    .bg(rgb(theme::BG_SURFACE))
                    .border_1()
                    .border_color(rgb(theme::BORDER_SUBTLE))
                    .rounded(px(10.0))
                    .overflow_hidden();

                if narrow {
                    // Narrow layout: show selected detail with a Back button, or the full model list.
                    if let Some(group) = self.weights_search.selected_group() {
                        Some(
                            frame
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .w_full()
                                        .px(px(16.0))
                                        .py(px(10.0))
                                        .border_b_1()
                                        .border_color(rgb(theme::BORDER_SUBTLE))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            outline_button(
                                                "weights-split-back",
                                                "Back to models",
                                                10.0,
                                            )
                                            .h(px(28.0))
                                            .on_mouse_up(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    this.clear_search_selection(cx)
                                                }),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .text_color(rgb(theme::TEXT_MUTED))
                                                .child(format!(
                                                    "{} models",
                                                    self.weights_search.results.len()
                                                )),
                                        ),
                                )
                                .child(self.render_detail_pane(group, compact, cx)),
                        )
                    } else {
                        Some(frame.flex().flex_col().child(self.render_master_list(false, cx)))
                    }
                } else {
                    // Desktop Split View: fixed 272 px model list on the left, model card + merged
                    // precisions on the right.
                    let detail = match self.weights_search.selected_group() {
                        Some(group) => self.render_detail_pane(group, compact, cx),
                        None => div()
                            .flex_1()
                            .min_w_0()
                            .p(px(20.0))
                            .text_size(px(13.0))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child("Select a model to inspect its model card and precisions."),
                    };
                    Some(
                        frame
                            .flex()
                            .flex_row()
                            .items_stretch()
                            .child(self.render_master_list(true, cx))
                            .child(detail),
                    )
                }
            }
        }
    }

    /// Renders the left Split View column listing merged model names without separate uploader tabs.
    fn render_master_list(&self, split_column: bool, cx: &mut Context<Self>) -> Div {
        let mut col = div()
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(format!("Models ({})", self.weights_search.results.len()))
                    .child(self.weights_search.sort.label()),
            );

        if split_column {
            col = col
                .w(px(272.0))
                .flex_shrink_0()
                .border_r_1()
                .border_color(rgb(theme::BORDER_SUBTLE));
        } else {
            col = col.w_full();
        }

        for (idx, group) in self.weights_search.results.iter().enumerate() {
            let is_selected = self.weights_search.selected_group_id.as_deref() == Some(&group.id);
            let group_id = group.id.clone();
            let repo_label = primary_group_repo(group).map(str::to_string);
            let publishers = format_group_publishers(group, 1);

            let mut meta_parts = Vec::new();
            // Show GGUF publisher summary unless Line 2 already displays the single source repo.
            if !publishers.is_empty() && (group.base_repo.is_some() || group.sources.len() > 1) {
                meta_parts.push(format!("by {publishers}"));
            }
            meta_parts.push(format!(
                "{} downloads",
                format_compact_count(group.total_downloads)
            ));
            meta_parts.push(format!("{} likes", format_compact_count(group.max_likes)));
            if group.sources.first().is_some_and(|s| s.gated) {
                meta_parts.push("Gated".to_string());
            }

            let mut item = div()
                .id(("hub-split-model", idx))
                .w_full()
                .px(px(10.0))
                .py(px(9.0))
                .rounded(px(8.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .cursor_pointer()
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.select_search_group(group_id.clone(), cx)
                    }),
                )
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .child(group.display_name.clone()),
                );
            if let Some(repo) = repo_label {
                item = item.child(
                    div()
                        .overflow_hidden()
                        .text_size(px(11.5))
                        .text_color(rgb(theme::TEXT_SECONDARY))
                        .child(repo),
                );
            }
            item = item.child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(meta_parts.join(" · ")),
            );

            if is_selected {
                item = item.bg(rgb(theme::BG_ELEVATED));
            } else {
                item = item.hover(|s| s.bg(rgb(theme::BG_ELEVATED)));
            }
            col = col.child(item);
        }

        col
    }

    /// Renders the right Split View detail pane containing the selected model header, cleaned
    /// Hugging Face model card, and single merged precision list across all uploaders.
    fn render_detail_pane(
        &self,
        group: &HubWeightGroup,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let primary_repo = primary_group_repo(group);
        let publishers = format_group_publishers(group, 4);
        let repo_line = match (primary_repo, publishers.is_empty()) {
            (Some(repo), false) if group.base_repo.is_some() || group.sources.len() > 1 => {
                Some(format!("{repo} · GGUF by {publishers}"))
            }
            (Some(repo), _) => Some(repo.to_string()),
            (None, false) => Some(format!("GGUF by {publishers}")),
            (None, true) => None,
        };

        let mut meta_parts = vec![
            format!("{} downloads", format_compact_count(group.total_downloads)),
            format!("{} likes", format_compact_count(group.max_likes)),
        ];
        if let Some(license) = group.sources.iter().find_map(|s| s.license.as_ref()) {
            meta_parts.push(license.clone());
        }

        let mut header_col = div().flex().flex_col().gap(px(4.0)).child(
            div()
                .text_size(px(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::TEXT_PRIMARY))
                .child(group.display_name.clone()),
        );
        if let Some(repo_summary) = repo_line {
            header_col = header_col.child(
                div()
                    .text_size(px(12.5))
                    .text_color(rgb(theme::TEXT_SECONDARY))
                    .child(repo_summary),
            );
        }
        header_col = header_col.child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(theme::TEXT_MUTED))
                .child(meta_parts.join(" · ")),
        );

        let mut pane = div()
            .flex_1()
            .min_w_0()
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(header_col);

        match self.weights_search.group_detail(&group.id) {
            None | Some(GroupDetailState::Loading) => {
                pane = pane.child(
                    div()
                        .text_size(px(13.0))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("Loading model card and available precisions..."),
                );
            }
            Some(GroupDetailState::Failed(err)) => {
                pane = pane.child(error_banner(err.clone()));
            }
            Some(GroupDetailState::Loaded { variants, card }) => {
                if let Some(model_card) = card {
                    pane = pane.child(self.render_model_card(model_card, cx));
                }
                pane = pane.child(self.render_merged_precisions_table(variants, compact, cx));
            }
        }

        pane
    }

    /// Renders the cleaned Hugging Face Model Card panel (structured GGUF facts + collapsible
    /// README summary).
    fn render_model_card(&self, card: &HubWeightCard, cx: &mut Context<Self>) -> Div {
        let mut facts = Vec::new();
        if let Some(arch) = &card.architecture {
            facts.push(format!("Architecture: {arch}"));
        }
        if let Some(params) = &card.parameters {
            facts.push(format!("Parameters: {params}"));
        }
        if let Some(ctx) = card.context_length {
            facts.push(format!("Context: {}", format_context_length(ctx)));
        }
        if let Some(license) = &card.license {
            facts.push(format!("License: {license}"));
        }
        if let Some(updated) = &card.last_modified {
            let short_date = updated.get(..10).unwrap_or(updated);
            facts.push(format!("Updated: {short_date}"));
        }

        let (summary_text, can_expand) = preview_card_summary(
            &card.summary,
            self.weights_search.card_expanded,
        );

        let mut card_title = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_SECONDARY))
                    .child("Model card"),
            );
        if let Some(source_repo) = card_source_repo(&card.source_url) {
            card_title = card_title.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(format!("· {source_repo}")),
            );
        }

        let mut header = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(card_title);

        if can_expand {
            let toggle_label = if self.weights_search.card_expanded {
                "Show less"
            } else {
                "Show full"
            };
            header = header.child(
                div()
                    .id("model-card-toggle")
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_MUTED))
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(theme::TEXT_PRIMARY)))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.toggle_model_card(cx)),
                    )
                    .child(toggle_label),
            );
        }

        let mut box_el = div()
            .w_full()
            .bg(rgb(theme::BG_CANVAS))
            .border_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .rounded(px(8.0))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(header);

        if !facts.is_empty() {
            box_el = box_el.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(facts.join(" · ")),
            );
        }

        if !summary_text.is_empty() {
            box_el = box_el.child(
                div()
                    .text_size(px(12.5))
                    .text_color(rgb(theme::TEXT_SECONDARY))
                    .child(summary_text),
            );
        }

        box_el
    }

    /// Renders ONE unified table of all available GGUF precisions merged across uploaders, with
    /// direct per-row Download, Cancel, Use in chat, or Active actions.
    fn render_merged_precisions_table(
        &self,
        variants: &[HubWeightVariant],
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .child(format!("Precisions ({})", variants.len())),
            );

        if variants.is_empty() {
            return section.child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("No loadable GGUF weight files found for this model."),
            );
        }

        let mut header = div()
            .w_full()
            .px(px(8.0))
            .pb(px(4.0))
            .border_b_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .text_size(px(12.0))
            .text_color(rgb(theme::TEXT_MUTED));
        if compact {
            header = header
                .child(div().flex_1().min_w_0().child("Precision & Repo"))
                .child(div().w(px(68.0)).flex_shrink_0().child("Size"));
        } else {
            header = header
                .child(div().w(px(116.0)).flex_shrink_0().child("Precision"))
                .child(div().w(px(80.0)).flex_shrink_0().child("Size"))
                .child(div().flex_1().min_w_0().child("Repo & File"));
        }
        header = header.child(
            div()
                .w(px(106.0))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .child("Action"),
        );

        let mut list = div().w_full().flex().flex_col().child(header);

        for (idx, variant) in variants.iter().enumerate() {
            let pending = self.weights.pending_action(&variant.weight_id);
            let is_active_in_chat = self
                .weights
                .weights
                .iter()
                .any(|w| w.id == variant.weight_id && w.active);
            let primary_file = variant
                .files
                .first()
                .cloned()
                .unwrap_or_else(|| "weights.gguf".to_string());
            let file_summary = if variant.files.len() > 1 {
                format!("{primary_file} (+{} more)", variant.files.len() - 1)
            } else {
                primary_file
            };
            let size_label = if variant.files.len() > 1 {
                format!(
                    "{} · {} shards",
                    format_bytes(variant.size_bytes),
                    variant.files.len()
                )
            } else {
                format_bytes(variant.size_bytes)
            };

            let variant_for_dl = variant.clone();
            let weight_id = variant.weight_id.clone();

            let action_el = match &variant.download {
                WeightDownloadState::NotDownloaded | WeightDownloadState::Failed { .. } => {
                    let label = if pending == Some(WeightAction::Downloading) {
                        "Starting..."
                    } else if matches!(variant.download, WeightDownloadState::Failed { .. }) {
                        "Retry"
                    } else {
                        "Download"
                    };
                    div()
                        .id(("hub-prec-dl", idx))
                        .h(px(28.0))
                        .px(px(11.0))
                        .rounded(px(6.0))
                        .bg(rgb(theme::BG_ELEVATED))
                        .border_1()
                        .border_color(rgb(theme::BORDER_STRONG))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .cursor_pointer()
                        .hover(|s| {
                            s.bg(rgb(theme::PRIMARY_BUTTON_BG))
                                .text_color(rgb(theme::PRIMARY_BUTTON_TEXT))
                        })
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.download_hub_variant(variant_for_dl.clone(), cx)
                            }),
                        )
                        .child(label)
                        .into_any_element()
                }
                WeightDownloadState::Downloading {
                    downloaded_bytes,
                    total_bytes,
                    ..
                } => {
                    let pct = download_progress_percent(
                        *downloaded_bytes,
                        *total_bytes,
                        variant.size_bytes,
                    );
                    let label = if pending == Some(WeightAction::Cancelling) {
                        "Cancelling...".to_string()
                    } else {
                        format!("{pct}% · Cancel")
                    };
                    secondary_button(("hub-prec-cancel", idx))
                        .h(px(28.0))
                        .px(px(10.0))
                        .text_size(px(12.0))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.cancel_download(weight_id.clone(), cx)
                            }),
                        )
                        .child(label)
                        .into_any_element()
                }
                WeightDownloadState::Downloaded { .. } => {
                    if is_active_in_chat {
                        div()
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(6.0))
                            .bg(rgb(theme::BG_ELEVATED))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::STATUS_READY))
                            .child(status_dot(theme::STATUS_READY, 6.0))
                            .child("Active")
                            .into_any_element()
                    } else {
                        let label = if pending == Some(WeightAction::Loading) {
                            "Loading..."
                        } else {
                            "Use in chat"
                        };
                        primary_button(("hub-prec-load", idx), label)
                            .h(px(28.0))
                            .px(px(10.0))
                            .text_size(px(12.0))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.load_weight(weight_id.clone(), cx)
                                }),
                            )
                            .into_any_element()
                    }
                }
            };

            let mut row = div()
                .w_full()
                .px(px(8.0))
                .py(px(7.0))
                .rounded(px(6.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .hover(|s| s.bg(rgb(theme::BG_ELEVATED)));

            if compact {
                let mut prec_col = div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child(variant.quantization.clone()),
                    );
                if !variant.repo.trim().is_empty() {
                    prec_col = prec_col.child(
                        div()
                            .overflow_hidden()
                            .text_size(px(11.5))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(variant.repo.clone()),
                    );
                }
                row = row.child(prec_col).child(
                    div()
                        .w(px(68.0))
                        .flex_shrink_0()
                        .text_size(px(12.0))
                        .text_color(rgb(theme::TEXT_SECONDARY))
                        .child(size_label),
                );
            } else {
                let mut source_col = div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(1.0));
                if !variant.repo.trim().is_empty() {
                    source_col = source_col.child(
                        div()
                            .overflow_hidden()
                            .text_size(px(12.0))
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child(variant.repo.clone()),
                    );
                }
                source_col = source_col.child(
                    div()
                        .overflow_hidden()
                        .text_size(px(11.5))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(file_summary),
                );
                row = row
                    .child(
                        div()
                            .w(px(116.0))
                            .flex_shrink_0()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child(variant.quantization.clone()),
                    )
                    .child(
                        div()
                            .w(px(80.0))
                            .flex_shrink_0()
                            .text_size(px(12.5))
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child(size_label),
                    )
                    .child(source_col);
            }

            row = row.child(
                div()
                    .w(px(106.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(action_el),
            );
            list = list.child(row);
        }

        section = section.child(list);
        section
    }

    /// Renders the `Your weights` section ordered with active downloads first, then downloaded
    /// weights, then remaining starter catalog entries.
    fn render_your_weights_section(&self, cx: &mut Context<Self>) -> Div {
        let mut downloading_count = 0usize;
        let mut downloaded_count = 0usize;
        for weight in &self.weights.weights {
            match weight.download {
                WeightDownloadState::Downloading { .. } => downloading_count += 1,
                WeightDownloadState::Downloaded { .. } => downloaded_count += 1,
                WeightDownloadState::NotDownloaded | WeightDownloadState::Failed { .. } => {}
            }
        }

        let mut summary_parts = Vec::new();
        if downloading_count > 0 {
            summary_parts.push(format!("{downloading_count} downloading"));
        }
        if downloaded_count > 0 {
            summary_parts.push(format!("{downloaded_count} downloaded"));
        }
        let summary_text = summary_parts.join(" · ");

        let mut indices: Vec<usize> = (0..self.weights.weights.len()).collect();
        indices.sort_by_key(|&idx| {
            let weight = &self.weights.weights[idx];
            match weight.download {
                WeightDownloadState::Downloading { .. } => (0u8, idx),
                WeightDownloadState::Downloaded { .. } if weight.active => (1u8, idx),
                WeightDownloadState::Downloaded { .. } => (2u8, idx),
                WeightDownloadState::Failed { .. } => (3u8, idx),
                WeightDownloadState::NotDownloaded => (4u8, idx),
            }
        });

        let mut header = div()
            .w_full()
            .flex()
            .flex_row()
            .items_baseline()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .child("Your weights"),
            );
        if !summary_text.is_empty() {
            header = header.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(summary_text),
            );
        }

        let mut section = div().w_full().flex().flex_col().gap(px(12.0)).child(header);
        for idx in indices {
            let weight = &self.weights.weights[idx];
            section = section.child(self.render_weight_card(idx, weight, cx));
        }
        section
    }

    /// Renders one weights card showing metadata chips, download/active status, action buttons,
    /// live progress bar while downloading, and any failure banner.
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
            name_row = name_row.child(metadata_chip(format_label));
            if !weight.parameters.trim().is_empty() {
                name_row = name_row.child(metadata_chip(weight.parameters.clone()));
            }
            if !weight.quantization.trim().is_empty() {
                name_row = name_row.child(metadata_chip(weight.quantization.clone()));
            }
            if weight.size_bytes > 0 {
                name_row = name_row.child(metadata_chip(format_bytes(weight.size_bytes)));
            }
            if !weight.license.trim().is_empty() {
                name_row = name_row.child(metadata_chip(weight.license.clone()));
            }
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
                        .min_w(px(220.0))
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

    /// Renders the primary and secondary action buttons for one weights card.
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

/// Returns `(display_text, can_expand)` for a cleaned model card summary, clipping cleanly on a
/// word boundary when collapsed so the precisions table stays visible immediately below.
fn preview_card_summary(summary: &str, expanded: bool) -> (String, bool) {
    let trimmed = summary.trim();
    if trimmed.is_empty() {
        return (String::new(), false);
    }
    let Some((end_byte, _)) = trimmed.char_indices().nth(MODEL_CARD_PREVIEW_CHARS) else {
        return (trimmed.to_string(), false);
    };
    if expanded {
        return (trimmed.to_string(), true);
    }
    let slice = &trimmed[..end_byte];
    let cutoff = slice
        .rfind(|c: char| c.is_whitespace())
        .filter(|pos| *pos > end_byte / 2)
        .unwrap_or(end_byte);
    (format!("{}...", slice[..cutoff].trim_end()), true)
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
