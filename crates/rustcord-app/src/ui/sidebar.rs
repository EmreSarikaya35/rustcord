//! The server bar on the far left and the channel column next to it.

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, MouseButton, SharedString, Stateful, div, px,
};
use rustcord_proto::Id;
use rustcord_proto::gateway::conn::ConnStatus;
use rustcord_proto::model::{Channel, ChannelKind, Status};

use super::widgets::{
    Handle, act, avatar, avatar_with_status, badge, icon, icon_button, menu, status_label,
};
use super::{Action, AppView, FriendsTab, MainView, dm_name, is_text};
use crate::cdn;
use crate::i18n::{fill, t};
use crate::icons::Icon;
use crate::theme;

#[derive(Clone)]
pub(super) struct GuildEntry {
    id: Id,
    name: String,
    icon: Option<String>,
    unread: bool,
    mentions: u32,
}

/// One place of the server bar.
#[derive(Clone)]
pub(super) enum BarEntry {
    Guild(GuildEntry),
    Folder {
        id: i64,
        name: Option<String>,
        color: Option<u64>,
        guilds: Vec<GuildEntry>,
    },
}

/// What is being dragged in the server bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dragged {
    Guild(Id),
    Folder(i64),
}

/// What follows the pointer while a server or a folder is dragged.
struct DragGhost {
    image: Option<std::sync::Arc<gpui_kit::RenderImage>>,
    label: SharedString,
}

impl gpui_kit::Render for DragGhost {
    fn render(&mut self, _: &mut gpui_kit::Window, _: &mut Context<Self>) -> impl IntoElement {
        let face = match &self.image {
            Some(image) => tile(false).child(
                gpui_kit::img(gpui_kit::ImageSource::Render(image.clone()))
                    .size(px(40.0))
                    .rounded(px(12.0)),
            ),
            None => tile(false)
                .bg(theme::accent())
                .text_color(theme::on_color())
                .font_weight(FontWeight::MEDIUM)
                .child(self.label.clone()),
        };
        face.opacity(0.85)
    }
}

/// One line of the channel list, gathered before drawing.
#[derive(Clone)]
pub(super) enum Entry {
    Category {
        id: Id,
        name: String,
        collapsed: bool,
    },
    Channel(ChannelEntry),
    VoiceUser {
        user: Id,
        name: String,
        avatar: Option<String>,
        muted: bool,
        deafened: bool,
        speaking: bool,
        /// Their camera is on.
        video: bool,
        /// They share their screen.
        live: bool,
    },
}

#[derive(Clone)]
pub(super) struct ChannelEntry {
    id: Id,
    kind: ChannelKind,
    name: String,
    unread: bool,
    mentions: u32,
    muted: bool,
    indent: bool,
    locked: bool,
    /// Listed by the ShowHiddenChannels plugin only: it cannot be opened.
    hidden: bool,
}

#[derive(Clone)]
pub(super) struct DmEntry {
    id: Id,
    name: String,
    avatar: Option<String>,
    seed: u64,
    status: Option<Status>,
    subtitle: Option<String>,
    unread: bool,
    mentions: u32,
}

impl AppView {
    pub(super) fn render_guild_bar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let handle = cx.weak_entity();
        let model = match self.guild_bar_model.get(&self.epoch) {
            Some(model) => model,
            None => {
                let model = self.guild_bar_entries();
                self.guild_bar_model.put(self.epoch, model)
            }
        };
        let (entries, dm_mentions) = (model.0.clone(), model.1);

        let home_selected = self.selected_guild.is_none();
        let home = pill(home_selected, dm_mentions > 0, dm_mentions)
            .id("home")
            .child(
                tile(home_selected)
                    .bg(if home_selected {
                        theme::accent()
                    } else {
                        theme::bg_tile()
                    })
                    .child(icon(
                        Icon::MessageFill,
                        24.0,
                        if home_selected {
                            theme::on_color()
                        } else {
                            theme::text()
                        },
                    )),
            )
            .on_click(act(&handle, Action::SelectGuild(None)));

