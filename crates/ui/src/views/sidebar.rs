use gpui::{Context, Div, FontWeight, MouseButton, div, prelude::*, px, rgb};

use crate::{state::current_unix_ms, theme};

use super::ChatView;

impl ChatView {
    /// Renders the collapsible conversation history sidebar (248 px on desktop, 268 px inside the
    /// narrow overlay drawer) with `+ New chat`, date-grouped saved conversations, inline rename,
    /// delete controls, and local database count footer.
    pub(super) fn render_sidebar(&self, drawer_mode: bool, cx: &mut Context<Self>) -> Div {
        // Top action button to create and switch to a fresh conversation.
        let new_chat_btn = div()
            .id("new-chat-btn")
            .h(px(34.0))
            .w_full()
            .rounded(px(8.0))
            .bg(rgb(theme::BG_ELEVATED))
            .border_1()
            .border_color(rgb(theme::BORDER_STRONG))
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .text_size(px(13.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(theme::TEXT_PRIMARY))
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme::BG_STOP)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.start_new_conversation(window, cx)),
            )
            .child("+ New chat");

        let mut list_col = div().flex().flex_col().gap(px(14.0)).w_full();

        if let Some(error) = &self.conversations.error {
            list_col = list_col.child(
                div()
                    .w_full()
                    .bg(rgb(theme::BG_ELEVATED))
                    .border_1()
                    .border_color(rgb(theme::BORDER_STRONG))
                    .rounded(px(8.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .text_size(px(12.0))
                    .text_color(rgb(theme::TEXT_SECONDARY))
                    .child(error.clone()),
            );
        }

        // Group saved conversations into Today, Yesterday, and Earlier buckets with inline actions.
        let groups = self.conversations.grouped_items(current_unix_ms());
        if !self.conversations.loaded {
            list_col = list_col.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(12.5))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("Loading chats..."),
            );
        } else if groups.is_empty() {
            list_col = list_col.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(12.5))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("No saved chats yet."),
            );
        } else {
            let mut row_idx = 0usize;
            for (label, items) in groups {
                let mut group_el = div().flex().flex_col().gap(px(2.0)).w_full().child(
                    div()
                        .px(px(8.0))
                        .pb(px(4.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(label),
                );

                for item in items {
                    let idx = row_idx;
                    row_idx += 1;
                    let is_active = self.conversations.active_id.as_deref() == Some(item.id.as_str());
                    let is_renaming =
                        self.conversations.renaming_id.as_deref() == Some(item.id.as_str());

                    if is_renaming {
                        let rename_box = div()
                            .w_full()
                            .p(px(6.0))
                            .rounded(px(8.0))
                            .bg(rgb(theme::BG_ELEVATED))
                            .border_1()
                            .border_color(rgb(theme::BORDER_STRONG))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .w_full()
                                    .bg(rgb(theme::BG_CANVAS))
                                    .border_1()
                                    .border_color(rgb(theme::BORDER_STRONG))
                                    .rounded(px(6.0))
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .child(self.rename_input.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .justify_end()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id(("conv-rename-cancel", idx))
                                            .h(px(24.0))
                                            .px(px(8.0))
                                            .rounded(px(5.0))
                                            .border_1()
                                            .border_color(rgb(theme::BORDER_SUBTLE))
                                            .flex()
                                            .items_center()
                                            .text_size(px(11.5))
                                            .text_color(rgb(theme::TEXT_MUTED))
                                            .cursor_pointer()
                                            .hover(|s| s.text_color(rgb(theme::TEXT_PRIMARY)))
                                            .on_mouse_up(
                                                MouseButton::Left,
                                                cx.listener(|this, _, window, cx| {
                                                    this.cancel_rename(window, cx)
                                                }),
                                            )
                                            .child("Cancel"),
                                    )
                                    .child(
                                        div()
                                            .id(("conv-rename-save", idx))
                                            .h(px(24.0))
                                            .px(px(9.0))
                                            .rounded(px(5.0))
                                            .bg(rgb(theme::PRIMARY_BUTTON_BG))
                                            .flex()
                                            .items_center()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme::PRIMARY_BUTTON_TEXT))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgb(theme::TEXT_SECONDARY)))
                                            .on_mouse_up(
                                                MouseButton::Left,
                                                cx.listener(|this, _, window, cx| {
                                                    this.commit_rename(window, cx)
                                                }),
                                            )
                                            .child("Save"),
                                    ),
                            );
                        group_el = group_el.child(rename_box);
                        continue;
                    }

                    let id_for_select = item.id.clone();
                    let id_for_rename = item.id.clone();
                    let title_for_rename = item.title.clone();
                    let id_for_delete = item.id.clone();

                    let mut row = div()
                        .id(("conv-row", idx))
                        .h(px(34.0))
                        .w_full()
                        .px(px(10.0))
                        .rounded(px(8.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .when(is_active, |el| {
                            el.bg(rgb(theme::BG_ELEVATED))
                                .text_color(rgb(theme::TEXT_PRIMARY))
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!is_active, |el| {
                            el.text_color(rgb(theme::TEXT_SECONDARY))
                                .hover(|style| {
                                    style
                                        .bg(rgb(theme::BG_ELEVATED))
                                        .text_color(rgb(theme::TEXT_PRIMARY))
                                })
                        })
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.select_conversation(id_for_select.clone(), window, cx)
                            }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(13.0))
                                .child(item.title.clone()),
                        );

                    if is_active {
                        row = row.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .id(("conv-rename-btn", idx))
                                        .h(px(22.0))
                                        .px(px(6.0))
                                        .rounded(px(5.0))
                                        .bg(rgb(theme::BG_STOP))
                                        .flex()
                                        .items_center()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(theme::TEXT_SECONDARY))
                                        .cursor_pointer()
                                        .hover(|s| {
                                            s.bg(rgb(theme::BORDER_STRONG))
                                                .text_color(rgb(theme::TEXT_PRIMARY))
                                        })
                                        .on_mouse_up(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.begin_rename(
                                                    id_for_rename.clone(),
                                                    title_for_rename.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child("Edit"),
                                )
                                .child(
                                    div()
                                        .id(("conv-delete-btn", idx))
                                        .h(px(22.0))
                                        .px(px(6.0))
                                        .rounded(px(5.0))
                                        .flex()
                                        .items_center()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(theme::TEXT_MUTED))
                                        .cursor_pointer()
                                        .hover(|s| {
                                            s.bg(rgb(theme::BG_STOP))
                                                .text_color(rgb(theme::TEXT_PRIMARY))
                                        })
                                        .on_mouse_up(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.delete_conversation(
                                                    id_for_delete.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child("Del"),
                                ),
                        );
                    }

                    group_el = group_el.child(row);
                }
                list_col = list_col.child(group_el);
            }
        }

        let scroll = div()
            .id("sidebar-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .child(list_col);

        // Footer showing total saved conversations stored in local SQLite.
        let count = self.conversations.items.len();
        let count_label = if count == 1 {
            "1 saved chat".to_string()
        } else {
            format!("{count} saved chats")
        };

        let footer = div()
            .w_full()
            .border_t_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .pt(px(10.0))
            .px(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .text_size(px(11.5))
            .text_color(rgb(theme::TEXT_MUTED))
            .child(count_label)
            .child("Local DB");

        div()
            .w(if drawer_mode { px(268.0) } else { px(248.0) })
            .h_full()
            .flex_shrink_0()
            .bg(rgb(theme::BG_SURFACE))
            .border_r_1()
            .border_color(rgb(if drawer_mode {
                theme::BORDER_STRONG
            } else {
                theme::BORDER_SUBTLE
            }))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .min_h_0()
            .child(new_chat_btn)
            .child(scroll)
            .child(footer)
    }

    /// Renders the compact conversation title strip displayed on narrow viewports (`< 760 px`)
    /// when the sidebar is collapsed.
    pub(super) fn render_narrow_conversation_bar(&self, cx: &mut Context<Self>) -> Div {
        // Show active conversation title (opens drawer on tap) alongside a compact "+ New" action.
        let title = self.conversations.active_title();
        div()
            .w_full()
            .border_b_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .bg(rgb(theme::BG_CANVAS))
            .px(px(14.0))
            .py(px(8.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .flex_shrink_0()
            .child(
                div()
                    .id("narrow-conv-title")
                    .h(px(30.0))
                    .px(px(10.0))
                    .rounded(px(7.0))
                    .bg(rgb(theme::BG_SURFACE))
                    .border_1()
                    .border_color(rgb(theme::BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(theme::BG_ELEVATED)))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.toggle_sidebar(true, cx)),
                    )
                    .child(title),
            )
            .child(
                div()
                    .id("narrow-new-chat")
                    .h(px(30.0))
                    .px(px(10.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(rgb(theme::BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_SECONDARY))
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(rgb(theme::BG_ELEVATED))
                            .text_color(rgb(theme::TEXT_PRIMARY))
                    })
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.start_new_conversation(window, cx)),
                    )
                    .child("+ New"),
            )
    }
}
