//! Direct conversations and the user's own presence: the menu of a
//! conversation, groups, private notes and the custom status.

use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, FontWeight, SharedString, Window, div, px};
use rustcord_proto::Id;
use rustcord_proto::gateway::Outgoing;
use rustcord_proto::model::{Channel, ChannelKind, User};
use rustcord_proto::status::CustomStatus;

use super::settings::dialog;
use super::widgets::{Handle, act, avatar, button, icon};
use super::{Action, AppView, MenuItem, Overlay, dm_name};
use crate::backend::Command;
use crate::cdn;
use crate::i18n::{fill, t, tk};
use crate::icons::Icon;
use crate::theme;

/// Most people a group conversation holds, the user included.
const GROUP_LIMIT: usize = 10;

/// A question answered by typing one line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Prompt {
    /// The private note about a user.
    Note(Id),
    /// The name of a group conversation.
    GroupName(Id),
    CustomStatus,
}

/// When a custom status clears itself, in the order offered.
const CLEAR_AFTER: [&str; 5] = [
    tk("Today"),
    tk("4 hours"),
    tk("1 hour"),
    tk("30 minutes"),
    tk("Don't clear"),
];

/// The lengths a mute is offered for, in seconds.
const MUTE_FOR: [(&str, Option<u32>); 6] = [
    (tk("For 15 minutes"), Some(900)),
    (tk("For 1 hour"), Some(3600)),
    (tk("For 3 hours"), Some(10_800)),
    (tk("For 8 hours"), Some(28_800)),
    (tk("For 24 hours"), Some(86_400)),
    (tk("Until I turn it back on"), None),
];

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// The moment the choice at `index` of [`CLEAR_AFTER`] stands for; 0 for never.
fn clear_at(index: u8, now: u64) -> u64 {
    const HOUR: u64 = 3_600_000;
    match index {
        0 => {
            use chrono::{Local, TimeZone};
            let tomorrow = Local::now().date_naive().succ_opt();
            tomorrow
                .and_then(|day| day.and_hms_opt(0, 0, 0))
                .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
                .map_or(now + 24 * HOUR, |midnight| {
                    midnight.timestamp_millis().max(0) as u64
                })
        }
        1 => now + 4 * HOUR,
        2 => now + HOUR,
        3 => now + HOUR / 2,
        _ => 0,
    }
}

impl AppView {
    /// The custom status in effect, if any.
    pub(super) fn custom_status(&self) -> Option<&CustomStatus> {
        self.store
            .status_settings()?
            .custom
            .as_ref()
            .filter(|custom| !custom.is_expired(now_ms()))
            .filter(|custom| !custom.text.is_empty() || custom.emoji_name.is_some())
    }

    /// The custom status as one line: its emoji, then its text.
    pub(super) fn custom_status_line(&self) -> Option<SharedString> {
        let custom = self.custom_status()?;
        let emoji = custom
            .emoji_name
            .as_deref()
            .filter(|_| custom.emoji_id.is_none());
        Some(match emoji {
            Some(emoji) if custom.text.is_empty() => emoji.to_owned().into(),
            Some(emoji) => format!("{emoji} {}", custom.text).into(),
            None => custom.text.clone().into(),
        })
    }

    /// Tells Discord the status and custom status this session shows.
    pub(super) fn send_presence(&self) {
        let custom = self
            .custom_status()
            .map(|custom| (custom.text.clone(), custom.emoji_name.clone()));
        let listening = self
            .listening
            .clone()
            .filter(|_| self.settings.share_listening);
        self.command(Command::Gateway(Outgoing::UpdatePresence {
            status: self.store.status(),
            afk: false,
            custom,
            listening,
        }));
    }

