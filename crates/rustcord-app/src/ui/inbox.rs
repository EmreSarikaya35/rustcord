//! The inbox that hangs from the title strip: unread channels and the
//! messages that mention the user.

use gpui_kit::prelude::*;
use gpui_kit::{FontWeight, SharedString, div, px};
use rustcord_proto::Id;

use super::overlays::floating;
use super::widgets::{
    Handle, act, backdrop, badge, icon, icon_button, placeholder, swallow_clicks,
};
use super::{Action, AppView, InboxTab, dm_name};
use crate::i18n::t;
use crate::icons::Icon;
use crate::theme;

impl AppView {
    /// Where a channel lives, as the inbox names it: its own name and the
    /// server around it.
    fn inbox_place(&self, channel: Id) -> (Icon, SharedString, Option<SharedString>) {
        match self.store.channel(channel) {
            Some(c) if c.kind.is_private() => (Icon::At, dm_name(c).into(), None),
            Some(c) => (
                Icon::Hash,
                c.name.clone().unwrap_or_default().into(),
                c.guild_id
                    .and_then(|guild| self.store.guild(guild))
                    .map(|guild| guild.name.clone().into()),
            ),
            None => (Icon::Hash, SharedString::default(), None),
        }
    }

    fn inbox_heading(&self, channel: Id) -> gpui_kit::Div {
        let (shape, name, guild) = self.inbox_place(channel);
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .child(icon(shape, 20.0, theme::text_muted()))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_bright())
                            .child(name),
                    )
                    .children(guild.map(|guild| {
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(guild)
                    })),
            )
    }

    pub(super) fn render_inbox(
        &mut self,
        tab: InboxTab,
        viewport_height: f32,
        handle: &Handle,
    ) -> gpui_kit::Div {
        let height = (viewport_height - theme::TITLE_BAR_HEIGHT - 16.0).min(640.0);
        let tab_button = |id: &'static str, label: &'static str, this: InboxTab| {
            let active = tab == this;
            div()
                .id(id)
                .h(px(40.0))
                .px_2()
                .flex()
                .items_center()
                .cursor_pointer()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .border_b_2()
                .border_color(if active {
                    theme::accent()
                } else {
                    gpui_kit::transparent_black().into()
                })
                .text_color(if active {
                    theme::text_bright()
                } else {
                    theme::text_subtle()
                })
                .hover(|style| style.text_color(theme::text_bright()))
                .child(t(label))
                .on_click(act(handle, Action::OpenInbox(this)))
        };

        let mut list = div()
            .id("inbox-list")
            .flex_1()
            .min_h_0()
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll();
        let mut any_unread = false;
        match tab {
            InboxTab::Unreads => {
                let unread = self.store.unread_channels();
                any_unread = !unread.is_empty();
                if unread.is_empty() {
                    list = list.child(placeholder(t("You're all caught up!")));
                }
                for channel in unread {
                    let mentions = self.store.mention_count(channel);
                    list = list.child(
                        div()
                            .id(("inbox-unread", channel.0))
                            .flex_shrink_0()
                            .h(px(56.0))
                            .px_3()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded_lg()
                            .bg(theme::bg_chat())
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::bg_hover()))
                            .child(self.inbox_heading(channel))
                            .children((mentions > 0).then(|| badge(mentions)))
                            .child(
                                icon_button(
                                    ("inbox-read", channel.0),
                                    Icon::Check,
                                    handle,
                                    Action::MarkChannelRead(channel),
                                )
                                .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                }),
                            )
                            .on_click(act(handle, Action::SelectChannel(channel))),
                    );
                }
            }
            InboxTab::Mentions => match self.inbox_mentions.clone() {
                None => list = list.child(placeholder(t("Loading mentions…"))),
                Some(rows) if rows.is_empty() => {
                    list = list.child(placeholder(t("Nobody has mentioned you yet.")));
                }
                Some(rows) => {
                    for (index, (channel, row)) in rows.iter().enumerate() {
                        let message = self.render_message(
                            row,
                            ("mention-message", index).into(),
                            false,
                            false,
                            false,
                            handle,
                        );
                        list = list.child(
                            div()
                                .id(("inbox-mention", index))
                                .flex_shrink_0()
                                .pb_2()
                                .flex()
                                .flex_col()
                                .rounded_lg()
                                .bg(theme::bg_chat())
                                .cursor_pointer()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h(px(48.0))
                                        .px_3()
                                        .flex()
                                        .items_center()
                                        .border_b_1()
                                        .border_color(theme::divider())
                                        .child(self.inbox_heading(*channel)),
                                )
                                .child(message)
                                .on_click(act(
                                    handle,
                                    Action::JumpToIn {
                                        channel: *channel,
                                        message: row.id,
                                    },
                                )),
                        );
                    }
                }
            },
        }

        let panel = swallow_clicks(
            floating()
                .bg(theme::bg_sidebar())
                .absolute()
                .top(px(4.0))
                .right(px(8.0))
                .w(px(560.0))
                .h(px(height))
                .flex()
                .flex_col()
                .overflow_hidden(),
        )
        .child(
            div()
                .flex_shrink_0()
                .px_4()
                .pt_3()
                .flex()
                .flex_col()
                .border_b_1()
                .border_color(theme::divider())
                .child(
                    div()
                        .h(px(36.0))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(Icon::Inbox, 22.0, theme::text_bright()))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(20.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme::text_bright())
                                .child(t("Inbox")),
                        )
                        .children((tab == InboxTab::Unreads && any_unread).then(|| {
                            icon_button("inbox-read-all", Icon::Check, handle, Action::MarkAllRead)
                        })),
                )
                .child(
                    div()
                        .flex()
                        .gap_4()
                        .child(tab_button("inbox-unreads", "Unreads", InboxTab::Unreads))
                        .child(tab_button("inbox-mentions", "Mentions", InboxTab::Mentions)),
                ),
        )
        .child(list);
        backdrop(handle, 0.0).child(panel)
    }
}