        let mut bar = div()
            .id("guild-bar")
            .w(px(theme::GUILD_BAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .pt(px(4.0))
            .pb(px(self.left_bottom_room()))
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll()
            .child(home)
            .child(
                div()
                    .mx_auto()
                    .w(px(32.0))
                    .h(px(1.0))
                    .flex_shrink_0()
                    .bg(theme::divider()),
            );

        for entry in entries {
            match entry {
                BarEntry::Guild(guild) => {
                    bar = bar.child(self.render_guild_pill(&guild, &handle, cx));
                }
                BarEntry::Folder {
                    id,
                    name,
                    color,
                    guilds,
                } => {
                    bar = bar.child(self.render_folder(id, name, color, &guilds, &handle, cx));
                }
            }
        }
        // Like Discord: a plus under the servers creates one.
        bar.child(
            pill(false, false, 0)
                .id("new-guild")
                .child(tile(false).bg(theme::bg_tile()).child(icon(
                    Icon::Plus,
                    20.0,
                    theme::text(),
                )))
                .on_click(act(
                    &handle,
                    Action::Manage(super::manage::ManageAction::NewGuild),
                ))
                // Dropped on the plus, a server goes to the end of the bar.
                .drag_over::<Dragged>(drop_mark)
                .on_drop(drop_to(&handle, rustcord_state::Place::End)),
        )
        .into_any_element()
    }

    /// One server of the bar: its icon, its markers, and the drag that
    /// moves it.
    fn render_guild_pill(
        &mut self,
        guild: &GuildEntry,
        handle: &Handle,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let _ = cx;
        let selected = self.selected_guild == Some(guild.id);
        let image = guild
            .icon
            .as_deref()
            .and_then(|url| self.image(url, 96, 96));
        let label = super::widgets::initials(&guild.name);
        let face = match &image {
            Some(image) => tile(selected).child(
                gpui_kit::img(gpui_kit::ImageSource::Render(image.clone()))
                    .size(px(40.0))
                    .rounded(px(12.0)),
            ),
            None => tile(selected)
                .bg(if selected {
                    theme::accent()
                } else {
                    theme::bg_tile()
                })
                .text_color(if selected {
                    theme::on_color()
                } else {
                    theme::text()
                })
                .font_weight(FontWeight::MEDIUM)
                .child(label.clone()),
        };
        let id = guild.id;
        pill(selected, guild.unread, guild.mentions)
            .id(("guild", id.0))
            .child(face)
            .on_click(act(handle, Action::SelectGuild(Some(id))))
            .on_mouse_down(
                MouseButton::Right,
                menu(handle, move |this| this.guild_menu(id)),
            )
            .on_drag(Dragged::Guild(id), move |_, _, _, cx| {
                cx.new(|_| DragGhost {
                    image: image.clone(),
                    label: label.clone(),
                })
            })
            .drag_over::<Dragged>(drop_mark)
            .on_drop(drop_to(handle, rustcord_state::Place::Guild(id)))
    }

    /// A folder of the bar: closed it shows its first servers small, open
    /// it lists them under its header.
    fn render_folder(
        &mut self,
        id: i64,
        name: Option<String>,
        color: Option<u64>,
        guilds: &[GuildEntry],
        handle: &Handle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.open_folders.contains(&id);
        let tint = color.map_or(theme::accent(), |color| gpui_kit::rgb(color as u32));
        let holds_selected = guilds.iter().any(|g| self.selected_guild == Some(g.id));
        let label: SharedString = name
            .as_deref()
            .map_or_else(|| "…".into(), super::widgets::initials);

        let face = if open {
            tile(false).child(icon(Icon::Folder, 22.0, tint))
        } else {
            // Up to four of its servers, two by two.
            let mut grid = tile(false)
                .bg(gpui_kit::Rgba { a: 0.4, ..tint })
                .flex_wrap()
                .content_center()
                .gap(px(2.0))
                .p(px(3.0));
            for guild in guilds.iter().take(4) {
                let image = guild
                    .icon
                    .as_deref()
                    .and_then(|url| self.image(url, 96, 96));
                grid = grid.child(match image {
                    Some(image) => div().size(px(16.0)).flex_shrink_0().child(
                        gpui_kit::img(gpui_kit::ImageSource::Render(image))
                            .size(px(16.0))
                            .rounded(px(5.0)),
                    ),
                    None => div()
                        .size(px(16.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.0))
                        .bg(theme::bg_tile())
                        .text_size(px(8.0))
                        .text_color(theme::text())
                        .child(super::widgets::initials(&guild.name)),
                });
            }
            grid
        };

        // A closed folder speaks for the servers inside it.
        let (unread, mentions) = if open {
            (false, 0)
        } else {
            (
                guilds.iter().any(|g| g.unread),
                guilds.iter().map(|g| g.mentions).sum(),
            )
        };
        let header = pill(!open && holds_selected, unread, mentions)
            .id(("folder", id as u64))
            .child(face)
            .on_click(act(handle, Action::ToggleFolder(id)))
            .on_drag(Dragged::Folder(id), move |_, _, _, cx| {
                cx.new(|_| DragGhost {
                    image: None,
                    label: label.clone(),
                })
            })
            .drag_over::<Dragged>(drop_mark)
            .on_drop(drop_to(handle, rustcord_state::Place::Folder(id)));
        if !open {
            return header.into_any_element();
        }

        let mut column = div()
            .relative()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            // The band that holds an open folder together.
            .child(
                div()
                    .absolute()
                    .left(px((theme::GUILD_BAR_WIDTH - 48.0) / 2.0))
                    .top(px(-4.0))
                    .bottom(px(-4.0))
                    .w(px(48.0))
                    .rounded(px(16.0))
                    .bg(theme::bg_tile()),
            )
            .child(header);
        for guild in guilds {
            column = column.child(self.render_guild_pill(guild, handle, cx));
        }
        column.into_any_element()
    }

    pub(super) fn render_channel_column(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let handle = cx.weak_entity();
        let (title, list) = match self.selected_guild {
            Some(guild) => (
                self.store
                    .guild(guild)
                    .map(|g| g.name.clone())
                    .unwrap_or_default(),
                self.render_guild_channels(guild, &handle),
            ),
            None => (
                t("Direct Messages").to_owned(),
                self.render_private_channels(&handle),
            ),
        };

        let header = match self.selected_guild {
            // A server's name, and the search next to it.
            // A server's name; pressing it opens what can be done with the server.
            Some(guild) => div()
                .px_4()
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_bright())
                .hover(|style| style.bg(theme::bg_hover()))
                .child(div().min_w_0().truncate().child(title))
                .child(icon(Icon::ChevronDown, 16.0, theme::text_bright()))
                .on_mouse_down(
                    MouseButton::Left,
                    menu(&handle, move |this| this.guild_menu(guild)),
                ),
            // Above the direct messages: the button that finds a chat.
            None => div().px_2().flex().items_center().child(
                div()
                    .id("open-switcher")
                    .w_full()
                    .h(px(32.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme::divider())
                    .bg(theme::bg_button())
                    .cursor_pointer()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::text())
                    .hover(|style| style.bg(theme::bg_hover()))
                    .child(t("Find or start a conversation"))
                    .on_click(act(&handle, Action::OpenSwitcher)),
            ),
        };
        div()
            .w(px(theme::CHANNEL_LIST_WIDTH))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_l_1()
            .border_t_1()
            .border_color(theme::divider())
            .rounded_tl(px(12.0))
            .child(
                header
                    .h(px(theme::HEADER_HEIGHT))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(theme::divider()),
            )
            .child(list)
            .into_any_element()
    }

