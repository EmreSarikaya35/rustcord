//! Things drawn above the window: menus, pickers, dialogs.

use gpui_kit::component::Sizable;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, FontWeight, Hsla, Pixels, Point, Window, div, px, rgb};
use rustcord_proto::Id;
use rustcord_proto::model::Emoji;

use super::widgets::icon;
use super::widgets::{
    Handle, act, avatar_with_status, backdrop, button, picture, status_color, status_label,
    swallow_clicks,
};
use super::{Action, AppView, MenuItem, Overlay, PickerTab, Prompt, SelfSub};
use crate::cdn;
use crate::i18n::t;
use crate::icons::Icon;
use crate::theme;
use rustcord_proto::model::Status;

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
            // Overlays are laid out below the title strip; the pointer is
            // measured from the top of the window.
            let strip = theme::TITLE_BAR_HEIGHT;
            let y = (f32::from(position.y) - strip)
                .min(f32::from(viewport.height) - strip - height - 8.0)
                .max(8.0);
            (px(x), px(y))
        };

        let overlay = self.overlay.as_ref()?;
        // One fade per kind of overlay: turning a page inside one does not
        // play it again.
        let kind = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            std::mem::discriminant(overlay).hash(&mut hasher);
            hasher.finish()
        };
        let element = match overlay {
            Overlay::SelfMenu(sub) => {
                let sub = *sub;
                self.render_self_menu(sub, f32::from(viewport.height), &handle)?
            }
            Overlay::Inbox(tab) => {
                let tab = *tab;
                self.render_inbox(tab, f32::from(viewport.height), &handle)
            }
            Overlay::Menu { position, items } => {
                let items = items.clone();
                let (x, y) = place(*position, 220.0, items.len() as f32 * 32.0 + 16.0);
                backdrop(&handle, 0.0).child(
                    swallow_clicks(
                        floating()
                            .bg(theme::bg_menu())
                            .absolute()
                            .left(x)
                            .top(y)
                            .w(px(222.0))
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
            Overlay::EmojiPicker {
                position,
                message,
                tab,
            } => {
                let (position, message, tab) = (*position, *message, *tab);
                let query = self.emoji_search.read(cx).value().trim().to_lowercase();
                self.render_emoji_picker(
                    place(position, EMOJI_PICKER.0, EMOJI_PICKER.1),
                    message,
                    tab,
                    query,
                    &handle,
                )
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
                                    .child(t("Loading…"))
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
                                    .child(t("Open in browser"))
                                    .on_click(act(&handle, Action::OpenUrl(url))),
                            ),
                    )
            }
            Overlay::Profile { user, position } => {
                let (user, mut position) = (*user, *position);
                // Opened from the member list, the card stands to its left.
                let list = f32::from(viewport.width) - theme::SIDE_PANEL_WIDTH;
                if f32::from(position.x) > list {
                    position.x = px(list - 310.0);
                }
                self.render_profile(user, place(position, 300.0, 420.0), &handle)?
            }
            Overlay::Switcher => {
                let results = self.switcher_results(cx);
                let forwarding = self.forwarding.is_some();
                backdrop(&handle, 0.72)
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .mt(px(120.0))
                            .mb_4()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(gpui_kit::white())
                            .child(if self.forwarding.is_some() {
                                t("Forward to a channel or DM")
                            } else {
                                t("Search for servers, channels or DMs")
                            }),
                    )
                    .child(
                        swallow_clicks(
                            floating()
                                .w(px(680.0))
                                .max_h(px(440.0))
                                .p_4()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .text_size(px(15.0)),
                        )
                        .child(div().pb_2().child(Input::new(&self.switcher_input).large()))
                        .children(results.into_iter().take(9).enumerate().map(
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
                                    .when(index == 0, |row| row.bg(theme::bg_selected()))
                                    .hover(|style| style.bg(theme::bg_selected()))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_color(theme::text_bright())
                                            .child(label),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .truncate()
                                            .text_sm()
                                            .text_color(theme::text_muted())
                                            .child(detail),
                                    )
                                    .on_click(act(
                                        &handle,
                                        if forwarding {
                                            Action::ForwardTo(channel)
                                        } else {
                                            Action::SelectChannel(channel)
                                        },
                                    ))
                            },
                        ))
                        .child(
                            div()
                                .pt_1()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(t("Enter opens the first result. Escape closes.")),
                        ),
                    )
            }
            Overlay::Settings => self.render_settings(&handle, window, cx),
            Overlay::Notifications { guild, channel } => {
                let (guild, channel) = (*guild, *channel);
                self.render_notification_dialog(&handle, guild, channel)
            }
            Overlay::Nickname(guild) => {
                let guild = *guild;
                self.render_nickname_dialog(&handle, guild)
            }
            Overlay::Prompt(prompt) => {
                let prompt = *prompt;
                self.render_prompt(&handle, prompt)
            }
            Overlay::MuteFor { guild, channel } => {
                let (guild, channel) = (*guild, *channel);
                self.render_mute_dialog(&handle, guild, channel)
            }
            Overlay::UserVolume(user) => {
                let user = *user;
                self.render_user_volume(&handle, user)
            }
            Overlay::MoveUser { guild, user } => {
                let (guild, user) = (*guild, *user);
                self.render_move_user(&handle, guild, user)
            }
            Overlay::GroupPicker(channel) => {
                let channel = *channel;
                self.render_group_picker(&handle, channel, cx)
            }
            Overlay::EditChannel(channel) => {
                let channel = *channel;
                self.render_edit_channel(&handle, channel)
            }
            Overlay::NewChannel { guild, parent } => {
                let (guild, parent) = (*guild, *parent);
                self.render_new_channel(&handle, guild, parent)
            }
            Overlay::EditGuild(guild) => {
                let guild = *guild;
                self.render_edit_guild(&handle, guild)
            }
            Overlay::Member { guild, user } => {
                let (guild, user) = (*guild, *user);
                self.render_member_dialog(&handle, guild, user)
            }
            Overlay::Roles { guild, role } => {
                let (guild, role) = (*guild, *role);
                self.render_roles(&handle, guild, role)
            }
            Overlay::NewGuild => self.render_new_guild(&handle),
            Overlay::Bans(guild) => {
                let guild = *guild;
                self.render_bans(&handle, guild)
            }
            Overlay::AuditLog(guild) => {
                let guild = *guild;
                self.render_audit_log(&handle, guild)
            }
            Overlay::ChannelPermissions { channel, target } => {
                let (channel, target) = (*channel, *target);
                self.render_channel_permissions(&handle, channel, target)
            }
            Overlay::Invite(link) => {
                let link = link.clone();
                self.render_invite(&handle, link)
            }
            Overlay::ScreenShare => self.render_share_picker(&handle),
            Overlay::HiddenChannel(channel) => {
                let channel = self.store.channel(*channel);
                let name = channel.and_then(|c| c.name.clone()).unwrap_or_default();
                let topic = channel
                    .and_then(|c| c.topic.clone())
                    .filter(|t| !t.is_empty());
                backdrop(&handle, 0.7)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        swallow_clicks(
                            floating()
                                .w(px(440.0))
                                .p_5()
                                .flex()
                                .flex_col()
                                .gap_3()
                                .bg(theme::bg_chat()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_lg()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text_bright())
                                .child(icon(Icon::Lock, 20.0, theme::text_muted()))
                                .child(name),
                        )
                        .child(div().text_color(theme::text()).child(t(
                            "This is a hidden channel. You have no permission to see its messages.",
                        )))
                        .children(topic.map(|topic| {
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::text_muted())
                                        .child(t("TOPIC")),
                                )
                                .child(div().text_sm().text_color(theme::text()).child(topic))
                        }))
                        .child(div().flex().justify_end().child(
                            button("hidden-close", t("Close"), theme::bg_selected()).on_click({
                                let handle = handle.clone();
                                move |_, _, cx| {
                                    let _ = handle.update(cx, |this, cx| this.close_overlay(cx));
                                }
                            }),
                        )),
                    )
            }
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
                                button("confirm-cancel", t("Cancel"), theme::bg_selected())
                                    .on_click({
                                        let handle = handle.clone();
                                        move |_, _, cx| {
                                            let _ = handle
                                                .update(cx, |this, cx| this.close_overlay(cx));
                                        }
                                    }),
                            )
                            .child(
                                button("confirm-ok", confirm_label.clone(), theme::danger())
                                    .on_click(act(&handle, action.clone())),
                            ),
                    ),
                ),
        };
        Some(super::widgets::fade_in(("overlay", kind), element))
    }

    fn render_emoji_picker(
        &mut self,
        at: (Pixels, Pixels),
        message: Option<Id>,
        tab: PickerTab,
        query: String,
        handle: &Handle,
    ) -> Div {
        let searching = !query.is_empty();
        let group = self
            .emoji_group
            .filter(|_| !searching)
            .and_then(|index| emojis::Group::iter().nth(usize::from(index)));
        let cdn_base = self.endpoints.cdn.clone();
        let custom: Vec<(Emoji, Option<String>)> = self
            .selected_guild
            .and_then(|guild| self.store.guild(guild))
            .map(|guild| {
                guild
                    .emojis
                    .iter()
                    .filter(|e| {
                        e.name
                            .as_deref()
                            .is_some_and(|name| name.to_lowercase().contains(&query))
                    })
                    .map(|e| (e.clone(), cdn::emoji(&cdn_base, e, 40)))
                    .collect()
            })
            .filter(|_| group.is_none())
            .unwrap_or_default();
        // What the grid shows below the server's own: a search through every
        // emoji, one group of them, or the usual ones.
        let symbols: Vec<&'static str> = if searching {
            emojis::iter()
                .filter(|emoji| {
                    emoji.name().contains(&query)
                        || emoji.shortcodes().any(|code| code.contains(&query))
                })
                .take(90)
                .map(emojis::Emoji::as_str)
                .collect()
        } else if let Some(group) = group {
            group.emojis().map(emojis::Emoji::as_str).collect()
        } else {
            EMOJI.to_vec()
        };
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
                .size(px(48.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .text_size(px(32.0))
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
        // Down the left: the usual ones first, then Unicode's groups.
        const GROUPS: [&str; 9] = ["🙂", "👋", "🐻", "🍔", "✈️", "⚽", "💡", "🔣", "🏳️"];
        let chosen = self.emoji_group.filter(|_| !searching);
        let rail_button = |index: usize, symbol: &'static str, target: Option<u8>| {
            div()
                .id(("emoji-group", index))
                .size(px(32.0))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .text_size(px(18.0))
                .when(chosen == target && !searching, |button| {
                    button.bg(theme::bg_selected())
                })
                .hover(|style| style.bg(theme::bg_selected()))
                .child(symbol)
                .on_click(act(handle, Action::EmojiGroup(target)))
        };
        let rail = div()
            .w(px(40.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .child(rail_button(0, "🕘", None))
            .child(div().w(px(24.0)).h(px(1.0)).bg(theme::divider()))
            .children(
                GROUPS
                    .into_iter()
                    .enumerate()
                    .map(|(index, symbol)| rail_button(index + 1, symbol, Some(index as u8))),
            );
        let heading = |title: String| {
            div()
                .w_full()
                .h(px(32.0))
                .px_1()
                .flex()
                .items_center()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted())
                .child(title)
        };
        let server = self
            .selected_guild
            .and_then(|guild| self.store.guild(guild))
            .map(|guild| guild.name.clone());
        if let Some(name) = server.filter(|_| !custom.is_empty()) {
            grid = grid.child(heading(name));
        }
        let has_custom = !custom.is_empty();
        let mut index = 0;
        for (emoji, url) in custom {
            let image = url.as_deref().and_then(|url| self.image(url, 80, 80));
            let label = emoji.name.clone().unwrap_or_default();
            grid = grid.child(
                cell(index)
                    .child(match image {
                        Some(image) => picture(Some(image), 40.0, 40.0).into_any_element(),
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
        if has_custom {
            grid = grid.child(heading(t("Emoji").to_owned()));
        }
        for symbol in &symbols {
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

        let body = match tab {
            PickerTab::Emoji => div()
                .flex_1()
                .min_h_0()
                .flex()
                .gap_1()
                .child(rail)
                .child(grid),
            PickerTab::Gifs => self.render_gifs(&query, handle),
            PickerTab::Stickers => self.render_stickers(&query, handle),
        };
        let page = |id: &'static str, label: &'static str, this: PickerTab| {
            div()
                .id(id)
                .h(px(28.0))
                .px_2()
                .flex()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .text_color(if tab == this {
                    theme::text_bright()
                } else {
                    theme::text_subtle()
                })
                .when(tab == this, |page| page.bg(theme::bg_selected()))
                .hover(|style| style.text_color(theme::text_bright()))
                .child(t(label))
                .on_click(act(handle, Action::OpenPicker(this)))
        };
        backdrop(handle, 0.0).child(
            swallow_clicks(
                floating()
                    .absolute()
                    .left(at.0)
                    .top(at.1)
                    .w(px(EMOJI_PICKER.0))
                    .h(px(EMOJI_PICKER.1))
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1(),
            )
            // Reactions are emoji only; the composer may send all three.
            .children(message.is_none().then(|| {
                div()
                    .px_1()
                    .pb_1()
                    .flex()
                    .flex_shrink_0()
                    .gap_2()
                    .child(page("picker-gifs", "GIFs", PickerTab::Gifs))
                    .child(page("picker-stickers", "Stickers", PickerTab::Stickers))
                    .child(page("picker-emoji", "Emoji", PickerTab::Emoji))
            }))
            .child(
                div()
                    .px_1()
                    .pb_1()
                    .flex_shrink_0()
                    .child(Input::new(&self.emoji_search).cleanable(true)),
            )
            .child(body),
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
            .map(crate::i18n::activity)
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

        let profile = self.profile_of(user);
        let banner_url = profile
            .as_ref()
            .and_then(|profile| profile.banner.as_deref())
            .map(|hash| cdn::banner(&self.endpoints.cdn, user, hash));
        let banner_image = banner_url.and_then(|url| self.image(&url, 600, 210));
        let banner = match banner_image {
            Some(image) => picture(Some(image), 300.0, 105.0),
            None => div().h(px(105.0)).flex_shrink_0().bg(
                match profile.as_ref().and_then(|profile| profile.accent) {
                    Some(color) => rgb(color),
                    None => theme::avatar_color(user.0),
                },
            ),
        };
        let badges = profile
            .as_ref()
            .and_then(|profile| self.render_badges(profile));
        let bio = profile
            .as_ref()
            .map(|profile| profile.bio.clone())
            .filter(|bio| !bio.is_empty());
        let shared = profile
            .as_ref()
            .map(|profile| {
                profile
                    .mutual_guilds
                    .iter()
                    .filter(|id| self.store.guild(**id).is_some())
                    .count()
            })
            .filter(|count| *count > 0 && !is_me);

        let listening = self.render_listening_card(user);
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
        .child(banner)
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
                    .children(badges)
                    .children(known.bot.then(|| {
                        div()
                            .px_1()
                            .rounded_sm()
                            .bg(theme::accent())
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_bright())
                            .child(t("APP"))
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
            )
            .children(shared.map(|count| {
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(if count == 1 {
                        t("1 Mutual Server").to_owned()
                    } else {
                        crate::i18n::fill(t("{count} Mutual Servers"), &[("count", &count)])
                    })
            }))
            .children(listening)
            .children(bio.map(|bio| Self::profile_section("About Me", bio)));
        if !roles.is_empty() {
            body = body
                .child(
                    div()
                        .pt_3()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child(t("ROLES")),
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
                Some(1) => Some((t("Remove friend"), false, theme::bg_selected())),
                Some(3) => Some((t("Accept request"), true, theme::online())),
                Some(4) => Some((t("Cancel request"), false, theme::bg_selected())),
                Some(2) => None,
                _ => Some((t("Add friend"), true, theme::online())),
            };
            body = body.child(
                div()
                    .pt_3()
                    .flex()
                    .gap_2()
                    .child(
                        button("profile-message", t("Message"), theme::accent())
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
                    button("profile-message", t("Message"), theme::accent())
                        .on_click(act(handle, Action::OpenDm(user))),
                ),
            );
        }
        card = card.child(body);
        Some(backdrop(handle, 0.0).child(card))
    }
}

/// Width and height of the emoji picker: nine emoji across, as in Discord.
const EMOJI_PICKER: (f32, f32) = (498.0, 486.0);

/// Width of the card above the user panel.
const SELF_MENU_WIDTH: f32 = 300.0;
/// How far above the bottom of the window the card ends: just over the user panel.
const SELF_MENU_BOTTOM: f32 = 72.0;
const SELF_ROW: f32 = 44.0;

impl AppView {
    /// The user's own card: opens above the user panel and never leaves the window.
    fn render_self_menu(
        &mut self,
        sub: Option<SelfSub>,
        window_height: f32,
        handle: &Handle,
    ) -> Option<Div> {
        let me = self.store.me()?.clone();
        let status = self.store.status();
        let name = me.display_name().to_owned();
        let url = cdn::avatar(&self.endpoints.cdn, &me, 80);
        let image = url.as_deref().and_then(|url| self.image(url, 160, 160));
        let profile = self.own_profile.clone().unwrap_or_default();
        let banner_height = 106.0;
        let banner_url = profile
            .banner
            .as_deref()
            .map(|hash| cdn::banner(&self.endpoints.cdn, me.id, hash));
        let banner_image = banner_url
            .as_deref()
            .and_then(|url| self.image(url, 600, 212));
        let banner = match banner_image {
            Some(image) => picture(Some(image), SELF_MENU_WIDTH, banner_height),
            None => div().h(px(banner_height)).bg(match profile.accent {
                Some(color) => rgb(color),
                None => theme::avatar_color(me.id.0),
            }),
        };

        let links = profile
            .bio
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(6)
            .enumerate()
            .map(|(index, line)| {
                let row = div().id(("self-bio", index)).text_sm().truncate();
                if line.starts_with("https://") || line.starts_with("http://") {
                    row.text_color(theme::link())
                        .cursor_pointer()
                        .hover(|style| style.underline())
                        .child(line.to_owned())
                        .on_click(act(handle, Action::OpenUrl(line.to_owned())))
                } else {
                    row.child(line.to_owned())
                }
            })
            .collect::<Vec<_>>();

        let listening = self.render_listening_card(me.id);
        let chevron = || icon(Icon::ChevronRight, 16.0, theme::text_muted()).into_any_element();
        let head = div()
            .px_4()
            .pb_3()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().mt(px(-40.0)).mb_1().child(avatar_with_status(
                image.clone(),
                &name,
                me.id.0,
                80.0,
                status,
                theme::bg_floating(),
            )))
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::text_bright())
                    .truncate()
                    .child(name.clone()),
            )
            .child(div().text_sm().truncate().child(me.username.clone()))
            .children((!links.is_empty()).then(|| div().pt_2().flex().flex_col().children(links)))
            .children(listening);

        let first = self_card()
            .child(
                self_row(
                    "self-edit",
                    icon(Icon::Edit, 18.0, theme::text_muted()).into_any_element(),
                    t("Edit Profile"),
                    Some(
                        div()
                            .px(px(6.0))
                            .h(px(16.0))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .bg(theme::accent())
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(gpui_kit::white())
                            .child(t("NEW"))
                            .into_any_element(),
                    ),
                    false,
                )
                .on_click(act(handle, Action::OpenSettings)),
            )
            .child(self_rule())
            .child(
                self_row(
                    "self-status",
                    status_dot(status),
                    status_label(status),
                    Some(chevron()),
                    sub == Some(SelfSub::Status),
                )
                .on_click(act(handle, Action::SelfSub(SelfSub::Status))),
            )
            .child(
                self_row(
                    "self-custom-status",
                    icon(Icon::Smile, 18.0, theme::text_muted()).into_any_element(),
                    self.custom_status_line()
                        .unwrap_or_else(|| t("Set Custom Status").into()),
                    None,
                    false,
                )
                .on_click(act(handle, Action::AskPrompt(Prompt::CustomStatus))),
            );
        let second = self_card()
            .child(
                self_row(
                    "self-accounts",
                    icon(Icon::UserCircle, 18.0, theme::text_muted()).into_any_element(),
                    t("Switch Accounts"),
                    Some(chevron()),
                    sub == Some(SelfSub::Accounts),
                )
                .on_click(act(handle, Action::SelfSub(SelfSub::Accounts))),
            )
            .child(self_rule())
            .child(
                self_row(
                    "self-copy-id",
                    icon(Icon::IdCard, 18.0, theme::text_muted()).into_any_element(),
                    t("Copy User ID"),
                    None,
                    false,
                )
                .on_click(act(handle, Action::CopyText(me.id.to_string().into()))),
            );

        let card = swallow_clicks(
            floating()
                .absolute()
                .left(px(8.0))
                .bottom(px(SELF_MENU_BOTTOM))
                .w(px(SELF_MENU_WIDTH))
                .max_h(px((window_height - SELF_MENU_BOTTOM - 40.0).max(200.0)))
                .flex()
                .flex_col()
                .overflow_hidden(),
        )
        .child(banner)
        .child(head)
        .child(
            div()
                .px_3()
                .pb_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(first)
                .child(second),
        );

        // The lists fly out to the right, level with the row that opened them.
        let flyout = sub.map(|sub| {
            let (bottom, rows): (f32, Vec<AnyElement>) = match sub {
                SelfSub::Status => (
                    SELF_MENU_BOTTOM + 12.0 + SELF_ROW * 2.0 + 18.0,
                    [Status::Online, Status::Idle, Status::Dnd, Status::Offline]
                        .into_iter()
                        .enumerate()
                        .map(|(index, choice)| {
                            self_row(
                                ("self-status-choice", index),
                                status_dot(choice),
                                if choice == Status::Offline {
                                    t("Invisible")
                                } else {
                                    status_label(choice)
                                },
                                (choice == status).then(|| {
                                    icon(Icon::Check, 16.0, theme::text_bright()).into_any_element()
                                }),
                                false,
                            )
                            .on_click(act(handle, Action::SetStatus(choice)))
                            .into_any_element()
                        })
                        .collect(),
                ),
                SelfSub::Accounts => {
                    let cdn_base = self.endpoints.cdn.clone();
                    let mut rows = vec![
                        self_row(
                            "self-account-current",
                            avatar_with_status(
                                image.clone(),
                                &name,
                                me.id.0,
                                24.0,
                                status,
                                theme::bg_floating(),
                            )
                            .into_any_element(),
                            name.clone(),
                            Some(icon(Icon::Check, 16.0, theme::text_bright()).into_any_element()),
                            false,
                        )
                        .into_any_element(),
                    ];
                    let others: Vec<crate::config::SavedAccount> = self
                        .settings
                        .accounts
                        .iter()
                        .filter(|account| account.id != me.id.0)
                        .cloned()
                        .collect();
                    for account in others {
                        let picture = account
                            .avatar
                            .as_deref()
                            .map(|hash| {
                                format!("{cdn_base}/avatars/{}/{hash}.webp?size=64", account.id)
                            })
                            .and_then(|url| self.image(&url, 48, 48));
                        // Its own little button takes the account off the list.
                        let remove = div()
                            .id(("self-account-remove", account.id))
                            .size(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .hover(|style| style.bg(theme::bg_selected()))
                            .child(icon(Icon::Close, 14.0, theme::text_muted()))
                            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click({
                                let handle = handle.clone();
                                let id = account.id;
                                move |_, window, cx| {
                                    cx.stop_propagation();
                                    let _ = handle.update(cx, |this, cx| {
                                        this.run(Action::RemoveAccount(id), window, cx);
                                    });
                                }
                            });
                        rows.push(
                            self_row(
                                ("self-account", account.id),
                                super::widgets::avatar(picture, &account.name, account.id, 24.0)
                                    .into_any_element(),
                                account.name.clone(),
                                Some(remove.into_any_element()),
                                false,
                            )
                            .on_click(act(handle, Action::SwitchAccount(account.id)))
                            .into_any_element(),
                        );
                    }
                    rows.push(self_rule().into_any_element());
                    rows.push(
                        self_row(
                            "self-add-account",
                            icon(Icon::UserPlus, 18.0, theme::text_muted()).into_any_element(),
                            t("Add an account"),
                            None,
                            false,
                        )
                        .on_click(act(handle, Action::AddAccount))
                        .into_any_element(),
                    );
                    rows.push(
                        self_row(
                            "self-log-out",
                            icon(Icon::Logout, 18.0, theme::danger()).into_any_element(),
                            t("Log Out"),
                            None,
                            false,
                        )
                        .text_color(theme::danger())
                        .on_click(act(handle, Action::AskLogOut))
                        .into_any_element(),
                    );
                    (SELF_MENU_BOTTOM + 12.0, rows)
                }
            };
            swallow_clicks(
                floating()
                    .absolute()
                    .left(px(8.0 + SELF_MENU_WIDTH + 8.0))
                    .bottom(px(bottom))
                    .w(px(240.0))
                    .p_2()
                    .flex()
                    .flex_col(),
            )
            .children(rows)
        });

        Some(backdrop(handle, 0.0).child(card).children(flyout))
    }
}

/// A group of rows inside the card above the user panel.
fn self_card() -> Div {
    div()
        .p_1()
        .flex()
        .flex_col()
        .rounded_lg()
        .bg(theme::bg_card())
        .border_1()
        .border_color(theme::divider())
}

fn self_rule() -> Div {
    div().h(px(1.0)).mx_3().bg(theme::divider())
}

fn status_dot(status: Status) -> AnyElement {
    div()
        .size(px(18.0))
        .flex()
        .items_center()
        .justify_center()
        .child(div().size(px(12.0)).rounded_full().bg(status_color(status)))
        .into_any_element()
}

fn self_row(
    id: impl Into<gpui_kit::ElementId>,
    lead: AnyElement,
    label: impl Into<gpui_kit::SharedString>,
    trail: Option<AnyElement>,
    open: bool,
) -> gpui_kit::Stateful<Div> {
    div()
        .id(id)
        .h(px(SELF_ROW))
        .px_3()
        .flex()
        .items_center()
        .gap_3()
        .rounded_md()
        .cursor_pointer()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::text())
        .when(open, |row| row.bg(theme::bg_hover()))
        .hover(|style| style.bg(theme::bg_hover()))
        .child(lead)
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
        .children(trail)
}

/// The surface of anything floating above the window.
pub(super) fn floating() -> Div {
    div()
        .rounded_lg()
        .bg(theme::bg_floating())
        .border_1()
        .border_color(theme::divider())
        .shadow_lg()
        .text_color(theme::text())
}

fn menu_row(index: usize, item: MenuItem, handle: &Handle) -> gpui_kit::Stateful<Div> {
    let color = if item.danger {
        theme::text_danger()
    } else {
        theme::text_bright()
    };
    div()
        .id(("menu-item", index))
        .h(px(32.0))
        .px_2()
        .flex()
        .items_center()
        .rounded(px(4.0))
        .cursor_pointer()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .gap_2()
        .hover(|style| style.bg(theme::bg_selected()))
        .children(item.icon.map(|shape| icon(shape, 18.0, color)))
        .child(item.label.clone())
        .on_click(act(handle, item.action))
}
