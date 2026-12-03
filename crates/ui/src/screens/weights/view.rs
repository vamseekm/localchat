use gpui::{Context, Div, FontWeight, Stateful, div, prelude::*, px, relative, rgb};
use protocol::{
    HubWeightCard, HubWeightGroup, HubWeightSort, HubWeightVariant, WeightDownloadState,
    WeightRecord, WeightVariant,
};

use crate::{
    components::{
        ClickExt, DivExt, active_badge, bold_label, compact_button, error_banner, hstack,
        muted_label, outline_button, page_header, page_scroll_container, primary_button,
        secondary_button, segmented_button, segmented_group, status_dot, surface_card, text_label,
        vstack,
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

/// Target variant entry rendered by [`AppShell::render_weight_controls`].
enum WeightControlTarget<'a> {
    Precision(&'a HubWeightVariant, bool),
    Variant(&'a WeightVariant),
}

/// Renders a surface card containing a single muted status message.
fn muted_card(message: impl Into<gpui::SharedString>) -> Div {
    surface_card(8.0).child(muted_label(13.0, message))
}

/// Formats compact download and like counters for a grouped Hugging Face model.
fn format_group_stats(group: &HubWeightGroup) -> [String; 2] {
    [
        format!("{} downloads", format_compact_count(group.total_downloads)),
        format!("{} likes", format_compact_count(group.max_likes)),
    ]
}

impl AppShell {
    /// Renders the scrollable Weights page containing the Hugging Face search bar, sort controls,
    /// Split View (model list + model card + merged precision list), and `Your weights` cards.
    pub(in crate::screens) fn render_weights_body(
        &self,
        narrow: bool,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let header = page_header(
            "Weights",
            "Search Hugging Face models, inspect model cards, and pick any available GGUF precision.",
        )
        .when(!self.weights.weights_dir.is_empty(), |el| {
            el.child(
                muted_label(12.0, format!("Saved to {}", self.weights.weights_dir)).pt(px(2.0)),
            )
        });

        let body_section = match self.weights.load_status {
            LoadStatus::Loading => muted_label(13.0, "Loading weights catalog..."),
            LoadStatus::Failed => muted_label(13.0, "Unable to load weights catalog."),
            LoadStatus::Loaded => self.render_your_weights_section(narrow, cx),
        };
        let split = self.render_split_search_results(narrow, compact, cx);
        let col = vstack(20.0)
            .w_full()
            .max_w(px(960.0))
            .mx_auto()
            .child(header)
            .child(self.render_search_and_sort(compact, cx))
            .when_some(split, |el, block| el.child(block))
            .when_some(self.weights.error.as_ref(), |el, err| {
                el.child(error_banner(format!("Error: {err}")))
            })
            .child(body_section);

        page_scroll_container("weights-scroll", col)
    }

    /// Renders the Hugging Face search input, primary Search button, and sort selector
    /// (`Downloads`, `Trending`, `Likes`, `Recent`).
    fn render_search_and_sort(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let has_input = !self.weights_search_input.read(cx).text().trim().is_empty()
            || self.weights_search.status != HubSearchStatus::Idle;
        let searching = self.weights_search.status == HubSearchStatus::Searching;

        let search_input = div()
            .flex_1()
            .min_w_0()
            .child(self.weights_search_input.clone());
        let input_shell = hstack(8.0)
            .box_style(theme::BG_SURFACE, theme::BORDER_STRONG, 8.0)
            .flex_1()
            .min_w(px(if compact { 240.0 } else { 260.0 }))
            .min_h(px(36.0))
            .px(px(12.0))
            .py(px(6.0))
            .child(search_input)
            .when(has_input, |el| {
                el.child(
                    muted_label(12.0, "Clear")
                        .id("weights-search-clear")
                        .px(px(4.0))
                        .py(px(2.0))
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(theme::TEXT_PRIMARY)))
                        .on_press_win(cx, |this, w, cx| this.clear_weights_search(w, cx)),
                )
            });

        let search_label = if searching { "Searching..." } else { "Search" };
        let search_btn = primary_button("weights-search-submit", search_label)
            .h(px(36.0))
            .on_press_win(cx, |this, w, cx| this.submit_weights_search(w, cx));

        let search_row = if compact {
            vstack(8.0)
                .w_full()
                .items_start()
                .child(input_shell.w_full())
                .child(search_btn)
        } else {
            hstack(8.0).w_full().child(input_shell).child(search_btn)
        };

        let sort_group = segmented_group(theme::BG_SURFACE).flex_wrap().children(
            SORT_OPTIONS
                .iter()
                .copied()
                .enumerate()
                .map(|(idx, option)| {
                    segmented_button(
                        ("weights-sort-btn", idx),
                        option.label(),
                        self.weights_search.sort == option,
                        10.0,
                        12.0,
                    )
                    .on_press(cx, move |this, cx| this.set_weights_sort(option, cx))
                }),
        );

        let sort_row = hstack(10.0)
            .w_full()
            .flex_wrap()
            .child(muted_label(12.0, "Sort by"))
            .child(sort_group);

        vstack(10.0).w_full().child(search_row).child(sort_row)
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
            HubSearchStatus::Searching => Some(muted_card("Searching Hugging Face...")),
            HubSearchStatus::Failed(err) => Some(error_banner(err.clone())),
            HubSearchStatus::Loaded if self.weights_search.results.is_empty() => {
                Some(muted_card(format!(
                    "No GGUF models found for \"{}\".",
                    self.weights_search.query
                )))
            }
            HubSearchStatus::Loaded => {
                let frame = div()
                    .box_style(theme::BG_SURFACE, theme::BORDER_SUBTLE, 10.0)
                    .w_full()
                    .overflow_hidden()
                    .flex();
                if narrow {
                    let col = frame.flex_col();
                    let Some(group) = self.weights_search.selected_group() else {
                        return Some(col.child(self.render_master_list(false, cx)));
                    };
                    let back_bar = hstack(0.0)
                        .w_full()
                        .px(px(16.0))
                        .py(px(10.0))
                        .border_b_1()
                        .border_color(rgb(theme::BORDER_SUBTLE))
                        .justify_between()
                        .child(
                            outline_button("weights-split-back", "Back to models", 10.0)
                                .h(px(28.0))
                                .on_press(cx, |this, cx| this.clear_search_selection(cx)),
                        )
                        .child(muted_label(
                            12.0,
                            format!("{} models", self.weights_search.results.len()),
                        ));
                    Some(
                        col.child(back_bar)
                            .child(self.render_detail_pane(group, compact, cx)),
                    )
                } else {
                    let detail = match self.weights_search.selected_group() {
                        Some(group) => self.render_detail_pane(group, compact, cx),
                        None => muted_label(
                            13.0,
                            "Select a model to inspect its model card and precisions.",
                        )
                        .flex_1()
                        .min_w_0()
                        .p(px(20.0)),
                    };
                    Some(
                        frame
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
        vstack(2.0)
            .p(px(10.0))
            .when(split_column, |el| {
                el.w(px(272.0))
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(rgb(theme::BORDER_SUBTLE))
            })
            .when(!split_column, |el| el.w_full())
            .child(
                hstack(0.0)
                    .px(px(10.0))
                    .py(px(6.0))
                    .justify_between()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(format!("Models ({})", self.weights_search.results.len()))
                    .child(self.weights_search.sort.label()),
            )
            .children(
                self.weights_search
                    .results
                    .iter()
                    .enumerate()
                    .map(|(idx, group)| {
                        let is_selected =
                            self.weights_search.selected_group_id.as_deref() == Some(&group.id);
                        let group_id = group.id.clone();
                        let publishers = format_group_publishers(group, 1);

                        let mut meta_parts = Vec::new();
                        // Show GGUF publisher summary unless Line 2 already displays the single source repo.
                        if !publishers.is_empty()
                            && (group.base_repo.is_some() || group.sources.len() > 1)
                        {
                            meta_parts.push(format!("by {publishers}"));
                        }
                        meta_parts.extend(format_group_stats(group));
                        if group.sources.first().is_some_and(|s| s.gated) {
                            meta_parts.push("Gated".to_string());
                        }

                        vstack(2.0)
                            .id(("hub-split-model", idx))
                            .w_full()
                            .px(px(10.0))
                            .py(px(9.0))
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .when(is_selected, |el| el.bg(rgb(theme::BG_ELEVATED)))
                            .when(!is_selected, |el| {
                                el.hover(|s| s.bg(rgb(theme::BG_ELEVATED)))
                            })
                            .on_press(cx, move |this, cx| {
                                this.select_search_group(group_id.clone(), cx)
                            })
                            .child(bold_label(
                                13.5,
                                theme::TEXT_PRIMARY,
                                group.display_name.clone(),
                            ))
                            .when_some(primary_group_repo(group), |el, repo| {
                                el.child(
                                    text_label(11.5, theme::TEXT_SECONDARY, repo.to_string())
                                        .overflow_hidden(),
                                )
                            })
                            .child(muted_label(11.5, meta_parts.join(" · ")))
                    }),
            )
    }

    /// Renders the right Split View detail pane containing the selected model header, cleaned
    /// Hugging Face model card, and single merged precision list across all uploaders.
    fn render_detail_pane(
        &self,
        group: &HubWeightGroup,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let publishers = format_group_publishers(group, 4);
        let repo_line = match (primary_group_repo(group), publishers.is_empty()) {
            (Some(repo), false) if group.base_repo.is_some() || group.sources.len() > 1 => {
                Some(format!("{repo} · GGUF by {publishers}"))
            }
            (Some(repo), _) => Some(repo.to_string()),
            (None, false) => Some(format!("GGUF by {publishers}")),
            (None, true) => None,
        };

        let mut meta_parts = format_group_stats(group).to_vec();
        if let Some(license) = group.sources.iter().find_map(|s| s.license.as_ref()) {
            meta_parts.push(license.clone());
        }

        let title = group.display_name.clone();
        let header_col = vstack(4.0)
            .child(bold_label(16.0, theme::TEXT_PRIMARY, title))
            .when_some(repo_line, |el, repo| {
                el.child(text_label(12.5, theme::TEXT_SECONDARY, repo))
            })
            .child(muted_label(12.0, meta_parts.join(" · ")));

        let pane = vstack(16.0)
            .flex_1()
            .min_w_0()
            .p(px(18.0))
            .child(header_col);
        match self.weights_search.group_detail(&group.id) {
            None | Some(GroupDetailState::Loading) => pane.child(muted_label(
                13.0,
                "Loading model card and available precisions...",
            )),
            Some(GroupDetailState::Failed(err)) => pane.child(error_banner(err.clone())),
            Some(GroupDetailState::Loaded { variants, card }) => pane
                .when_some(card.as_ref(), |el, model_card| {
                    el.child(self.render_model_card(model_card, cx))
                })
                .child(self.render_merged_precisions_table(variants, compact, cx)),
        }
    }

    /// Renders the cleaned Hugging Face Model Card panel (structured GGUF facts + collapsible
    /// README summary).
    fn render_model_card(&self, card: &HubWeightCard, cx: &mut Context<Self>) -> Div {
        let facts: Vec<String> = [
            ("Architecture", card.architecture.clone()),
            ("Parameters", card.parameters.clone()),
            ("Context", card.context_length.map(format_context_length)),
            ("License", card.license.clone()),
            (
                "Updated",
                card.last_modified
                    .as_deref()
                    .map(|d| d.get(..10).unwrap_or(d).to_string()),
            ),
        ]
        .into_iter()
        .filter_map(|(k, v)| v.map(|val| format!("{k}: {val}")))
        .collect();

        let (summary_text, can_expand) =
            preview_card_summary(&card.summary, self.weights_search.card_expanded);

        let card_title = hstack(6.0)
            .flex_wrap()
            .child(bold_label(12.0, theme::TEXT_SECONDARY, "Model card"))
            .when_some(card_source_repo(&card.source_url), |el, repo| {
                el.child(muted_label(12.0, format!("· {repo}")))
            });

        let header = hstack(8.0)
            .w_full()
            .justify_between()
            .child(card_title)
            .when(can_expand, |el| {
                let label = if self.weights_search.card_expanded {
                    "Show less"
                } else {
                    "Show full"
                };
                el.child(
                    bold_label(12.0, theme::TEXT_MUTED, label)
                        .id("model-card-toggle")
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(theme::TEXT_PRIMARY)))
                        .on_press(cx, |this, cx| this.toggle_model_card(cx)),
                )
            });

        vstack(8.0)
            .w_full()
            .p(px(12.0))
            .box_style(theme::BG_CANVAS, theme::BORDER_SUBTLE, 8.0)
            .child(header)
            .when(!facts.is_empty(), |el| {
                el.child(muted_label(12.0, facts.join(" · ")))
            })
            .when(!summary_text.is_empty(), |el| {
                el.child(text_label(12.5, theme::TEXT_SECONDARY, summary_text))
            })
    }

    /// Renders ONE unified table of all available GGUF precisions merged across uploaders, with
    /// direct per-row Download, Cancel, Use in chat, or Active actions.
    fn render_merged_precisions_table(
        &self,
        variants: &[HubWeightVariant],
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let section = vstack(6.0).w_full().child(bold_label(
            13.0,
            theme::TEXT_PRIMARY,
            format!("Precisions ({})", variants.len()),
        ));
        if variants.is_empty() {
            return section.child(muted_label(
                13.0,
                "No loadable GGUF weight files found for this model.",
            ));
        }

        let header = hstack(10.0)
            .w_full()
            .px(px(8.0))
            .pb(px(4.0))
            .border_b_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .text_size(px(12.0))
            .text_color(rgb(theme::TEXT_MUTED))
            .when(compact, |el| {
                el.child(div().flex_1().min_w_0().child("Precision & Repo"))
                    .child(div().w(px(68.0)).flex_shrink_0().child("Size"))
            })
            .when(!compact, |el| {
                el.child(div().w(px(116.0)).flex_shrink_0().child("Precision"))
                    .child(div().w(px(80.0)).flex_shrink_0().child("Size"))
                    .child(div().flex_1().min_w_0().child("Repo & File"))
            })
            .child(
                hstack(0.0)
                    .w(px(106.0))
                    .flex_shrink_0()
                    .justify_end()
                    .child("Action"),
            );

        section.child(
            vstack(0.0).w_full().child(header).children(
                variants
                    .iter()
                    .enumerate()
                    .map(|(idx, variant)| self.render_precision_row(idx, variant, compact, cx)),
            ),
        )
    }

    /// Renders one precision table row in either compact (narrow) or desktop column layout.
    fn render_precision_row(
        &self,
        idx: usize,
        variant: &HubWeightVariant,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let primary_file = variant.files.first().map_or("weights.gguf", String::as_str);
        let (file_summary, size_label) = if variant.files.len() > 1 {
            (
                format!("{primary_file} (+{} more)", variant.files.len() - 1),
                format!(
                    "{} · {} shards",
                    format_bytes(variant.size_bytes),
                    variant.files.len()
                ),
            )
        } else {
            (primary_file.to_string(), format_bytes(variant.size_bytes))
        };
        let repo_opt = (!variant.repo.trim().is_empty()).then(|| variant.repo.clone());
        let is_active = self
            .weights
            .variants()
            .any(|v| v.id == variant.weight_id && v.active);

        let quant_el = bold_label(13.0, theme::TEXT_PRIMARY, variant.quantization.clone());
        let (size_font, size_w) = if compact { (12.0, 68.0) } else { (12.5, 80.0) };
        let size_el = text_label(size_font, theme::TEXT_SECONDARY, size_label)
            .w(px(size_w))
            .flex_shrink_0();

        let row = hstack(10.0)
            .w_full()
            .px(px(8.0))
            .py(px(7.0))
            .rounded(px(6.0))
            .hover(|s| s.bg(rgb(theme::BG_ELEVATED)));

        let row = if compact {
            let prec_col = vstack(1.0)
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(quant_el)
                .when_some(repo_opt, |el, repo| {
                    el.child(muted_label(11.5, repo).overflow_hidden())
                });
            row.child(prec_col).child(size_el)
        } else {
            let source_col = vstack(1.0)
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .when_some(repo_opt, |el, repo| {
                    el.child(text_label(12.0, theme::TEXT_SECONDARY, repo).overflow_hidden())
                })
                .child(muted_label(11.5, file_summary).overflow_hidden());
            row.child(quant_el.w(px(116.0)).flex_shrink_0())
                .child(size_el)
                .child(source_col)
        };

        let controls = self.render_weight_controls(
            idx,
            WeightControlTarget::Precision(variant, is_active),
            cx,
        );
        row.child(
            hstack(0.0)
                .w(px(106.0))
                .flex_shrink_0()
                .justify_end()
                .child(controls),
        )
    }

    /// Renders Download, Cancel, Use in chat (+ Delete on local variant rows), or Active controls
    /// shared between Hugging Face precision rows and `Your weights` variant rows.
    fn render_weight_controls(
        &self,
        row_key: usize,
        target: WeightControlTarget<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let (weight_id, download, fallback_total, active, hub_variant) = match target {
            WeightControlTarget::Precision(v, active) => (
                v.weight_id.as_str(),
                &v.download,
                v.size_bytes,
                active,
                Some(v),
            ),
            WeightControlTarget::Variant(v) => {
                (v.id.as_str(), &v.download, v.size_bytes, v.active, None)
            }
        };
        let is_search_row = hub_variant.is_some();
        let pending = self.weights.pending_action(weight_id);
        let container = hstack(8.0).flex_shrink_0();
        let btn_id = |c: &'static str, f: &'static str| (if is_search_row { c } else { f }, row_key);
        let compact_btn = |btn: Stateful<Div>| {
            btn.h(px(28.0))
                .px(px(11.0))
                .rounded(px(6.0))
                .text_size(px(12.0))
        };
        let bind = |btn: Stateful<Div>, act: WeightAction, cx: &mut Context<Self>| {
            let id = weight_id.to_string();
            btn.on_press(cx, move |this, cx| {
                this.run_weight_action(id.clone(), act, cx)
            })
        };

        match download {
            WeightDownloadState::NotDownloaded | WeightDownloadState::Failed { .. } => {
                let label = match (pending, download) {
                    (Some(WeightAction::Downloading), _) => "Starting...",
                    (_, WeightDownloadState::Failed { .. }) => "Retry",
                    _ => "Download",
                };
                if let Some(variant) = hub_variant {
                    let variant = variant.clone();
                    container.child(
                        compact_button(("hub-prec-dl", row_key), label, 28.0, 11.0, 6.0, 12.0)
                            .bg(rgb(theme::BG_ELEVATED))
                            .border_rgb(theme::BORDER_STRONG)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .hover(|s| {
                                s.bg(rgb(theme::PRIMARY_BUTTON_BG))
                                    .text_color(rgb(theme::PRIMARY_BUTTON_TEXT))
                            })
                            .on_press(cx, move |this, cx| {
                                this.download_hub_variant(variant.clone(), cx)
                            }),
                    )
                } else {
                    let btn = compact_btn(primary_button(("weight-download-btn", row_key), label));
                    container.child(bind(btn, WeightAction::Downloading, cx))
                }
            }
            WeightDownloadState::Downloading {
                downloaded_bytes,
                total_bytes,
                ..
            } => {
                let label = if pending == Some(WeightAction::Cancelling) {
                    "Cancelling...".to_string()
                } else if is_search_row {
                    let pct =
                        download_progress_percent(*downloaded_bytes, *total_bytes, fallback_total);
                    format!("{pct}% · Cancel")
                } else {
                    "Cancel".to_string()
                };
                let btn = compact_btn(secondary_button(btn_id(
                    "hub-prec-cancel",
                    "weight-cancel-btn",
                )))
                .child(label);
                container.child(bind(btn, WeightAction::Cancelling, cx))
            }
            WeightDownloadState::Downloaded { .. } if active => container.child(active_badge()),
            WeightDownloadState::Downloaded { .. } => {
                let load_label = if pending == Some(WeightAction::Loading) {
                    "Loading..."
                } else {
                    "Use in chat"
                };
                let load_btn = compact_btn(primary_button(
                    btn_id("hub-prec-load", "weight-load-btn"),
                    load_label,
                ));
                let load_btn = bind(load_btn, WeightAction::Loading, cx);
                container.child(load_btn).when(!is_search_row, |el| {
                    let del_label = if pending == Some(WeightAction::Deleting) {
                        "Deleting..."
                    } else {
                        "Delete"
                    };
                    let btn = compact_btn(outline_button(
                        ("weight-delete-btn", row_key),
                        del_label,
                        10.0,
                    ));
                    el.child(bind(btn, WeightAction::Deleting, cx))
                })
            }
        }
    }

    /// Renders the `Your weights` section with one card per model and inline quantization variant
    /// rows, ordered with active downloads first, then active/downloaded models, then starter models.
    fn render_your_weights_section(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        let count = |f: fn(&WeightVariant) -> bool| {
            self.weights.variants().filter(|variant| f(variant)).count()
        };
        let dl_ing = count(|v| matches!(v.download, WeightDownloadState::Downloading { .. }));
        let dl_ed = count(|v| matches!(v.download, WeightDownloadState::Downloaded { .. }));
        let summary_text = [
            (dl_ing > 0).then(|| format!("{dl_ing} downloading")),
            (dl_ed > 0).then(|| format!("{dl_ed} downloaded")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");

        let mut indices: Vec<usize> = (0..self.weights.weights.len()).collect();
        indices.sort_by_key(|&idx| (model_sort_rank(&self.weights.weights[idx]), idx));

        let header = hstack(12.0)
            .w_full()
            .items_baseline()
            .justify_between()
            .child(bold_label(15.0, theme::TEXT_PRIMARY, "Your weights"))
            .when(!summary_text.is_empty(), |el| {
                el.child(muted_label(12.0, summary_text))
            });

        vstack(12.0).w_full().child(header).children(
            indices
                .into_iter()
                .map(|idx| self.render_weight_card(idx, &self.weights.weights[idx], narrow, cx)),
        )
    }

    /// Renders one grouped model card with its header metadata and compact inline variant rows
    /// (Option B) for downloading, cancelling, deleting, or loading individual quantizations.
    fn render_weight_card(
        &self,
        model_idx: usize,
        model: &WeightRecord,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut meta_parts = Vec::new();
        if !model.parameters.trim().is_empty() {
            meta_parts.push(model.parameters.as_str());
        }
        meta_parts.push(model.format.label());
        if !model.license.trim().is_empty() {
            meta_parts.push(model.license.as_str());
        }

        let shared_repo = shared_model_repo(model);
        let header = vstack(3.0)
            .child(
                hstack(10.0)
                    .flex_wrap()
                    .items_baseline()
                    .child(bold_label(15.0, theme::TEXT_PRIMARY, model.name.clone()))
                    .child(muted_label(12.5, meta_parts.join(" · "))),
            )
            .when_some(shared_repo, |el, repo| {
                el.child(muted_label(12.5, repo.to_string()))
            });

        let show_variant_repo = shared_repo.is_none();
        let rows = vstack(6.0).w_full().children(
            model
                .variants
                .iter()
                .enumerate()
                .map(|(variant_idx, variant)| {
                    self.render_variant_row(
                        model_idx * 1024 + variant_idx,
                        variant,
                        show_variant_repo,
                        narrow,
                        cx,
                    )
                }),
        );

        surface_card(12.0).child(header).child(rows)
    }

    /// Renders one quantization variant row inside a grouped model card.
    fn render_variant_row(
        &self,
        row_key: usize,
        variant: &WeightVariant,
        show_repo: bool,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let display_bytes = match variant.download {
            WeightDownloadState::Downloaded { size_bytes } => size_bytes,
            _ => variant.size_bytes,
        };
        let quant_label = bold_label(13.0, theme::TEXT_PRIMARY, variant.quantization.clone())
            .when(!narrow, |el| el.min_w(px(76.0)));
        let size_label = text_label(12.5, theme::TEXT_SECONDARY, format_bytes(display_bytes))
            .when(!narrow, |el| el.min_w(px(64.0)));

        let status_el = match &variant.download {
            WeightDownloadState::Downloaded { .. } => {
                let text = if variant.active {
                    "Downloaded · Active"
                } else {
                    "Downloaded"
                };
                hstack(6.0)
                    .text_size(px(12.5))
                    .text_color(rgb(theme::TEXT_SECONDARY))
                    .child(status_dot(theme::STATUS_READY, 6.0))
                    .child(text)
            }
            WeightDownloadState::Downloading {
                downloaded_bytes,
                total_bytes,
                ..
            } => {
                let pct =
                    download_progress_percent(*downloaded_bytes, *total_bytes, variant.size_bytes);
                muted_label(12.5, format!("Downloading {pct}%"))
            }
            WeightDownloadState::Failed { .. } => muted_label(12.5, "Download failed"),
            WeightDownloadState::NotDownloaded => muted_label(12.5, "Not downloaded"),
        };

        let info = hstack(if narrow { 8.0 } else { 14.0 })
            .flex_wrap()
            .flex_1()
            .min_w(px(180.0))
            .child(quant_label)
            .child(size_label)
            .child(status_el)
            .when(show_repo && !variant.repo.trim().is_empty(), |el| {
                el.child(muted_label(12.0, variant.repo.clone()))
            });

        let controls =
            self.render_weight_controls(row_key, WeightControlTarget::Variant(variant), cx);

        let main_row = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(info)
            .child(controls);

        let row = vstack(8.0)
            .w_full()
            .px(px(10.0))
            .py(px(9.0))
            .rounded(px(8.0))
            .bg(rgb(theme::BG_CANVAS))
            .child(main_row);

        match &variant.download {
            WeightDownloadState::Downloading {
                downloaded_bytes,
                total_bytes,
                bytes_per_sec,
            } => row.child(render_download_progress(
                *downloaded_bytes,
                *total_bytes,
                variant.size_bytes,
                *bytes_per_sec,
            )),
            WeightDownloadState::Failed { message } => row.child(error_banner(message.clone())),
            _ => row,
        }
    }
}

/// Computes the display sort priority for a grouped model card based on its highest-priority variant.
fn model_sort_rank(model: &WeightRecord) -> u8 {
    model
        .variants
        .iter()
        .map(|variant| match variant.download {
            WeightDownloadState::Downloading { .. } => 0,
            WeightDownloadState::Downloaded { .. } if variant.active => 1,
            WeightDownloadState::Downloaded { .. } => 2,
            WeightDownloadState::Failed { .. } => 3,
            WeightDownloadState::NotDownloaded => 4,
        })
        .min()
        .unwrap_or(4)
}

/// Returns the shared repository string when every variant in `model` belongs to the same repo.
fn shared_model_repo(model: &WeightRecord) -> Option<&str> {
    let first = model.variants.first()?.repo.trim();
    if first.is_empty() {
        return None;
    }
    model
        .variants
        .iter()
        .all(|v| v.repo.trim() == first)
        .then_some(first)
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

    vstack(6.0)
        .w_full()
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
            hstack(0.0)
                .w_full()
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
