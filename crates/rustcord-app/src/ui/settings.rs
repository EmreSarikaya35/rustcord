//! The settings: a page per subject, chosen from a list on the left.

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, Entity, FontWeight, SharedString, Stateful, Window, div, px,
};
use rustcord_proto::Id;
use rustcord_proto::model::Status;

use super::overlays::floating;
use super::widgets::{
    Handle, act, avatar_with_status, backdrop, button, icon, status_color, status_label,
    swallow_clicks,
};
use super::{Action, AppView, NotifyChange, Setting, SettingsTab};
use crate::cdn;
use crate::i18n::{fill, t};
use crate::icons::Icon;
use crate::theme::{self, Palette};

const SIDEBAR_WIDTH: f32 = 253.0;
const PAGE_WIDTH: f32 = 696.0;

impl SettingsTab {
    fn label(self) -> &'static str {
        match self {
            Self::Account => t("My Account"),
            Self::DataPrivacy => t("Data & Privacy"),
            Self::Messaging => t("Messaging Permissions"),
            Self::Notifications => t("Notifications"),
            Self::Nitro => t("Nitro"),
            Self::Boost => t("Server Boost"),
            Self::Subscriptions => t("Subscriptions"),
            Self::Gifts => t("Gift Inventory"),
            Self::Billing => t("Billing"),
            Self::Voice => t("Voice & Video"),
            Self::Appearance => t("Appearance"),
            Self::Accessibility => t("Accessibility"),
            Self::Keybinds => t("Keybinds"),
            Self::Plugins => t("Plugins"),
            Self::Language => t("Language & Time"),
            Self::ActivityPrivacy => t("Activity Privacy"),
            Self::Connections => t("Connected Apps"),
            Self::Advanced => t("Developer"),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Account => Icon::UserCircle,
            Self::DataPrivacy => Icon::Shield,
            Self::Messaging => Icon::Message,
            Self::Notifications => Icon::Bell,
            Self::Nitro => Icon::Nitro,
            Self::Boost => Icon::Signal,
            Self::Subscriptions => Icon::List,
            Self::Gifts => Icon::Shop,
            Self::Billing => Icon::IdCard,
            Self::Voice => Icon::Mic,
            Self::Appearance => Icon::Edit,
            Self::Accessibility => Icon::Help,
            Self::Keybinds => Icon::Settings,
            Self::Plugins => Icon::Puzzle,
            Self::Language => Icon::At,
            Self::ActivityPrivacy => Icon::Lock,
            Self::Connections => Icon::Link,
            Self::Advanced => Icon::File,
        }
    }

    /// For the settings Discord keeps on its own servers in a form this
    /// app does not write yet: what they are about and where to change them.
    fn on_the_web(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Self::DataPrivacy => (
                t("How Discord uses your data, and requesting a copy of it."),
                "https://discord.com/settings/privacy-and-safety",
            ),
            Self::Messaging => (
                t(
                    "Who may send you direct messages and friend requests, and how unknown senders are filtered.",
                ),
                "https://discord.com/settings/privacy-and-safety",
            ),
            Self::Nitro => (
                t("Your Nitro membership and its perks."),
                "https://discord.com/settings/premium",
            ),
            Self::Boost => (
                t("The server boosts you own and where they are used."),
                "https://discord.com/settings/guild-boosting",
            ),
            Self::Subscriptions => (
                t("What you are subscribed to and when it renews."),
                "https://discord.com/settings/subscriptions",
            ),
            Self::Gifts => (
                t("Gifts you bought or received, and redeeming a code."),
                "https://discord.com/settings/inventory",
            ),
            Self::Billing => (
                t("Payment methods and your past payments."),
                "https://discord.com/settings/billing",
            ),
            Self::ActivityPrivacy => (
                t("Whether others see the game you play, and which servers may show it."),
                "https://discord.com/settings/activity-privacy",
            ),
            _ => return None,
        })
    }
}

/// The heading over a group of settings.
pub(super) fn section(title: &'static str) -> Div {
    div()
        .pt_8()
        .pb_2()
        .text_size(px(20.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::text_bright())
        .child(title)
}

/// A setting with its explanation on the left and its control on the right.
pub(super) fn setting_row(
    label: &'static str,
    hint: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    div()
        .py_2()
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_color(theme::text_bright()).child(label))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(hint.into()),
                ),
        )
        .child(control)
}

/// The sliding switch of a setting that is on or off.
pub(super) fn switch(on: bool) -> Div {
    div()
        .w(px(48.0))
        .h(px(24.0))
        .flex()
        .flex_shrink_0()
        .rounded_full()
        .when(on, |track| track.bg(theme::accent()).justify_end())
        .when(!on, |track| {
            track
                .bg(theme::bg_input())
                .border_1()
                .border_color(theme::divider())
        })
        .child(
            div()
                .size(px(if on { 24.0 } else { 22.0 }))
                .rounded_full()
                .bg(if on { theme::on_color() } else { theme::text() }),
        )
}

