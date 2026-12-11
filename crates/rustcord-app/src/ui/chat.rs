//! The conversation: header, message list, typing line and composer.

use std::ops::Range;
use std::time::Instant;

use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, Context, Corners, Div, FontWeight, Hsla, InteractiveText, MouseButton,
    RenderImage, SharedString, Window, canvas, div, list, point, px, relative, size,
};
use rustcord_proto::Id;
use rustcord_proto::gateway::conn::ConnStatus;
use rustcord_proto::model::{ChannelKind, Emoji};

use super::rows::{EmbedCard, Media, PollCard, Row, SendState};
use super::widgets::{
    Handle, act, avatar, avatar_with_status, button, icon, icon_button, menu, picture, placeholder,
    styled,
};
use super::{Action, AppView, dm_name};
use crate::cdn;
use crate::i18n::{fill, t};
use crate::icons::Icon;
use crate::rich::{Block, Click, RichText};
use crate::theme;

/// Width of the column holding avatars, left of the message text.
const GUTTER: f32 = 56.0;

impl AppView {
    pub(super) fn render_chat(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let handle = cx.weak_entity();
        let Some(channel_id) = self.selected_channel else {
            return div()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(theme::bg_chat())
                .child(placeholder(if self.selected_guild.is_some() {
                    t("There are no text channels you can read in this server.")
                } else {
                    t("Pick a conversation to start reading.")
                }))
                .into_any_element();
        };

        let empty_dm = (self.rows.is_empty() && !self.loading_channel)
            .then(|| self.render_dm_beginning(&handle))
            .flatten();
        let body: AnyElement = if let Some(beginning) = empty_dm {
            div()
                .size_full()
                .flex()
                .flex_col()
                .justify_end()
                .pb_4()
                .child(beginning)
                .into_any_element()
        } else if self.rows.is_empty() {
            placeholder(if self.loading_channel {
                t("Loading messages…")
            } else {
                t("No messages here yet. Say hello!")
            })
        } else {
            div()
                .size_full()
                .text_size(px(f32::from(self.settings.chat_font_size)))
                .child(
                    list(
                        self.list.clone(),
                        cx.processor(|this, ix: usize, _window, cx| this.render_row(ix, cx)),
                    )
                    .size_full(),
                )
                .into_any_element()
        };

        let banner: Option<(SharedString, gpui_kit::Rgba)> = match (&self.notice, self.status) {
            (Some(notice), _) => Some((notice.clone(), theme::danger())),
            (None, Some(ConnStatus::Reconnecting { attempt })) => Some((
                fill(
                    t("Connection lost. Reconnecting (attempt {attempt})…"),
                    &[("attempt", &attempt)],
                )
                .into(),
                theme::warning(),
            )),
            (None, Some(ConnStatus::Connecting)) => {
                Some((t("Connecting…").into(), theme::warning()))
            }
            _ => None,
        };
        let viewing_old = !self.store.is_at_latest(channel_id) && !self.loading_channel;

        let conversation = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .children(banner.map(|(text, color)| {
                div()
                    .id("banner")
                    .flex_shrink_0()
                    .px_4()
                    .py_1()
                    .text_sm()
                    .text_color(theme::bg_darkest())
                    .bg(color)
                    .cursor_pointer()
                    .child(text)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.notice = None;
                        cx.notify();
                    }))
            }))
            .children(self.loading_older.then(|| {
                div()
                    .flex_shrink_0()
                    .px_4()
                    .py_1()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(t("Loading older messages…"))
            }))
            .child(div().flex_1().min_h_0().child(body))
            .children(viewing_old.then(|| {
                div()
                    .id("jump-present")
                    .flex_shrink_0()
                    .mx_4()
                    .px_3()
                    .py_1()
                    .flex()
                    .justify_between()
                    .rounded_t_md()
                    .bg(theme::bg_selected())
                    .text_sm()
                    .cursor_pointer()
                    .child(t("You are viewing older messages"))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("Jump to present")),
                    )
                    .on_click(act(&handle, Action::JumpToPresent))
            }))
            .child(self.render_composer(channel_id, &handle))
            .child(self.render_typing(channel_id));

        let header = self.render_header(channel_id, &handle);
        let panel = self.render_side_panel(&handle, cx);
        // Pinned messages hang under their button, over the chat; the
        // member list stays where it is.
        let pins_open = matches!(self.panel, Some(super::SidePanel::Pins { .. }));
        let (panel, pins) = if pins_open {
            let members = self
                .settings
                .show_member_list
                .then(|| self.render_members(&handle))
                .flatten();
            (members, panel)
        } else {
            (panel, None)
        };
        let can_send = self.store.can_send(channel_id);
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::bg_chat())
            // Files dragged in from outside are attached to the message.
            .when(can_send, |chat| {
                chat.drag_over::<gpui_kit::ExternalPaths>(|style, _, _, _| {
                    style.bg(theme::bg_hover())
                })
                .on_drop(cx.listener(
                    |this, dropped: &gpui_kit::ExternalPaths, _, cx| {
                        for path in dropped.paths() {
                            if path.is_file()
                                && this.attachments.len() < 10
                                && !this.attachments.contains(path)
                            {
                                this.attachments.push(path.clone());
                            }
                        }
                        cx.notify();
                    },
                ))
            })
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .relative()
                    .child(conversation)
                    .children(panel)
                    .children(self.render_search_hints(&handle, window, cx))
                    .children(pins.map(|pins| {
                        div()
                            .absolute()
                            .top(px(4.0))
                            .right(px(190.0))
                            .h(px(480.0))
                            .rounded_lg()
                            .overflow_hidden()
                            .border_1()
                            .border_color(theme::divider())
                            .shadow_lg()
                            .occlude()
                            .child(pins)
                    })),
            )
            .into_any_element()
    }

    /// The box under the search field: the filters, then values for the
    /// one being typed.
    fn render_search_hints(
        &self,
        handle: &Handle,
        window: &Window,
        cx: &gpui_kit::App,
    ) -> Option<AnyElement> {
        let hints = self.search_hints(window, cx);
        if hints.is_empty() {
            return None;
        }
        let mut list = div()
            .absolute()
            .top(px(4.0))
            .right(px(8.0))
            .w(px(320.0))
            .p_2()
            .flex()
            .flex_col()
            .rounded_lg()
            .bg(theme::bg_menu())
            .border_1()
            .border_color(theme::divider())
            .shadow_lg()
            .occlude()
            .child(
                div()
                    .h(px(28.0))
                    .px_2()
                    .flex()
                    .items_center()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child(t("Filters")),
            );
        for (index, (title, note, insert)) in hints.into_iter().enumerate() {
            let handle = handle.clone();
            list = list.child(
                div()
                    .id(("search-hint", index))
                    .min_h(px(32.0))
                    .px_2()
                    .py_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::bg_selected()))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text_bright())
                            .child(title),
                    )
                    .children(
                        (!note.is_empty())
                            .then(|| div().text_xs().text_color(theme::text_muted()).child(note)),
                    )
                    // On press, before the field loses the keyboard and the
                    // box goes away.
                    .on_mouse_down(gpui_kit::MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        window.prevent_default();
                        let insert = insert.clone();
                        let _ = handle.update(cx, |this, cx| {
                            this.run(Action::SearchFill(insert), window, cx);
                        });
                    }),
            );
        }
        Some(list.into_any_element())
    }

    fn render_header(&mut self, channel_id: Id, handle: &Handle) -> AnyElement {
        let channel = self.store.channel(channel_id);
        let private = channel.is_some_and(|c| c.kind.is_private());
        let (shape, title): (Icon, SharedString) = match channel {
            Some(c) if private => (Icon::At, dm_name(c).into()),
            Some(c) => (
                match c.kind {
                    ChannelKind::GuildAnnouncement => Icon::Megaphone,
                    kind if kind.is_voice() => Icon::Volume,
                    kind if kind.is_thread() => Icon::Thread,
                    _ => Icon::Hash,
                },
                c.name
                    .clone()
                    .unwrap_or_else(|| "channel".to_owned())
                    .into(),
            ),
            None => (Icon::Hash, "channel".into()),
        };
        let topic: SharedString = channel
            .and_then(|c| c.topic.as_deref())
            .and_then(|topic| topic.lines().next())
            .unwrap_or_default()
            .to_owned()
            .into();
        let has_members = self.selected_guild.is_some()
            || channel.is_some_and(|c| c.kind == ChannelKind::GroupDm);
        // The other person of a conversation between two.
        let peer_user = channel
            .filter(|c| c.kind == ChannelKind::Dm)
            .and_then(|c| c.recipients.first())
            .cloned();
        let peer = peer_user.map(|user| {
            let url = cdn::avatar(&self.endpoints.cdn, &user, 24);
            let image = url.as_deref().and_then(|url| self.image(url, 48, 48));
            (user.id, user.display_name().to_owned(), image)
        });
        let is_dm = peer.is_some();

        div()
            .h(px(48.0))
            .flex_shrink_0()
            .px_4()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(theme::divider())
            .child(match &peer {
                Some((user, name, image)) => avatar_with_status(
                    image.clone(),
                    name,
                    user.0,
                    24.0,
                    self.store.user_status(*user),
                    theme::bg_chat(),
                )
                .into_any_element(),
                None => icon(shape, 22.0, theme::text_muted()).into_any_element(),
            })
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(px(320.0))
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_bright())
                    .child(title),
            )
            .children(
                (!topic.is_empty())
                    .then(|| div().w(px(1.0)).h(px(24.0)).mx_2().bg(theme::divider())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child(topic),
            )
            .children(private.then(|| {
                // Green while a call is going on that can be joined.
                let ongoing = self.store.call(channel_id).is_some();
                div()
                    .id("call")
                    .h(px(28.0))
                    .px_1()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded_md()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(theme::online())
                    .hover(|style| style.bg(theme::bg_selected()))
                    .child(icon(
                        Icon::Phone,
                        18.0,
                        if ongoing {
                            theme::online()
                        } else {
                            theme::text_muted()
                        },
                    ))
                    .children(ongoing.then_some(t("Join call")))
                    .on_click(act(handle, Action::Call(channel_id)))
            }))
            .child(icon_button(
                "show-pins",
                Icon::Pin,
                handle,
                Action::ShowPins,
            ))
            .children(
                has_members.then(|| {
                    icon_button("toggle-members", Icon::Users, handle, Action::ToggleMembers)
                }),
            )
            .children(is_dm.then(|| {
                icon_button(
                    "toggle-profile",
                    Icon::UserCircle,
                    handle,
                    Action::ToggleMembers,
                )
            }))
            .child(
                div()
                    .w(px(200.0))
                    .flex_shrink_0()
                    .child(Input::new(&self.search_input).cleanable(true)),
            )
            .into_any_element()
    }

    fn render_typing(&self, channel_id: Id) -> AnyElement {
        let me = self.store.me().map(|me| me.id);
        let names: Vec<&str> = self
            .store
            .typing_users(channel_id, Instant::now())
            .into_iter()
            .filter(|user| Some(*user) != me)
            .filter_map(|user| self.store.display_name(self.selected_guild, user))
            .collect();
        let text = match names.as_slice() {
            [] => match self.store.slowmode(channel_id) {
                0 => String::new(),
                seconds => fill(
                    t("Slow mode is on: one message every {span}."),
                    &[("span", &super::manage::span(seconds))],
                ),
            },
            [one] => fill(t("{one} is typing…"), &[("one", one)]),
            [one, two] => fill(
                t("{one} and {two} are typing…"),
                &[("one", one), ("two", two)],
            ),
            [one, two, three] => fill(
                t("{one}, {two} and {three} are typing…"),
                &[("one", one), ("two", two), ("three", three)],
            ),
            _ => t("Several people are typing…").to_owned(),
        };
        div()
            .h(px(22.0))
            .flex_shrink_0()
            .px_4()
            .text_xs()
            .text_color(theme::text_muted())
            .truncate()
            .child(text)
            .into_any_element()
    }

    fn render_composer(&mut self, channel_id: Id, handle: &Handle) -> AnyElement {
        if !self.store.can_send(channel_id) {
            return div()
                .flex_shrink_0()
                .mx_4()
                .px_4()
                .h(px(44.0))
                .flex()
                .items_center()
                .rounded_lg()
                .bg(theme::bg_input())
                .text_sm()
                .text_color(theme::text_muted())
                .child(t(
                    "You do not have permission to send messages in this channel.",
                ))
                .into_any_element();
        }

        // Someone who is timed out cannot write anywhere in the server.
        let timed_out = self.selected_guild.and_then(|guild| {
            let me = self.store.me()?.id;
            let until = self.store.member(guild, me)?.timed_out_until.as_deref();
            super::manage::timeout_end(until, chrono::Utc::now())
        });
        if let Some(end) = timed_out {
            return div()
                .flex_shrink_0()
                .mx_4()
                .px_4()
                .h(px(44.0))
                .flex()
                .items_center()
                .rounded_lg()
                .bg(theme::bg_input())
                .text_sm()
                .text_color(theme::text_muted())
                .child(fill(
                    t("You are timed out in this server until {end}."),
                    &[(
                        "end",
                        &end.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M"),
                    )],
                ))
                .into_any_element();
        }

        let bar = |text: SharedString, extra: Option<AnyElement>| {
            div()
                .h(px(32.0))
                .px_4()
                .flex()
                .items_center()
                .justify_between()
                .rounded_t_lg()
                .bg(theme::bg_sidebar())
                .text_sm()
                .text_color(theme::text_muted())
                .child(div().truncate().child(text))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .children(extra)
                        .child(icon_button(
                            "cancel-compose",
                            Icon::Close,
                            handle,
                            Action::CancelCompose,
                        )),
                )
        };
        let context_bar = if self.editing.is_some() {
            Some(bar(
                t("Editing message. Press Escape to cancel, Enter to save.").into(),
                None,
            ))
        } else if let Some(reply) = self.reply_to {
            let author = self
                .rows
                .iter()
                .find(|row| row.id == reply)
                .and_then(|row| self.store.display_name(self.selected_guild, row.author_id))
                .unwrap_or("message");
            let ping = self.reply_ping;
            let in_server = self.selected_guild.is_some();
            let toggle = in_server.then(|| {
                div()
                    .id("reply-ping")
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .font_weight(FontWeight::BOLD)
                    .text_color(if ping {
                        theme::link()
                    } else {
                        theme::text_muted()
                    })
                    .child(icon(
                        Icon::At,
                        16.0,
                        if ping {
                            theme::link()
                        } else {
                            theme::text_muted()
                        },
                    ))
                    .child(if ping { t("ON") } else { t("OFF") })
                    .on_click(act(handle, Action::ToggleReplyPing))
                    .into_any_element()
            });
            Some(bar(
                fill(t("Replying to {author}"), &[("author", &author)]).into(),
                toggle,
            ))
        } else {
            None
        };
        let has_bar = context_bar.is_some();

        let attachments = (!self.attachments.is_empty()).then(|| {
            div().px_3().pt_3().flex().flex_wrap().gap_2().children(
                self.attachments.iter().enumerate().map(|(index, path)| {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    div()
                        .h(px(32.0))
                        .pl_2()
                        .flex()
                        .items_center()
                        .gap_1()
                        .rounded_md()
                        .bg(theme::bg_sidebar())
                        .text_sm()
                        .child(icon(Icon::File, 16.0, theme::text_muted()))
                        .child(div().max_w(px(220.0)).truncate().child(name))
                        .child(icon_button(
                            ("remove-attachment", index),
                            Icon::Close,
                            handle,
                            Action::RemoveAttachment(index),
                        ))
                }),
            )
        });

        let suggestions = (!self.suggestions.is_empty()).then(|| {
            let items: Vec<(usize, String, SharedString, Option<String>)> = self
                .suggestions
                .iter()
                .enumerate()
                .map(|(index, s)| (index, s.label.clone(), s.detail.clone(), s.avatar.clone()))
                .collect();
            let selected = self.suggestion_selected;
            let mut popup = div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_full()
                .mb_2()
                .p_2()
                .flex()
                .flex_col()
                .rounded_lg()
                .bg(theme::bg_sidebar())
                .border_1()
                .border_color(theme::divider())
                .occlude();
            for (index, label, detail, url) in items {
                let image = url.as_deref().and_then(|url| self.image(url, 48, 48));
                popup = popup.child(
                    div()
                        .id(("suggestion", index))
                        .h(px(32.0))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_md()
                        .cursor_pointer()
                        .when(index == selected, |row| row.bg(theme::bg_selected()))
                        .hover(|style| style.bg(theme::bg_selected()))
                        .children(image.map(|image| avatar(Some(image), &label, 0, 24.0)))
                        .child(div().text_color(theme::text_bright()).child(label))
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(detail),
                        )
                        .on_click(act(handle, Action::PickSuggestion(index))),
                );
            }
            popup
        });

        div()
            .relative()
            .flex_shrink_0()
            .mx_4()
            .flex()
            .flex_col()
            .children(suggestions)
            .children(context_bar)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .bg(theme::bg_input())
                    .border_1()
                    .border_color(theme::divider())
                    .when(has_bar, |box_| box_.rounded_b_lg())
                    .when(!has_bar, |box_| box_.rounded_lg())
                    .children(attachments)
                    .child(
                        div()
                            .min_h(px(44.0))
                            .px_2()
                            .py_1()
                            .flex()
                            .items_start()
                            .gap_1()
                            .child(div().pt(px(4.0)).child(icon_button(
                                "attach",
                                Icon::Plus,
                                handle,
                                Action::AttachFiles,
                            )))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Textarea::new(&self.composer)
                                        .appearance(false)
                                        .bordered(false),
                                ),
                            )
                            .child(
                                div()
                                    .pt(px(4.0))
                                    .flex()
                                    .child(icon_button(
                                        "gif",
                                        Icon::Gif,
                                        handle,
                                        Action::OpenPicker(super::PickerTab::Gifs),
                                    ))
                                    .child(icon_button(
                                        "sticker",
                                        Icon::Sticker,
                                        handle,
                                        Action::OpenPicker(super::PickerTab::Stickers),
                                    ))
                                    .child(icon_button(
                                        "emoji",
                                        Icon::Smile,
                                        handle,
                                        Action::OpenPicker(super::PickerTab::Emoji),
                                    )),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// What stands above the first message of a conversation between two:
    /// who it is with. Nothing while older messages may still exist.
    fn render_dm_beginning(&mut self, handle: &Handle) -> Option<AnyElement> {
        let channel_id = self.selected_channel?;
        let channel = self.store.channel(channel_id)?;
        if channel.kind != ChannelKind::Dm || self.store.has_older(channel_id) {
            return None;
        }
        let user = channel.recipients.first()?.clone();
        let name = user.display_name().to_owned();
        let url = cdn::avatar(&self.endpoints.cdn, &user, 80);
        let image = url.as_deref().and_then(|url| self.image(url, 160, 160));
        let relation = self
            .store
            .relationships()
            .iter()
            .find(|r| r.id == user.id)
            .map(|r| r.kind);
        let friend_button = match relation {
            Some(1) => Some((t("Remove friend"), false, theme::bg_button())),
            Some(3) => Some((t("Accept request"), true, theme::online())),
            Some(4) => Some((t("Cancel request"), false, theme::bg_button())),
            Some(2) => None,
            _ => Some((t("Add Friend"), true, theme::accent())),
        };
        let id = user.id;
        Some(
            div()
                .px_4()
                .pt_4()
                .pb_2()
                .flex()
                .flex_col()
                .gap_2()
                .child(avatar(image, &name, id.0, 80.0))
                .child(
                    div()
                        .text_size(px(32.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::text_bright())
                        .child(name.clone()),
                )
                .child(
                    div()
                        .text_size(px(24.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_bright())
                        .child(user.username.clone()),
                )
                .child(div().pt_2().child(fill(
                    t("This is the beginning of your direct message history with {name}."),
                    &[("name", &name)],
                )))
                .child(
                    div()
                        .pt_1()
                        .flex()
                        .gap_2()
                        .children(friend_button.map(|(label, friend, color)| {
                            button("dm-friend", label, color)
                                .on_click(act(handle, Action::SetFriend { user: id, friend }))
                        }))
                        .child(if relation == Some(2) {
                            button("dm-unblock", t("Unblock"), theme::bg_button()).on_click(act(
                                handle,
                                Action::SetFriend {
                                    user: id,
                                    friend: false,
                                },
                            ))
                        } else {
                            button("dm-block", t("Block"), theme::bg_button())
                                .on_click(act(handle, Action::AskBlock(id)))
                        }),
                )
                .into_any_element(),
        )
    }

    /// One message of the open channel, drawn on demand as the list scrolls.
    pub(super) fn render_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.rows.clone();
        let Some(row) = rows.get(ix) else {
            return div().into_any_element();
        };
        let handle = cx.weak_entity();
        let highlighted = self.highlighted == Some(row.id);
        let compact = self.settings.compact;
        let message =
            self.render_message(row, ("row", ix).into(), true, compact, highlighted, &handle);

        let beginning = (ix == 0)
            .then(|| self.render_dm_beginning(&handle))
            .flatten();

        div()
            .w_full()
            .flex()
            .flex_col()
            .children(beginning)
            .children(
                row.date
                    .clone()
                    .map(|date| divider(date, theme::text_muted().into(), theme::divider().into())),
            )
            .children(row.new_divider.then(|| {
                divider(
                    t("NEW").into(),
                    theme::danger().into(),
                    theme::danger().into(),
                )
            }))
            .child(message)
            // Room under the newest message, so it does not touch the composer.
            .when(ix + 1 == rows.len(), |column| column.pb_4())
            .into_any_element()
    }

    /// A message as drawn in the conversation and, without its tools, in the
    /// pins and search panels.
    pub(super) fn render_message(
        &mut self,
        row: &Row,
        id: gpui_kit::ElementId,
        interactive: bool,
        compact: bool,
        highlighted: bool,
        handle: &Handle,
    ) -> AnyElement {
        let message = row.id;
        let sent = row.state == SendState::Sent;

        let gutter = match (&row.header, compact) {
            (_, true) => div().w(px(16.0)).flex_shrink_0(),
            (Some(header), false) => {
                let image = header
                    .avatar
                    .as_deref()
                    .and_then(|url| self.image(url, 80, 80));
                div().w(px(GUTTER)).flex_shrink_0().pt(px(2.0)).child(
                    avatar(image, &header.author, row.author_id.0, theme::AVATAR_SIZE)
                        .id("avatar")
                        .cursor_pointer()
                        .on_click(act(handle, Action::ShowOverlayProfile(row.author_id))),
                )
            }
            (None, false) if row.call => div()
                .w(px(GUTTER))
                .flex_shrink_0()
                .pl(px(10.0))
                .pt(px(2.0))
                .child(icon(Icon::Phone, 18.0, theme::online())),
            (None, false) => div()
                .w(px(GUTTER))
                .flex_shrink_0()
                .pt(px(4.0))
                .text_size(px(10.0))
                .text_color(theme::text_muted())
                .invisible()
                .group_hover("message", |style| style.visible())
                .child(row.time.clone()),
        };

        let mut content = div().min_w_0().flex_1().flex().flex_col().gap(px(2.0));
        if let Some(header) = &row.header {
            content = content.child(
                div()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .child(
                        div()
                            .id("author")
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(header.color.unwrap_or(theme::text_bright().into()))
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .child(header.author.clone())
                            .on_click(act(handle, Action::ShowOverlayProfile(row.author_id))),
                    )
                    .children(header.bot.then(|| {
                        div()
                            .px_1()
                            .rounded_sm()
                            .bg(theme::accent())
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_bright())
                            .child(t("APP"))
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(header.time.clone()),
                    ),
            );
        }
        for earlier in &row.earlier {
            content = content.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap_1()
                    .text_color(theme::text_muted())
                    .child(div().min_w_0().line_through().child(earlier.clone()))
                    .child(div().text_size(px(10.0)).child(t("(before the edit)"))),
            );
        }
        if !row.blocks.is_empty() {
            let marks = div()
                .flex()
                .items_baseline()
                .gap_1()
                .children(row.system.then(|| {
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(row.time.clone())
                }))
                .children(row.edited.then(|| {
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::text_muted())
                        .child("(edited)")
                }))
                .children(row.deleted.then(|| {
                    div()
                        .text_size(px(10.0))
                        .text_color(theme::danger())
                        .child(t("(deleted)"))
                }));
            let last = row.blocks.len() - 1;
            let mut body = div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .when(row.system, |body| body.text_color(theme::text_muted()))
                .when(row.state == SendState::Sending, |body| body.opacity(0.5))
                .when(row.state == SendState::Failed, |body| {
                    body.text_color(theme::danger())
                })
                .when(row.deleted, |body| body.text_color(theme::danger()));
            let mut marks = Some(marks);
            for (index, block) in row.blocks.iter().enumerate() {
                let drawn = self.render_block(index, block, row.jumbo, message, handle);
                // The marks follow the last paragraph on its own line of text.
                body = body.child(if index == last && matches!(block, Block::Text(_)) {
                    div()
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .gap_1()
                        .child(div().min_w_0().child(drawn))
                        .children(marks.take())
                        .into_any_element()
                } else {
                    drawn
                });
            }
            body = body.children(marks);
            content = content.child(if row.forwarded {
                div()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .w(px(4.0))
                            .flex_shrink_0()
                            .rounded_sm()
                            .bg(theme::bg_selected()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(forwarded_label())
                            .child(body),
                    )
                    .into_any_element()
            } else {
                body.into_any_element()
            });
        } else if row.forwarded {
            content = content.child(forwarded_label());
        }
        if let Some(poll) = &row.poll {
            content = content.child(render_poll(poll, message, interactive, handle));
        }
        if row.state == SendState::Failed {
            let nonce = self.pending_nonce(message);
            content =
                content.child(
                    div()
                        .flex()
                        .gap_3()
                        .text_xs()
                        .text_color(theme::danger())
                        .child(t("This message could not be sent."))
                        .children(
                            nonce.clone().map(|nonce| {
                                link("retry", t("Retry"), handle, Action::Retry(nonce))
                            }),
                        )
                        .children(nonce.map(|nonce| {
                            link("discard", t("Delete"), handle, Action::Discard(nonce))
                        })),
                );
        }
        for (index, media) in row.media.iter().enumerate() {
            content = content.child(self.render_media(("media", index).into(), media, handle));
        }
        for (index, file) in row.files.iter().enumerate() {
            content = content.child(
                div()
                    .id(("file", index))
                    .w(px(400.0))
                    .max_w_full()
                    .p_3()
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded_md()
                    .bg(theme::bg_sidebar())
                    .border_1()
                    .border_color(theme::divider())
                    .cursor_pointer()
                    .child(icon(
                        if file.audio { Icon::Music } else { Icon::File },
                        28.0,
                        theme::text_muted(),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_color(theme::link())
                                    .child(file.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(file.size.clone()),
                            ),
                    )
                    .child(icon(
                        if file.audio {
                            Icon::Play
                        } else {
                            Icon::Download
                        },
                        20.0,
                        theme::text_muted(),
                    ))
                    .on_click(act(handle, Action::OpenUrl(file.url.clone()))),
            );
        }
        for (index, embed) in row.embeds.iter().enumerate() {
            content = content.child(self.render_embed(index, embed, message, handle));
        }
        if !row.reactions.is_empty() {
            let mut chips = div().pt(px(2.0)).flex().flex_wrap().gap_1();
            for (index, chip) in row.reactions.iter().enumerate() {
                let image = chip
                    .image
                    .as_deref()
                    .and_then(|url| self.image(url, 32, 32));
                chips = chips.child(
                    div()
                        .id(("reaction", index))
                        .h(px(24.0))
                        .px(px(6.0))
                        .flex()
                        .items_center()
                        .gap_1()
                        .rounded_md()
                        .border_1()
                        .cursor_pointer()
                        .text_sm()
                        .when(chip.me, |c| {
                            c.bg(theme::mention_bg()).border_color(theme::accent())
                        })
                        .when(!chip.me, |c| {
                            c.bg(theme::bg_sidebar()).border_color(theme::bg_sidebar())
                        })
                        .hover(|style| style.border_color(theme::text_muted()))
                        .child(match image {
                            Some(image) => picture(Some(image), 16.0, 16.0).into_any_element(),
                            None => div().child(chip.label.clone()).into_any_element(),
                        })
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if chip.me {
                                    theme::mention_text()
                                } else {
                                    theme::text_muted()
                                })
                                .child(chip.count.to_string()),
                        )
                        .when(interactive, |c| {
                            c.on_click(act(
                                handle,
                                Action::React {
                                    message,
                                    emoji: chip.emoji.clone(),
                                    add: !chip.me,
                                },
                            ))
                        }),
                );
            }
            content = content.child(chips);
        }

        let toolbar = (interactive && sent).then(|| {
            let tool = |id: &'static str, shape: Icon, action: Action| {
                div()
                    .id(id)
                    .size(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::bg_selected()))
                    .child(icon(shape, 20.0, theme::text_subtle()))
                    .on_click(act(handle, action))
            };
            // The three reactions Discord offers first, one press away.
            let quick = ["👍", "❤️", "😂"]
                .into_iter()
                .enumerate()
                .map(|(index, symbol)| {
                    div()
                        .id(("tool-quick", index))
                        .size(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .text_size(px(18.0))
                        .hover(|style| style.bg(theme::bg_selected()))
                        .child(symbol)
                        .on_click(act(
                            handle,
                            Action::React {
                                message,
                                emoji: Emoji {
                                    id: None,
                                    name: Some(symbol.to_owned()),
                                    animated: false,
                                },
                                add: true,
                            },
                        ))
                });
            div()
                .absolute()
                .top(px(-16.0))
                .right_4()
                .h(px(34.0))
                .px(px(2.0))
                .flex()
                .items_center()
                .rounded_lg()
                .bg(theme::bg_floating())
                .border_1()
                .border_color(theme::divider())
                .shadow_md()
                .invisible()
                .group_hover("message", |style| style.visible())
                .children(quick)
                .child(tool(
                    "tool-react",
                    Icon::Smile,
                    Action::OpenEmojiPicker(Some(message)),
                ))
                .child(tool("tool-reply", Icon::Reply, Action::Reply(message)))
                .child(tool(
                    "tool-forward",
                    Icon::Forward,
                    Action::Forward(message),
                ))
                .children(
                    (row.own && !row.forwarded)
                        .then(|| tool("tool-edit", Icon::Edit, Action::Edit(message))),
                )
                .child(tool("tool-more", Icon::More, Action::MessageMenu(message)))
        });

        let reply = row.reply.as_ref().map(|reply| {
            div()
                .id("reply")
                .pl(px(if compact { 16.0 } else { GUTTER }))
                .pr_4()
                .flex()
                .items_center()
                .gap_1()
                .text_sm()
                .text_color(theme::text_muted())
                .cursor_pointer()
                .hover(|style| style.text_color(theme::text_bright()))
                .child(icon(Icon::Reply, 14.0, theme::text_muted()))
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(reply.color.unwrap_or(theme::text().into()))
                        .child(reply.author.clone()),
                )
                .child(div().min_w_0().truncate().child(reply.text.clone()))
                .on_click(act(handle, Action::JumpTo(reply.message)))
        });

        let background: Option<Hsla> = if highlighted {
            Some(theme::mention_bg().into())
        } else if row.mentioned {
            Some(theme::bg_mentioned().into())
        } else {
            None
        };

        div()
            .id(id)
            .group("message")
            .relative()
            .w_full()
            .pl_4()
            .pr_4()
            .when(row.header.is_some() || row.system, |row| {
                row.mt(px(if compact { 6.0 } else { 14.0 }))
            })
            .py(px(2.0))
            .flex()
            .flex_col()
            .when_some(background, |row, color| row.bg(color))
            .when(background.is_none(), |row| {
                row.hover(|style| style.bg(theme::bg_message_hover()))
            })
            .when(row.mentioned, |row| {
                row.border_l_2().border_color(theme::warning())
            })
            .children(reply)
            .child(div().flex().child(gutter).child(content))
            .children(toolbar)
            .when(interactive && sent, |row| {
                row.on_mouse_down(
                    MouseButton::Right,
                    menu(handle, move |this| this.message_menu(message)),
                )
            })
            .into_any_element()
    }

    fn render_media(
        &mut self,
        id: gpui_kit::ElementId,
        media: &Media,
        handle: &Handle,
    ) -> AnyElement {
        let image = self.image(
            &media.preview,
            media.width as u32 * 2,
            media.height as u32 * 2,
        );
        if media.video {
            // A still of the video; it plays in the system's player.
            return picture(image, media.width, media.height)
                .id(id)
                .relative()
                .cursor_pointer()
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(px(48.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(gpui_kit::black().opacity(0.6))
                                .child(icon(Icon::Play, 24.0, gpui_kit::white())),
                        ),
                )
                .on_click(act(handle, Action::OpenUrl(media.full.clone())))
                .into_any_element();
        }
        picture(image, media.width, media.height)
            .id(id)
            .cursor_pointer()
            .on_click(act(
                handle,
                Action::ViewImage {
                    url: media.full.clone(),
                    width: media.source_width,
                    height: media.source_height,
                },
            ))
            .into_any_element()
    }

    /// One block of a message body.
    fn render_block(
        &mut self,
        index: usize,
        block: &Block,
        jumbo: bool,
        message: Id,
        handle: &Handle,
    ) -> AnyElement {
        let font = f32::from(self.settings.chat_font_size);
        let id = gpui_kit::ElementId::from(("block", index));
        match block {
            Block::Text(text) if jumbo => div()
                .text_size(px(JUMBO_FONT))
                .line_height(px(JUMBO_FONT * 1.35))
                .child(self.emoji_text(id, text, JUMBO_FONT, message, handle))
                .into_any_element(),
            Block::Text(text) => self.emoji_text(id, text, font, message, handle),
            Block::Heading(level, text) => {
                let size = match level {
                    1 => font * 1.5,
                    2 => font * 1.25,
                    _ => font,
                };
                div()
                    .mt(px(if index == 0 { 0.0 } else { 8.0 }))
                    .mb(px(2.0))
                    .text_size(px(size))
                    .line_height(px(size * 1.375))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::text_bright())
                    .child(self.emoji_text(id, text, size, message, handle))
                    .into_any_element()
            }
            Block::Subtext(text) => {
                let size = font * 0.8125;
                div()
                    .text_size(px(size))
                    .text_color(theme::text_muted())
                    .child(self.emoji_text(id, text, size, message, handle))
                    .into_any_element()
            }
            Block::Item {
                indent,
                marker,
                text,
            } => div()
                .pl(px(4.0 + 20.0 * f32::from(*indent)))
                .flex()
                .gap_2()
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(16.0))
                        .flex()
                        .justify_end()
                        .text_color(theme::text_subtle())
                        .child(marker.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(self.emoji_text(id, text, font, message, handle)),
                )
                .into_any_element(),
            Block::Code { code, .. } => div()
                .my(px(2.0))
                .max_w(px(720.0))
                .p_2()
                .rounded_md()
                .bg(theme::bg_sidebar())
                .border_1()
                .border_color(theme::divider())
                .text_size(px(font * 0.875))
                .line_height(px(font * 1.125))
                .when_some(mono_font(), |code, family| code.font_family(family))
                .child(code.clone())
                .into_any_element(),
            Block::Quote(text) => div()
                .flex()
                .gap_3()
                .child(
                    div()
                        .w(px(4.0))
                        .flex_shrink_0()
                        .rounded_sm()
                        .bg(theme::bg_selected()),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(self.emoji_text(id, text, font, message, handle)),
                )
                .into_any_element(),
        }
    }

    /// Message text with the server emoji in it drawn as pictures.
    fn emoji_text(
        &mut self,
        id: gpui_kit::ElementId,
        text: &RichText,
        font: f32,
        message: Id,
        handle: &Handle,
    ) -> AnyElement {
        if text.emojis.is_empty() {
            return rich_text(id, styled(text), text, message, handle);
        }
        let side = (font * 1.3).round();
        let pixels = (side * 2.0) as u32;
        let cdn = self.endpoints.cdn.clone();
        let spots: Vec<(Range<usize>, Option<std::sync::Arc<RenderImage>>)> = text
            .emojis
            .iter()
            .map(|(range, emoji)| {
                let url = cdn::emoji_by_id(&cdn, emoji.id, side as u32);
                (range.clone(), self.image(&url, pixels, pixels))
            })
            .collect();
        let words = styled(text);
        let layout = words.layout().clone();
        div()
            .relative()
            .child(rich_text(id, words, text, message, handle))
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, (), window, _| {
                        let line = layout.line_height();
                        for (range, image) in spots {
                            let (Some(image), Some(start)) =
                                (image, layout.position_for_index(range.start))
                            else {
                                continue;
                            };
                            // The blank stretch is as wide as the picture unless
                            // a line break fell inside it.
                            let width = match layout.position_for_index(range.end) {
                                Some(end) if end.y == start.y && end.x > start.x => end.x - start.x,
                                _ => px(side),
                            };
                            let origin = point(
                                start.x + (width - px(side)) / 2.0,
                                start.y + (line - px(side)) / 2.0,
                            );
                            let bounds = Bounds::new(origin, size(px(side), px(side)));
                            let _ = window.paint_image(
                                bounds,
                                bounds,
                                Corners::default(),
                                image,
                                0,
                                false,
                            );
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }

    fn render_embed(
        &mut self,
        index: usize,
        embed: &EmbedCard,
        message: Id,
        handle: &Handle,
    ) -> AnyElement {
        let mut text = div().min_w_0().flex_1().flex().flex_col().gap_1();
        if let Some(provider) = &embed.provider {
            text = text.child(
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(provider.clone()),
            );
        }
        if let Some(author) = &embed.author {
            text = text.child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_bright())
                    .child(author.clone()),
            );
        }
        if let Some(title) = &embed.title {
            let title_box = div().font_weight(FontWeight::SEMIBOLD).child(title.clone());
            text = text.child(match &embed.url {
                Some(url) => title_box
                    .id("embed-title")
                    .text_color(theme::link())
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .on_click(act(handle, Action::OpenUrl(url.clone())))
                    .into_any_element(),
                None => title_box
                    .text_color(theme::text_bright())
                    .into_any_element(),
            });
        }
        if let Some(description) = &embed.description {
            text = text.child(div().text_sm().child(self.emoji_text(
                "embed-text".into(),
                description,
                14.0,
                message,
                handle,
            )));
        }
        if !embed.fields.is_empty() {
            let mut fields = div().flex().flex_wrap().gap_2();
            for (name, value, inline) in &embed.fields {
                fields = fields.child(
                    div()
                        .when(*inline, |field| field.w(px(150.0)))
                        .when(!*inline, |field| field.w_full())
                        .flex()
                        .flex_col()
                        .text_sm()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text_bright())
                                .child(name.clone()),
                        )
                        .child(div().child(value.clone())),
                );
            }
            text = text.child(fields);
        }
        let image = embed
            .image
            .as_ref()
            .map(|media| self.render_media("embed-image".into(), media, handle));
        let thumbnail = embed
            .thumbnail
            .as_ref()
            .map(|media| self.render_media("embed-thumb".into(), media, handle));
        text = text.children(image);
        if let Some(footer) = &embed.footer {
            text = text.child(
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(footer.clone()),
            );
        }

        div()
            .id(("embed", index))
            .max_w(px(520.0))
            .p_3()
            .flex()
            .gap_3()
            .rounded_md()
            .bg(theme::bg_sidebar())
            .border_l_4()
            .border_color(embed.color.unwrap_or(theme::bg_darkest().into()))
            .child(text)
            .children(thumbnail)
            .into_any_element()
    }

    /// The nonce of the unsent message behind a pending row.
    fn pending_nonce(&self, row: Id) -> Option<String> {
        let channel = self.selected_channel?;
        let index = usize::try_from(u64::MAX - row.0).ok()?;
        self.pending
            .iter()
            .filter(|pending| pending.channel == channel)
            .nth(index)
            .map(|pending| pending.nonce.clone())
    }
}

