//! Managing a server: its channels, its invites and its members. Everything
//! here is offered only when the user is known to have the permission for it.

use chrono::{DateTime, Local, Utc};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Entity, SharedString, Window, div, px};
use rustcord_proto::Id;
use rustcord_proto::model::{Channel, ChannelKind, Permissions};
use serde_json::json;

use super::settings::{choice, dialog, section, setting_row, switch, wide_dialog};
use super::widgets::{Handle, act, button};
use super::{Action, AppView, MenuItem, Overlay};
use crate::backend::{Command, Manage};
use crate::i18n::{fill, t, tk};
use crate::theme;

/// The slow mode steps Discord offers, in seconds.
const SLOWMODES: [u32; 13] = [0, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 21600];
/// The timeouts Discord offers, in seconds.
const TIMEOUTS: [u32; 6] = [60, 300, 600, 3600, 86_400, 604_800];
/// How many people a voice channel can be limited to, as Discord offers.
const USER_LIMITS: [u32; 7] = [0, 2, 5, 10, 25, 50, 99];

/// The role colors Discord offers; 0 is "no color".
const ROLE_COLORS: [u32; 19] = [
    0, 0x1abc9c, 0x2ecc71, 0x3498db, 0x9b59b6, 0xe91e63, 0xf1c40f, 0xe67e22, 0xe74c3c, 0x95a5a6,
    0x11806a, 0x1f8b4c, 0x206694, 0x71368a, 0xad1457, 0xc27c0e, 0xa84300, 0x992d22, 0x607d8b,
];

/// The permissions a role can carry, as Discord groups and names them.
const ROLE_PERMISSIONS: [(&str, &[(&str, u8)]); 5] = [
    (
        tk("GENERAL"),
        &[
            (tk("View channels"), 10),
            (tk("Manage channels"), 4),
            (tk("Manage roles"), 28),
            (tk("Manage expressions"), 30),
            (tk("View audit log"), 7),
            (tk("Manage webhooks"), 29),
            (tk("Manage server"), 5),
        ],
    ),
    (
        tk("MEMBERSHIP"),
        &[
            (tk("Create invite"), 0),
            (tk("Change nickname"), 26),
            (tk("Manage nicknames"), 27),
            (tk("Kick members"), 1),
            (tk("Ban members"), 2),
            (tk("Timeout members"), 40),
        ],
    ),
    (
        tk("TEXT"),
        &[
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
            (tk("Use application commands"), 31),
        ],
    ),
    (
        tk("VOICE"),
        &[
            (tk("Connect"), 20),
            (tk("Speak"), 21),
            (tk("Video"), 9),
            (tk("Use voice activity"), 25),
            (tk("Priority speaker"), 8),
            (tk("Mute members"), 22),
            (tk("Deafen members"), 23),
            (tk("Move members"), 24),
        ],
    ),
    (tk("ADVANCED"), &[(tk("Administrator"), 3)]),
];

/// What the role editor is set to besides the name.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RoleForm {
    color: u32,
    hoist: bool,
    mentionable: bool,
    permissions: u64,
}

/// What a channel dialog is set to besides its text boxes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ManageForm {
    slowmode: u32,
    nsfw: bool,
    user_limit: u32,
    kind: ChannelKind,
}