    /// How much room the lists on the left leave at their end for the panel
    /// floating over them.
    fn left_bottom_room(&self) -> f32 {
        if self.voice.is_some() { 132.0 } else { 72.0 }
    }

    /// The servers and the channels, with the user's own panel floating
    /// over the bottom of both, as in Discord.
    pub(super) fn render_left(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let handle = cx.weak_entity();
        let panel = div()
            .absolute()
            .left(px(8.0))
            .right(px(8.0))
            .bottom(px(8.0))
            .flex()
            .flex_col()
            .rounded(px(8.0))
            .border_1()
            .border_color(theme::divider())
            .bg(theme::bg_user_panel())
            .overflow_hidden()
            .children(self.render_voice_panel(&handle))
            .child(self.render_user_panel(&handle));
        div()
            .relative()
            .h_full()
            .flex_shrink_0()
            .flex()
            .bg(theme::bg_sidebar())
            .child(self.render_guild_bar(cx))
            .child(self.render_channel_column(cx))
            .child(panel)
            .into_any_element()
    }

    fn render_guild_channels(&mut self, guild: Id, handle: &Handle) -> AnyElement {
        let key = (self.epoch, guild);
        let entries = match self.channel_model.get(&key) {
            Some(entries) => entries,
            None => {
                let entries = self.guild_entries(guild);
                self.channel_model.put(key, entries)
            }
        };
        let mut list = div()
            .id("channel-list")
            .flex_1()
            .min_h_0()
            .px_2()
            .pt_2()
            .pb(px(self.left_bottom_room()))
            .flex()
            .flex_col()
            .gap(px(1.0))
            .overflow_y_scroll();
        for entry in entries.iter().cloned() {
            list = list.child(match entry {
                Entry::Category {
                    id,
                    name,
                    collapsed,
                } => div()
                    .id(("category", id.0))
                    .h(px(32.0))
                    .flex_shrink_0()
                    .pt_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::text_channel())
                    .hover(|style| style.text_color(theme::text_bright()))
                    .pl_2()
                    .child(div().truncate().child(name))
                    .child(icon(
                        if collapsed {
                            Icon::ChevronRight
                        } else {
                            Icon::ChevronDown
                        },
                        12.0,
                        theme::text_muted(),
                    ))
                    .on_click(act(handle, Action::ToggleCategory(id)))
                    .on_mouse_down(
                        MouseButton::Right,
                        menu(handle, move |this| this.category_menu(id)),
                    )
                    .into_any_element(),
                Entry::Channel(channel) => self.render_channel_entry(channel, handle),
                Entry::VoiceUser {
                    user,
                    name,
                    avatar: url,
                    muted,
                    deafened,
                    speaking,
                    video,
                    live,
                } => {
                    let image = url.as_deref().and_then(|url| self.image(url, 48, 48));
                    div()
                        .id(("voice-user", user.0))
                        .h(px(28.0))
                        .flex_shrink_0()
                        .ml(px(28.0))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_md()
                        .cursor_pointer()
                        .text_sm()
                        .text_color(theme::text_muted())
                        .hover(|style| style.bg(theme::bg_hover()))
                        .when(speaking, |row| row.text_color(theme::text_bright()))
                        .child(
                            // A ring marks who is speaking; it is always
                            // there so that names do not shift.
                            div()
                                .p(px(1.0))
                                .rounded_full()
                                .border_2()
                                .border_color(if speaking {
                                    theme::online()
                                } else {
                                    theme::bg_sidebar()
                                })
                                .child(avatar(image, &name, user.0, 20.0)),
                        )
                        .child(div().flex_1().truncate().child(name))
                        .children(live.then(|| {
                            div()
                                .px_1()
                                .rounded_sm()
                                .bg(theme::danger())
                                .text_color(theme::text_bright())
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .child(t("LIVE"))
                        }))
                        .children(video.then(|| icon(Icon::Video, 14.0, theme::text_muted())))
                        .children(muted.then(|| icon(Icon::MicOff, 14.0, theme::text_muted())))
                        .children(
                            deafened.then(|| icon(Icon::HeadphonesOff, 14.0, theme::text_muted())),
                        )
                        .on_click(act(handle, Action::ShowOverlayProfile(user)))
                        .on_mouse_down(
                            MouseButton::Right,
                            menu(handle, move |this| this.voice_user_menu(user)),
                        )
                        .into_any_element()
                }
            });
        }
        list.into_any_element()
    }

    /// The servers of the server bar and the number on the home button.
    fn guild_bar_entries(&self) -> (Vec<BarEntry>, u32) {
        let cdn_base = self.endpoints.cdn.clone();
        let entry = |id: Id| {
            let guild = self.store.guild(id)?;
            Some(GuildEntry {
                id: guild.id,
                name: guild.name.clone(),
                icon: guild
                    .icon
                    .as_deref()
                    .map(|hash| cdn::guild_icon(&cdn_base, guild.id, hash, 48)),
                unread: !self.store.guild_is_muted(guild.id)
                    && self.store.guild_is_unread(guild.id),
                mentions: self.store.guild_mention_count(guild.id),
            })
        };
        // In the order of the account's settings, folders included.
        let mut entries = Vec::new();
        for folder in self.store.arrangement() {
            let mut guilds: Vec<GuildEntry> = folder
                .guild_ids
                .iter()
                .filter_map(|id| entry(*id))
                .collect();
            match folder.id {
                Some(_) if guilds.is_empty() => {}
                Some(id) => entries.push(BarEntry::Folder {
                    id,
                    name: folder.name.clone(),
                    color: folder.color,
                    guilds,
                }),
                None => entries.extend(guilds.pop().map(BarEntry::Guild)),
            }
        }
        // Only messages that were counted for the user: a conversation whose
        // newest message is the user's own has nothing to announce.
        let dm_mentions: u32 = self
            .store
            .private_channels()
            .iter()
            .filter(|c| !self.store.is_muted(c.id))
            .map(|c| self.store.mention_count(c.id))
            .sum();
        (entries, dm_mentions)
    }

    /// The private conversations, newest first.
    fn dm_entries(&self) -> Vec<DmEntry> {
        let cdn_base = self.endpoints.cdn.clone();
        let store = &self.store;
        let mut channels = store.private_channels();
        channels.sort_by_key(|c| std::cmp::Reverse(c.last_message_id.unwrap_or(c.id)));
        channels
            .into_iter()
            .map(|channel| {
                let group = channel.kind == ChannelKind::GroupDm;
                let other = channel.recipients.first();
                DmEntry {
                    id: channel.id,
                    name: dm_name(channel),
                    avatar: if group {
                        channel
                            .icon
                            .as_deref()
                            .map(|hash| cdn::group_icon(&cdn_base, channel.id, hash, 32))
                    } else {
                        other.and_then(|user| cdn::avatar(&cdn_base, user, 32))
                    },
                    seed: other.map_or(channel.id.0, |user| user.id.0),
                    status: (!group)
                        .then(|| other.map(|user| store.user_status(user.id)))
                        .flatten(),
                    subtitle: if group {
                        Some(fill(
                            t("{count} members"),
                            &[("count", &(channel.recipients.len() + 1))],
                        ))
                    } else {
                        other
                            .and_then(|user| store.presence(user.id))
                            .and_then(|presence| presence.activities.first())
                            .map(crate::i18n::activity)
                            .filter(|summary| !summary.is_empty())
                    },
                    unread: store.is_unread(channel.id),
                    mentions: store.mention_count(channel.id),
                }
            })
            .collect()
    }

    /// The lines of a server's channel list in drawing order.
    fn guild_entries(&self, guild: Id) -> Vec<Entry> {
        let store = &self.store;
        let cdn_base = &self.endpoints.cdn;
        let channels = store.channels_in(guild);
        let show_hidden = self
            .settings
            .plugin(crate::plugins::Builtin::ShowHiddenChannels);
        let mut categories: Vec<&Channel> = channels
            .iter()
            .copied()
            .filter(|c| c.kind == ChannelKind::GuildCategory)
            .collect();
        categories.sort_by_key(|c| (c.position, c.id));
        let children_of = |parent: Option<Id>| {
            let mut children: Vec<&Channel> = channels
                .iter()
                .copied()
                .filter(|c| {
                    c.kind != ChannelKind::GuildCategory
                        && !c.kind.is_thread()
                        && c.parent_id == parent
                        && (show_hidden || store.can_view(c.id))
                })
                .collect();
            // Voice channels sit below text channels, as in the official client.
            children.sort_by_key(|c| (c.kind.is_voice(), c.position, c.id));
            children
        };

        let mut entries = Vec::new();
        let push_channel = |entries: &mut Vec<Entry>, channel: &Channel, indent: bool| {
            entries.push(Entry::Channel(ChannelEntry {
                id: channel.id,
                kind: channel.kind,
                name: channel.name.clone().unwrap_or_else(|| "channel".to_owned()),
                unread: store.is_unread(channel.id) && store.can_view(channel.id),
                mentions: store.mention_count(channel.id),
                muted: store.is_muted(channel.id),
                indent,
                locked: !is_text(channel.kind),
                hidden: !store.can_view(channel.id),
            }));
        };
        let push_group = |entries: &mut Vec<Entry>, group: Vec<&Channel>, collapsed: bool| {
            for channel in group {
                let selected = self.selected_channel == Some(channel.id);
                let threads = store.threads_in(channel.id);
                let shown = !collapsed
                    || selected
                    || (store.is_unread(channel.id) && !store.is_muted(channel.id));
                if shown {
                    push_channel(entries, channel, false);
                }
                for thread in threads {
                    if !collapsed || self.selected_channel == Some(thread.id) {
                        push_channel(entries, thread, true);
                    }
                }
                if channel.kind.is_voice() && !collapsed {
                    for state in store.voice_states_in(channel.id) {
                        let user = store.user(state.user_id);
                        entries.push(Entry::VoiceUser {
                            user: state.user_id,
                            name: store
                                .display_name(Some(guild), state.user_id)
                                .unwrap_or(t("Unknown user"))
                                .to_owned(),
                            avatar: user.and_then(|user| cdn::avatar(cdn_base, user, 24)),
                            muted: state.mute || state.self_mute,
                            deafened: state.deaf || state.self_deaf,
                            speaking: self.is_speaking(channel.id, state.user_id),
                            video: state.self_video,
                            live: state.self_stream,
                        });
                    }
                }
            }
        };

        push_group(&mut entries, children_of(None), false);
        for category in categories {
            let children = children_of(Some(category.id));
            if children.is_empty() {
                continue;
            }
            let collapsed = self.collapsed.contains(&category.id);
            entries.push(Entry::Category {
                id: category.id,
                name: category.name.clone().unwrap_or_default(),
                collapsed,
            });
            push_group(&mut entries, children, collapsed);
        }
        entries
    }

    fn render_channel_entry(&self, channel: ChannelEntry, handle: &Handle) -> AnyElement {
        let id = channel.id;
        let selected = self.selected_channel == Some(id);
        let loud = channel.unread && !channel.muted;
        let shape = match channel.kind {
            ChannelKind::GuildVoice | ChannelKind::GuildStageVoice => Icon::Volume,
            ChannelKind::GuildAnnouncement => Icon::Megaphone,
            ChannelKind::GuildForum | ChannelKind::GuildMedia => Icon::Forum,
            kind if kind.is_thread() => Icon::Thread,
            _ => Icon::Hash,
        };
        let color = if selected || loud {
            theme::text_bright()
        } else {
            theme::text_muted()
        };
        row_base(("channel", id.0), selected)
            .when(channel.indent, |row| row.ml_4())
            .when(channel.muted && !selected, |row| row.opacity(0.5))
            .when(channel.locked || channel.hidden, |row| row.opacity(0.5))
            .text_color(color)
            .when(loud, |row| row.font_weight(FontWeight::SEMIBOLD))
            .children(loud.then(|| {
                div()
                    .absolute()
                    .left(px(-8.0))
                    .top(px(12.0))
                    .w(px(4.0))
                    .h(px(8.0))
                    .rounded_r_md()
                    .bg(theme::text_bright())
            }))
            .child(icon(shape, 18.0, theme::text_muted()))
            .child(div().flex_1().truncate().child(channel.name))
            .children(
                channel
                    .hidden
                    .then(|| icon(Icon::Lock, 14.0, theme::text_muted())),
            )
            .children((channel.mentions > 0).then(|| badge(channel.mentions)))
            .when(channel.hidden, |row| {
                row.on_click(act(handle, Action::HiddenChannel(id)))
            })
            .when(channel.kind.is_voice() && !channel.hidden, |row| {
                row.on_click(act(handle, Action::VoiceChannel(id)))
            })
            .when(
                !channel.hidden && !channel.locked && !channel.kind.is_voice(),
                |row| row.on_click(act(handle, Action::SelectChannel(id))),
            )
            .on_mouse_down(
                MouseButton::Right,
                menu(handle, move |this| {
                    this.store
                        .channel(id)
                        .map(|c| this.channel_menu(c))
                        .unwrap_or_default()
                }),
            )
            .into_any_element()
    }

    fn render_private_channels(&mut self, handle: &Handle) -> AnyElement {
        let entries = match self.dm_model.get(&self.epoch) {
            Some(entries) => entries,
            None => {
                let entries = self.dm_entries();
                self.dm_model.put(self.epoch, entries)
            }
        };
        let store = &self.store;
        let pending = store.relationships().iter().filter(|r| r.kind == 3).count() as u32;

        let friends_selected = matches!(self.view, MainView::Friends(_));
        let mut list = div()
            .id("dm-list")
            .flex_1()
            .min_h_0()
            .px_2()
            .pt_2()
            .pb(px(self.left_bottom_room()))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .overflow_y_scroll()
            .child(
                row_base("friends", friends_selected)
                    .h(px(38.0))
                    .px_3()
                    .gap_3()
                    .rounded(px(8.0))
                    .text_color(if friends_selected {
                        theme::text_bright()
                    } else {
                        theme::text_muted()
                    })
                    .font_weight(FontWeight::MEDIUM)
                    .child(icon(
                        Icon::FriendsFill,
                        20.0,
                        if friends_selected {
                            theme::text_bright()
                        } else {
                            theme::text_muted()
                        },
                    ))
                    .child(div().flex_1().child(t("Friends")))
                    .children((pending > 0).then(|| badge(pending)))
                    .on_click(act(handle, Action::ShowFriends(FriendsTab::Online))),
            )
            .children(super::StorePage::ALL.map(|page| {
                let selected = self.view == MainView::Store(page);
                let color = if selected {
                    theme::text_bright()
                } else {
                    theme::text_muted()
                };
                row_base(page.label(), selected)
                    .h(px(38.0))
                    .px_3()
                    .gap_3()
                    .rounded(px(8.0))
                    .text_color(color)
                    .font_weight(FontWeight::MEDIUM)
                    .child(icon(page.icon(), 20.0, color))
                    .child(div().flex_1().child(page.label()))
                    .on_click(act(handle, Action::ShowStore(page)))
            }))
            .child(div().mt_2().h(px(1.0)).flex_shrink_0().bg(theme::divider()))
            .child(
                div()
                    .h(px(40.0))
                    .flex_shrink_0()
                    .pl_2()
                    .pr_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::text_muted())
                    .child(t("Direct Messages"))
                    .child(icon_button(
                        "new-dm",
                        Icon::Plus,
                        handle,
                        Action::OpenGroupPicker(None),
                    )),
            );

        for entry in entries.iter().cloned() {
            let id = entry.id;
            let selected = self.selected_channel == Some(id) && !friends_selected;
            let image = entry
                .avatar
                .as_deref()
                .and_then(|url| self.image(url, 64, 64));
            let face = match entry.status {
                Some(status) => avatar_with_status(
                    image,
                    &entry.name,
                    entry.seed,
                    32.0,
                    status,
                    theme::bg_sidebar(),
                ),
                None => avatar(image, &entry.name, entry.seed, 32.0),
            };
            let bright = selected || entry.unread;
            list = list.child(
                row_base(("dm", id.0), selected)
                    .h(px(42.0))
                    .gap_3()
                    .rounded(px(8.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if bright {
                        theme::text_bright()
                    } else {
                        theme::text_muted()
                    })
                    .when(entry.unread, |row| row.font_weight(FontWeight::SEMIBOLD))
                    .child(face)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child(entry.name))
                            .children(entry.subtitle.map(|subtitle| {
                                div()
                                    .truncate()
                                    .text_xs()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(theme::text_muted())
                                    .child(subtitle)
                            })),
                    )
                    .children((entry.mentions > 0).then(|| badge(entry.mentions)))
                    .on_click(act(handle, Action::SelectChannel(id)))
                    .on_mouse_down(
                        MouseButton::Right,
                        menu(handle, move |this| {
                            this.store
                                .channel(id)
                                .map(|c| this.dm_menu(c))
                                .unwrap_or_default()
                        }),
                    ),
            );
        }
        list.into_any_element()
    }

    fn render_user_panel(&mut self, handle: &Handle) -> AnyElement {
        let me = self.store.me().cloned();
        let name = me
            .as_ref()
            .map_or_else(String::new, |user| user.display_name().to_owned());
        let seed = me.as_ref().map_or(0, |user| user.id.0);
        let url = me
            .as_ref()
            .and_then(|user| cdn::avatar(&self.endpoints.cdn, user, 32));
        let image = url.as_deref().and_then(|url| self.image(url, 64, 64));
        let status = self.store.status();
        let line: SharedString = match self.status {
            Some(ConnStatus::Connected) => self
                .custom_status_line()
                .unwrap_or_else(|| status_label(status).into()),
            Some(ConnStatus::Reconnecting { .. }) => t("Reconnecting…").into(),
            _ => t("Connecting…").into(),
        };

        div()
            .h(px(56.0))
            .flex_shrink_0()
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .id("me")
                    .flex_1()
                    .min_w_0()
                    .h(px(44.0))
                    .px_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::bg_hover()))
                    .child(avatar_with_status(
                        image,
                        &name,
                        seed,
                        36.0,
                        status,
                        theme::bg_user_panel(),
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text_bright())
                                    .child(name),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(line),
                            ),
                    )
                    .on_click(act(handle, Action::StatusMenu)),
            )
            .children(self.render_voice_toggles(handle))
            .child(icon_button(
                "open-settings",
                Icon::Settings,
                handle,
                Action::OpenSettings,
            ))
            .into_any_element()
    }
}

