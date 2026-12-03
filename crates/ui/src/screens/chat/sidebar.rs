use gpui::{Context, Div, FontWeight, Stateful, div, prelude::*, px, rgb};
use protocol::ConversationSummary;

use crate::{
    components::{
        ClickExt, DivExt, bold_label, compact_button, error_banner, hstack, muted_label, vstack,
    },
    state::{LoadStatus, current_unix_ms},
    theme,
};

use super::super::AppShell;

impl AppShell {
    /// Renders the collapsible conversation history sidebar (248 px on desktop, 268 px inside the
    /// narrow overlay drawer) with `+ New chat`, date-grouped saved conversations, inline rename,
    /// delete controls, and local database count footer.
    pub(super) fn render_sidebar(&self, drawer_mode: bool, cx: &mut Context<Self>) -> Div {
        // Top action button to create and switch to a fresh conversation.
        let new_chat_btn = compact_button("new-chat-btn", "+ New chat", 34.0, 0.0, 8.0, 13.0)
            .w_full()
            .box_style(theme::BG_ELEVATED, theme::BORDER_STRONG, 8.0)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(theme::TEXT_PRIMARY))
            .hover(|style| style.bg(rgb(theme::BG_STOP)))
            .on_press_win(cx, |this, window, cx| {
                this.start_new_conversation(window, cx)
            });

        let mut list_col = vstack(14.0).w_full();
        if let Some(error) = &self.conversations.error {
            list_col = list_col.child(error_banner(error.clone()));
        }

