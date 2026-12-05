//! Things drawn above the window: menus, pickers, dialogs.

use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, Hsla, Pixels, Point, SharedString, Window, div, px, rgb,
};
use rustcord_proto::Id;
use rustcord_proto::model::{Emoji, Status};

use super::widgets::{
    Handle, act, avatar_with_status, backdrop, button, icon, picture, status_color, status_label,
    swallow_clicks,
};
use super::{Action, AppView, MenuItem, Overlay, Setting, SettingsTab};
use crate::cdn;
use crate::icons::Icon;
use crate::theme;

/// The emoji offered by the picker, most used first.
const EMOJI: &[&str] = &[
    "👍", "👎", "❤️", "😂", "😮", "😢", "😡", "🎉", "🔥", "👀", "✅", "❌", "💯", "🙏", "👏", "🤔",
    "😀", "😃", "😄", "😁", "😆", "😅", "🤣", "🙂", "🙃", "😉", "😊", "😇", "🥰", "😍", "🤩", "😘",
    "😋", "😛", "😜", "🤪", "😎", "🤓", "🧐", "🥳", "😏", "😒", "😞", "😔", "😟", "😕", "🙁", "😣",
    "😖", "😫", "😩", "🥺", "😭", "😤", "😠", "🤬", "🤯", "😳", "🥵", "🥶", "😱", "😨", "😰", "😥",
    "🤗", "🤫", "🤭", "🫡", "😶", "😐", "😑", "😬", "🙄", "😯", "😴", "🤤", "😪", "🤐", "🥴", "🤢",
    "🤮", "🤧", "😷", "🤒", "🤕", "🤑", "🤠", "😈", "👿", "💀", "👻", "👽", "🤖", "💩", "😺", "😸",
    "😹", "😻", "🙈", "🙉", "🙊", "👋", "🤚", "✋", "🖖", "👌", "🤌", "✌️", "🤞", "🤟", "🤘", "🤙",
    "👈", "👉", "👆", "👇", "☝️", "✊", "👊", "🤛", "🤜", "🙌", "🤝", "💪", "🧠", "👑", "💔", "🧡",
    "💛", "💚", "💙", "💜", "🖤", "🤍", "✨", "⭐", "🌟", "💥", "💤", "💢", "💬", "🎮", "🎧", "🎵",
    "🎶", "🏆", "🥇", "⚽", "🏀", "🍕", "🍔", "🍟", "🌮", "🍣", "🍪", "🎂", "☕", "🍺", "🍻", "🥂",
    "🚀", "⏰", "📌", "📎", "🔒", "🔑", "💡", "📢", "⚠️", "🚫", "❓", "❗", "➕", "➖", "🆗", "🆒",
    "🐶", "🐱", "🦊", "🐸",
];

impl AppView {
    pub(super) fn render_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let handle = cx.weak_entity();
        let viewport = window.viewport_size();
        let place = |position: Point<Pixels>, width: f32, height: f32| {
            let x = f32::from(position.x)
                .min(f32::from(viewport.width) - width - 8.0)
                .max(8.0);
            let y = f32::from(position.y)
                .min(f32::from(viewport.height) - height - 8.0)
                .max(8.0);
            (px(x), px(y))
        };