impl Default for ManageForm {
    fn default() -> Self {
        Self {
            slowmode: 0,
            nsfw: false,
            user_limit: 0,
            kind: ChannelKind::GuildText,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum ManageAction {
    EditChannel(Id),
    SaveChannel(Id),
    Slowmode(u32),
    UserLimit(u32),
    ToggleNsfw,
    NewChannel {
        guild: Id,
        parent: Option<Id>,
    },
    NewKind(ChannelKind),
    SaveNewChannel {
        guild: Id,
        parent: Option<Id>,
    },
    AskDeleteChannel(Id),
    EditGuild(Id),
    SaveGuild(Id),
    Member {
        guild: Id,
        user: Id,
    },
    SaveMemberNick {
        guild: Id,
        user: Id,
    },
    /// Times a member out for so many seconds; `None` ends the timeout.
    Timeout {
        guild: Id,
        user: Id,
        seconds: Option<u32>,
    },
    NewGuild,
    SaveNewGuild,
    Bans(Id),
    AuditLog(Id),
    /// Opens what roles may do in a channel, on one of them if given.
    ChannelPermissions {
        channel: Id,
        target: Option<Id>,
    },
    /// Moves one permission bit to denied (-1), left alone (0) or allowed.
    Overwrite {
        bit: u8,
        state: i8,
    },
    SaveOverwrite {
        channel: Id,
        target: Id,
    },
    PickIcon(Id),
    /// Opens the roles of a server, on one of them if given.
    Roles {
        guild: Id,
        role: Option<Id>,
    },
    RoleColor(u32),
    RoleHoist,
    RoleMentionable,
    /// Flips one permission bit of the role being edited.
    RolePermission(u8),
    SaveRole {
        guild: Id,
        role: Id,
    },
    AskDeleteRole {
        guild: Id,
        role: Id,
    },
    AskKick {
        guild: Id,
        user: Id,
    },
    AskBan {
        guild: Id,
        user: Id,
    },
    Do(Manage),
}

/// A length of time in the largest unit that fits: "5 seconds", "1 hour".
pub(crate) fn span(seconds: u32) -> String {
    let (count, one, many) = match seconds {
        0..60 => (seconds, t("{count} second"), t("{count} seconds")),
        60..3600 => (seconds / 60, t("{count} minute"), t("{count} minutes")),
        3600..86_400 => (seconds / 3600, t("{count} hour"), t("{count} hours")),
        86_400..604_800 => (seconds / 86_400, t("{count} day"), t("{count} days")),
        _ => (seconds / 604_800, t("{count} week"), t("{count} weeks")),
    };
    fill(if count == 1 { one } else { many }, &[("count", &count)])
}

/// A channel name as Discord stores it: text channels are lower case with
/// dashes for spaces, the others are kept as typed.
pub(crate) fn channel_name(kind: ChannelKind, typed: &str) -> String {
    let typed = typed.trim();
    if matches!(kind, ChannelKind::GuildVoice | ChannelKind::GuildCategory) {
        return typed.to_owned();
    }
    typed
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
}

/// A picture as Discord takes server icons: its bytes in a `data:` address.
/// Refuses what Discord would: other kinds of files and those over 10 MB.
pub(crate) fn icon_data_uri(path: &std::path::Path, bytes: &[u8]) -> Result<String, String> {
    use base64::Engine;
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_lowercase();
    let kind = match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return Err(t("A server icon has to be a PNG, JPEG, GIF or WebP picture.").into()),
    };
    if bytes.len() > 10 * 1024 * 1024 {
        return Err(t("That picture is larger than 10 MB.").into());
    }
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:{kind};base64,{data}"))
}

/// How many seconds are left before slow mode lets the next message
/// through, if any.
pub(crate) fn slowmode_wait(limit: u32, since_last: Option<std::time::Duration>) -> Option<u32> {
    let passed = since_last?.as_secs();
    let left = u64::from(limit).checked_sub(passed)?;
    u32::try_from(left).ok().filter(|left| *left > 0)
}

/// When a timeout ends, if it has not ended yet.
pub(crate) fn timeout_end(until: Option<&str>, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let end = DateTime::parse_from_rfc3339(until?).ok()?.to_utc();
    (end > now).then_some(end)
}

fn kind_label(kind: ChannelKind) -> &'static str {
    match kind {
        ChannelKind::GuildVoice | ChannelKind::GuildStageVoice => t("Voice"),
        ChannelKind::GuildCategory => t("Category"),
        _ => t("Text"),
    }
}

impl AppView {
    fn fill(
        input: &Entity<InputState>,
        placeholder: &'static str,
        value: String,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(value, window, cx);
            if focus {
                input.focus(window, cx);
            }
        });
    }

    /// Runs a management action. Returns whether whatever is open closes.
    pub(super) fn run_manage(
        &mut self,
        action: ManageAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let confirm = |text: String, label: &'static str, manage: Manage| Overlay::Confirm {
            text: text.into(),
            confirm_label: label.into(),
            action: Action::Manage(ManageAction::Do(manage)),
        };
        match action {
            ManageAction::EditChannel(id) => {
                let Some(channel) = self.store.channel(id) else {
                    return true;
                };
                self.manage_form = ManageForm {
                    slowmode: channel.rate_limit_per_user,
                    nsfw: channel.nsfw,
                    user_limit: channel.user_limit,
                    kind: channel.kind,
                };
                let name = channel.name.clone().unwrap_or_default();
                let topic = channel.topic.clone().unwrap_or_default();
                Self::fill(
                    &self.prompt_input,
                    t("Channel name"),
                    name,
                    true,
                    window,
                    cx,
                );
                Self::fill(
                    &self.topic_input,
                    t("What this channel is for"),
                    topic,
                    false,
                    window,
                    cx,
                );
                self.overlay = Some(Overlay::EditChannel(id));
                false
            }
            ManageAction::SaveChannel(channel) => {
                let form = self.manage_form;
                let name = channel_name(form.kind, &self.prompt_input.read(cx).value());
                if name.is_empty() {
                    return false;
                }
                let mut body = json!({"name": name});
                if form.kind.is_voice() {
                    body["user_limit"] = json!(form.user_limit);
                    body["nsfw"] = json!(form.nsfw);
                } else if form.kind != ChannelKind::GuildCategory {
                    body["topic"] = json!(self.topic_input.read(cx).value().trim());
                    body["rate_limit_per_user"] = json!(form.slowmode);
                    body["nsfw"] = json!(form.nsfw);
                }
                self.command(Command::Manage(Manage::EditChannel { channel, body }));
                true
            }
            ManageAction::Slowmode(seconds) => {
                self.manage_form.slowmode = seconds;
                false
            }
            ManageAction::UserLimit(limit) => {
                self.manage_form.user_limit = limit;
                false
            }
            ManageAction::ToggleNsfw => {
                self.manage_form.nsfw = !self.manage_form.nsfw;
                false
            }
            ManageAction::NewChannel { guild, parent } => {
                self.manage_form = ManageForm::default();
                Self::fill(
                    &self.prompt_input,
                    "new-channel",
                    String::new(),
                    true,
                    window,
                    cx,
                );
                self.overlay = Some(Overlay::NewChannel { guild, parent });
                false
            }
            ManageAction::NewKind(kind) => {
                self.manage_form.kind = kind;
                false
            }
            ManageAction::SaveNewChannel { guild, parent } => {
                let kind = self.manage_form.kind;
                let name = channel_name(kind, &self.prompt_input.read(cx).value());
                if name.is_empty() {
                    return false;
                }
                let mut body = json!({"name": name, "type": kind.raw()});
                if let Some(parent) = parent.filter(|_| kind != ChannelKind::GuildCategory) {
                    body["parent_id"] = json!(parent.to_string());
                }
                self.command(Command::Manage(Manage::CreateChannel { guild, body }));
                true
            }
            ManageAction::AskDeleteChannel(id) => {
                let Some(channel) = self.store.channel(id) else {
                    return true;
                };
                let name = channel.name.clone().unwrap_or_default();
                let text = if channel.kind == ChannelKind::GuildCategory {
                    fill(
                        t("Delete the category {name}? Its channels are kept."),
                        &[("name", &name)],
                    )
                } else {
                    fill(
                        t("Delete #{name}? Its messages are lost and this cannot be undone."),
                        &[("name", &name)],
                    )
                };
                self.overlay = Some(confirm(text, t("Delete"), Manage::DeleteChannel(id)));
                false
            }
            ManageAction::EditGuild(guild) => {
                let name = self
                    .store
                    .guild(guild)
                    .map(|guild| guild.name.clone())
                    .unwrap_or_default();
                Self::fill(&self.prompt_input, t("Server name"), name, true, window, cx);
                self.overlay = Some(Overlay::EditGuild(guild));
                false
            }
            ManageAction::SaveGuild(guild) => {
                let name = self.prompt_input.read(cx).value().trim().to_owned();
                if name.len() < 2 {
                    return false;
                }
                let body = json!({"name": name});
                self.command(Command::Manage(Manage::EditGuild { guild, body }));
                true
            }
            ManageAction::Member { guild, user } => {
                let nick = self
                    .store
                    .member(guild, user)
                    .and_then(|member| member.nick.clone())
                    .unwrap_or_default();
                Self::fill(&self.prompt_input, t("Nickname"), nick, false, window, cx);
                self.overlay = Some(Overlay::Member { guild, user });
                false
            }
            ManageAction::SaveMemberNick { guild, user } => {
                let nick = self.prompt_input.read(cx).value().trim().to_owned();
                self.command(Command::Manage(Manage::Nick {
                    guild,
                    user,
                    nick: (!nick.is_empty()).then_some(nick),
                }));
                false
            }
            ManageAction::Timeout {
                guild,
                user,
                seconds,
            } => {
                let until = seconds.map(|seconds| {
                    (Utc::now() + chrono::Duration::seconds(i64::from(seconds))).to_rfc3339()
                });
                self.command(Command::Manage(Manage::Timeout { guild, user, until }));
                false
            }
            ManageAction::NewGuild => {
                let name = self
                    .store
                    .me()
                    .map(|me| fill(t("{name}'s server"), &[("name", &me.display_name())]))
                    .unwrap_or_default();
                Self::fill(&self.prompt_input, t("Server name"), name, true, window, cx);
                self.overlay = Some(Overlay::NewGuild);
                false
            }
            ManageAction::SaveNewGuild => {
                let name = self.prompt_input.read(cx).value().trim().to_owned();
                // Discord takes names of 2 to 100 characters.
                if !(2..=100).contains(&name.chars().count()) {
                    return false;
                }
                self.command(Command::Manage(Manage::CreateGuild(name)));
                true
            }
            ManageAction::Bans(guild) => {
                self.bans = None;
                self.command(Command::FetchBans(guild));
                self.overlay = Some(Overlay::Bans(guild));
                false
            }
            ManageAction::AuditLog(guild) => {
                self.audit_log = None;
                self.command(Command::FetchAuditLog(guild));
                self.overlay = Some(Overlay::AuditLog(guild));
                false
            }
            ManageAction::ChannelPermissions { channel, target } => {
                let existing = target.and_then(|target| {
                    self.store
                        .channel(channel)?
                        .permission_overwrites
                        .iter()
                        .find(|overwrite| overwrite.id == target)
                });
                self.overwrite_form = existing.map_or((0, 0), |o| (o.allow.0, o.deny.0));
                self.overlay = Some(Overlay::ChannelPermissions { channel, target });
                false
            }
            ManageAction::Overwrite { bit, state } => {
                super::moderation::set_overwrite_state(&mut self.overwrite_form, bit, state);
                false
            }
            ManageAction::SaveOverwrite { channel, target } => {
                let (allow, deny) = self.overwrite_form;
                // Anything that is not a role of the server is a member.
                let member = self
                    .store
                    .channel(channel)
                    .and_then(|channel| channel.guild_id)
                    .is_none_or(|guild| self.store.role(guild, target).is_none());
                self.command(Command::Manage(Manage::Overwrite {
                    channel,
                    target,
                    member,
                    allow,
                    deny,
                }));
                false
            }
            ManageAction::PickIcon(guild) => {
                self.pick_icon(guild, window, cx);
                false
            }
            ManageAction::Roles { guild, role } => {
                let found = role.and_then(|role| self.store.role(guild, role));
                if let Some(found) = found {
                    self.role_form = RoleForm {
                        color: found.color,
                        hoist: found.hoist,
                        mentionable: found.mentionable,
                        permissions: found.permissions.0,
                    };
                    let name = found.name.clone();
                    Self::fill(&self.prompt_input, t("Role name"), name, false, window, cx);
                }
                self.overlay = Some(Overlay::Roles {
                    guild,
                    role: role.filter(|_| found.is_some()),
                });
                false
            }
            ManageAction::RoleColor(color) => {
                self.role_form.color = color;
                false
            }
            ManageAction::RoleHoist => {
                self.role_form.hoist = !self.role_form.hoist;
                false
            }
            ManageAction::RoleMentionable => {
                self.role_form.mentionable = !self.role_form.mentionable;
                false
            }
            ManageAction::RolePermission(bit) => {
                self.role_form.permissions ^= 1 << bit;
                false
            }
            ManageAction::SaveRole { guild, role } => {
                let form = self.role_form;
                let mut body = json!({"permissions": form.permissions.to_string()});
                // `@everyone` has only its permissions to change.
                if role != guild {
                    let name = self.prompt_input.read(cx).value().trim().to_owned();
                    if name.is_empty() {
                        return false;
                    }
                    body["name"] = json!(name);
                    body["color"] = json!(form.color);
                    body["hoist"] = json!(form.hoist);
                    body["mentionable"] = json!(form.mentionable);
                }
                self.command(Command::Manage(Manage::EditRole { guild, role, body }));
                false
            }
            ManageAction::AskDeleteRole { guild, role } => {
                let name = self
                    .store
                    .role(guild, role)
                    .map(|role| role.name.clone())
                    .unwrap_or_default();
                self.overlay = Some(confirm(
                    fill(
                        t("Delete the role {name}? Everyone who has it loses it."),
                        &[("name", &name)],
                    ),
                    t("Delete"),
                    Manage::DeleteRole { guild, role },
                ));
                false
            }
            ManageAction::AskKick { guild, user } => {
                let name = self.member_name(guild, user);
                self.overlay = Some(confirm(
                    fill(
                        t("Kick {name}? They can come back with a new invite."),
                        &[("name", &name)],
                    ),
                    t("Kick"),
                    Manage::Kick { guild, user },
                ));
                false
            }
            ManageAction::AskBan { guild, user } => {
                let name = self.member_name(guild, user);
                self.overlay = Some(confirm(
                    fill(
                        t("Ban {name}? They cannot come back until the ban is lifted."),
                        &[("name", &name)],
                    ),
                    t("Ban"),
                    Manage::Ban { guild, user },
                ));
                false
            }
            ManageAction::Do(manage) => {
                // Roles are flipped in a dialog that stays open to show them.
                let closes = !matches!(
                    manage,
                    Manage::Role { .. }
                        | Manage::CreateRole(_)
                        | Manage::Unban { .. }
                        | Manage::ClearOverwrite { .. }
                );
                self.command(Command::Manage(manage));
                closes
            }
        }
    }

    /// Asks for a picture and makes it the server's icon.
    fn pick_icon(&mut self, guild: Id, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let picture = std::fs::read(&path)
                .map_err(|error| error.to_string())
                .and_then(|bytes| icon_data_uri(&path, &bytes));
            let _ = this.update(cx, |this, cx| {
                match picture {
                    Ok(icon) => {
                        this.command(Command::Manage(Manage::EditGuild {
                            guild,
                            body: json!({"icon": icon}),
                        }));
                        this.overlay = None;
                    }
                    Err(error) => {
                        this.overlay = None;
                        this.notice = Some(error.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn member_name(&self, guild: Id, user: Id) -> String {
        self.store
            .display_name(Some(guild), user)
            .unwrap_or(t("this member"))
            .to_owned()
    }

    /// What the user may do to a channel of a server, for its menu.
    pub(super) fn manage_channel_items(&self, channel: &Channel) -> Vec<MenuItem> {
        let Some(guild) = channel.guild_id else {
            return Vec::new();
        };
        let category = channel.kind == ChannelKind::GuildCategory;
        let may = |needed| self.store.may(guild, Some(channel.id), needed);
        let item = |label: &'static str, action| MenuItem::new(label, Action::Manage(action));
        let mut items = Vec::new();
        if !category && !channel.kind.is_thread() && may(Permissions::CREATE_INSTANT_INVITE) {
            items.push(item(
                t("Invite people"),
                ManageAction::Do(Manage::Invite(channel.id)),
            ));
        }
        if may(Permissions::MANAGE_CHANNELS) && !channel.kind.is_thread() {
            if category {
                items.push(item(
                    t("Create channel"),
                    ManageAction::NewChannel {
                        guild,
                        parent: Some(channel.id),
                    },
                ));
            }
            if may(Permissions::MANAGE_ROLES) {
                items.push(item(
                    t("Permissions"),
                    ManageAction::ChannelPermissions {
                        channel: channel.id,
                        target: None,
                    },
                ));
            }
            items.push(item(
                if category {
                    t("Edit category")
                } else {
                    t("Edit channel")
                },
                ManageAction::EditChannel(channel.id),
            ));
            items.push(
                item(
                    if category {
                        t("Delete category")
                    } else {
                        t("Delete channel")
                    },
                    ManageAction::AskDeleteChannel(channel.id),
                )
                .danger(),
            );
        }
        items
    }

    /// What the user may do to a server, for its menu.
    pub(super) fn manage_guild_items(&self, guild: Id) -> Vec<MenuItem> {
        use crate::icons::Icon;
        let item = |label: &'static str, icon, action| {
            MenuItem::new(label, Action::Manage(action)).icon(icon)
        };
        let mut items = Vec::new();
        let invite_to = self
            .store
            .channels_in(guild)
            .into_iter()
            .find(|channel| {
                channel.kind == ChannelKind::GuildText
                    && self.store.can_view(channel.id)
                    && self
                        .store
                        .may(guild, Some(channel.id), Permissions::CREATE_INSTANT_INVITE)
            })
            .map(|channel| channel.id);
        if let Some(channel) = invite_to {
            items.push(item(
                t("Invite people"),
                Icon::UserPlus,
                ManageAction::Do(Manage::Invite(channel)),
            ));
        }
        if self.store.may(guild, None, Permissions::MANAGE_CHANNELS) {
            items.push(item(
                t("Create channel"),
                Icon::Plus,
                ManageAction::NewChannel {
                    guild,
                    parent: None,
                },
            ));
        }
        if self.store.may(guild, None, Permissions::MANAGE_ROLES) {
            items.push(item(
                t("Roles"),
                Icon::Shield,
                ManageAction::Roles { guild, role: None },
            ));
        }
        if self.store.may(guild, None, Permissions::BAN_MEMBERS) {
            items.push(item(t("Bans"), Icon::Ban, ManageAction::Bans(guild)));
        }
        if self.store.may(guild, None, Permissions::VIEW_AUDIT_LOG) {
            items.push(item(
                t("Audit log"),
                Icon::List,
                ManageAction::AuditLog(guild),
            ));
        }
        if self.store.may(guild, None, Permissions::MANAGE_GUILD) {
            items.push(item(
                t("Server settings"),
                Icon::Settings,
                ManageAction::EditGuild(guild),
            ));
        }
        items
    }

    /// Whether there is anything the user may do to a member.
    fn can_manage_member(&self, guild: Id, user: Id) -> bool {
        let may = |needed| self.store.may(guild, None, needed);
        let roles =
            may(Permissions::MANAGE_ROLES) && !self.store.assignable_roles(guild).is_empty();
        let moderate = self.store.outranks(guild, user)
            && (may(Permissions::KICK_MEMBERS)
                || may(Permissions::BAN_MEMBERS)
                || may(Permissions::MODERATE_MEMBERS)
                || may(Permissions::MANAGE_NICKNAMES));
        roles || moderate
    }

    /// The menu of a member in a server's member list.
    pub(super) fn member_menu(&self, guild: Id, user: Id) -> Vec<MenuItem> {
        let mut items = vec![MenuItem::new(
            t("Profile"),
            Action::ShowOverlayProfile(user),
        )];
        if self.store.me().is_some_and(|me| me.id != user) {
            items.push(MenuItem::new(t("Message"), Action::OpenDm(user)));
            items.push(MenuItem::new(
                if self.notes.get(&user).is_some_and(|note| !note.is_empty()) {
                    t("Edit note")
                } else {
                    t("Add note")
                },
                Action::AskPrompt(super::Prompt::Note(user)),
            ));
        }
        if self.can_manage_member(guild, user) {
            items.push(MenuItem::new(
                t("Manage member"),
                Action::Manage(ManageAction::Member { guild, user }),
            ));
        }
        items.push(MenuItem::new(
            t("Copy user ID"),
            Action::CopyText(user.to_string().into()),
        ));
        items
    }

    fn footer(handle: &Handle, save: &'static str, action: ManageAction) -> Div {
        div()
            .flex()
            .gap_2()
            .child(
                button("manage-cancel", t("Cancel"), theme::bg_selected()).on_click({
                    let handle = handle.clone();
                    move |_, _, cx| {
                        let _ = handle.update(cx, |this, cx| this.close_overlay(cx));
                    }
                }),
            )
            .child(
                button("manage-save", save, theme::accent())
                    .on_click(act(handle, Action::Manage(action))),
            )
    }

    fn label(text: &'static str) -> Div {
        section(text).pt_4()
    }

    pub(super) fn render_edit_channel(&self, handle: &Handle, id: Id) -> Div {
        let form = self.manage_form;
        let category = form.kind == ChannelKind::GuildCategory;
        let name = self
            .store
            .channel(id)
            .and_then(|channel| channel.name.clone())
            .unwrap_or_default();
        let chosen = |action: ManageAction| Action::Manage(action);
        let mut dialog = dialog(
            handle,
            if category {
                t("Edit Category")
            } else {
                t("Edit Channel")
            },
            if category || form.kind.is_voice() {
                name.into()
            } else {
                format!("#{name}").into()
            },
        )
        .child(Self::label(t("NAME")))
        .child(Input::new(&self.prompt_input));
        if form.kind.is_voice() {
            let mut limits = div().flex().flex_wrap().gap_2();
            for limit in USER_LIMITS {
                let label = if limit == 0 {
                    t("No limit").to_owned()
                } else {
                    limit.to_string()
                };
                limits = limits.child(choice(
                    handle,
                    label,
                    form.user_limit == limit,
                    chosen(ManageAction::UserLimit(limit)),
                ));
            }
            dialog = dialog.child(Self::label(t("USER LIMIT"))).child(limits);
        } else if !category {
            let mut slow = div().flex().flex_wrap().gap_2();
            for seconds in SLOWMODES {
                let label = if seconds == 0 {
                    t("Off").to_owned()
                } else {
                    span(seconds)
                };
                slow = slow.child(choice(
                    handle,
                    label,
                    form.slowmode == seconds,
                    chosen(ManageAction::Slowmode(seconds)),
                ));
            }
            dialog = dialog
                .child(Self::label(t("TOPIC")))
                .child(Input::new(&self.topic_input))
                .child(Self::label(t("SLOW MODE")))
                .child(slow);
        }
        if !category {
            dialog = dialog.child(
                div().pt_2().child(
                    setting_row(
                        t("Age-restricted channel"),
                        t("People have to confirm their age before they see what is in it."),
                        switch(form.nsfw),
                    )
                    .id("manage-nsfw")
                    .cursor_pointer()
                    .on_click(act(handle, chosen(ManageAction::ToggleNsfw))),
                ),
            );
        }
        dialog
            .child(
                div()
                    .pt_4()
                    .flex()
                    .justify_between()
                    .child(
                        button(
                            "manage-delete",
                            if category {
                                t("Delete category")
                            } else {
                                t("Delete channel")
                            },
                            theme::danger(),
                        )
                        .on_click(act(handle, chosen(ManageAction::AskDeleteChannel(id)))),
                    )
                    .child(Self::footer(
                        handle,
                        t("Save"),
                        ManageAction::SaveChannel(id),
                    )),
            )
            .into()
    }

    pub(super) fn render_new_channel(&self, handle: &Handle, guild: Id, parent: Option<Id>) -> Div {
        let kind = self.manage_form.kind;
        let within = parent
            .and_then(|parent| self.store.channel(parent))
            .and_then(|parent| parent.name.clone())
            .or_else(|| self.store.guild(guild).map(|guild| guild.name.clone()))
            .unwrap_or_default();
        let mut kinds = div().flex().gap_2();
        for option in [
            ChannelKind::GuildText,
            ChannelKind::GuildVoice,
            ChannelKind::GuildCategory,
        ] {
            kinds = kinds.child(choice(
                handle,
                kind_label(option),
                kind == option,
                Action::Manage(ManageAction::NewKind(option)),
            ));
        }
        let hint = match kind {
            ChannelKind::GuildVoice => t("Talk, show your camera and share your screen."),
            ChannelKind::GuildCategory => t("A heading that channels are sorted under."),
            _ => t("Send messages, pictures and files."),
        };
        dialog(
            handle,
            t("Create Channel"),
            fill(t("in {within}"), &[("within", &within)]).into(),
        )
        .child(Self::label(t("KIND")))
        .child(kinds)
        .child(
            div()
                .pt_1()
                .text_xs()
                .text_color(theme::text_muted())
                .child(hint),
        )
        .child(Self::label(t("NAME")))
        .child(Input::new(&self.prompt_input))
        .child(div().pt_4().flex().justify_end().child(Self::footer(
            handle,
            t("Create"),
            ManageAction::SaveNewChannel { guild, parent },
        )))
        .into()
    }

    pub(super) fn render_new_guild(&self, handle: &Handle) -> Div {
        dialog(
            handle,
            t("Create a Server"),
            t("A place for you and your friends. It starts with a text and a voice channel.")
                .into(),
        )
        .child(Self::label(t("NAME")))
        .child(Input::new(&self.prompt_input))
        .child(div().pt_4().flex().justify_end().child(Self::footer(
            handle,
            t("Create"),
            ManageAction::SaveNewGuild,
        )))
        .into()
    }

    pub(super) fn render_edit_guild(&self, handle: &Handle, guild: Id) -> Div {
        let name = self
            .store
            .guild(guild)
            .map(|guild| guild.name.clone())
            .unwrap_or_default();
        let has_icon = self
            .store
            .guild(guild)
            .is_some_and(|guild| guild.icon.is_some());
        let mut icon = div().flex().gap_2().child(
            button("guild-icon", t("Choose a picture…"), theme::bg_selected())
                .on_click(act(handle, Action::Manage(ManageAction::PickIcon(guild)))),
        );
        if has_icon {
            icon = icon.child(
                button("guild-icon-remove", t("Remove icon"), theme::bg_selected()).on_click(act(
                    handle,
                    Action::Manage(ManageAction::Do(Manage::EditGuild {
                        guild,
                        body: json!({"icon": null}),
                    })),
                )),
            );
        }
        dialog(handle, t("Server Settings"), name.into())
            .child(Self::label(t("NAME")))
            .child(Input::new(&self.prompt_input))
            .child(Self::label(t("ICON")))
            .child(icon)
            .child(
                div()
                    .pt_1()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(t("A PNG, JPEG, GIF or WebP picture, best square and at least 512 pixels wide.")),
            )
            .child(div().pt_4().flex().justify_end().child(Self::footer(
                handle,
                t("Save"),
                ManageAction::SaveGuild(guild),
            )))
            .into()
    }

    pub(super) fn render_invite(&self, handle: &Handle, link: SharedString) -> Div {
        dialog(
            handle,
            t("Invite People"),
            t("Anyone with this link can join. It stops working after 7 days.").into(),
        )
        .child(
            div()
                .mt_4()
                .h(px(40.0))
                .px_3()
                .flex()
                .items_center()
                .rounded_md()
                .bg(theme::bg_input())
                .text_color(theme::text_bright())
                .child(link.clone()),
        )
        .child(
            div()
                .pt_4()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    button("invite-done", t("Done"), theme::bg_selected()).on_click({
                        let handle = handle.clone();
                        move |_, _, cx| {
                            let _ = handle.update(cx, |this, cx| this.close_overlay(cx));
                        }
                    }),
                )
                .child(
                    button("invite-copy", t("Copy link"), theme::accent())
                        .on_click(act(handle, Action::CopyText(link))),
                ),
        )
        .into()
    }

    /// The roles of a server on the left, the chosen one's settings on the
    /// right.
    pub(super) fn render_roles(&self, handle: &Handle, guild: Id, chosen: Option<Id>) -> Div {
        let manage = |action: ManageAction| Action::Manage(action);
        let roles = self.store.roles_for_editing(guild);
        let color_of = |color: u32| -> gpui_kit::Hsla {
            if color == 0 {
                theme::text_muted().into()
            } else {
                gpui_kit::rgb(color).into()
            }
        };

        let mut list = div()
            .id("role-list")
            .w(px(200.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .overflow_y_scroll();
        for (role, editable) in &roles {
            let id = role.id;
            list = list.child(
                div()
                    .id(("role", id.0))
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
                    .when(*editable, |row| {
                        row.cursor_pointer()
                            .hover(|style| style.bg(theme::bg_hover()))
                            .on_click(act(
                                handle,
                                manage(ManageAction::Roles {
                                    guild,
                                    role: Some(id),
                                }),
                            ))
                    })
                    .when(!*editable, |row| row.opacity(0.45))
                    .child(
                        div()
                            .size(px(12.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(color_of(role.color)),
                    )
                    .child(div().truncate().child(role.name.clone())),
            );
        }

        let editing = chosen.and_then(|id| roles.iter().find(|(role, _)| role.id == id));
        let pane = match editing {
            None => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme::text_muted())
                .child(t(
                    "Choose a role to change it. Faded roles are not below yours.",
                ))
                .into_any_element(),
            Some((role, _)) => {
                let form = self.role_form;
                let everyone = role.id == guild;
                let mut pane = div()
                    .id("role-pane")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll();
                if !everyone {
                    let mut colors = div().flex().flex_wrap().gap(px(6.0));
                    for color in ROLE_COLORS {
                        colors = colors.child(
                            div()
                                .id(("role-color", color as usize))
                                .size(px(24.0))
                                .rounded_md()
                                .cursor_pointer()
                                .bg(color_of(color))
                                .border_2()
                                .border_color(if form.color == color {
                                    theme::text_bright()
                                } else {
                                    theme::bg_chat()
                                })
                                .on_click(act(handle, manage(ManageAction::RoleColor(color)))),
                        );
                    }
                    let flag = |id: &'static str, label, hint, on, action| {
                        setting_row(label, hint, switch(on))
                            .id(id)
                            .cursor_pointer()
                            .on_click(act(handle, manage(action)))
                    };
                    pane = pane
                        .child(section(t("Name")).pt_0())
                        .child(Input::new(&self.prompt_input))
                        .child(Self::label(t("COLOR")))
                        .child(colors)
                        .child(div().pt_2().child(flag(
                            "role-hoist",
                            t("Show members separately"),
                            t("Lists the members with this role under their own heading."),
                            form.hoist,
                            ManageAction::RoleHoist,
                        )))
                        .child(flag(
                            "role-mention",
                            t("Allow anyone to mention this role"),
                            t("Otherwise only people who may mention everyone can."),
                            form.mentionable,
                            ManageAction::RoleMentionable,
                        ));
                }
                for (index, (heading, permissions)) in ROLE_PERMISSIONS.into_iter().enumerate() {
                    let mut chips = div().flex().flex_wrap().gap_2();
                    for (name, bit) in permissions {
                        chips = chips.child(choice(
                            handle,
                            t(name),
                            form.permissions & (1 << bit) != 0,
                            manage(ManageAction::RolePermission(*bit)),
                        ));
                    }
                    let heading = section(t(heading));
                    pane = pane
                        .child(if index == 0 && everyone {
                            heading.pt_0()
                        } else {
                            heading.pt_4()
                        })
                        .child(chips);
                }
                pane.into_any_element()
            }
        };

        let name = self
            .store
            .guild(guild)
            .map(|guild| guild.name.clone())
            .unwrap_or_default();
        let close = {
            let handle = handle.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut gpui_kit::App| {
                let _ = handle.update(cx, |this, cx| this.close_overlay(cx));
            }
        };
        wide_dialog(handle, t("Roles"), name.into())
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
                    .justify_between()
                    .child(
                        button("role-new", t("New role"), theme::bg_selected()).on_click(act(
                            handle,
                            manage(ManageAction::Do(Manage::CreateRole(guild))),
                        )),
                    )
                    .child({
                        let mut right = div().flex().gap_2();
                        if let Some(role) = chosen.filter(|_| editing.is_some()) {
                            // Bots keep their own roles; `@everyone` cannot go.
                            let managed = editing.is_some_and(|(role, _)| role.managed);
                            if role != guild && !managed {
                                right = right.child(
                                    button("role-delete", t("Delete role"), theme::danger())
                                        .on_click(act(
                                            handle,
                                            manage(ManageAction::AskDeleteRole { guild, role }),
                                        )),
                                );
                            }
                            right = right.child(
                                button("role-save", t("Save"), theme::accent()).on_click(act(
                                    handle,
                                    manage(ManageAction::SaveRole { guild, role }),
                                )),
                            );
                        }
                        right.child(
                            button("role-done", t("Done"), theme::bg_selected()).on_click(close),
                        )
                    }),
            )
            .into()
    }

    pub(super) fn render_member_dialog(&self, handle: &Handle, guild: Id, user: Id) -> Div {
        let may = |needed| self.store.may(guild, None, needed);
        let outranks = self.store.outranks(guild, user);
        let member = self.store.member(guild, user);
        let manage = |action: ManageAction| Action::Manage(action);
        let mut dialog = dialog(
            handle,
            t("Manage Member"),
            self.member_name(guild, user).into(),
        );

        if outranks && may(Permissions::MANAGE_NICKNAMES) {
            dialog = dialog.child(Self::label(t("NICKNAME"))).child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.prompt_input)))
                    .child(
                        button("member-nick", t("Set"), theme::accent()).on_click(act(
                            handle,
                            manage(ManageAction::SaveMemberNick { guild, user }),
                        )),
                    ),
            );
        }

        let roles = self.store.assignable_roles(guild);
        if may(Permissions::MANAGE_ROLES) && !roles.is_empty() {
            let mut chips = div().flex().flex_wrap().gap_2();
            for role in roles {
                let has = member.is_some_and(|member| member.roles.contains(&role.id));
                chips = chips.child(choice(
                    handle,
                    role.name.clone(),
                    has,
                    manage(ManageAction::Do(Manage::Role {
                        guild,
                        user,
                        role: role.id,
                        has: !has,
                    })),
                ));
            }
            dialog = dialog.child(Self::label(t("ROLES"))).child(chips).child(
                div()
                    .pt_1()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(t("Click a role to give it or take it away.")),
            );
        }

        if outranks && may(Permissions::MODERATE_MEMBERS) {
            let end = timeout_end(
                member.and_then(|member| member.timed_out_until.as_deref()),
                Utc::now(),
            );
            let mut chips = div().flex().flex_wrap().gap_2();
            for seconds in TIMEOUTS {
                chips = chips.child(choice(
                    handle,
                    span(seconds),
                    false,
                    manage(ManageAction::Timeout {
                        guild,
                        user,
                        seconds: Some(seconds),
                    }),
                ));
            }
            let state = match end {
                Some(end) => fill(
                    t("Timed out until {end}. They cannot write, react or speak until then."),
                    &[("end", &end.with_timezone(&Local).format("%d.%m.%Y %H:%M"))],
                ),
                None => {
                    t("Not timed out. A timeout stops them from writing, reacting and speaking.")
                        .to_owned()
                }
            };
            dialog = dialog
                .child(Self::label(t("TIMEOUT")))
                .child(chips)
                .child(
                    div()
                        .pt_1()
                        .text_xs()
                        .text_color(if end.is_some() {
                            theme::danger()
                        } else {
                            theme::text_muted()
                        })
                        .child(state),
                )
                .children(end.map(|_| {
                    div().pt_2().flex().child(
                        button(
                            "member-untimeout",
                            t("Remove timeout"),
                            theme::bg_selected(),
                        )
                        .on_click(act(
                            handle,
                            manage(ManageAction::Timeout {
                                guild,
                                user,
                                seconds: None,
                            }),
                        )),
                    )
                }));
        }

        let mut left = div().flex().gap_2();
        if outranks && may(Permissions::KICK_MEMBERS) {
            left = left.child(
                button("member-kick", t("Kick"), theme::danger())
                    .on_click(act(handle, manage(ManageAction::AskKick { guild, user }))),
            );
        }
        if outranks && may(Permissions::BAN_MEMBERS) {
            left = left.child(
                button("member-ban", t("Ban"), theme::danger())
                    .on_click(act(handle, manage(ManageAction::AskBan { guild, user }))),
            );
        }
        dialog
            .child(div().pt_5().flex().justify_between().child(left).child(
                button("member-done", t("Done"), theme::accent()).on_click({
                    let handle = handle.clone();
                    move |_, _, cx| {
                        let _ = handle.update(cx, |this, cx| this.close_overlay(cx));
                    }
                }),
            ))
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_become_data_addresses() {
        use std::path::Path;
        assert_eq!(
            icon_data_uri(Path::new("/tmp/Logo.PNG"), b"abc").unwrap(),
            "data:image/png;base64,YWJj"
        );
        assert!(
            icon_data_uri(Path::new("a.jpeg"), b"x")
                .unwrap()
                .starts_with("data:image/jpeg;")
        );
        assert!(icon_data_uri(Path::new("notes.txt"), b"x").is_err());
        assert!(icon_data_uri(Path::new("noextension"), b"x").is_err());
        let huge = vec![0u8; 10 * 1024 * 1024 + 1];
        assert!(icon_data_uri(Path::new("big.png"), &huge).is_err());
    }

    #[test]
    fn slow_mode_counts_down_from_the_last_message() {
        use std::time::Duration;
        assert_eq!(slowmode_wait(10, None), None);
        assert_eq!(slowmode_wait(10, Some(Duration::from_secs(3))), Some(7));
        assert_eq!(
            slowmode_wait(10, Some(Duration::from_millis(9_900))),
            Some(1)
        );
        assert_eq!(slowmode_wait(10, Some(Duration::from_secs(10))), None);
        assert_eq!(slowmode_wait(10, Some(Duration::from_secs(500))), None);
        assert_eq!(slowmode_wait(0, Some(Duration::from_secs(0))), None);
    }

    #[test]
    fn spans_read_like_discord() {
        assert_eq!(span(5), "5 seconds");
        assert_eq!(span(60), "1 minute");
        assert_eq!(span(900), "15 minutes");
        assert_eq!(span(3600), "1 hour");
        assert_eq!(span(21600), "6 hours");
        assert_eq!(span(86_400), "1 day");
        assert_eq!(span(604_800), "1 week");
    }

    #[test]
    fn text_channel_names_are_lowered_and_dashed() {
        assert_eq!(
            channel_name(ChannelKind::GuildText, "  Off Topic  chat "),
            "off-topic-chat"
        );
        assert_eq!(
            channel_name(ChannelKind::GuildVoice, " Movie Night "),
            "Movie Night"
        );
        assert_eq!(
            channel_name(ChannelKind::GuildCategory, "Voice channels"),
            "Voice channels"
        );
        assert_eq!(channel_name(ChannelKind::GuildText, "   "), "");
    }

    #[test]
    fn a_timeout_counts_only_while_it_lasts() {
        let now = DateTime::parse_from_rfc3339("2026-12-05T12:00:00+00:00")
            .unwrap()
            .to_utc();
        assert!(timeout_end(None, now).is_none());
        assert!(timeout_end(Some("nonsense"), now).is_none());
        assert!(timeout_end(Some("2026-12-05T11:59:59+00:00"), now).is_none());
        // Discord writes times with a fraction and its own offset form.
        let end = timeout_end(Some("2026-12-05T15:00:00.123000+03:00"), now);
        assert_eq!(end.unwrap().to_rfc3339(), "2026-12-05T12:00:00.123+00:00");
    }
}