        // Render explicit loading, failed-initial-load, empty, or grouped conversation lists.
        let groups = self.conversations.grouped_items(current_unix_ms());
        let empty_message = match self.conversations.load_status {
            LoadStatus::Loading => Some("Loading chats..."),
            LoadStatus::Failed => Some("Unable to load saved chats."),
            LoadStatus::Loaded if groups.is_empty() => Some("No saved chats yet."),
            LoadStatus::Loaded => None,
        };
        if let Some(msg) = empty_message {
            list_col = list_col.child(muted_label(12.5, msg).px(px(8.0)).py(px(6.0)));
        } else {
            let mut row_idx = 0usize;
            for group in groups {
                let mut group_el = vstack(2.0).w_full().child(
                    bold_label(11.0, theme::TEXT_MUTED, group.label)
                        .px(px(8.0))
                        .pb(px(4.0)),
                );
                for item in group.items {
                    let idx = row_idx;
                    row_idx += 1;
                    let is_active =
                        self.conversations.active_id.as_deref() == Some(item.id.as_str());
                    let is_renaming =
                        self.conversations.renaming_id.as_deref() == Some(item.id.as_str());
                    group_el = if is_renaming {
                        group_el.child(self.render_rename_row(idx, cx))
                    } else {
                        group_el.child(self.render_conversation_row(idx, item, is_active, cx))
                    };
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

        let footer = hstack(0.0)
            .w_full()
            .border_t_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .pt(px(10.0))
            .px(px(4.0))
            .justify_between()
            .text_size(px(11.5))
            .text_color(rgb(theme::TEXT_MUTED))
            .child(count_label)
            .child("Local DB");

        vstack(14.0)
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
            .min_h_0()
            .child(new_chat_btn)
            .child(scroll)
            .child(footer)
    }

    /// Renders the inline conversation title editor with `Cancel` and `Save` actions.
    fn render_rename_row(&self, idx: usize, cx: &mut Context<Self>) -> Div {
        let cancel_btn =
            compact_button(("conv-rename-cancel", idx), "Cancel", 24.0, 8.0, 5.0, 11.5)
                .border_rgb(theme::BORDER_SUBTLE)
                .text_color(rgb(theme::TEXT_MUTED))
                .hover(|s| s.text_color(rgb(theme::TEXT_PRIMARY)))
                .on_press_win(cx, |this, window, cx| this.cancel_rename(window, cx));
        let save_btn = compact_button(("conv-rename-save", idx), "Save", 24.0, 9.0, 5.0, 11.5)
            .bg(rgb(theme::PRIMARY_BUTTON_BG))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(theme::PRIMARY_BUTTON_TEXT))
            .hover(|s| s.bg(rgb(theme::TEXT_SECONDARY)))
            .on_press_win(cx, |this, window, cx| this.commit_rename(window, cx));

        vstack(6.0)
            .w_full()
            .p(px(6.0))
            .box_style(theme::BG_ELEVATED, theme::BORDER_STRONG, 8.0)
            .child(
                div()
                    .w_full()
                    .px(px(6.0))
                    .py(px(2.0))
                    .box_style(theme::BG_CANVAS, theme::BORDER_STRONG, 6.0)
                    .child(self.rename_input.clone()),
            )
            .child(hstack(6.0).justify_end().child(cancel_btn).child(save_btn))
    }

    /// Renders one sidebar conversation row with inline `Edit` and `Del` actions when active.
    fn render_conversation_row(
        &self,
        idx: usize,
        item: &ConversationSummary,
        is_active: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id_for_select = item.id.clone();
        hstack(6.0)
            .id(("conv-row", idx))
            .h(px(34.0))
            .w_full()
            .px(px(10.0))
            .rounded(px(8.0))
            .justify_between()
            .cursor_pointer()
            .when(is_active, |el| {
                el.bg(rgb(theme::BG_ELEVATED))
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!is_active, |el| {
                el.text_color(rgb(theme::TEXT_SECONDARY)).hover(|style| {
                    style
                        .bg(rgb(theme::BG_ELEVATED))
                        .text_color(rgb(theme::TEXT_PRIMARY))
                })
            })
            .on_press_win(cx, move |this, window, cx| {
                this.select_conversation(id_for_select.clone(), window, cx)
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(13.0))
                    .child(item.title.clone()),
            )
            .when(is_active, |el| {
                let (id_rename, title_rename, id_del) =
                    (item.id.clone(), item.title.clone(), item.id.clone());
                let row_btn = |id: (&'static str, usize),
                               label: &'static str,
                               color: u32,
                               hover_bg: u32| {
                    compact_button(id, label, 22.0, 6.0, 5.0, 11.0)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(color))
                        .hover(move |s| s.bg(rgb(hover_bg)).text_color(rgb(theme::TEXT_PRIMARY)))
                };
                let edit_btn = row_btn(
                    ("conv-rename-btn", idx),
                    "Edit",
                    theme::TEXT_SECONDARY,
                    theme::BORDER_STRONG,
                )
                .bg(rgb(theme::BG_STOP))
                .on_press_win(cx, move |this, window, cx| {
                    cx.stop_propagation();
                    this.begin_rename(id_rename.clone(), title_rename.clone(), window, cx);
                });
                let del_btn = row_btn(
                    ("conv-delete-btn", idx),
                    "Del",
                    theme::TEXT_MUTED,
                    theme::BG_STOP,
                )
                .on_press_win(cx, move |this, window, cx| {
                    cx.stop_propagation();
                    this.delete_conversation(id_del.clone(), window, cx);
                });
                el.child(hstack(4.0).flex_shrink_0().child(edit_btn).child(del_btn))
            })
    }

    /// Renders the compact conversation title strip displayed on narrow viewports (`< 760 px`)
    /// when the sidebar is collapsed.
    pub(super) fn render_narrow_conversation_bar(&self, cx: &mut Context<Self>) -> Div {
        // Show active conversation title (opens drawer on tap) alongside a compact "+ New" action.
        let title_btn = hstack(0.0)
            .id("narrow-conv-title")
            .h(px(30.0))
            .px(px(10.0))
            .box_style(theme::BG_SURFACE, theme::BORDER_SUBTLE, 7.0)
            .min_w_0()
            .flex_1()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(theme::TEXT_PRIMARY))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(theme::BG_ELEVATED)))
            .on_press(cx, |this, cx| this.toggle_sidebar(true, cx))
            .child(self.conversations.active_title());

        let new_btn = compact_button("narrow-new-chat", "+ New", 30.0, 10.0, 7.0, 12.0)
            .border_rgb(theme::BORDER_SUBTLE)
            .flex_shrink_0()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(theme::TEXT_SECONDARY))
            .hover(|s| {
                s.bg(rgb(theme::BG_ELEVATED))
                    .text_color(rgb(theme::TEXT_PRIMARY))
            })
            .on_press_win(cx, |this, window, cx| {
                this.start_new_conversation(window, cx)
            });

        hstack(10.0)
            .w_full()
            .border_b_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .bg(rgb(theme::BG_CANVAS))
            .px(px(14.0))
            .py(px(8.0))
            .justify_between()
            .flex_shrink_0()
            .child(title_btn)
            .child(new_btn)
    }
}