        let overlay = self.overlay.as_ref()?;
        let element = match overlay {
            Overlay::Menu { position, items } => {
                let items = items.clone();
                let (x, y) = place(*position, 220.0, items.len() as f32 * 32.0 + 16.0);
                backdrop(&handle, 0.0).child(
                    swallow_clicks(
                        floating()
                            .absolute()
                            .left(x)
                            .top(y)
                            .w(px(220.0))
                            .p_2()
                            .flex()
                            .flex_col(),
                    )
                    .children(
                        items
                            .into_iter()
                            .enumerate()
                            .map(|(index, item)| menu_row(index, item, &handle)),
                    ),
                )
            }
            Overlay::EmojiPicker { position, message } => {
                let (position, message) = (*position, *message);
                self.render_emoji_picker(place(position, 344.0, 380.0), message, &handle)
            }
            Overlay::ImageViewer { url, width, height } => {
                let (url, width, height) = (url.clone(), *width, *height);
                let max_w = f32::from(viewport.width) * 0.85;
                let max_h = f32::from(viewport.height) * 0.8;
                let (w, h) = cdn::fit(width, height, max_w, max_h);
                let image = self.image(&url, (w * 2.0) as u32, (h * 2.0) as u32);
                let loading = image.is_none();
                backdrop(&handle, 0.85)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(
                        swallow_clicks(div().flex().flex_col().gap_2())
                            .child(picture(image, w, h))
                            .children(loading.then(|| {
                                div()
                                    .text_sm()
                                    .text_color(theme::text_muted())
                                    .child("Loading…")
                            }))
                            .child(
                                div()
                                    .id("open-original")
                                    .text_sm()
                                    .text_color(theme::text_muted())
                                    .cursor_pointer()
                                    .hover(|style| {
                                        style.text_color(theme::text_bright()).underline()
                                    })
                                    .child("Open in browser")
                                    .on_click(act(&handle, Action::OpenUrl(url))),
                            ),
                    )
            }
            Overlay::Profile { user, position } => {
                let (user, position) = (*user, *position);
                self.render_profile(user, place(position, 300.0, 360.0), &handle)?
            }
            Overlay::Switcher => {
                let results = self.switcher_results(cx);
                backdrop(&handle, 0.6)
                    .flex()
                    .items_start()
                    .justify_center()
                    .child(
                        swallow_clicks(
                            floating()
                                .mt(px(96.0))
                                .w(px(560.0))
                                .max_h(px(520.0))
                                .p_4()
                                .flex()
                                .flex_col()
                                .gap_2(),
                        )
                        .child(Input::new(&self.switcher_input))
                        .children(results.into_iter().enumerate().map(
                            |(index, (channel, label, detail))| {
                                div()
                                    .id(("switch", index))
                                    .h(px(34.0))
                                    .px_2()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .when(index == 0, |row| row.bg(theme::bg_hover()))
                                    .hover(|style| style.bg(theme::bg_selected()))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_color(theme::text_bright())
                                            .child(label),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .truncate()
                                            .text_xs()
                                            .text_color(theme::text_muted())
                                            .child(detail),
                                    )
                                    .on_click(act(&handle, Action::SelectChannel(channel)))
                            },
                        ))
                        .child(
                            div()
                                .pt_1()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child("Enter opens the first result. Escape closes."),
                        ),
                    )
            }
            Overlay::Settings => self.render_settings(&handle),
            Overlay::Confirm {
                text,
                confirm_label,
                action,
            } => backdrop(&handle, 0.7)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    swallow_clicks(
                        floating()
                            .w(px(420.0))
                            .p_5()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .bg(theme::bg_chat()),
                    )
                    .child(div().text_color(theme::text_bright()).child(text.clone()))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                button("confirm-cancel", "Cancel", theme::bg_selected()).on_click(
                                    {
                                        let handle = handle.clone();
                                        move |_, _, cx| {
                                            let _ = handle
                                                .update(cx, |this, cx| this.close_overlay(cx));
                                        }
                                    },
                                ),
                            )
                            .child(
                                button("confirm-ok", confirm_label.clone(), theme::danger())
                                    .on_click(act(&handle, action.clone())),
                            ),
                    ),
                ),
        };
        Some(element.into_any_element())
    }

    fn render_emoji_picker(
        &mut self,
        at: (Pixels, Pixels),
        message: Option<Id>,
        handle: &Handle,
    ) -> Div {
        let cdn_base = self.endpoints.cdn.clone();
        let custom: Vec<(Emoji, Option<String>)> = self
            .selected_guild
            .and_then(|guild| self.store.guild(guild))
            .map(|guild| {
                guild
                    .emojis
                    .iter()
                    .map(|e| (e.clone(), cdn::emoji(&cdn_base, e, 24)))
                    .collect()
            })
            .unwrap_or_default();
        let pick = |emoji: Emoji| match message {
            Some(message) => Action::React {
                message,
                emoji,
                add: true,
            },
            None if emoji.id.is_some() => Action::InsertCustomEmoji(emoji),
            None => Action::InsertEmoji(emoji.name.unwrap_or_default().into()),
        };
        let cell = |index: usize| {
            div()
                .id(("emoji", index))
                .size(px(36.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .text_size(px(22.0))
                .hover(|style| style.bg(theme::bg_selected()))
        };

        let mut grid = div()
            .id("emoji-grid")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_wrap()
            .content_start()
            .overflow_y_scroll();
        let mut index = 0;
        for (emoji, url) in custom {
            let image = url.as_deref().and_then(|url| self.image(url, 48, 48));
            let label = emoji.name.clone().unwrap_or_default();
            grid = grid.child(
                cell(index)
                    .child(match image {
                        Some(image) => picture(Some(image), 24.0, 24.0).into_any_element(),
                        None => div()
                            .text_size(px(9.0))
                            .text_color(theme::text_muted())
                            .truncate()
                            .child(label)
                            .into_any_element(),
                    })
                    .on_click(act(handle, pick(emoji))),
            );
            index += 1;
        }
        for symbol in EMOJI {
            let emoji = Emoji {
                id: None,
                name: Some((*symbol).to_owned()),
                animated: false,
            };
            grid = grid.child(
                cell(index)
                    .child(*symbol)
                    .on_click(act(handle, pick(emoji))),
            );
            index += 1;
        }

        backdrop(handle, 0.0).child(
            swallow_clicks(
                floating()
                    .absolute()
                    .left(at.0)
                    .top(at.1)
                    .w(px(344.0))
                    .h(px(380.0))
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2(),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child(if message.is_some() {
                        "ADD REACTION"
                    } else {
                        "EMOJI"
                    }),
            )
            .child(grid),
        )
    }

    fn render_profile(&mut self, user: Id, at: (Pixels, Pixels), handle: &Handle) -> Option<Div> {
        let store = &self.store;
        let guild = self.selected_guild;
        let known = store.user(user)?.clone();
        let name = store
            .display_name(guild, user)
            .unwrap_or(known.display_name())
            .to_owned();
        let status = store.user_status(user);
        let activity = store
            .presence(user)
            .and_then(|presence| presence.activities.first())
            .map(|activity| activity.summary())
            .filter(|summary| !summary.is_empty());
        let roles: Vec<(String, Hsla)> = guild
            .zip(guild.and_then(|g| store.member(g, user)))
            .map(|(g, member)| {
                member
                    .roles
                    .iter()
                    .filter_map(|role| store.role(g, *role))
                    .map(|role| {
                        let color = if role.color == 0 {
                            theme::text_muted().into()
                        } else {
                            rgb(role.color).into()
                        };
                        (role.name.clone(), color)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let is_me = store.me().is_some_and(|me| me.id == user);
        let relation = store
            .relationships()
            .iter()
            .find(|r| r.id == user)
            .map(|r| r.kind);
        let url = cdn::avatar(&self.endpoints.cdn, &known, 80);
        let image = url.as_deref().and_then(|url| self.image(url, 160, 160));
        let tag = match known.discriminator.as_deref() {
            Some(tag) if tag != "0" && !tag.is_empty() => format!("{}#{tag}", known.username),
            _ => known.username.clone(),
        };

        let mut card = swallow_clicks(
            floating()
                .absolute()
                .left(at.0)
                .top(at.1)
                .w(px(300.0))
                .flex()
                .flex_col()
                .overflow_hidden(),
        )
        .child(div().h(px(60.0)).bg(theme::avatar_color(user.0)))
        .child(div().px_4().mt(px(-40.0)).child(avatar_with_status(
            image,
            &name,
            user.0,
            80.0,
            status,
            theme::bg_floating(),
        )));
        let mut body = div()
            .p_4()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_bright())
                    .child(name),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child(tag)
                    .children(known.bot.then(|| {
                        div()
                            .px_1()
                            .rounded_sm()
                            .bg(theme::accent())
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_bright())
                            .child("APP")
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child(div().size(px(8.0)).rounded_full().bg(status_color(status)))
                    .child(activity.unwrap_or_else(|| status_label(status).to_owned())),
            );
        if !roles.is_empty() {
            body = body
                .child(
                    div()
                        .pt_3()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child("ROLES"),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(roles.into_iter().map(|(role, color)| {
                            div()
                                .h(px(22.0))
                                .px_2()
                                .flex()
                                .items_center()
                                .gap_1()
                                .rounded_sm()
                                .bg(theme::bg_sidebar())
                                .text_xs()
                                .child(div().size(px(10.0)).rounded_full().bg(color))
                                .child(role)
                        })),
                );
        }
        if !is_me && !known.bot {
            let friend_button = match relation {
                Some(1) => Some(("Remove friend", false, theme::bg_selected())),
                Some(3) => Some(("Accept request", true, theme::online())),
                Some(4) => Some(("Cancel request", false, theme::bg_selected())),
                Some(2) => None,
                _ => Some(("Add friend", true, theme::online())),
            };
            body = body.child(
                div()
                    .pt_3()
                    .flex()
                    .gap_2()
                    .child(
                        button("profile-message", "Message", theme::accent())
                            .flex_1()
                            .on_click(act(handle, Action::OpenDm(user))),
                    )
                    .children(friend_button.map(|(label, friend, color)| {
                        button("profile-friend", label, color)
                            .flex_1()
                            .on_click(act(handle, Action::SetFriend { user, friend }))
                    })),
            );
        } else if !is_me {
            body = body.child(
                div().pt_3().child(
                    button("profile-message", "Message", theme::accent())
                        .on_click(act(handle, Action::OpenDm(user))),
                ),
            );
        }
        card = card.child(body);
        Some(backdrop(handle, 0.0).child(card))
    }

    fn render_settings(&mut self, handle: &Handle) -> Div {
        let me = self.store.me().cloned();
        let name = me
            .as_ref()
            .map_or_else(String::new, |user| user.display_name().to_owned());
        let username = me
            .as_ref()
            .map_or_else(String::new, |user| user.username.clone());
        let seed = me.as_ref().map_or(0, |user| user.id.0);
        let url = me
            .as_ref()
            .and_then(|user| cdn::avatar(&self.endpoints.cdn, user, 64));
        let image = url.as_deref().and_then(|url| self.image(url, 128, 128));
        let status = self.store.status();
        let settings = &self.settings;

        let section = |title: &'static str| {
            div()
                .pt_4()
                .pb_1()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_muted())
                .child(title)
        };
        let toggle = |label: &'static str, hint: &'static str, on: bool, setting: Setting| {
            div()
                .id(label)
                .py_2()
                .flex()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(div().text_color(theme::text_bright()).child(label))
                        .child(div().text_xs().text_color(theme::text_muted()).child(hint)),
                )
                .child(
                    div()
                        .w(px(40.0))
                        .h(px(24.0))
                        .p(px(3.0))
                        .flex()
                        .flex_shrink_0()
                        .rounded_full()
                        .when(on, |track| track.bg(theme::online()).justify_end())
                        .when(!on, |track| track.bg(theme::offline()))
                        .child(div().size(px(18.0)).rounded_full().bg(theme::text_bright())),
                )
                .on_click(act(handle, Action::ToggleSetting(setting)))
        };
        let status_option = |target: Status| {
            let selected = status == target;
            div()
                .id(status_label(target))
                .h(px(32.0))
                .px_3()
                .flex()
                .items_center()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .text_sm()
                .when(selected, |option| {
                    option
                        .bg(theme::bg_selected())
                        .text_color(theme::text_bright())
                })
                .when(!selected, |option| {
                    option
                        .bg(theme::bg_sidebar())
                        .hover(|style| style.bg(theme::bg_hover()))
                })
                .child(div().size(px(10.0)).rounded_full().bg(status_color(target)))
                .child(if target == Status::Offline {
                    "Invisible"
                } else {
                    status_label(target)
                })
                .on_click(act(handle, Action::SetStatus(target)))
        };

        let page = self.settings_tab;
        let tab = |label: &'static str, target: SettingsTab| {
            let selected = page == target;
            div()
                .id(label)
                .h(px(30.0))
                .px_3()
                .flex()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .text_sm()
                .when(selected, |tab| {
                    tab.bg(theme::bg_selected())
                        .text_color(theme::text_bright())
                })
                .when(!selected, |tab| {
                    tab.hover(|style| style.bg(theme::bg_hover()))
                })
                .child(label)
                .on_click(act(handle, Action::SettingsPage(target)))
        };
        let card = swallow_clicks(
            floating()
                .w(px(560.0))
                .max_h(px(640.0))
                .p_6()
                .flex()
                .flex_col()
                .bg(theme::bg_chat()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_bright())
                        .child("Settings"),
                )
                .child(
                    div()
                        .id("close-settings")
                        .size(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::bg_selected()))
                        .child(icon(Icon::Close, 18.0, theme::text_muted()))
                        .on_click({
                            let handle = handle.clone();
                            move |_, _, cx| {
                                let _ = handle.update(cx, |this, cx| this.close_overlay(cx));
                            }
                        }),
                ),
        )
        .child(
            div()
                .pt_3()
                .flex()
                .gap_2()
                .child(tab("General", SettingsTab::General))
                .child(tab("Voice & Audio", SettingsTab::Voice))
                .child(tab("Keybinds", SettingsTab::Keybinds)),
        );
        let card = if page == SettingsTab::Voice {
            card.child(self.render_voice_settings(handle))
        } else if page == SettingsTab::Keybinds {
            card.child(self.render_keybind_settings(handle))
        } else {
            card.child(section("ACCOUNT"))
                .child(
                    div()
                        .p_3()
                        .flex()
                        .items_center()
                        .gap_3()
                        .rounded_md()
                        .bg(theme::bg_sidebar())
                        .child(avatar_with_status(
                            image,
                            &name,
                            seed,
                            48.0,
                            status,
                            theme::bg_sidebar(),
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
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::text_bright())
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_sm()
                                        .text_color(theme::text_muted())
                                        .child(username),
                                ),
                        )
                        .child(
                            button("log-out", "Log Out", theme::danger())
                                .on_click(act(handle, Action::AskLogOut)),
                        ),
                )
                .child(section("STATUS"))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(status_option(Status::Online))
                        .child(status_option(Status::Idle))
                        .child(status_option(Status::Dnd))
                        .child(status_option(Status::Offline)),
                )
                .child(section("NOTIFICATIONS"))
                .child(toggle(
                    "Desktop notifications",
                    "Show a notification for mentions and direct messages.",
                    settings.desktop_notifications,
                    Setting::DesktopNotifications,
                ))
                .child(toggle(
                    "Notification sound",
                    "Play the system sound with each notification.",
                    settings.notification_sound,
                    Setting::NotificationSound,
                ))
                .child(section("CHAT"))
                .child(toggle(
                    "Show when I am typing",
                    "Let others see the typing indicator while you write.",
                    settings.send_typing,
                    Setting::SendTyping,
                ))
                .child(toggle(
                    "Compact messages",
                    "Hide avatars and tighten the spacing between messages.",
                    settings.compact,
                    Setting::Compact,
                ))
                .child(
                    div()
                        .pt_4()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(SharedString::from(format!(
                            "rustcord {}",
                            env!("CARGO_PKG_VERSION")
                        ))),
                )
        };
        backdrop(handle, 0.7)
            .flex()
            .items_center()
            .justify_center()
            .child(card)
    }
}

/// The surface of anything floating above the window.
fn floating() -> Div {
    div()
        .rounded_lg()
        .bg(theme::bg_floating())
        .border_1()
        .border_color(theme::bg_darkest())
        .shadow_lg()
        .text_color(theme::text())
}

fn menu_row(index: usize, item: MenuItem, handle: &Handle) -> gpui_kit::Stateful<Div> {
    let color = if item.danger {
        theme::danger()
    } else {
        theme::text()
    };
    div()
        .id(("menu-item", index))
        .h(px(32.0))
        .px_2()
        .flex()
        .items_center()
        .rounded_sm()
        .cursor_pointer()
        .text_sm()
        .text_color(color)
        .hover(move |style| {
            style
                .bg(if item.danger {
                    theme::danger()
                } else {
                    theme::accent()
                })
                .text_color(theme::text_bright())
        })
        .child(item.label.clone())
        .on_click(act(handle, item.action))
}