/// Message text whose links, mentions and spoilers react to clicks.
fn rich_text(
    id: gpui_kit::ElementId,
    words: gpui_kit::StyledText,
    text: &RichText,
    message: Id,
    handle: &Handle,
) -> AnyElement {
    if text.clicks.is_empty() {
        return words.into_any_element();
    }
    let ranges: Vec<Range<usize>> = text.clicks.iter().map(|(range, _)| range.clone()).collect();
    let clicks: Vec<Click> = text.clicks.iter().map(|(_, click)| click.clone()).collect();
    let handle = handle.clone();
    InteractiveText::new(id, words)
        .on_click(ranges, move |index, window, cx| {
            let Some(click) = clicks.get(index) else {
                return;
            };
            let action = match click {
                Click::Url(url) => Action::OpenUrl(url.clone()),
                Click::User(user) => Action::ShowOverlayProfile(*user),
                Click::Channel(channel) => Action::SelectChannel(*channel),
                Click::Spoiler => Action::RevealSpoilers(message),
            };
            let _ = handle.update(cx, |this, cx| this.run(action, window, cx));
        })
        .into_any_element()
}

/// Font size of a message that is nothing but emoji.
const JUMBO_FONT: f32 = 36.0;

/// A fixed-width font for code, if the system has one of the usual ones.
fn mono_font() -> Option<&'static str> {
    super::mono_font()
}

