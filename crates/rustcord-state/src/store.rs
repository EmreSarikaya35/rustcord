use std::collections::HashMap;

use rustcord_proto::Id;
use rustcord_proto::gateway::{Event, Ready};
use rustcord_proto::model::{Channel, Guild, Message, User};

use crate::messages::MessageBuffer;

/// What a call changed, so the UI can redraw only that.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Change {
    /// The logged-in user.
    SelfChanged,
    /// The list of servers, or a server's name, icon or availability.
    GuildsChanged,
    /// The channels of a server, or the DM list for `None`.
    ChannelsChanged(Option<Id>),
    /// The buffered messages of a channel.
    MessagesChanged(Id),
    /// The unread state or mention count of a channel.
    UnreadChanged(Id),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuildSummary {
    pub id: Id,
    pub name: String,
    pub icon: Option<String>,
    pub unavailable: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct ReadMarker {
    last_read: Option<Id>,
    mentions: u32,
}

#[derive(Debug, Default)]
pub struct Store {
    me: Option<User>,
    guilds: Vec<GuildSummary>,
    channels: HashMap<Id, Channel>,
    /// Channel ids per server, sorted by position.
    guild_channels: HashMap<Id, Vec<Id>>,
    private_channels: Vec<Id>,
    buffers: HashMap<Id, MessageBuffer>,
    read: HashMap<Id, ReadMarker>,
}

impl Store {
    pub fn new() -> Self {
        Self::default()
    }

    // ----- Queries -----

    pub fn me(&self) -> Option<&User> {
        self.me.as_ref()
    }

    pub fn guilds(&self) -> &[GuildSummary] {
        &self.guilds
    }

    pub fn channel(&self, id: Id) -> Option<&Channel> {
        self.channels.get(&id)
    }

    /// The channels of a server, sorted by position.
    pub fn channels_in(&self, guild: Id) -> Vec<&Channel> {
        self.guild_channels
            .get(&guild)
            .into_iter()
            .flatten()
            .filter_map(|id| self.channels.get(id))
            .collect()
    }

    /// DMs and group DMs, most recently active first.
    pub fn private_channels(&self) -> Vec<&Channel> {
        let mut channels: Vec<&Channel> = self
            .private_channels
            .iter()
            .filter_map(|id| self.channels.get(id))
            .collect();
        channels.sort_by_key(|c| std::cmp::Reverse(c.last_message_id.unwrap_or(c.id)));
        channels
    }

    /// The buffered messages of a channel, oldest first. Empty until the
    /// channel has been opened with [`Store::load_latest`].
    pub fn messages(&self, channel: Id) -> impl DoubleEndedIterator<Item = &Message> {
        self.buffers
            .get(&channel)
            .into_iter()
            .flat_map(MessageBuffer::iter)
    }

    /// Whether the buffer reaches the newest message of the channel.
    pub fn is_at_latest(&self, channel: Id) -> bool {
        self.buffers
            .get(&channel)
            .is_some_and(MessageBuffer::is_at_latest)
    }

    /// Whether older history may exist before the start of the buffer.
    pub fn has_older(&self, channel: Id) -> bool {
        self.buffers
            .get(&channel)
            .is_some_and(MessageBuffer::has_older)
    }

    pub fn is_unread(&self, channel: Id) -> bool {
        let Some(last) = self.channels.get(&channel).and_then(|c| c.last_message_id) else {
            return false;
        };
        match self.read.get(&channel).and_then(|marker| marker.last_read) {
            Some(read) => last > read,
            None => true,
        }
    }

    pub fn mention_count(&self, channel: Id) -> u32 {
        self.read.get(&channel).map_or(0, |marker| marker.mentions)
    }

    pub fn guild_is_unread(&self, guild: Id) -> bool {
        self.guild_channels
            .get(&guild)
            .into_iter()
            .flatten()
            .any(|id| self.is_unread(*id))
    }

    pub fn guild_mention_count(&self, guild: Id) -> u32 {
        self.guild_channels
            .get(&guild)
            .into_iter()
            .flatten()
            .map(|id| self.mention_count(*id))
            .sum()
    }

    // ----- History loaded over HTTP -----

    /// Opens a channel on its newest page of messages, replacing any buffer.
    pub fn load_latest(&mut self, channel: Id, messages: Vec<Message>) -> Vec<Change> {
        if !self.channels.contains_key(&channel) {
            return Vec::new();
        }
        self.buffers
            .insert(channel, MessageBuffer::latest(messages));
        vec![Change::MessagesChanged(channel)]
    }

    /// Adds a page of older history to an open channel.
    pub fn prepend_older(&mut self, channel: Id, page: Vec<Message>) -> Vec<Change> {
        let changed = self
            .buffers
            .get_mut(&channel)
            .is_some_and(|buffer| buffer.prepend(page));
        messages_changed(channel, changed)
    }

    /// Records that the start of a channel's history has been reached.
    pub fn mark_history_start(&mut self, channel: Id) {
        if let Some(buffer) = self.buffers.get_mut(&channel) {
            buffer.mark_history_start();
        }
    }

    // ----- Gateway events -----

    pub fn apply(&mut self, event: &Event) -> Vec<Change> {
        match event {
            Event::Ready(ready) => self.on_ready(ready),
            Event::GuildCreate(guild) => {
                self.upsert_guild(guild);
                vec![
                    Change::GuildsChanged,
                    Change::ChannelsChanged(Some(guild.id)),
                ]
            }
            Event::GuildDelete { id, unavailable } => self.on_guild_delete(*id, *unavailable),
            Event::ChannelCreate(channel) | Event::ChannelUpdate(channel) => {
                self.upsert_channel(channel.clone());
                vec![Change::ChannelsChanged(channel.guild_id)]
            }
            Event::ChannelDelete(channel) => match self.remove_channel(channel.id) {
                Some(removed) => vec![Change::ChannelsChanged(removed.guild_id)],
                None => Vec::new(),
            },
            Event::MessageCreate(message) => self.on_message_create(message),
            Event::MessageUpdate(update) => {
                let channel = update.channel_id;
                let changed = self
                    .buffers
                    .get_mut(&channel)
                    .is_some_and(|b| b.update(update));
                messages_changed(channel, changed)
            }
            Event::MessageDelete { id, channel_id } => {
                let changed = self
                    .buffers
                    .get_mut(channel_id)
                    .is_some_and(|b| b.remove(*id));
                messages_changed(*channel_id, changed)
            }
            Event::MessageAck {
                channel_id,
                message_id,
            } => {
                if !self.channels.contains_key(channel_id) {
                    return Vec::new();
                }
                self.read.insert(
                    *channel_id,
                    ReadMarker {
                        last_read: Some(*message_id),
                        mentions: 0,
                    },
                );
                vec![Change::UnreadChanged(*channel_id)]
            }
            Event::Resumed | Event::Unknown { .. } => Vec::new(),
        }
    }

    fn on_ready(&mut self, ready: &Ready) -> Vec<Change> {
        *self = Self::default();
        self.me = Some(ready.user.clone());
        for guild in &ready.guilds {
            self.upsert_guild(guild);
        }
        for channel in &ready.private_channels {
            self.upsert_channel(channel.clone());
        }
        for state in &ready.read_state {
            self.read.insert(
                state.channel_id,
                ReadMarker {
                    last_read: state.last_message_id,
                    mentions: state.mention_count,
                },
            );
        }
        vec![
            Change::SelfChanged,
            Change::GuildsChanged,
            Change::ChannelsChanged(None),
        ]
    }

    fn upsert_guild(&mut self, guild: &Guild) {
        let summary = GuildSummary {
            id: guild.id,
            name: guild.name.clone(),
            icon: guild.icon.clone(),
            unavailable: guild.unavailable,
        };
        match self.guilds.iter_mut().find(|g| g.id == guild.id) {
            Some(existing) => *existing = summary,
            None => self.guilds.push(summary),
        }
        // The payload carries the complete channel list; drop what it omits.
        let stale: Vec<Id> = self
            .guild_channels
            .get(&guild.id)
            .into_iter()
            .flatten()
            .copied()
            .filter(|id| !guild.channels.iter().any(|c| c.id == *id))
            .collect();
        for id in stale {
            self.remove_channel(id);
        }
        for channel in &guild.channels {
            let mut channel = channel.clone();
            channel.guild_id = Some(guild.id);
            self.upsert_channel(channel);
        }
    }

    fn on_guild_delete(&mut self, id: Id, unavailable: bool) -> Vec<Change> {
        let Some(index) = self.guilds.iter().position(|g| g.id == id) else {
            return Vec::new();
        };
        if unavailable {
            self.guilds[index].unavailable = true;
        } else {
            self.guilds.remove(index);
            for channel in self.guild_channels.remove(&id).unwrap_or_default() {
                self.forget_channel(channel);
            }
        }
        vec![Change::GuildsChanged]
    }

    fn upsert_channel(&mut self, mut channel: Channel) {
        let id = channel.id;
        if let Some(existing) = self.channels.get(&id) {
            // Updates do not always repeat what is already known.
            channel.last_message_id = channel.last_message_id.or(existing.last_message_id);
            channel.guild_id = channel.guild_id.or(existing.guild_id);
        }
        match channel.guild_id {
            Some(guild) => {
                self.channels.insert(id, channel);
                let ids = self.guild_channels.entry(guild).or_default();
                if !ids.contains(&id) {
                    ids.push(id);
                }
                let channels = &self.channels;
                ids.sort_by_key(|id| channels.get(id).map(|c| (c.position, c.id)));
            }
            None => {
                self.channels.insert(id, channel);
                if !self.private_channels.contains(&id) {
                    self.private_channels.push(id);
                }
            }
        }
    }

    fn remove_channel(&mut self, id: Id) -> Option<Channel> {
        let channel = self.forget_channel(id)?;
        match channel.guild_id {
            Some(guild) => {
                if let Some(ids) = self.guild_channels.get_mut(&guild) {
                    ids.retain(|other| *other != id);
                }
            }
            None => self.private_channels.retain(|other| *other != id),
        }
        Some(channel)
    }

    /// Drops a channel's data without touching the lists that reference it.
    fn forget_channel(&mut self, id: Id) -> Option<Channel> {
        self.buffers.remove(&id);
        self.read.remove(&id);
        self.channels.remove(&id)
    }

    fn on_message_create(&mut self, message: &Message) -> Vec<Change> {
        let channel_id = message.channel_id;
        let Some(channel) = self.channels.get_mut(&channel_id) else {
            return Vec::new();
        };
        channel.last_message_id = channel.last_message_id.max(Some(message.id));

        let mut changes = Vec::new();
        if let Some(buffer) = self.buffers.get_mut(&channel_id)
            && buffer.push_live(message.clone())
        {
            changes.push(Change::MessagesChanged(channel_id));
        }

        let me = self.me.as_ref().map(|user| user.id);
        let marker = self.read.entry(channel_id).or_default();
        if Some(message.author.id) == me {
            // Sending a message reads the channel up to it.
            marker.last_read = marker.last_read.max(Some(message.id));
        } else {
            let mentioned =
                message.mention_everyone || message.mentions.iter().any(|u| Some(u.id) == me);
            if mentioned {
                marker.mentions += 1;
            }
            changes.push(Change::UnreadChanged(channel_id));
        }
        changes
    }
}

fn messages_changed(channel: Id, changed: bool) -> Vec<Change> {
    if changed {
        vec![Change::MessagesChanged(channel)]
    } else {
        Vec::new()
    }
}