/// The frame of a server icon with its unread marker and mention badge.
fn pill(selected: bool, unread: bool, mentions: u32) -> Div {
    div()
        .relative()
        .w_full()
        .h(px(40.0))
        .flex_shrink_0()
        .flex()
        .justify_center()
        .cursor_pointer()
        .children((selected || unread).then(|| {
            // Tall when selected, a dot when only unread.
            div()
                .absolute()
                .left_0()
                .top(px(if selected { 0.0 } else { 16.0 }))
                .w(px(4.0))
                .h(px(if selected { 40.0 } else { 8.0 }))
                .rounded_r_md()
                .bg(theme::text_bright())
        }))
        .children((mentions > 0).then(|| {
            div()
                .absolute()
                .right(px(10.0))
                .bottom(px(-2.0))
                .child(badge(mentions))
        }))
}

/// How a place of the bar looks while something is dragged over it.
fn drop_mark(
    style: gpui_kit::StyleRefinement,
    _: &Dragged,
    _: &mut gpui_kit::Window,
    _: &mut gpui_kit::App,
) -> gpui_kit::StyleRefinement {
    style.bg(gpui_kit::Rgba {
        a: 0.35,
        ..theme::accent()
    })
}

/// A drop handler that moves what was dragged to a place of the bar.
fn drop_to(
    handle: &Handle,
    to: rustcord_state::Place,
) -> impl Fn(&Dragged, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static {
    let handle = handle.clone();
    move |dragged, window, cx| {
        let action = Action::MoveInBar {
            dragged: *dragged,
            to,
        };
        let _ = handle.update(cx, |this, cx| this.run(action, window, cx));
    }
}

fn tile(selected: bool) -> Div {
    let _ = selected;
    // Discord's servers are rounded squares, chosen or not.
    div()
        .size(px(40.0))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(px(12.0))
}

/// A selectable line of the channel column.
fn row_base(id: impl Into<gpui_kit::ElementId>, selected: bool) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .h(px(32.0))
        .flex_shrink_0()
        .px_2()
        .flex()
        .items_center()
        .gap_2()
        .rounded_md()
        .cursor_pointer()
        .when(selected, |row| row.bg(theme::bg_selected()))
        .when(!selected, |row| {
            row.hover(|style| style.bg(theme::bg_hover()))
        })
}
