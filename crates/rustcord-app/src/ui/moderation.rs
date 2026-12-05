//! The parts of server management that are lists to read and change: who is
//! banned, the audit log, and what roles may do in one channel.

use chrono::Local;
use gpui_kit::prelude::*;
use gpui_kit::{Div, SharedString, div, px};
use rustcord_proto::Id;
use rustcord_proto::model::{ChannelKind, OverwriteKind};
use rustcord_proto::rest::AuditEntry;

use super::manage::ManageAction;
use super::rows::format_time;
use super::settings::{section, wide_dialog};
use super::widgets::{Handle, act, button};
use super::{Action, AppView};
use crate::backend::Manage;
use crate::i18n::{fill, t, tk};
use crate::theme;

/// What can be allowed or denied in a text channel, as Discord names it.
const TEXT_PERMISSIONS: [(&str, u8); 16] = [
    (tk("View channel"), 10),
    (tk("Manage channel"), 4),
    (tk("Manage permissions"), 28),
    (tk("Create invite"), 0),
    (tk("Send messages"), 11),
    (tk("Send messages in threads"), 38),
    (tk("Create public threads"), 35),
    (tk("Create private threads"), 36),
    (tk("Embed links"), 14),
    (tk("Attach files"), 15),
    (tk("Add reactions"), 6),
    (tk("Use external emoji"), 18),
    (tk("Mention @everyone"), 17),
    (tk("Manage messages"), 13),
    (tk("Manage threads"), 34),
    (tk("Read message history"), 16),
];

/// The same for a voice channel.
const VOICE_PERMISSIONS: [(&str, u8); 12] = [
    (tk("View channel"), 10),
    (tk("Manage channel"), 4),
    (tk("Manage permissions"), 28),
    (tk("Create invite"), 0),
    (tk("Connect"), 20),
    (tk("Speak"), 21),
    (tk("Video"), 9),
    (tk("Use voice activity"), 25),
    (tk("Priority speaker"), 8),
    (tk("Mute members"), 22),
    (tk("Deafen members"), 23),
    (tk("Move members"), 24),
];

/// What an audit log entry's number means, as the middle of a sentence
/// between who did it and what it was done to.
pub(crate) fn audit_verb(action: u16) -> &'static str {
    match action {
        1 => t("changed the server"),
        10 => t("created the channel"),
        11 => t("changed the channel"),
        12 => t("deleted a channel"),
        13 => t("added permissions in"),
        14 => t("changed permissions in"),
        15 => t("removed permissions in"),
        20 => "kicked",
        21 => t("pruned inactive members"),
        22 => "banned",
        23 => "unbanned",
        24 => "changed",
        25 => t("changed the roles of"),
        26 => t("moved members between voice channels"),
        27 => t("disconnected members from voice"),
        28 => t("added the bot"),
        30 => t("created the role"),
        31 => t("changed the role"),
        32 => t("deleted a role"),
        40 => t("created an invite"),
        41 => t("changed an invite"),
        42 => t("deleted an invite"),
        50 => t("created a webhook"),
        51 => t("changed a webhook"),
        52 => t("deleted a webhook"),
        60 => t("created an emoji"),
        61 => t("changed an emoji"),
        62 => t("deleted an emoji"),
        72 => t("deleted messages by"),
        73 => t("deleted many messages in"),
        74 => t("pinned a message by"),
        75 => t("unpinned a message by"),
        80 => t("added an integration"),
        81 => t("changed an integration"),
        82 => t("removed an integration"),
        83 => t("started a stage"),
        84 => t("changed a stage"),
        85 => t("ended a stage"),
        90 => t("created a sticker"),
        91 => t("changed a sticker"),
        92 => t("deleted a sticker"),
        100 => t("created an event"),
        101 => t("changed an event"),
        102 => t("cancelled an event"),
        110 => t("created the thread"),
        111 => t("changed the thread"),
        112 => t("deleted a thread"),
        121 => t("changed command permissions"),
        140 => t("created an AutoMod rule"),
        141 => t("changed an AutoMod rule"),
        142 => t("deleted an AutoMod rule"),
        143 => t("had AutoMod block a message by"),
        _ => t("did something this client has no name for"),
    }
}