/// The line above a forwarded message.
fn forwarded_label() -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .text_sm()
        .italic()
        .text_color(theme::text_muted())
        .child(icon(Icon::Forward, 14.0, theme::text_muted()))
        .child(t("Forwarded"))
}

fn render_poll(poll: &PollCard, message: Id, interactive: bool, handle: &Handle) -> AnyElement {
    // Results show once the user voted or the poll closed, as in Discord.
    let results = poll.closed || !poll.mine.is_empty();
    let hint = if poll.closed {
        t("Poll closed")
    } else if poll.multiple {
        t("Select one or more answers")
    } else {
        t("Select one answer")
    };
    let mut card = div()
        .id("poll")
        .w(px(440.0))
        .max_w_full()
        .p_4()
        .flex()
        .flex_col()
        .gap_2()
        .rounded_lg()
        .bg(theme::bg_sidebar())
        .border_1()
        .border_color(theme::divider())
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_bright())
                .child(poll.question.clone()),
        )
        .child(div().text_sm().text_color(theme::text_muted()).child(hint));
    for answer in &poll.answers {
        let percent = (answer.share * 100.0).round() as u32;
        card = card.child(
            div()
                .id(("poll-answer", answer.id as usize))
                .relative()
                .min_h(px(44.0))
                .rounded_lg()
                .overflow_hidden()
                .bg(theme::bg_hover())
                .border_1()
                .border_color(if answer.voted {
                    theme::accent()
                } else {
                    theme::bg_hover()
                })
                .when(results, |row| {
                    row.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .h_full()
                            .w(relative(answer.share.clamp(0.0, 1.0)))
                            .bg(if answer.voted {
                                theme::mention_bg()
                            } else {
                                theme::bg_selected()
                            }),
                    )
                })
                .child(
                    div()
                        .relative()
                        .min_h(px(44.0))
                        .px_3()
                        .py_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .children(answer.emoji.clone().map(|emoji| div().child(emoji)))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .text_color(theme::text_bright())
                                .child(answer.text.clone()),
                        )
                        .children(
                            answer
                                .voted
                                .then(|| icon(Icon::Check, 16.0, theme::accent())),
                        )
                        .children(results.then(|| {
                            div()
                                .flex_shrink_0()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text_muted())
                                .child(format!("{}  {percent}%", answer.count))
                        })),
                )
                .when(interactive && !poll.closed, |row| {
                    row.cursor_pointer()
                        .hover(|style| style.border_color(theme::text_muted()))
                        .on_click(act(
                            handle,
                            Action::VotePoll {
                                message,
                                answer: answer.id,
                            },
                        ))
                }),
        );
    }
    card.child(
        div()
            .text_sm()
            .text_color(theme::text_muted())
            .child(if poll.total == 1 {
                t("1 vote").to_owned()
            } else {
                fill(t("{count} votes"), &[("count", &poll.total)])
            }),
    )
    .into_any_element()
}

fn link(
    id: &'static str,
    label: &'static str,
    handle: &Handle,
    action: Action,
) -> gpui_kit::Stateful<Div> {
    div()
        .id(id)
        .text_color(theme::link())
        .cursor_pointer()
        .hover(|style| style.underline())
        .child(label)
        .on_click(act(handle, action))
}

/// A horizontal rule with a label, between days and above unread messages.
fn divider(label: SharedString, text: Hsla, line: Hsla) -> Div {
    div()
        .mt_3()
        .mx_4()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_1().h(px(1.0)).bg(line))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(text)
                .child(label),
        )
        .child(div().flex_1().h(px(1.0)).bg(line))
}