    /// Changes the status settings and tells Discord. They are saved in the
    /// account only when they were read from it in a shape this client
    /// knows; otherwise the change lasts for this session.
    fn change_status(&mut self, change: impl FnOnce(&mut rustcord_proto::status::StatusSettings)) {
        let mut settings = self.store.status_settings().cloned().unwrap_or_default();
        let understood = settings.is_understood();
        change(&mut settings);
        self.store.set_status_settings(settings.clone());
        if understood {
            self.command(Command::SaveStatus(settings));
        }
        self.send_presence();
    }

    /// Goes online, idle, do not disturb or invisible.
    pub(super) fn set_status(&mut self, status: rustcord_proto::model::Status) {
        self.store
            .apply(&rustcord_proto::gateway::Event::SessionsReplace(status));
        self.change_status(|settings| settings.status = Some(status.as_str().to_owned()));
    }

    pub(super) fn clear_custom_status(&mut self) {
        self.change_status(|settings| settings.custom = None);
    }

    /// The private note about a user; asks Discord for it the first time.
    pub(super) fn note_of(&mut self, user: Id) -> Option<SharedString> {
        if self.notes_asked.insert(user) {
            self.command(Command::FetchNote(user));
        }
        self.notes
            .get(&user)
            .filter(|note| !note.is_empty())
            .cloned()
            .map(Into::into)
    }

    /// The menu of a direct conversation or a group.
    pub(super) fn dm_menu(&self, channel: &Channel) -> Vec<MenuItem> {
        let id = channel.id;
        let group = channel.kind == ChannelKind::GroupDm;
        let muted = self.store.is_muted(id);
        let mut items = Vec::new();
        if self.store.is_unread(id) {
            items.push(
                MenuItem::new(t("Mark as read"), Action::MarkChannelRead(id)).icon(Icon::Check),
            );
        }
        if group {
            items.push(
                MenuItem::new(t("Add friends to group"), Action::OpenGroupPicker(Some(id)))
                    .icon(Icon::UserPlus),
            );
            items.push(
                MenuItem::new(
                    t("Change group name"),
                    Action::AskPrompt(Prompt::GroupName(id)),
                )
                .icon(Icon::Edit),
            );
        } else if let Some(other) = channel.recipients.first() {
            items.push(
                MenuItem::new(t("Profile"), Action::ShowOverlayProfile(other.id))
                    .icon(Icon::UserCircle),
            );
            items.push(MenuItem::new(t("Call"), Action::Call(id)).icon(Icon::Phone));
            items.push(
                MenuItem::new(
                    if self.notes.get(&other.id).is_some_and(|n| !n.is_empty()) {
                        t("Edit note")
                    } else {
                        t("Add note")
                    },
                    Action::AskPrompt(Prompt::Note(other.id)),
                )
                .icon(Icon::Edit),
            );
            items.push(
                MenuItem::new(t("Create group DM"), Action::OpenGroupPicker(Some(id)))
                    .icon(Icon::UserPlus),
            );
        }
        items.push(
            MenuItem::new(
                if muted {
                    t("Unmute conversation")
                } else {
                    t("Mute conversation")
                },
                Action::SetMuted {
                    guild: None,
                    channel: Some(id),
                    muted: !muted,
                },
            )
            .icon(if muted { Icon::Bell } else { Icon::BellOff }),
        );
        items.push(
            MenuItem::new(
                t("Copy channel ID"),
                Action::CopyText(id.to_string().into()),
            )
            .icon(Icon::IdCard),
        );
        items.push(if group {
            MenuItem::new(t("Leave group"), Action::AskLeaveGroup(id))
                .icon(Icon::Logout)
                .danger()
        } else {
            MenuItem::new(t("Close DM"), Action::CloseDm(id)).icon(Icon::Close)
        });
        items
    }