/// Where a permission bit stands in a channel: -1 denied, 1 allowed, 0 left
/// to the roles.
pub(crate) fn overwrite_state(allow: u64, deny: u64, bit: u8) -> i8 {
    let mask = 1u64 << bit;
    if deny & mask != 0 {
        -1
    } else {
        i8::from(allow & mask != 0)
    }
}

/// Moves a permission bit to a state, keeping allow and deny apart.
pub(crate) fn set_overwrite_state(form: &mut (u64, u64), bit: u8, state: i8) {
    let mask = 1u64 << bit;
    form.0 &= !mask;
    form.1 &= !mask;
    match state {
        1 => form.0 |= mask,
        -1 => form.1 |= mask,
        _ => {}
    }
}

impl AppView {
    fn guild_name(&self, guild: Id) -> SharedString {
        self.store
            .guild(guild)
            .map(|guild| guild.name.clone())
            .unwrap_or_default()
            .into()
    }

    fn done(handle: &Handle) -> impl IntoElement + use<> {
        let handle = handle.clone();
        button("list-done", t("Done"), theme::bg_selected()).on_click(move |_, _, cx| {
            let _ = handle.update(cx, |this, cx| this.close_overlay(cx));
        })
    }

    fn note(text: impl Into<SharedString>) -> Div {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(theme::text_muted())
            .child(text.into())
    }