/// A setting that is on or off; a click anywhere on it flips it.
pub(super) fn toggle(
    handle: &Handle,
    label: &'static str,
    hint: &'static str,
    on: bool,
    setting: Setting,
) -> Stateful<Div> {
    setting_row(label, hint, switch(on))
        .id(label)
        .cursor_pointer()
        .on_click(act(handle, Action::ToggleSetting(setting)))
}

/// One of several choices next to each other.
pub(super) fn choice(
    handle: &Handle,
    label: impl Into<SharedString>,
    selected: bool,
    action: Action,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    div()
        .id(label.clone())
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
        .child(label)
        .on_click(act(handle, action))
}

/// A value with a button on each side to lower and raise it.
pub(super) fn stepper(
    handle: &Handle,
    id: &'static str,
    value: SharedString,
    lower: Action,
    raise: Action,
) -> Div {
    let step = |suffix: &'static str, label: &'static str, action: Action| {
        div()
            .id((id, usize::from(suffix == "raise")))
            .size(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .bg(theme::bg_sidebar())
            .hover(|style| style.bg(theme::bg_hover()))
            .text_color(theme::text_bright())
            .child(label)
            .on_click(act(handle, action))
    };
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .child(step("lower", "−", lower))
        .child(
            div()
                .w(px(64.0))
                .flex()
                .justify_center()
                .text_sm()
                .text_color(theme::text_bright())
                .child(value),
        )
        .child(step("raise", "+", raise))
}

/// A small window over the dimmed app, with a title and what it is about.
/// Returns the dimmed layer; children go into the window on it.
pub(super) fn dialog(handle: &Handle, title: &'static str, subject: SharedString) -> Dialog {
    sized_dialog(handle, title, subject, 460.0)
}

/// A dialog with room for a list next to what is chosen in it.
pub(super) fn wide_dialog(handle: &Handle, title: &'static str, subject: SharedString) -> Dialog {
    sized_dialog(handle, title, subject, 760.0)
}

fn sized_dialog(handle: &Handle, title: &'static str, subject: SharedString, width: f32) -> Dialog {
    Dialog {
        layer: backdrop(handle, 0.7).flex().items_center().justify_center(),
        card: swallow_clicks(
            floating()
                .w(px(width))
                .p_5()
                .flex()
                .flex_col()
                .bg(theme::bg_chat()),
        )
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_bright())
                .child(title),
        )
        .child(
            div()
                .text_sm()
                .text_color(theme::text_muted())
                .child(subject),
        ),
    }
}

pub(super) struct Dialog {
    layer: Div,
    card: Div,
}

impl Dialog {
    pub(super) fn child(mut self, child: impl IntoElement) -> Self {
        self.card = self.card.child(child);
        self
    }

    pub(super) fn children(mut self, children: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.card = self.card.children(children);
        self
    }
}

impl From<Dialog> for Div {
    fn from(dialog: Dialog) -> Div {
        dialog.layer.child(dialog.card)
    }
}