    /// Opens the one-line dialog for `prompt`, filled with what is there now.
    pub(super) fn ask(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        let (placeholder, value) = match prompt {
            Prompt::Note(user) => {
                if self.notes_asked.insert(user) {
                    self.command(Command::FetchNote(user));
                }
                (
                    t("Click to add a note"),
                    self.notes.get(&user).cloned().unwrap_or_default(),
                )
            }
            Prompt::GroupName(channel) => (
                t("Group name"),
                self.store
                    .channel(channel)
                    .and_then(|channel| channel.name.clone())
                    .unwrap_or_default(),
            ),
            Prompt::CustomStatus => {
                self.status_clear = 0;
                (
                    t("What's on your mind?"),
                    self.custom_status_line()
                        .map(|line| line.to_string())
                        .unwrap_or_default(),
                )
            }
        };
        self.prompt_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value("", window, cx);
            if !value.is_empty() {
                input.insert(value, window, cx);
            }
            input.focus(window, cx);
        });
        self.overlay = Some(Overlay::Prompt(prompt));
    }

    /// Saves what was typed into the dialog for `prompt`.
    pub(super) fn save_prompt(&mut self, prompt: Prompt, cx: &mut Context<Self>) {
        let text = self.prompt_input.read(cx).value().trim().to_owned();
        match prompt {
            Prompt::Note(user) => {
                let note: String = text.chars().take(256).collect();
                self.notes.insert(user, note.clone());
                self.command(Command::SetNote { user, note });
            }
            Prompt::GroupName(channel) => {
                let name: String = text.chars().take(100).collect();
                self.command(Command::RenameGroup { channel, name });
            }
            Prompt::CustomStatus if text.is_empty() => self.clear_custom_status(),
            Prompt::CustomStatus => {
                let now = now_ms();
                let text: String = text.chars().take(128).collect();
                let custom = CustomStatus::new(text, None, clear_at(self.status_clear, now), now);
                self.change_status(|settings| settings.custom = Some(custom));
            }
        }
    }

    pub(super) fn render_prompt(&self, handle: &Handle, prompt: Prompt) -> Div {
        let (title, subject, hint): (&'static str, SharedString, &'static str) = match prompt {
            Prompt::Note(user) => (
                t("Note"),
                self.store
                    .display_name(None, user)
                    .unwrap_or_default()
                    .to_owned()
                    .into(),
                t("Only you can see this note."),
            ),
            Prompt::GroupName(channel) => (
                t("Change Group Name"),
                self.store
                    .channel(channel)
                    .map(dm_name)
                    .unwrap_or_default()
                    .into(),
                t("Everyone in the group sees the new name. Leave it empty to remove it."),
            ),
            Prompt::CustomStatus => (
                t("Set a custom status"),
                SharedString::default(),
                t("Shown under your name to everyone who can see you."),
            ),
        };
        let mut body = dialog(handle, title, subject)
            .child(
                div()
                    .pt_2()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(hint),
            )
            .child(div().pt_3().child(Input::new(&self.prompt_input)));
        if prompt == Prompt::CustomStatus {
            let chosen = self.status_clear;
            body = body
                .child(
                    div()
                        .pt_4()
                        .pb_2()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::text_muted())
                        .child(t("CLEAR AFTER")),
                )
                .child(div().flex().flex_wrap().gap_2().children(
                    CLEAR_AFTER.iter().enumerate().map(|(index, label)| {
                        let on = usize::from(chosen) == index;
                        div()
                            .id(("clear-after", index))
                            .h(px(32.0))
                            .px_3()
                            .flex()
                            .items_center()
                            .rounded_lg()
                            .cursor_pointer()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .border_1()
                            .border_color(if on {
                                theme::accent()
                            } else {
                                theme::divider()
                            })
                            .bg(if on {
                                theme::mention_bg()
                            } else {
                                theme::bg_button()
                            })
                            .text_color(theme::text_bright())
                            .child(t(label))
                            .on_click(act(handle, Action::StatusClearAfter(index as u8)))
                    }),
                ));
        }
        let clear = (prompt == Prompt::CustomStatus && self.custom_status().is_some()).then(|| {
            button("prompt-clear", t("Clear Status"), theme::bg_selected())
                .on_click(act(handle, Action::ClearCustomStatus))
        });
        let body = body.child(
            div()
                .pt_4()
                .flex()
                .items_center()
                .gap_2()
                .children(clear)
                .child(div().flex_1())
                .child(
                    button("prompt-cancel", t("Cancel"), theme::bg_selected()).on_click({
                        let handle = handle.clone();
                        move |_, _, cx| {
                            let _ = handle.update(cx, |this, cx| this.close_overlay(cx));
                        }
                    }),
                )
                .child(
                    button("prompt-save", t("Save"), theme::accent())
                        .on_click(act(handle, Action::SavePrompt(prompt))),
                ),
        );
        body.into()
    }

    /// Asks for how long to mute a server (`channel` is none) or a channel.
    pub(super) fn render_mute_dialog(
        &self,
        handle: &Handle,
        guild: Option<Id>,
        channel: Option<Id>,
    ) -> Div {
        let subject: SharedString = match channel.and_then(|id| self.store.channel(id)) {
            Some(channel) if channel.kind.is_private() => dm_name(channel).into(),
            Some(channel) => format!("#{}", channel.name.as_deref().unwrap_or_default()).into(),
            None => guild
                .and_then(|id| self.store.guild(id))
                .map(|guild| guild.name.clone())
                .unwrap_or_default()
                .into(),
        };
        let mut body = dialog(handle, t("Mute for how long?"), subject).child(div().pt_2());
        for (index, (label, seconds)) in MUTE_FOR.iter().enumerate() {
            body = body.child(
                div()
                    .id(("mute-for", index))
                    .h(px(40.0))
                    .px_3()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(theme::text_bright())
                    .hover(|style| style.bg(theme::bg_hover()))
                    .child(t(label))
                    .on_click(act(
                        handle,
                        Action::MuteFor {
                            guild,
                            channel,
                            seconds: *seconds,
                        },
                    )),
            );
        }
        body.into()
    }

    /// Friends who can still be added to the conversation `channel` (or to
    /// a new one), filtered by what is typed.
    fn group_candidates(&self, channel: Option<Id>, query: &str) -> Vec<User> {
        let already: Vec<Id> = channel
            .and_then(|id| self.store.channel(id))
            .map(|channel| channel.recipients.iter().map(|user| user.id).collect())
            .unwrap_or_default();
        let query = query.trim().to_lowercase();
        let mut friends: Vec<User> = self
            .store
            .relationships()
            .iter()
            .filter(|relationship| relationship.kind == 1)
            .filter_map(|relationship| {
                relationship
                    .user
                    .clone()
                    .or_else(|| self.store.user(relationship.id).cloned())
            })
            .filter(|user| !already.contains(&user.id))
            .filter(|user| {
                query.is_empty()
                    || user.display_name().to_lowercase().contains(&query)
                    || user.username.to_lowercase().contains(&query)
            })
            .collect();
        friends.sort_by_key(|user| user.display_name().to_lowercase());
        friends
    }

    /// How many more people fit into the conversation being put together.
    fn group_room(&self, channel: Option<Id>) -> usize {
        let there = channel
            .and_then(|id| self.store.channel(id))
            .map_or(0, |channel| channel.recipients.len());
        (GROUP_LIMIT - 1).saturating_sub(there + self.picked.len())
    }

    pub(super) fn toggle_pick(&mut self, channel: Option<Id>, user: Id) {
        if let Some(index) = self.picked.iter().position(|picked| *picked == user) {
            self.picked.remove(index);
        } else if self.group_room(channel) > 0 {
            self.picked.push(user);
        }
    }

    /// Starts the conversation that was put together, or adds the chosen
    /// friends to the group it was opened for.
    pub(super) fn confirm_group(&mut self, channel: Option<Id>) {
        let picked = std::mem::take(&mut self.picked);
        if picked.is_empty() {
            return;
        }
        let existing = channel.and_then(|id| self.store.channel(id));
        match existing {
            Some(group) if group.kind == ChannelKind::GroupDm => {
                self.command(Command::AddRecipients {
                    channel: group.id,
                    users: picked,
                });
            }
            // Adding someone to a conversation of two starts a new group.
            Some(direct) => {
                let mut users: Vec<Id> = direct.recipients.iter().map(|user| user.id).collect();
                users.extend(picked);
                self.command(Command::CreateGroup(users));
            }
            None if picked.len() == 1 => self.command(Command::OpenDm(picked[0])),
            None => self.command(Command::CreateGroup(picked)),
        }
    }

    pub(super) fn render_group_picker(
        &mut self,
        handle: &Handle,
        channel: Option<Id>,
        cx: &mut Context<Self>,
    ) -> Div {
        let query = self.prompt_input.read(cx).value().to_string();
        let friends = self.group_candidates(channel, &query);
        let room = self.group_room(channel);
        let cdn_base = self.endpoints.cdn.clone();
        let adding = channel
            .and_then(|id| self.store.channel(id))
            .is_some_and(|channel| channel.kind == ChannelKind::GroupDm);
        let subject: SharedString = if room == 0 {
            t("This group is full.").into()
        } else {
            fill(t("You can add {count} more friends."), &[("count", &room)]).into()
        };

        let mut list = div()
            .id("group-friends")
            .mt_3()
            .h(px(260.0))
            .flex()
            .flex_col()
            .overflow_y_scroll();
        if friends.is_empty() {
            list = list.child(
                div()
                    .pt_8()
                    .flex()
                    .justify_center()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child(t("No friends found that are not already in this DM.")),
            );
        }
        for friend in friends {
            let id = friend.id;
            let chosen = self.picked.contains(&id);
            let image = cdn::avatar(&cdn_base, &friend, 32)
                .as_deref()
                .and_then(|url| self.image(url, 64, 64));
            list = list.child(
                div()
                    .id(("group-friend", id.0))
                    .h(px(44.0))
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::bg_hover()))
                    .child(avatar(image, friend.display_name(), id.0, 32.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::text_bright())
                                    .child(friend.display_name().to_owned()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .text_color(theme::text_muted())
                                    .child(friend.username.clone()),
                            ),
                    )
                    .child(
                        div()
                            .size(px(20.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(if chosen {
                                theme::accent()
                            } else {
                                theme::text_muted()
                            })
                            .when(chosen, |tick| {
                                tick.bg(theme::accent()).child(icon(
                                    Icon::Check,
                                    14.0,
                                    gpui_kit::white(),
                                ))
                            }),
                    )
                    .on_click(act(handle, Action::TogglePick { channel, user: id })),
            );
        }

        let ready = !self.picked.is_empty();
        let confirm = button(
            "group-confirm",
            if adding { t("Add") } else { t("Create DM") },
            theme::accent(),
        )
        .w_full()
        .justify_center()
        .when(!ready, |confirm| confirm.opacity(0.5))
        .when(ready, |confirm| {
            confirm.on_click(act(handle, Action::ConfirmGroup(channel)))
        });
        dialog(handle, t("Select Friends"), subject)
            .child(div().pt_3().child(Input::new(&self.prompt_input)))
            .child(list)
            .child(div().pt_4().child(confirm))
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_clears_at_the_time_chosen() {
        let now = 1_800_000_000_000;
        assert_eq!(clear_at(4, now), 0);
        assert_eq!(clear_at(2, now), now + 3_600_000);
        assert_eq!(clear_at(3, now), now + 1_800_000);
        assert_eq!(clear_at(1, now), now + 4 * 3_600_000);
        // "Today" ends at the coming local midnight, at most a day away.
        let today = clear_at(0, now_ms());
        assert!(today > now_ms() && today <= now_ms() + 24 * 3_600_000);
    }
}