    pub(super) fn render_bans(&self, handle: &Handle, guild: Id) -> Div {
        let mut list = div()
            .id("ban-list")
            .h(px(400.0))
            .mt_4()
            .flex()
            .flex_col()
            .overflow_y_scroll();
        match &self.bans {
            None => list = list.child(Self::note(t("Loading…"))),
            Some(Err(error)) => list = list.child(Self::note(error.clone())),
            Some(Ok(bans)) if bans.is_empty() => {
                list = list.child(Self::note(t("Nobody is banned from this server.")));
            }
            Some(Ok(bans)) => {
                for ban in bans {
                    let user = ban.user.id;
                    let reason = ban
                        .reason
                        .clone()
                        .filter(|reason| !reason.is_empty())
                        .unwrap_or_else(|| t("No reason given").to_owned());
                    list = list.child(
                        div()
                            .py_2()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_3()
                            .border_b_1()
                            .border_color(theme::divider())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .flex()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_color(theme::text_bright())
                                                    .child(ban.user.display_name().to_owned()),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(theme::text_muted())
                                                    .child(ban.user.username.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme::text_muted())
                                            .child(reason),
                                    ),
                            )
                            .child(
                                button(("unban", user.0), t("Unban"), theme::bg_selected())
                                    .on_click(act(
                                        handle,
                                        Action::Manage(ManageAction::Do(Manage::Unban {
                                            guild,
                                            user,
                                        })),
                                    )),
                            ),
                    );
                }
            }
        }
        wide_dialog(handle, t("Bans"), self.guild_name(guild))
            .child(list)
            .child(div().pt_4().flex().justify_end().child(Self::done(handle)))
            .into()
    }

    /// What an audit entry was done to, named as well as it can be.
    fn audit_target(&self, guild: Id, entry: &AuditEntry) -> String {
        if let Some(user) = &entry.target_user {
            return user.display_name().to_owned();
        }
        let Some(target) = entry.target_id else {
            return String::new();
        };
        if let Some(channel) = self.store.channel(target) {
            return format!("#{}", channel.name.clone().unwrap_or_default());
        }
        if let Some(role) = self.store.role(guild, target) {
            return format!("@{}", role.name.trim_start_matches('@'));
        }
        String::new()
    }

    pub(super) fn render_audit_log(&self, handle: &Handle, guild: Id) -> Div {
        let mut list = div()
            .id("audit-list")
            .h(px(440.0))
            .mt_4()
            .flex()
            .flex_col()
            .overflow_y_scroll();
        match &self.audit_log {
            None => list = list.child(Self::note(t("Loading…"))),
            Some(Err(error)) => list = list.child(Self::note(error.clone())),
            Some(Ok(entries)) if entries.is_empty() => {
                list = list.child(Self::note(t("Nothing has been logged yet.")));
            }
            Some(Ok(entries)) => {
                let today = Local::now().date_naive();
                for entry in entries {
                    let actor = entry
                        .user
                        .as_ref()
                        .map_or(t("Someone"), |user| user.display_name())
                        .to_owned();
                    let target = self.audit_target(guild, entry);
                    let when = format_time(entry.id.timestamp_ms(), today, self.settings.clock12);
                    list = list.child(
                        div()
                            .py_2()
                            .flex()
                            .flex_shrink_0()
                            .flex_col()
                            .border_b_1()
                            .border_color(theme::divider())
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(div().text_color(theme::text_bright()).child(actor))
                                    .child(div().child(audit_verb(entry.action)))
                                    .child(div().text_color(theme::text_bright()).child(target)),
                            )
                            .child(div().text_xs().text_color(theme::text_muted()).child(
                                match entry.reason.as_deref() {
                                    Some(reason) if !reason.is_empty() => fill(
                                        t("{when} · Reason: {reason}"),
                                        &[("when", &when), ("reason", &reason)],
                                    ),
                                    _ => when,
                                },
                            )),
                    );
                }
            }
        }
        wide_dialog(handle, t("Audit Log"), self.guild_name(guild))
            .child(list)
            .child(div().pt_4().flex().justify_end().child(Self::done(handle)))
            .into()
    }

    /// Roles (and members with an exception) on the left; on the right what
    /// the chosen one is allowed, denied or left alone in this channel.
    pub(super) fn render_channel_permissions(
        &self,
        handle: &Handle,
        channel_id: Id,
        chosen: Option<Id>,
    ) -> Div {
        let manage = |action: ManageAction| Action::Manage(action);
        let Some(channel) = self.store.channel(channel_id) else {
            return div();
        };
        let Some(guild) = channel.guild_id else {
            return div();
        };
        let overwrites = &channel.permission_overwrites;
        let has_overwrite = |id: Id| overwrites.iter().any(|o| o.id == id);

        // `@everyone` first, then the roles from the top, then members.
        let mut targets: Vec<(Id, String, bool)> = Vec::new();
        let roles = self.store.roles_for_editing(guild);
        if let Some((everyone, _)) = roles.iter().find(|(role, _)| role.id == guild) {
            targets.push((everyone.id, everyone.name.clone(), true));
        }
        for (role, editable) in &roles {
            if role.id != guild {
                targets.push((role.id, role.name.clone(), *editable));
            }
        }
        for overwrite in overwrites {
            if overwrite.kind == OverwriteKind::Member {
                let name = self
                    .store
                    .display_name(Some(guild), overwrite.id)
                    .unwrap_or(t("A member"))
                    .to_owned();
                targets.push((overwrite.id, name, true));
            }
        }

        let mut list = div()
            .id("overwrite-list")
            .w(px(200.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .overflow_y_scroll();
        for (id, name, editable) in &targets {
            let (id, editable) = (*id, *editable);
            list = list.child(
                div()
                    .id(("overwrite", id.0))
                    .h(px(32.0))
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .text_sm()
                    .when(chosen == Some(id), |row| {
                        row.bg(theme::bg_selected())
                            .text_color(theme::text_bright())
                    })
                    .when(editable, |row| {
                        row.cursor_pointer()
                            .hover(|style| style.bg(theme::bg_hover()))
                            .on_click(act(
                                handle,
                                manage(ManageAction::ChannelPermissions {
                                    channel: channel_id,
                                    target: Some(id),
                                }),
                            ))
                    })
                    .when(!editable, |row| row.opacity(0.45))
                    .child(div().flex_1().truncate().child(name.clone()))
                    // A dot marks who already has an exception here.
                    .when(has_overwrite(id), |row| {
                        row.child(
                            div()
                                .size(px(8.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(theme::accent()),
                        )
                    }),
            );
        }

        let permissions: &[(&'static str, u8)] = if channel.kind.is_voice() {
            &VOICE_PERMISSIONS
        } else {
            &TEXT_PERMISSIONS
        };
        let pane = match chosen.filter(|id| targets.iter().any(|(target, ..)| target == id)) {
            None => Self::note(t("Choose a role to change what it may do in this channel."))
                .into_any_element(),
            Some(_) => {
                let (allow, deny) = self.overwrite_form;
                let mut pane = div()
                    .id("overwrite-pane")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .child(section(t("✕ DENY   / LEAVE TO THE ROLES   ✓ ALLOW")).pt_0());
                for (name, bit) in permissions {
                    let name = t(name);
                    let state = overwrite_state(allow, deny, *bit);
                    let cell = |label: &'static str, value: i8, color: gpui_kit::Rgba| {
                        div()
                            .id((label, usize::from(*bit)))
                            .w(px(34.0))
                            .h(px(28.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_sm()
                            .when(state == value, |cell| {
                                cell.bg(color).text_color(theme::on_color())
                            })
                            .when(state != value, |cell| {
                                cell.bg(theme::bg_sidebar())
                                    .hover(|style| style.bg(theme::bg_hover()))
                            })
                            .child(label)
                            .on_click(act(
                                handle,
                                manage(ManageAction::Overwrite {
                                    bit: *bit,
                                    state: value,
                                }),
                            ))
                    };
                    pane = pane.child(
                        div()
                            .py_1()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .child(div().flex_1().child(name))
                            .child(
                                div()
                                    .flex()
                                    .rounded_md()
                                    .overflow_hidden()
                                    .child(cell("✕", -1, theme::danger()))
                                    .child(cell("/", 0, theme::offline()))
                                    .child(cell("✓", 1, theme::online())),
                            ),
                    );
                }
                pane.into_any_element()
            }
        };

        let subject: SharedString =
            if matches!(channel.kind, ChannelKind::GuildCategory) || channel.kind.is_voice() {
                channel.name.clone().unwrap_or_default().into()
            } else {
                format!("#{}", channel.name.clone().unwrap_or_default()).into()
            };
        let mut right = div().flex().gap_2();
        if let Some(target) = chosen {
            if has_overwrite(target) {
                right = right.child(
                    button(
                        "overwrite-clear",
                        t("Remove exception"),
                        theme::bg_selected(),
                    )
                    .on_click(act(
                        handle,
                        manage(ManageAction::Do(Manage::ClearOverwrite {
                            channel: channel_id,
                            target,
                        })),
                    )),
                );
            }
            right = right.child(
                button("overwrite-save", t("Save"), theme::accent()).on_click(act(
                    handle,
                    manage(ManageAction::SaveOverwrite {
                        channel: channel_id,
                        target,
                    }),
                )),
            );
        }
        wide_dialog(handle, t("Channel Permissions"), subject)
            .child(
                div()
                    .pt_4()
                    .flex()
                    .gap_4()
                    .h(px(440.0))
                    .child(list)
                    .child(pane),
            )
            .child(
                div()
                    .pt_4()
                    .flex()
                    .justify_end()
                    .child(right.child(Self::done(handle))),
            )
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_permission_is_allowed_denied_or_left_alone() {
        let mut form = (0u64, 0u64);
        assert_eq!(overwrite_state(form.0, form.1, 10), 0);
        set_overwrite_state(&mut form, 10, 1);
        assert_eq!(form, (1 << 10, 0));
        // Denying takes the permission out of what is allowed.
        set_overwrite_state(&mut form, 10, -1);
        assert_eq!(form, (0, 1 << 10));
        assert_eq!(overwrite_state(form.0, form.1, 10), -1);
        set_overwrite_state(&mut form, 11, 1);
        set_overwrite_state(&mut form, 10, 0);
        assert_eq!(form, (1 << 11, 0));
        // High bits such as "send messages in threads" fit.
        set_overwrite_state(&mut form, 40, -1);
        assert_eq!(overwrite_state(form.0, form.1, 40), -1);
    }

    #[test]
    fn audit_actions_have_words() {
        assert_eq!(audit_verb(22), "banned");
        assert_eq!(audit_verb(25), "changed the roles of");
        assert!(audit_verb(9999).contains("no name"));
    }
}