impl AppView {
    /// The settings, over the whole window.
    pub(super) fn render_settings(
        &mut self,
        handle: &Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let page = self.settings_tab;
        let tab = |target: SettingsTab| {
            let selected = page == target;
            div()
                .id(target.label())
                .h(px(36.0))
                .flex_shrink_0()
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded_lg()
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .child(icon(
                    target.icon(),
                    20.0,
                    if selected {
                        theme::text_bright()
                    } else {
                        theme::text_muted()
                    },
                ))
                .when(selected, |tab| {
                    tab.bg(theme::bg_selected())
                        .text_color(theme::text_bright())
                })
                .when(!selected, |tab| {
                    tab.text_color(theme::text_muted())
                        .hover(|style| style.bg(theme::bg_hover()))
                })
                .child(target.label())
                .on_click(act(handle, Action::SettingsPage(target)))
        };
        let group = |title: &'static str| {
            div()
                .mt_2()
                .px_2()
                .pt_3()
                .pb_1()
                .border_t_1()
                .border_color(theme::divider())
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted())
                .child(title)
        };
        let me = self.store.me().cloned();
        let my_name = me
            .as_ref()
            .map_or_else(String::new, |user| user.display_name().to_owned());
        let my_picture = me
            .as_ref()
            .and_then(|user| crate::cdn::avatar(&self.endpoints.cdn, user, 48))
            .and_then(|url| self.image(&url, 96, 96));
        let profile = div()
            .pb_4()
            .flex()
            .items_center()
            .gap_3()
            .child(super::widgets::avatar(
                my_picture,
                &my_name,
                me.as_ref().map_or(0, |user| user.id.0),
                48.0,
            ))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text_bright())
                            .child(my_name),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme::text_muted())
                            .child(t("Edit Profile")),
                    ),
            );
        let sidebar = div()
            .id("settings-tabs")
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .p_4()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .overflow_y_scroll()
            .border_r_1()
            .border_color(theme::divider())
            .child(profile)
            .child(tab(SettingsTab::Account))
            .child(tab(SettingsTab::DataPrivacy))
            .child(tab(SettingsTab::Messaging))
            .child(tab(SettingsTab::Notifications))
            .child(group(t("Billing Settings")))
            .child(tab(SettingsTab::Nitro))
            .child(tab(SettingsTab::Boost))
            .child(tab(SettingsTab::Subscriptions))
            .child(tab(SettingsTab::Gifts))
            .child(tab(SettingsTab::Billing))
            .child(group(t("App Settings")))
            .child(tab(SettingsTab::Voice))
            .child(tab(SettingsTab::Appearance))
            .child(tab(SettingsTab::Accessibility))
            .child(tab(SettingsTab::Keybinds))
            .child(tab(SettingsTab::Language))
            .child(tab(SettingsTab::Plugins))
            .child(group(t("Activity Settings")))
            .child(tab(SettingsTab::ActivityPrivacy))
            .child(tab(SettingsTab::Connections))
            .child(group(""))
            .child(tab(SettingsTab::Advanced))
            .child(
                div()
                    .id("settings-log-out")
                    .h(px(36.0))
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_lg()
                    .cursor_pointer()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::text_danger())
                    .hover(|style| style.bg(theme::bg_hover()))
                    .child(icon(Icon::Logout, 20.0, theme::text_danger()))
                    .child(t("Log Out"))
                    .on_click(act(handle, Action::AskLogOut)),
            )
            .child(div().flex_1())
            .child(
                div()
                    .px_3()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(SharedString::from(format!(
                        "rustcord {}",
                        env!("CARGO_PKG_VERSION")
                    ))),
            );

        let content: AnyElement = match page {
            SettingsTab::Account => self
                .render_account_settings(handle, window, cx)
                .into_any_element(),
            SettingsTab::Appearance => div()
                .child(self.render_appearance_settings(handle))
                .child(self.render_chat_settings(handle))
                .into_any_element(),
            SettingsTab::Accessibility => self
                .render_accessibility_settings(handle)
                .into_any_element(),
            SettingsTab::Voice => div()
                .child(self.render_voice_settings(handle))
                .child(self.render_video_settings(handle))
                .into_any_element(),
            SettingsTab::Notifications => {
                self.render_notification_settings(handle).into_any_element()
            }
            SettingsTab::Keybinds => self.render_keybind_settings(handle).into_any_element(),
            SettingsTab::Language => self.render_language_settings(handle).into_any_element(),
            SettingsTab::Connections => self.render_connections(handle).into_any_element(),
            SettingsTab::Plugins => self.render_plugins(handle).into_any_element(),
            SettingsTab::Advanced => self.render_advanced_settings(handle).into_any_element(),
            SettingsTab::ActivityPrivacy => self.render_activity_privacy(handle).into_any_element(),
            other => {
                let (about, url) = other.on_the_web().unwrap_or_default();
                div()
                    .child(section(other.label()))
                    .child(
                        div()
                            .pb_4()
                            .text_color(theme::text_subtle())
                            .child(about),
                    )
                    .child(
                        div()
                            .pb_4()
                            .text_sm()
                            .text_color(theme::text_muted())
                            .child(t("Discord keeps these settings on its servers. They open on discord.com, where you change them with the same account.")),
                    )
                    .child(
                        div().flex().child(
                            super::widgets::button(
                                "settings-on-web",
                                t("Open in browser"),
                                theme::accent(),
                            )
                            .on_click(act(handle, Action::OpenUrl(url.to_owned()))),
                        ),
                    )
                    .into_any_element()
            }
        };
        let close = div()
            .id("close-settings")
            .size(px(32.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .cursor_pointer()
            .hover(|style| style.bg(theme::bg_selected()))
            .child(icon(Icon::Close, 16.0, theme::text_subtle()))
            .on_click({
                let handle = handle.clone();
                move |_, _, cx| {
                    let _ = handle.update(cx, |this, cx| this.close_overlay(cx));
                }
            });
        // A window inside the window, the app dimmed around it.
        let modal = swallow_clicks(
            div()
                .size_full()
                .flex()
                .overflow_hidden()
                .rounded(px(12.0))
                .border_1()
                .border_color(theme::divider())
                .bg(theme::bg_sidebar())
                .shadow_lg()
                .text_color(theme::text()),
        )
        .child(sidebar)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(49.0))
                        .flex_shrink_0()
                        .pl_4()
                        .pr_2()
                        .flex()
                        .items_center()
                        .justify_between()
                        .border_b_1()
                        .border_color(theme::divider())
                        .font_weight(FontWeight::MEDIUM)
                        .child(page.label())
                        .child(close),
                )
                .child(
                    div()
                        .id("settings-page")
                        .flex_1()
                        .min_h_0()
                        .px_8()
                        .pt_8()
                        .pb_8()
                        .flex()
                        .flex_col()
                        .items_center()
                        .overflow_y_scroll()
                        .child(super::widgets::fade_in(
                            ("settings-content", page as usize),
                            div().w_full().max_w(px(PAGE_WIDTH)).child(content),
                        )),
                ),
        );
        backdrop(handle, 0.72).p(px(40.0)).child(modal)
    }

    fn render_account_settings(
        &mut self,
        handle: &Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if let Some((bio, pronouns)) = self.profile_fetched.take() {
            self.profile_bio
                .update(cx, |input, cx| input.set_value(bio, window, cx));
            self.profile_pronouns
                .update(cx, |input, cx| input.set_value(pronouns, window, cx));
        }
        let field = |label: &'static str, input: &Entity<InputState>| {
            div()
                .pt_3()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child(label),
                )
                .child(Input::new(input))
        };
        let profile =
            div()
                .child(section(t("Profile")))
                .child(field(t("DISPLAY NAME"), &self.profile_name))
                .child(field(t("PRONOUNS"), &self.profile_pronouns))
                .child(field(t("ABOUT ME"), &self.profile_bio))
                .child(
                    div()
                        .pt_3()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            button("save-profile", t("Save Profile"), theme::accent())
                                .on_click(act(handle, Action::SaveProfile)),
                        )
                        .children(self.profile_note.clone().map(|note| {
                            div().text_sm().text_color(theme::text_muted()).child(note)
                        })),
                );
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
        let status_option = |target: Status| {
            choice(
                handle,
                if target == Status::Offline {
                    t("Invisible")
                } else {
                    status_label(target)
                },
                status == target,
                Action::SetStatus(target),
            )
            .flex_row_reverse()
            .child(div().size(px(10.0)).rounded_full().bg(status_color(target)))
        };
        div()
            .child(section(t("Account")))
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
                        button("log-out", t("Log Out"), theme::danger())
                            .on_click(act(handle, Action::AskLogOut)),
                    ),
            )
            .child(section(t("Status")))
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
            .child(profile)
    }

    /// The notification settings of a server, of direct messages, or of
    /// one channel.
    pub(super) fn render_notification_dialog(
        &self,
        handle: &Handle,
        guild: Option<Id>,
        channel: Option<Id>,
    ) -> Div {
        let settings = self.store.notify_settings(guild);
        let set = |change: NotifyChange| Action::SetNotify { guild, change };
        let flag = |label: &'static str, hint: &'static str, on: bool, change: NotifyChange| {
            setting_row(label, hint, switch(on))
                .id(label)
                .cursor_pointer()
                .on_click(act(handle, set(change)))
        };
        let level = |label: &'static str, selected: bool, change: NotifyChange| {
            choice(handle, label, selected, set(change))
        };
        let title: SharedString = match (guild, channel) {
            (_, Some(channel)) => format!(
                "#{}",
                self.store
                    .channel(channel)
                    .and_then(|channel| channel.name.clone())
                    .unwrap_or_default()
            )
            .into(),
            (Some(guild), None) => self
                .store
                .guild(guild)
                .map_or_else(String::new, |guild| guild.name.clone())
                .into(),
            (None, None) => t("Direct Messages").into(),
        };
        let body = match channel {
            Some(channel) => {
                let own = settings
                    .channel_overrides
                    .iter()
                    .find(|o| o.channel_id == channel);
                let muted = own.is_some_and(|o| o.is_muted());
                let chosen = own.map_or(3, |o| o.message_notifications);
                div()
                    .child(flag(
                        t("Mute channel"),
                        t("No unread markers or notifications, except when you are mentioned."),
                        muted,
                        NotifyChange::ChannelMuted(channel, !muted),
                    ))
                    .child(section(t("Notify me about")))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(level(
                                t("Server default"),
                                chosen == 3,
                                NotifyChange::ChannelLevel(channel, 3),
                            ))
                            .child(level(
                                t("All messages"),
                                chosen == 0,
                                NotifyChange::ChannelLevel(channel, 0),
                            ))
                            .child(level(
                                t("Only @mentions"),
                                chosen == 1,
                                NotifyChange::ChannelLevel(channel, 1),
                            ))
                            .child(level(
                                t("Nothing"),
                                chosen == 2,
                                NotifyChange::ChannelLevel(channel, 2),
                            )),
                    )
            }
            None => {
                // A server nobody changed anything in notifies for mentions.
                let chosen = if self.store.has_notify_settings(guild) {
                    settings.message_notifications
                } else {
                    1
                };
                div()
                    .child(flag(
                        t("Mute server"),
                        t("No unread markers or notifications, except when you are mentioned."),
                        settings.is_muted(),
                        NotifyChange::Muted(!settings.is_muted()),
                    ))
                    .child(section(t("Notify me about")))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(level(
                                t("All messages"),
                                chosen == 0,
                                NotifyChange::Level(0),
                            ))
                            .child(level(
                                t("Only @mentions"),
                                chosen == 1,
                                NotifyChange::Level(1),
                            ))
                            .child(level(t("Nothing"), chosen == 2, NotifyChange::Level(2))),
                    )
                    .child(section(t("Mentions")))
                    .child(flag(
                        t("Suppress @everyone and @here"),
                        t("Mentions of everyone do not count as mentions of you."),
                        settings.suppress_everyone,
                        NotifyChange::SuppressEveryone(!settings.suppress_everyone),
                    ))
                    .child(flag(
                        t("Suppress role mentions"),
                        t("Mentions of your roles do not count as mentions of you."),
                        settings.suppress_roles,
                        NotifyChange::SuppressRoles(!settings.suppress_roles),
                    ))
            }
        };
        let dialog = dialog(handle, t("Notification Settings"), title)
            .child(body)
            .child(div().pt_4().flex().justify_end().child(
                button("notify-done", t("Done"), theme::accent()).on_click({
                    let handle = handle.clone();
                    move |_, _, cx| {
                        let _ = handle.update(cx, |this, cx| this.close_overlay(cx));
                    }
                }),
            ));
        dialog.into()
    }

    /// Asks for the user's nickname in a server.
    pub(super) fn render_nickname_dialog(&self, handle: &Handle, guild: Id) -> Div {
        let name = self
            .store
            .guild(guild)
            .map_or_else(String::new, |guild| guild.name.clone());
        let dialog = dialog(handle, t("Change Nickname"), name.into())
            .child(
                div()
                    .pt_2()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(t(
                        "How you are called in this server. Leave it empty to use your name.",
                    )),
            )
            .child(div().pt_3().child(Input::new(&self.prompt_input)))
            .child(
                div()
                    .pt_4()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("nick-cancel", t("Cancel"), theme::bg_selected()).on_click({
                            let handle = handle.clone();
                            move |_, _, cx| {
                                let _ = handle.update(cx, |this, cx| this.close_overlay(cx));
                            }
                        }),
                    )
                    .child(
                        button("nick-save", t("Save"), theme::accent())
                            .on_click(act(handle, Action::SaveNickname(guild))),
                    ),
            );
        dialog.into()
    }

    fn render_appearance_settings(&self, handle: &Handle) -> Div {
        let settings = &self.settings;
        // Discord's own picker: square swatches, the chosen one ringed and ticked.
        let mut themes = div().flex().flex_wrap().gap_2().pb_2();
        for palette in Palette::ALL {
            let chosen = settings.theme == palette;
            themes = themes.child(
                div()
                    .id(palette.label())
                    .relative()
                    .size(px(48.0))
                    .rounded_lg()
                    .border_2()
                    .border_color(if chosen {
                        theme::accent()
                    } else {
                        theme::divider()
                    })
                    .bg(palette.swatch())
                    .cursor_pointer()
                    .when(chosen, |swatch| {
                        swatch.child(
                            div()
                                .absolute()
                                .top(px(-10.0))
                                .right(px(-10.0))
                                .size(px(24.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(theme::accent())
                                .child(icon(Icon::Check, 14.0, gpui_kit::rgb(0xffffff))),
                        )
                    })
                    .on_click(act(handle, Action::SetTheme(palette))),
            );
        }
        div()
            .child(section(t("Theme")))
            .child(themes)
            .child(section(t("Messages")))
            .child(toggle(
                handle,
                t("Compact messages"),
                t("Hide avatars and tighten the spacing between messages."),
                settings.compact,
                Setting::Compact,
            ))
            .child(setting_row(
                t("Chat font size"),
                t("The size of the text of messages."),
                stepper(
                    handle,
                    "font-size",
                    format!("{} px", settings.chat_font_size).into(),
                    Action::AdjustFontSize(-1),
                    Action::AdjustFontSize(1),
                ),
            ))
    }

    fn render_language_settings(&self, handle: &Handle) -> Div {
        let settings = &self.settings;
        let mut languages = div().flex().flex_wrap().gap_2();
        for choice_ in crate::i18n::LangChoice::ALL {
            languages = languages.child(choice(
                handle,
                choice_.label(),
                settings.language == choice_,
                Action::SetLanguage(choice_),
            ));
        }
        div()
            .child(section(t("Language")))
            .child(languages)
            .child(section(t("Time Format")))
            .child(toggle(
                handle,
                t("12-hour clock"),
                t("Show times as 3:07 PM instead of 15:07."),
                settings.clock12,
                Setting::Clock12,
            ))
    }

    /// The accounts of other services linked to this one.
    fn render_connections(&self, handle: &Handle) -> Div {
        let mut list = div().flex().flex_col().gap_2();
        match &self.connections {
            None => list = list.child(div().text_color(theme::text_muted()).child(t("Loading…"))),
            Some(found) if found.is_empty() => {
                list = list.child(
                    div()
                        .text_color(theme::text_muted())
                        .child(t("No accounts are connected.")),
                );
            }
            Some(found) => {
                for connection in found.iter() {
                    list = list.child(
                        div()
                            .h(px(64.0))
                            .px_4()
                            .flex()
                            .items_center()
                            .gap_3()
                            .rounded_lg()
                            .border_1()
                            .border_color(theme::divider())
                            .child(icon(Icon::Link, 24.0, theme::text_muted()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::text_bright())
                                            .child(connection.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(theme::text_muted())
                                            .child(connection.kind.clone()),
                                    ),
                            )
                            .child(div().text_sm().text_color(theme::text_subtle()).child(
                                if connection.visibility == 1 {
                                    t("Shown on profile")
                                } else {
                                    t("Hidden")
                                },
                            )),
                    );
                }
            }
        }
        div().child(section(t("Connections"))).child(list).child(
            div().pt_4().flex().child(
                super::widgets::button(
                    "connections-web",
                    t("Manage in browser"),
                    theme::bg_button(),
                )
                .on_click(act(
                    handle,
                    Action::OpenUrl("https://discord.com/settings/connections".to_owned()),
                )),
            ),
        )
    }

    fn render_plugins(&self, handle: &Handle) -> Div {
        use crate::plugins::{Builtin, script_key};
        let plugin_row =
            |name: SharedString,
             about: SharedString,
             detail: Option<SharedString>,
             error: Option<SharedString>,
             on: bool,
             key: String,
             remove: Option<String>| {
                div()
                    .mt_2()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme::divider())
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap_2()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme::text_bright())
                                            .child(name),
                                    )
                                    .children(detail.map(|detail| {
                                        div()
                                            .text_xs()
                                            .text_color(theme::text_muted())
                                            .child(detail)
                                    })),
                            )
                            .child(div().text_sm().text_color(theme::text_muted()).child(about))
                            .children(error.map(|error| {
                                div().text_xs().text_color(theme::danger()).child(error)
                            })),
                    )
                    .children(remove.map(|file| {
                        super::widgets::button(
                            SharedString::from(format!("plugin-remove-{file}")),
                            t("Remove"),
                            theme::bg_button(),
                        )
                        .on_click(act(handle, Action::RemovePlugin(file)))
                    }))
                    .child(
                        div()
                            .id(SharedString::from(format!("plugin-switch-{key}")))
                            .cursor_pointer()
                            .child(switch(on))
                            .on_click(act(handle, Action::TogglePlugin(key))),
                    )
            };
        let mut page = div().child(section(t("Built-in plugins"))).child(
            div().text_sm().text_color(theme::text_muted()).child(t(
                "Plugins change how rustcord behaves. All of them start switched off.",
            )),
        ).child(
            div().mt_1().text_sm().text_color(theme::text_muted()).child(t(
                "No plugin can send messages or do anything else on Discord by itself. Plugins that only change what you see do not add risk for your account; the ones that do say so.",
            )),
        );
        for plugin in Builtin::ALL {
            page = page.child(plugin_row(
                plugin.name().into(),
                plugin.about().into(),
                None,
                plugin.risk().map(Into::into),
                self.settings.plugin(plugin),
                plugin.key().to_owned(),
                None,
            ));
        }
        page = page
            .child(section(t("Installed plugins")))
            .child(div().text_sm().text_color(theme::text_muted()).child(t(
                "A plugin is one .rhai file. It runs in a sandbox: it cannot reach files, the network or your account's token. Share a plugin by sending its file.",
            )));
        if self.scripts.list().is_empty() {
            page = page.child(
                div()
                    .pt_3()
                    .text_sm()
                    .text_color(theme::text_subtle())
                    .child(t("No plugins installed yet.")),
            );
        }
        for script in self.scripts.list() {
            let mut detail = String::new();
            if !script.version.is_empty() {
                detail.push_str(&script.version);
            }
            if !script.author.is_empty() {
                if !detail.is_empty() {
                    detail.push_str(" · ");
                }
                detail.push_str(&script.author);
            }
            let about = if script.about.is_empty() {
                script.file.clone()
            } else {
                script.about.clone()
            };
            page = page.child(plugin_row(
                script.name.clone().into(),
                about.into(),
                (!detail.is_empty()).then(|| detail.into()),
                script
                    .error
                    .clone()
                    .map(|error| fill(t("Stopped: {error}"), &[("error", &error)]).into()),
                script.enabled && script.error.is_none(),
                script_key(&script.file),
                Some(script.file.clone()),
            ));
        }
        page.children(self.plugin_error.clone().map(|error| {
            div()
                .pt_2()
                .text_sm()
                .text_color(theme::danger())
                .child(error)
        }))
        .child(
            div()
                .pt_4()
                .flex()
                .gap_2()
                .child(
                    super::widgets::button(
                        "plugin-install",
                        t("Install from file"),
                        theme::accent(),
                    )
                    .on_click(act(handle, Action::InstallPlugin)),
                )
                .child(
                    super::widgets::button(
                        "plugin-guide",
                        t("How to write a plugin"),
                        theme::bg_button(),
                    )
                    .on_click(act(
                        handle,
                        Action::OpenUrl(
                            "https://github.com/EmreSarikaya35/rustcord/blob/main/docs/plugins.md"
                                .to_owned(),
                        ),
                    )),
                ),
        )
    }

    fn render_accessibility_settings(&self, handle: &Handle) -> Div {
        let settings = &self.settings;
        div()
            .child(section(t("Motion")))
            .child(toggle(
                handle,
                t("Reduced motion"),
                t("Show menus, windows and pages at once instead of fading them in."),
                settings.reduce_motion,
                Setting::ReduceMotion,
            ))
            .child(section(t("Animated pictures")))
            .child(toggle(
                handle,
                t("Play GIFs automatically"),
                t("Play animated GIFs, stickers and pictures as they appear. When off, they stay still."),
                settings.play_gifs,
                Setting::PlayGifs,
            ))
            .child(section(t("Colors")))
            .child(toggle(
                handle,
                t("Role colors in names"),
                t("Draw names in the color of the person's highest role."),
                settings.role_colors,
                Setting::RoleColors,
            ))
            .child(section(t("Links")))
            .child(toggle(
                handle,
                t("Always underline links"),
                t("Make links stand out by more than their color."),
                settings.underline_links,
                Setting::UnderlineLinks,
            ))
    }

    fn render_chat_settings(&self, handle: &Handle) -> Div {
        let settings = &self.settings;
        div()
            .child(section(t("Display")))
            .child(toggle(
                handle,
                t("Show pictures and videos"),
                t("Show them under the message. When off, they are listed as files."),
                settings.show_media,
                Setting::ShowMedia,
            ))
            .child(toggle(
                handle,
                t("Show link previews"),
                t("Show a card for the web pages linked in a message."),
                settings.show_embeds,
                Setting::ShowEmbeds,
            ))
            .child(toggle(
                handle,
                t("Show reactions"),
                t("Show the emoji people reacted with under a message."),
                settings.show_reactions,
                Setting::ShowReactions,
            ))
            .child(toggle(
                handle,
                t("Always show spoilers"),
                t("Show hidden text without having to click it."),
                settings.spoilers_always,
                Setting::SpoilersAlways,
            ))
            .child(section(t("Typing")))
            .child(toggle(
                handle,
                t("Show when I am typing"),
                t("Let others see the typing indicator while you write."),
                settings.send_typing,
                Setting::SendTyping,
            ))
    }

    fn render_notification_settings(&self, handle: &Handle) -> Div {
        let settings = &self.settings;
        div()
            .child(section(t("Desktop")))
            .child(toggle(
                handle,
                t("Desktop notifications"),
                t("Show a notification for mentions and direct messages."),
                settings.desktop_notifications,
                Setting::DesktopNotifications,
            ))
            .child(toggle(
                handle,
                t("Show message text"),
                t("Put what was written in the notification. When off, only who wrote."),
                settings.notification_preview,
                Setting::NotificationPreview,
            ))
            .child(toggle(
                handle,
                t("Notification sound"),
                t("Play the system sound with each notification."),
                settings.notification_sound,
                Setting::NotificationSound,
            ))
            .child(toggle(
                handle,
                t("Sounds"),
                t("Play a sound when you mute, deafen, join or leave a call, and while a call rings."),
                settings.sounds,
                Setting::Sounds,
            ))
    }

    /// What the voice page says about push to talk and shared screens.
    fn render_video_settings(&self, handle: &Handle) -> Div {
        let settings = &self.settings;
        let talk_key = settings
            .keybinds
            .get(crate::keybinds::KeyAction::PushToTalk)
            .map(crate::keybinds::Chord::label);
        let mode_hint: SharedString = match (&talk_key, settings.push_to_talk) {
            (Some(key), true) => fill(
                t("Your microphone sends while {key} is held."),
                &[("key", &key)],
            )
            .into(),
            (Some(_), false) => t("Your microphone sends whenever you speak.").into(),
            (None, _) => t("Push to talk needs a key: give it one under Keybinds.").into(),
        };
        let mut modes = div().flex().flex_shrink_0().gap_2().child(choice(
            handle,
            t("Voice Activity"),
            !settings.push_to_talk,
            Action::SetPushToTalk(false),
        ));
        modes = modes.child(if talk_key.is_some() {
            choice(
                handle,
                t("Push to Talk"),
                settings.push_to_talk,
                Action::SetPushToTalk(true),
            )
        } else {
            choice(
                handle,
                t("Push to Talk"),
                false,
                Action::SettingsPage(SettingsTab::Keybinds),
            )
        });
        div()
            .child(section(t("Input mode")))
            .child(setting_row(t("Input mode"), mode_hint, modes))
            .child(section(t("Screen share")))
            .child(self.render_stream_quality(handle))
    }

    /// The choice of how sharp and how smooth a shared screen is sent.
    pub(super) fn render_stream_quality(&self, handle: &Handle) -> Div {
        let settings = &self.settings;
        let unlocked = settings.plugin(crate::plugins::Builtin::FakeNitro);
        let (height_now, rate_now) = crate::capture::allowed_quality(
            settings.screen_share_height,
            settings.screen_share_fps,
            unlocked,
        );
        // A quality above the free limits leads to the plugin that lifts
        // them while that is switched off.
        let quality = |label: SharedString, height: u16, fps: u8, selected: bool| {
            let open = crate::capture::allowed_quality(height, fps, unlocked) == (height, fps);
            choice(
                handle,
                label,
                selected,
                if open {
                    Action::SetScreenShare { height, fps }
                } else {
                    Action::SettingsPage(SettingsTab::Plugins)
                },
            )
            .when(!open, |choice| choice.opacity(0.45))
        };
        let resolution = |label: &'static str, height: u16| {
            quality(label.into(), height, rate_now, height_now == height)
        };
        let frames = |fps: u8| {
            quality(
                format!("{fps} FPS").into(),
                height_now,
                fps,
                rate_now == fps,
            )
        };
        div()
            .child(setting_row(
                t("Resolution"),
                if unlocked {
                    t("Sharper and smoother streams need a faster computer and connection.")
                } else {
                    t("1080p and above and 60 FPS open with the FakeNitro plugin.")
                },
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap_2()
                    .child(resolution("720p", 720))
                    .child(resolution("1080p", 1080))
                    .child(resolution("1440p", 1440))
                    .child(resolution(t("Source"), crate::capture::SOURCE_HEIGHT)),
            ))
            .child(setting_row(
                t("Frame rate"),
                "",
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap_2()
                    .child(frames(15))
                    .child(frames(30))
                    .child(frames(60)),
            ))
    }

    fn render_advanced_settings(&self, handle: &Handle) -> Div {
        div()
            .child(self.render_update_settings(handle))
            .child(section(t("Servers")))
            .child(toggle(
                handle,
                t("Save the server order to Discord"),
                t("When you drag servers into a new order, your Discord account remembers it and the official apps show it too. Switched off, the order stays on this computer."),
                self.settings.sync_guild_order,
                Setting::SyncGuildOrder,
            ))
            .child(section(t("Developer")))
            .child(toggle(
                handle,
                t("Developer mode"),
                t("Offer to copy the ids of servers, channels, people and messages in their menus."),
                self.settings.developer_mode,
                Setting::DeveloperMode,
            ))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_notification_change_names_only_what_it_changes() {
        assert_eq!(NotifyChange::Muted(false).patch(), json!({"muted": false}));
        // Muting also says "until turned off", so an old end time is dropped.
        assert_eq!(
            NotifyChange::Muted(true).patch(),
            json!({"muted": true, "mute_config": {"selected_time_window": -1, "end_time": null}})
        );
        assert_eq!(
            NotifyChange::Level(2).patch(),
            json!({"message_notifications": 2})
        );
        assert_eq!(
            NotifyChange::SuppressRoles(true).patch(),
            json!({"suppress_roles": true})
        );
        assert_eq!(
            NotifyChange::ChannelLevel(Id(101), 3).patch(),
            json!({"channel_overrides": {"101": {"message_notifications": 3}}})
        );
        assert_eq!(
            NotifyChange::ChannelMuted(Id(101), false).patch(),
            json!({"channel_overrides": {"101": {"muted": false}}})
        );
    }
}
