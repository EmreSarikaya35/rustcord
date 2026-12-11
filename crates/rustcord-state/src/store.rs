use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use rustcord_proto::Id;
use rustcord_proto::folders::{GuildFolder, GuildFolders};
use rustcord_proto::gateway::{
    Call, Event, MemberListItem, MemberListOp, MemberListUpdate, PassiveUpdate, Ready,
};
use rustcord_proto::model::{
    Channel, ChannelKind, Emoji, Guild, Member, Message, Permissions, Presence, Reaction,
    Relationship, Role, Status, User, UserGuildSettings, VoiceState,
};

use crate::messages::MessageBuffer;

/// How long a typing indicator stays up without being renewed.
pub const TYPING_TIMEOUT: Duration = Duration::from_secs(10);

/// Most users remembered for name lookups before the cache is pruned.
const MAX_CACHED_USERS: usize = 20_000;
/// Most deleted or edited messages the message log remembers.
const MAX_LOGGED: usize = 5_000;
/// Most earlier texts kept for one edited message.
const MAX_EDITS_PER_MESSAGE: usize = 20;

/// What a call changed, so the UI can redraw only that.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Change {
    /// The logged-in user or their status.
    SelfChanged,
    /// The list of servers, or a server's name, icon or availability.
    GuildsChanged,
    /// The channels of a server, or the DM list for `None`.
    ChannelsChanged(Option<Id>),
    /// The buffered messages of a channel.
    MessagesChanged(Id),
    /// The unread state or mention count of a channel.
    UnreadChanged(Id),
    /// Who is typing in a channel.
    TypingChanged(Id),
    /// The member sidebar of a server.
    MemberListChanged(Id),
    /// Names, roles or presences that may be visible anywhere.
    PeopleChanged,
    /// Who is in which voice channel of a server, or in private calls.
    VoiceChanged(Option<Id>),
    /// Friends and friend requests.
    RelationshipsChanged,
    /// The call of a private channel started, changed or ended.
    CallChanged(Id),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuildSummary {
    pub id: Id,
    pub name: String,
    pub icon: Option<String>,
    pub unavailable: bool,
    pub owner_id: Option<Id>,
    pub roles: Vec<Role>,
    pub emojis: Vec<Emoji>,
    pub stickers: Vec<rustcord_proto::model::Sticker>,
    pub member_count: u32,
}

/// One row of a server's member sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemberRow {
    /// A heading: `online`, `offline` or a role id.
    Group {
        id: String,
        count: u32,
    },
    Member(Id),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemberList {
    /// Which of the server's lists this is.
    pub list_id: String,
    pub rows: Vec<MemberRow>,
    pub member_count: u32,
    pub online_count: u32,
}

/// What is known about a user's membership of a server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemberInfo {
    pub nick: Option<String>,
    pub roles: Vec<Id>,
    pub avatar: Option<String>,
    /// Until when the member is timed out, as the server wrote it.
    pub timed_out_until: Option<String>,
}

#[derive(Clone, Copy, Debug, Default)]
struct ReadMarker {
    last_read: Option<Id>,
    mentions: u32,
}

#[derive(Debug, Default)]
pub struct Store {
    me: Option<User>,
    status: Status,
    guilds: Vec<GuildSummary>,
    /// The order of the server bar and its folders, once known.
    folders: Option<GuildFolders>,
    /// The status and custom status as the account's settings have them.
    status_settings: Option<rustcord_proto::status::StatusSettings>,
    channels: HashMap<Id, Channel>,
    /// Channel ids per server, sorted by position.
    guild_channels: HashMap<Id, Vec<Id>>,
    /// Thread ids per parent channel.
    threads: HashMap<Id, Vec<Id>>,
    private_channels: Vec<Id>,
    buffers: HashMap<Id, MessageBuffer>,
    /// Whether deleted messages and earlier texts of edited ones are kept.
    message_log: bool,
    /// Messages that were deleted while the log was on; they stay in view.
    deleted: HashSet<Id>,
    /// What edited messages said before, oldest first.
    edits: HashMap<Id, Vec<String>>,
    read: HashMap<Id, ReadMarker>,
    users: HashMap<Id, User>,
    members: HashMap<(Id, Id), MemberInfo>,
    presences: HashMap<Id, Presence>,
    settings: HashMap<Option<Id>, UserGuildSettings>,
    typing: HashMap<Id, Vec<(Id, Instant)>>,
    member_lists: HashMap<Id, MemberList>,
    /// Voice states per server (`None` for private calls), by user.
    voice: HashMap<Option<Id>, HashMap<Id, VoiceState>>,
    relationships: Vec<Relationship>,
    calls: HashMap<Id, Call>,
}

impl Store {
    pub fn new() -> Self {
        Self::default()
    }

    // ----- Queries -----

    pub fn me(&self) -> Option<&User> {
        self.me.as_ref()
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn guilds(&self) -> &[GuildSummary] {
        &self.guilds
    }

    /// The order of the server bar as the account's settings have it.
    pub fn guild_folders(&self) -> Option<&GuildFolders> {
        self.folders.as_ref()
    }

    /// The status and custom status as the account's settings have them.
    pub fn status_settings(&self) -> Option<&rustcord_proto::status::StatusSettings> {
        self.status_settings.as_ref()
    }

    /// Replaces the status settings, after the user changed them here.
    pub fn set_status_settings(&mut self, settings: rustcord_proto::status::StatusSettings) {
        self.status_settings = Some(settings);
    }

    /// Replaces the order of the server bar.
    pub fn set_guild_folders(&mut self, folders: Option<GuildFolders>) -> Vec<Change> {
        if self.folders == folders {
            return Vec::new();
        }
        self.folders = folders;
        vec![Change::GuildsChanged]
    }

    /// The server bar from top to bottom: the order of the account's
    /// settings, with the servers it does not name on top, newest first, as
    /// Discord places a server that was just joined. Servers that are named
    /// but not known stay in, so that writing the order back keeps them.
    pub fn arrangement(&self) -> Vec<GuildFolder> {
        let mut placed: HashSet<Id> = HashSet::new();
        let mut arranged = Vec::new();
        for folder in self.folders.iter().flat_map(|f| &f.folders) {
            let mut folder = folder.clone();
            folder.guild_ids.retain(|id| placed.insert(*id));
            if folder.guild_ids.is_empty() {
                continue;
            }
            if folder.id.is_none() && folder.guild_ids.len() > 1 {
                // Without an id it is not a folder: each server stands alone.
                arranged.extend(folder.guild_ids.iter().copied().map(GuildFolder::single));
            } else {
                arranged.push(folder);
            }
        }
        let mut unplaced: Vec<GuildFolder> = self
            .guilds
            .iter()
            .filter(|guild| !placed.contains(&guild.id))
            .map(|guild| GuildFolder::single(guild.id))
            .collect();
        if self.folders.is_some() {
            unplaced.reverse();
        }
        unplaced.extend(arranged);
        unplaced
    }

    pub fn guild(&self, id: Id) -> Option<&GuildSummary> {
        self.guilds.iter().find(|guild| guild.id == id)
    }

    pub fn user(&self, id: Id) -> Option<&User> {
        match &self.me {
            Some(me) if me.id == id => Some(me),
            _ => self.users.get(&id),
        }
    }

    pub fn member(&self, guild: Id, user: Id) -> Option<&MemberInfo> {
        self.members.get(&(guild, user))
    }

    /// The name to show for a user: server nickname, else display name.
    pub fn display_name(&self, guild: Option<Id>, user: Id) -> Option<&str> {
        let nick = guild
            .and_then(|guild| self.members.get(&(guild, user)))
            .and_then(|member| member.nick.as_deref())
            .filter(|nick| !nick.is_empty());
        nick.or_else(|| self.user(user).map(User::display_name))
    }

    /// The color of a member's highest colored role.
    pub fn member_color(&self, guild: Id, user: Id) -> Option<u32> {
        let member = self.members.get(&(guild, user))?;
        self.guild(guild)?
            .roles
            .iter()
            .filter(|role| role.color != 0 && member.roles.contains(&role.id))
            .max_by_key(|role| role.position)
            .map(|role| role.color)
    }

    pub fn role(&self, guild: Id, role: Id) -> Option<&Role> {
        self.guild(guild)?.roles.iter().find(|r| r.id == role)
    }

    pub fn presence(&self, user: Id) -> Option<&Presence> {
        self.presences.get(&user)
    }

    pub fn user_status(&self, user: Id) -> Status {
        if self.me.as_ref().is_some_and(|me| me.id == user) {
            return self.status;
        }
        self.presences
            .get(&user)
            .map_or(Status::Offline, |p| p.status)
    }

    pub fn relationships(&self) -> &[Relationship] {
        &self.relationships
    }

    pub fn member_list(&self, guild: Id) -> Option<&MemberList> {
        self.member_lists.get(&guild)
    }

    /// How many people's presence is held; for tests of the cache bounds.
    pub fn presence_count(&self) -> usize {
        self.presences.len()
    }

    pub fn call(&self, channel: Id) -> Option<&Call> {
        self.calls.get(&channel)
    }

    /// The ongoing calls in private channels.
    pub fn calls(&self) -> impl Iterator<Item = &Call> {
        self.calls.values()
    }

    /// The users connected to a voice channel.
    pub fn voice_states_in(&self, channel: Id) -> Vec<&VoiceState> {
        let guild = self.channels.get(&channel).and_then(|c| c.guild_id);
        let mut states: Vec<&VoiceState> = self
            .voice
            .get(&guild)
            .into_iter()
            .flat_map(HashMap::values)
            .filter(|state| state.channel_id == Some(channel))
            .collect();
        states.sort_by_key(|state| state.user_id);
        states
    }

    /// The voice state of a user in a server (`None`: in a private call).
    pub fn voice_state(&self, guild: Option<Id>, user: Id) -> Option<&VoiceState> {
        self.voice.get(&guild)?.get(&user)
    }

    /// The users typing in a channel right now, excluding the user themselves.
    pub fn typing_users(&self, channel: Id, now: Instant) -> Vec<Id> {
        let me = self.me.as_ref().map(|me| me.id);
        self.typing
            .get(&channel)
            .into_iter()
            .flatten()
            .filter(|(user, started)| {
                Some(*user) != me && now.saturating_duration_since(*started) < TYPING_TIMEOUT
            })
            .map(|(user, _)| *user)
            .collect()
    }

    /// The user's effective permissions in a channel. Everything is allowed
    /// in private channels and while the user's roles are not known.
    pub fn permissions(&self, channel: Id) -> Permissions {
        let Some(channel) = self.channels.get(&channel) else {
            return Permissions::ALL;
        };
        // Threads inherit from their parent channel.
        let channel = match channel.parent_id {
            Some(parent) if channel.kind.is_thread() => {
                self.channels.get(&parent).unwrap_or(channel)
            }
            _ => channel,
        };
        let (Some(guild_id), Some(me)) = (channel.guild_id, self.me.as_ref()) else {
            return Permissions::ALL;
        };
        let Some(guild) = self.guild(guild_id) else {
            return Permissions::ALL;
        };
        if guild.roles.is_empty() {
            return Permissions::ALL;
        }
        let Some(own) = self.members.get(&(guild_id, me.id)) else {
            // Hiding channels on a guess would be worse than showing them.
            return Permissions::ALL;
        };
        let roles = &own.roles[..];
        Permissions::compute(
            guild_id,
            guild.owner_id,
            me.id,
            roles,
            &guild.roles,
            &channel.permission_overwrites,
        )
    }

    /// What the user's roles allow in a server, before any channel changes
    /// it. `None` while the roles are not known; unlike [`Self::permissions`]
    /// this is for offering things that need a permission, where guessing
    /// "yes" would be wrong.
    pub fn guild_permissions(&self, guild_id: Id) -> Option<Permissions> {
        let me = self.me.as_ref()?;
        let guild = self.guild(guild_id)?;
        if guild.owner_id == Some(me.id) {
            return Some(Permissions::ALL);
        }
        if guild.roles.is_empty() {
            return None;
        }
        let own = self.members.get(&(guild_id, me.id))?;
        Some(Permissions::compute(
            guild_id,
            guild.owner_id,
            me.id,
            &own.roles,
            &guild.roles,
            &[],
        ))
    }

    /// Whether the user is known to have a permission in a server and, when
    /// a channel is given, in that channel.
    pub fn may(&self, guild: Id, channel: Option<Id>, needed: Permissions) -> bool {
        let Some(base) = self.guild_permissions(guild) else {
            return false;
        };
        match channel {
            Some(channel) => self.permissions(channel).contains(needed),
            None => base.contains(needed),
        }
    }

    /// The position of a member's highest role; 0 with none.
    fn top_role(&self, guild: &GuildSummary, user: Id) -> i32 {
        let Some(member) = self.members.get(&(guild.id, user)) else {
            return 0;
        };
        guild
            .roles
            .iter()
            .filter(|role| member.roles.contains(&role.id))
            .map(|role| role.position)
            .max()
            .unwrap_or(0)
    }

    /// Whether the user outranks another member: the owner outranks
    /// everyone, nobody outranks the owner or themselves, and otherwise the
    /// higher role wins.
    pub fn outranks(&self, guild_id: Id, user: Id) -> bool {
        let (Some(me), Some(guild)) = (self.me.as_ref(), self.guild(guild_id)) else {
            return false;
        };
        if user == me.id || guild.owner_id == Some(user) {
            return false;
        }
        guild.owner_id == Some(me.id) || self.top_role(guild, me.id) > self.top_role(guild, user)
    }

    /// The roles the user may give to others or take from them: those below
    /// their own highest role (all for the owner), without `@everyone`.
    pub fn assignable_roles(&self, guild_id: Id) -> Vec<&Role> {
        let (Some(me), Some(guild)) = (self.me.as_ref(), self.guild(guild_id)) else {
            return Vec::new();
        };
        let owner = guild.owner_id == Some(me.id);
        let top = self.top_role(guild, me.id);
        let mut roles: Vec<&Role> = guild
            .roles
            .iter()
            .filter(|role| role.id != guild_id && !role.managed && (owner || role.position < top))
            .collect();
        roles.sort_by_key(|role| std::cmp::Reverse(role.position));
        roles
    }

    /// The roles of a server, highest first, each with whether the user may
    /// change it: `@everyone` and whatever is below their own highest role.
    pub fn roles_for_editing(&self, guild_id: Id) -> Vec<(&Role, bool)> {
        let (Some(me), Some(guild)) = (self.me.as_ref(), self.guild(guild_id)) else {
            return Vec::new();
        };
        let owner = guild.owner_id == Some(me.id);
        let top = self.top_role(guild, me.id);
        let mut roles: Vec<(&Role, bool)> = guild
            .roles
            .iter()
            .map(|role| (role, owner || role.id == guild_id || role.position < top))
            .collect();
        roles.sort_by_key(|(role, _)| (std::cmp::Reverse(role.position), role.id));
        roles
    }

    /// Turns the message log on or off. While on, a deleted message stays
    /// in view marked as deleted, and an edited one keeps what it said
    /// before. Nothing is written to disk; turning it off forgets it all.
    pub fn set_message_log(&mut self, on: bool) {
        if self.message_log == on {
            return;
        }
        self.message_log = on;
        if !on {
            for buffer in self.buffers.values_mut() {
                for id in &self.deleted {
                    buffer.remove(*id);
                }
            }
            self.deleted.clear();
            self.edits.clear();
        }
    }

    /// Whether the message was deleted and is only kept by the message log.
    pub fn is_deleted(&self, message: Id) -> bool {
        self.deleted.contains(&message)
    }

    /// What the message said before each edit, oldest first.
    pub fn earlier_texts(&self, message: Id) -> &[String] {
        self.edits.get(&message).map_or(&[], Vec::as_slice)
    }

    /// Removes a message, or only marks it when the message log is on.
    /// Returns whether the channel's view changed.
    fn delete_message(&mut self, channel: Id, id: Id) -> bool {
        if !self.message_log {
            return self.buffers.get_mut(&channel).is_some_and(|b| b.remove(id));
        }
        if self.buffers.get(&channel).and_then(|b| b.get(id)).is_none() {
            return false;
        }
        if self.deleted.len() >= MAX_LOGGED {
            for old in self.deleted.drain() {
                for buffer in self.buffers.values_mut() {
                    buffer.remove(old);
                }
            }
        }
        self.deleted.insert(id)
    }

    pub fn can_view(&self, channel: Id) -> bool {
        self.permissions(channel)
            .contains(Permissions::VIEW_CHANNEL)
    }

    pub fn can_send(&self, channel: Id) -> bool {
        let Some(found) = self.channels.get(&channel) else {
            return false;
        };
        let needed = if found.kind.is_thread() {
            Permissions::SEND_MESSAGES_IN_THREADS
        } else {
            Permissions::SEND_MESSAGES
        };
        self.permissions(channel).contains(needed)
    }

    /// How many seconds the user has to wait between messages in a channel;
    /// 0 without slow mode and for those it does not apply to (whoever may
    /// manage the channel or its messages).
    pub fn slowmode(&self, channel: Id) -> u32 {
        let Some(found) = self.channels.get(&channel) else {
            return 0;
        };
        let permissions = self.permissions(channel);
        if permissions.contains(Permissions::MANAGE_MESSAGES)
            || permissions.contains(Permissions::MANAGE_CHANNELS)
        {
            return 0;
        }
        found.rate_limit_per_user
    }

    /// Active threads of a channel that the user has joined.
    pub fn threads_in(&self, parent: Id) -> Vec<&Channel> {
        self.threads
            .get(&parent)
            .into_iter()
            .flatten()
            .filter_map(|id| self.channels.get(id))
            .collect()
    }

    pub fn is_muted(&self, channel: Id) -> bool {
        let Some(found) = self.channels.get(&channel) else {
            return false;
        };
        let Some(settings) = self.settings.get(&found.guild_id) else {
            return false;
        };
        let muted = |id: Id| {
            settings
                .channel_overrides
                .iter()
                .any(|o| o.channel_id == id && o.is_muted())
        };
        settings.is_muted() || muted(channel) || found.parent_id.is_some_and(muted)
    }

    /// The notification settings of a server, or of direct messages; the
    /// defaults when the user never changed any.
    pub fn notify_settings(&self, guild: Option<Id>) -> UserGuildSettings {
        self.settings.get(&guild).cloned().unwrap_or_default()
    }

    /// Whether the user ever changed the notification settings there.
    pub fn has_notify_settings(&self, guild: Option<Id>) -> bool {
        self.settings.contains_key(&guild)
    }

    pub fn guild_is_muted(&self, guild: Id) -> bool {
        self.settings
            .get(&Some(guild))
            .is_some_and(UserGuildSettings::is_muted)
    }

    /// Whether a new message deserves a desktop notification.
    pub fn should_notify(&self, message: &Message) -> bool {
        let Some(me) = &self.me else {
            return false;
        };
        if message.author.id == me.id || self.status == Status::Dnd {
            return false;
        }
        let Some(channel) = self.channels.get(&message.channel_id) else {
            return false;
        };
        if self.is_muted(channel.id) {
            return false;
        }
        if channel.kind.is_private() {
            return true;
        }
        if self.mentions_me(message, channel.guild_id) {
            return true;
        }
        let settings = self.settings.get(&channel.guild_id);
        let level = settings
            .and_then(|s| {
                s.channel_overrides
                    .iter()
                    .find(|o| o.channel_id == channel.id)
                    .map(|o| o.message_notifications)
                    .filter(|level| *level != 3)
            })
            .or(settings.map(|s| s.message_notifications))
            // Without explicit settings, servers default to mentions only.
            .unwrap_or(1);
        level == 0
    }

    fn mentions_me(&self, message: &Message, guild: Option<Id>) -> bool {
        let Some(me) = &self.me else {
            return false;
        };
        if message.mentions.iter().any(|user| user.id == me.id) {
            return true;
        }
        let settings = self.settings.get(&guild);
        if message.mention_everyone && !settings.is_some_and(|s| s.suppress_everyone) {
            return true;
        }
        if message.mention_roles.is_empty() || settings.is_some_and(|s| s.suppress_roles) {
            return false;
        }
        guild
            .and_then(|guild| self.members.get(&(guild, me.id)))
            .is_some_and(|member| {
                message
                    .mention_roles
                    .iter()
                    .any(|r| member.roles.contains(r))
            })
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
        let Some(found) = self.channels.get(&channel) else {
            return false;
        };
        if found.guild_id.is_none() {
            // In a private conversation every message of someone else is
            // counted, and that count is what Discord goes by. The newest
            // message says nothing: it may be the user's own, sent from
            // another device, which moves no read marker.
            return self.mention_count(channel) > 0;
        }
        let Some(last) = found.last_message_id else {
            return false;
        };
        match self.read.get(&channel).and_then(|marker| marker.last_read) {
            Some(read) => last > read,
            None => true,
        }
    }

    /// The newest message the user has read in a channel.
    pub fn last_read(&self, channel: Id) -> Option<Id> {
        self.read.get(&channel).and_then(|marker| marker.last_read)
    }

    pub fn mention_count(&self, channel: Id) -> u32 {
        self.read.get(&channel).map_or(0, |marker| marker.mentions)
    }

    pub fn guild_is_unread(&self, guild: Id) -> bool {
        if self.guild_is_muted(guild) {
            return false;
        }
        self.guild_channels
            .get(&guild)
            .into_iter()
            .flatten()
            .any(|id| self.is_unread(*id) && !self.is_muted(*id) && self.can_view(*id))
    }

    /// Every channel with unread messages that is not muted, private
    /// conversations first, each group newest first.
    pub fn unread_channels(&self) -> Vec<Id> {
        let mut found: Vec<Id> = self
            .private_channels()
            .into_iter()
            .map(|c| c.id)
            .filter(|id| self.is_unread(*id) && !self.is_muted(*id))
            .collect();
        for guild in &self.guilds {
            if self.guild_is_muted(guild.id) {
                continue;
            }
            let mut unread: Vec<&Channel> = self
                .channels_in(guild.id)
                .into_iter()
                .filter(|c| c.kind.is_text_based() && !c.kind.is_voice())
                .filter(|c| self.is_unread(c.id) && !self.is_muted(c.id) && self.can_view(c.id))
                .collect();
            unread.sort_by_key(|c| std::cmp::Reverse(c.last_message_id));
            found.extend(unread.into_iter().map(|c| c.id));
        }
        found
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

    /// Opens a channel on a page from the middle of its history, as when
    /// jumping to an old message. Live messages are not appended to it.
    pub fn load_window(&mut self, channel: Id, messages: Vec<Message>) -> Vec<Change> {
        if !self.channels.contains_key(&channel) {
            return Vec::new();
        }
        let newest = messages.iter().map(|m| m.id).max();
        let at_latest = newest >= self.channels.get(&channel).and_then(|c| c.last_message_id);
        self.buffers
            .insert(channel, MessageBuffer::window(messages, at_latest));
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
            Event::ReadySupplemental(sup) => {
                for presence in &sup.presences {
                    self.presences.insert(presence.user_id, presence.clone());
                }
                for (guild, members) in &sup.members {
                    for member in members {
                        self.remember_member(*guild, member);
                    }
                }
                let mut changes = vec![Change::PeopleChanged];
                for state in &sup.voice_states {
                    changes.extend(self.set_voice_state(state.clone()));
                }
                if !sup.private_channels.is_empty() {
                    for channel in &sup.private_channels {
                        self.upsert_channel(channel.clone());
                    }
                    changes.push(Change::ChannelsChanged(None));
                }
                changes
            }
            Event::GuildCreate(guild) => {
                self.upsert_guild(guild);
                vec![
                    Change::GuildsChanged,
                    Change::ChannelsChanged(Some(guild.id)),
                ]
            }
            Event::GuildUpdate(guild) => {
                let Some(existing) = self.guilds.iter_mut().find(|g| g.id == guild.id) else {
                    return Vec::new();
                };
                existing.name.clone_from(&guild.name);
                existing.icon.clone_from(&guild.icon);
                existing.owner_id = guild.owner_id.or(existing.owner_id);
                if !guild.roles.is_empty() {
                    existing.roles.clone_from(&guild.roles);
                }
                if !guild.emojis.is_empty() {
                    existing.emojis.clone_from(&guild.emojis);
                }
                vec![
                    Change::GuildsChanged,
                    Change::ChannelsChanged(Some(guild.id)),
                ]
            }
            Event::GuildDelete { id, unavailable } => self.on_guild_delete(*id, *unavailable),
            Event::GuildRoleUpsert { guild_id, role } => {
                let Some(guild) = self.guilds.iter_mut().find(|g| g.id == *guild_id) else {
                    return Vec::new();
                };
                match guild.roles.iter_mut().find(|r| r.id == role.id) {
                    Some(existing) => *existing = role.clone(),
                    None => guild.roles.push(role.clone()),
                }
                vec![
                    Change::ChannelsChanged(Some(*guild_id)),
                    Change::PeopleChanged,
                ]
            }
            Event::GuildRoleDelete { guild_id, role_id } => {
                let Some(guild) = self.guilds.iter_mut().find(|g| g.id == *guild_id) else {
                    return Vec::new();
                };
                guild.roles.retain(|role| role.id != *role_id);
                vec![
                    Change::ChannelsChanged(Some(*guild_id)),
                    Change::PeopleChanged,
                ]
            }
            Event::GuildStickersUpdate { guild_id, stickers } => {
                if let Some(guild) = self.guilds.iter_mut().find(|g| g.id == *guild_id) {
                    guild.stickers.clone_from(stickers);
                }
                Vec::new()
            }
            Event::GuildEmojisUpdate { guild_id, emojis } => {
                if let Some(guild) = self.guilds.iter_mut().find(|g| g.id == *guild_id) {
                    guild.emojis.clone_from(emojis);
                }
                Vec::new()
            }
            Event::GuildMemberUpdate { guild_id, member } => {
                self.remember_member(*guild_id, member);
                let mut changes = vec![Change::PeopleChanged];
                if member.id() == self.me.as_ref().map(|me| me.id) {
                    // The user's own roles decide which channels are visible.
                    changes.push(Change::ChannelsChanged(Some(*guild_id)));
                }
                changes
            }
            Event::GuildMembersChunk {
                guild_id,
                members,
                presences,
            } => {
                for member in members {
                    self.remember_member(*guild_id, member);
                }
                for presence in presences {
                    self.presences.insert(presence.user_id, presence.clone());
                }
                vec![Change::PeopleChanged]
            }
            Event::GuildMemberListUpdate(update) => self.on_member_list(update),
            Event::ChannelCreate(channel) | Event::ChannelUpdate(channel) => {
                self.upsert_channel(channel.clone());
                vec![Change::ChannelsChanged(channel.guild_id)]
            }
            Event::ThreadCreate(channel) | Event::ThreadUpdate(channel) => {
                let archived = channel.thread_metadata.as_ref().is_some_and(|m| m.archived);
                if archived {
                    self.remove_channel(channel.id);
                } else {
                    self.upsert_channel(channel.clone());
                }
                vec![Change::ChannelsChanged(channel.guild_id)]
            }
            Event::ChannelDelete(channel) => match self.remove_channel(channel.id) {
                Some(removed) => vec![Change::ChannelsChanged(removed.guild_id)],
                None => Vec::new(),
            },
            Event::ThreadDelete { id } => match self.remove_channel(*id) {
                Some(removed) => vec![Change::ChannelsChanged(removed.guild_id)],
                None => Vec::new(),
            },
            Event::ChannelRecipientAdd { channel_id, user } => {
                self.remember_user(user);
                let Some(channel) = self.channels.get_mut(channel_id) else {
                    return Vec::new();
                };
                if !channel.recipients.iter().any(|r| r.id == user.id) {
                    channel.recipients.push(user.clone());
                }
                vec![Change::ChannelsChanged(None)]
            }
            Event::ChannelRecipientRemove { channel_id, user } => {
                let Some(channel) = self.channels.get_mut(channel_id) else {
                    return Vec::new();
                };
                channel.recipients.retain(|r| r.id != user.id);
                vec![Change::ChannelsChanged(None)]
            }
            Event::PassiveUpdate(update) => self.on_passive_update(update),
            Event::MessageCreate(message) => self.on_message_create(message),
            Event::MessageUpdate(update) => {
                let channel = update.channel_id;
                if self.message_log
                    && let Some(new) = &update.content
                    && let Some(old) = self.buffers.get(&channel).and_then(|b| b.get(update.id))
                    && old.content != *new
                    && !old.content.is_empty()
                {
                    if self.edits.len() >= MAX_LOGGED {
                        self.edits.clear();
                    }
                    let earlier = self.edits.entry(update.id).or_default();
                    if earlier.len() < MAX_EDITS_PER_MESSAGE {
                        earlier.push(old.content.clone());
                    }
                }
                let changed = self
                    .buffers
                    .get_mut(&channel)
                    .is_some_and(|b| b.update(update));
                messages_changed(channel, changed)
            }
            Event::MessageDelete { id, channel_id } => {
                let changed = self.delete_message(*channel_id, *id);
                messages_changed(*channel_id, changed)
            }
            Event::MessageDeleteBulk { ids, channel_id } => {
                let mut changed = false;
                for id in ids {
                    changed |= self.delete_message(*channel_id, *id);
                }
                messages_changed(*channel_id, changed)
            }
            Event::MessageAck {
                channel_id,
                message_id,
                mention_count,
            } => {
                if !self.channels.contains_key(channel_id) {
                    return Vec::new();
                }
                self.read.insert(
                    *channel_id,
                    ReadMarker {
                        last_read: Some(*message_id),
                        mentions: mention_count.unwrap_or(0),
                    },
                );
                vec![Change::UnreadChanged(*channel_id)]
            }
            Event::ReactionAdd(reaction) => {
                let me = self.is_me(reaction.user_id);
                self.edit_reactions(reaction.channel_id, reaction.message_id, |list| {
                    add_reaction(list, &reaction.emoji, 1, me)
                })
            }
            Event::PollVote(vote, add) => {
                let me = self.is_me(vote.user_id);
                let (answer, add) = (vote.answer_id, *add);
                let changed = self
                    .buffers
                    .get_mut(&vote.channel_id)
                    .is_some_and(|buffer| {
                        buffer.edit(vote.message_id, |message| {
                            let Some(poll) = &mut message.poll else {
                                return;
                            };
                            let counts = &mut poll.results.get_or_insert_default().answer_counts;
                            let index = match counts.iter().position(|c| c.id == answer) {
                                Some(index) => index,
                                None => {
                                    counts.push(rustcord_proto::model::PollCount {
                                        id: answer,
                                        ..Default::default()
                                    });
                                    counts.len() - 1
                                }
                            };
                            let count = &mut counts[index];
                            if add {
                                count.count += 1;
                            } else {
                                count.count = count.count.saturating_sub(1);
                            }
                            if me {
                                count.me_voted = add;
                            }
                        })
                    });
                messages_changed(vote.channel_id, changed)
            }
            Event::ReactionAddMany {
                channel_id,
                message_id,
                reactions,
            } => {
                let me = self.me.as_ref().map(|me| me.id);
                self.edit_reactions(*channel_id, *message_id, |list| {
                    for (emoji, users) in reactions {
                        let mine = users.iter().any(|user| Some(*user) == me);
                        add_reaction(list, emoji, users.len() as u32, mine);
                    }
                })
            }
            Event::ReactionRemove(reaction) => {
                let me = self.is_me(reaction.user_id);
                self.edit_reactions(reaction.channel_id, reaction.message_id, |list| {
                    if let Some(index) = list
                        .iter()
                        .position(|r| same_emoji(&r.emoji, &reaction.emoji))
                    {
                        let entry = &mut list[index];
                        entry.count = entry.count.saturating_sub(1);
                        if me {
                            entry.me = false;
                        }
                        if entry.count == 0 {
                            list.remove(index);
                        }
                    }
                })
            }
            Event::ReactionRemoveAll {
                channel_id,
                message_id,
            } => self.edit_reactions(*channel_id, *message_id, Vec::clear),
            Event::ReactionRemoveEmoji {
                channel_id,
                message_id,
                emoji,
            } => self.edit_reactions(*channel_id, *message_id, |list| {
                list.retain(|r| !same_emoji(&r.emoji, emoji));
            }),
            Event::TypingStart {
                channel_id,
                user_id,
                member,
            } => {
                if let (Some(member), Some(guild)) = (
                    member,
                    self.channels.get(channel_id).and_then(|c| c.guild_id),
                ) {
                    self.remember_member(guild, member);
                }
                self.set_typing(*channel_id, *user_id, Instant::now());
                vec![Change::TypingChanged(*channel_id)]
            }
            Event::PresenceUpdate(presence) => {
                if presence.status == Status::Offline {
                    // Offline is what an unknown person counts as anyway.
                    self.presences.remove(&presence.user_id);
                } else {
                    self.presences
                        .insert(presence.user_id, (**presence).clone());
                }
                vec![Change::PeopleChanged]
            }
            Event::VoiceStateUpdate { state, member } => {
                if let (Some(member), Some(guild)) = (member, state.guild_id) {
                    self.remember_member(guild, member);
                }
                self.set_voice_state((**state).clone())
            }
            Event::CallCreate(call) | Event::CallUpdate(call) => {
                let channel = call.channel_id;
                let mut changes = vec![Change::CallChanged(channel)];
                for state in &call.voice_states {
                    changes.extend(self.set_voice_state(state.clone()));
                }
                self.calls.insert(channel, (**call).clone());
                changes
            }
            Event::CallDelete { channel_id } => {
                self.calls.remove(channel_id);
                if let Some(states) = self.voice.get_mut(&None) {
                    states.retain(|_, state| state.channel_id != Some(*channel_id));
                }
                vec![Change::CallChanged(*channel_id), Change::VoiceChanged(None)]
            }
            Event::UserUpdate(user) => {
                self.me = Some((**user).clone());
                vec![Change::SelfChanged]
            }
            Event::SessionsReplace(status) => {
                self.status = *status;
                vec![Change::SelfChanged]
            }
            Event::RelationshipAdd(relationship) => {
                if let Some(user) = &relationship.user {
                    self.remember_user(user);
                }
                let mut relationship = (**relationship).clone();
                match self
                    .relationships
                    .iter_mut()
                    .find(|r| r.id == relationship.id)
                {
                    Some(existing) => {
                        relationship.user = relationship.user.or(existing.user.take());
                        *existing = relationship;
                    }
                    None => self.relationships.push(relationship),
                }
                vec![Change::RelationshipsChanged]
            }
            Event::RelationshipRemove { id } => {
                self.relationships.retain(|r| r.id != *id);
                vec![Change::RelationshipsChanged]
            }
            Event::GuildFoldersUpdate(folders) => self.set_guild_folders(Some(folders.clone())),
            Event::SettingsProto { folders, status } => {
                let mut changes = match folders {
                    Some(folders) => self.set_guild_folders(Some(folders.clone())),
                    None => Vec::new(),
                };
                if let Some(status) = status
                    && self.status_settings.as_ref() != Some(status)
                {
                    self.status_settings = Some(status.clone());
                    changes.push(Change::SelfChanged);
                }
                changes
            }
            Event::UserGuildSettingsUpdate(settings) => {
                let guild = settings.guild_id;
                self.settings.insert(guild, (**settings).clone());
                vec![Change::GuildsChanged, Change::ChannelsChanged(guild)]
            }
            Event::VoiceServerUpdate(_)
            | Event::StreamCreate { .. }
            | Event::StreamServerUpdate(_)
            | Event::StreamDelete { .. }
            | Event::Resumed
            | Event::Unknown { .. }
            | Event::Malformed { .. } => Vec::new(),
        }
    }

    fn is_me(&self, user: Id) -> bool {
        self.me.as_ref().is_some_and(|me| me.id == user)
    }

    fn remember_user(&mut self, user: &User) {
        // Partial user objects (id only) must not erase a known name.
        if user.username.is_empty() && self.users.contains_key(&user.id) {
            return;
        }
        if self.users.len() >= MAX_CACHED_USERS && !self.users.contains_key(&user.id) {
            // Crude but bounded: start over rather than track recency.
            // What is known about the user themselves decides which
            // channels they see, so that always stays.
            let me = self.me.as_ref().map(|me| me.id);
            self.users.retain(|id, _| Some(*id) == me);
            self.members.retain(|(_, user), _| Some(*user) == me);
        }
        self.users.insert(user.id, user.clone());
    }

    fn remember_member(&mut self, guild: Id, member: &Member) {
        if let Some(user) = &member.user {
            self.remember_user(user);
        }
        if let Some(id) = member.id() {
            self.remember_member_info(guild, id, member);
        }
    }

    fn remember_member_info(&mut self, guild: Id, user: Id, member: &Member) {
        self.members.insert(
            (guild, user),
            MemberInfo {
                nick: member.nick.clone(),
                roles: member.roles.clone(),
                avatar: member.avatar.clone(),
                timed_out_until: member.communication_disabled_until.clone(),
            },
        );
    }

    fn set_typing(&mut self, channel: Id, user: Id, now: Instant) {
        let typing = self.typing.entry(channel).or_default();
        typing.retain(|(other, started)| {
            *other != user && now.saturating_duration_since(*started) < TYPING_TIMEOUT
        });
        typing.push((user, now));
    }

    fn set_voice_state(&mut self, state: VoiceState) -> Vec<Change> {
        let guild = state.guild_id;
        let states = self.voice.entry(guild).or_default();
        if state.channel_id.is_some() {
            states.insert(state.user_id, state);
        } else {
            states.remove(&state.user_id);
        }
        vec![Change::VoiceChanged(guild)]
    }

    fn edit_reactions(
        &mut self,
        channel: Id,
        message: Id,
        edit: impl FnOnce(&mut Vec<Reaction>),
    ) -> Vec<Change> {
        let changed = self
            .buffers
            .get_mut(&channel)
            .is_some_and(|buffer| buffer.edit_reactions(message, edit));
        messages_changed(channel, changed)
    }

    fn on_passive_update(&mut self, update: &PassiveUpdate) -> Vec<Change> {
        let mut changes = Vec::new();
        for unread in &update.channels {
            if let Some(channel) = self.channels.get_mut(&unread.id)
                && unread.last_message_id > channel.last_message_id
            {
                channel.last_message_id = unread.last_message_id;
                changes.push(Change::UnreadChanged(unread.id));
            }
        }
        for member in &update.members {
            self.remember_member(update.guild_id, member);
        }
        let voice_changed =
            !update.voice_states.is_empty() || !update.removed_voice_states.is_empty();
        for state in &update.voice_states {
            let mut state = state.clone();
            state.guild_id = Some(update.guild_id);
            self.set_voice_state(state);
        }
        if let Some(states) = self.voice.get_mut(&Some(update.guild_id)) {
            for user in &update.removed_voice_states {
                states.remove(user);
            }
        }
        if voice_changed {
            changes.push(Change::VoiceChanged(Some(update.guild_id)));
        }
        changes
    }

    fn on_member_list(&mut self, update: &MemberListUpdate) -> Vec<Change> {
        let guild = update.guild_id;
        // A server has one list per set of channels with the same audience.
        // Only one is shown, the one synced last.
        let synced = update
            .ops
            .iter()
            .any(|op| matches!(op, MemberListOp::Sync { .. }));
        let shown = self
            .member_lists
            .get(&guild)
            .map(|list| list.list_id.as_str());
        if shown.is_some_and(|shown| shown != update.list_id) && !synced {
            return Vec::new();
        }
        let mut rows = self
            .member_lists
            .remove(&guild)
            .filter(|list| list.list_id == update.list_id)
            .map(|list| list.rows)
            .unwrap_or_default();
        for op in &update.ops {
            match op {
                MemberListOp::Sync { start, items } => {
                    let new: Vec<MemberRow> = items
                        .iter()
                        .map(|item| self.member_row(guild, item))
                        .collect();
                    if rows.len() < *start {
                        continue;
                    }
                    // One range is subscribed, so a sync holds everything
                    // from its start to the end of what is known.
                    rows.truncate(*start);
                    rows.extend(new);
                }
                MemberListOp::Insert { index, item } => {
                    let row = self.member_row(guild, item);
                    rows.insert((*index).min(rows.len()), row);
                }
                MemberListOp::Update { index, item } => {
                    let row = self.member_row(guild, item);
                    if let Some(slot) = rows.get_mut(*index) {
                        *slot = row;
                    }
                }
                MemberListOp::Delete { index } => {
                    if *index < rows.len() {
                        rows.remove(*index);
                    }
                }
                MemberListOp::Invalidate { start, .. } => rows.truncate(*start),
            }
        }
        self.member_lists.insert(
            guild,
            MemberList {
                list_id: update.list_id.clone(),
                rows,
                member_count: update.member_count,
                online_count: update.online_count,
            },
        );
        vec![Change::MemberListChanged(guild)]
    }

    fn member_row(&mut self, guild: Id, item: &MemberListItem) -> MemberRow {
        match item {
            MemberListItem::Group(group) => MemberRow::Group {
                id: group.id.clone(),
                count: group.count,
            },
            MemberListItem::Member { member, presence } => {
                self.remember_member(guild, member);
                let id = member.id().unwrap_or(Id(0));
                if let Some(presence) = presence {
                    let mut presence = (**presence).clone();
                    presence.user_id = id;
                    self.presences.insert(id, presence);
                }
                MemberRow::Member(id)
            }
        }
    }

    fn on_ready(&mut self, ready: &Ready) -> Vec<Change> {
        let message_log = self.message_log;
        *self = Self::default();
        self.message_log = message_log;
        self.me = Some(ready.user.clone());
        self.status = ready.status;
        self.folders.clone_from(&ready.guild_folders);
        self.status_settings.clone_from(&ready.status_settings);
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
        for relationship in &ready.relationships {
            if let Some(user) = &relationship.user {
                self.remember_user(user);
            }
        }
        self.relationships.clone_from(&ready.relationships);
        for settings in &ready.user_guild_settings {
            self.settings.insert(settings.guild_id, settings.clone());
        }
        for presence in &ready.presences {
            self.presences.insert(presence.user_id, presence.clone());
        }
        vec![
            Change::SelfChanged,
            Change::GuildsChanged,
            Change::ChannelsChanged(None),
            Change::RelationshipsChanged,
        ]
    }

    fn upsert_guild(&mut self, guild: &Guild) {
        let summary = GuildSummary {
            id: guild.id,
            name: guild.name.clone(),
            icon: guild.icon.clone(),
            unavailable: guild.unavailable,
            owner_id: guild.owner_id,
            roles: guild.roles.clone(),
            emojis: guild.emojis.clone(),
            stickers: guild.stickers.clone(),
            member_count: guild.member_count,
        };
        for member in &guild.members {
            self.remember_member(guild.id, member);
        }
        for state in &guild.voice_states {
            let mut state = state.clone();
            state.guild_id = Some(guild.id);
            self.set_voice_state(state);
        }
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
        for channel in guild.channels.iter().chain(&guild.threads) {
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
                for thread in self.threads.remove(&channel).unwrap_or_default() {
                    self.forget_channel(thread);
                }
                self.forget_channel(channel);
            }
            self.member_lists.remove(&id);
            self.voice.remove(&Some(id));
            self.settings.remove(&Some(id));
            self.members.retain(|(guild, _), _| *guild != id);
        }
        vec![Change::GuildsChanged]
    }

    fn upsert_channel(&mut self, mut channel: Channel) {
        let id = channel.id;
        if let Some(existing) = self.channels.get(&id) {
            // Updates do not always repeat what is already known.
            channel.last_message_id = channel.last_message_id.or(existing.last_message_id);
            channel.guild_id = channel.guild_id.or(existing.guild_id);
            if channel.recipients.is_empty() && !channel.recipient_ids.is_empty() {
                channel.recipients.clone_from(&existing.recipients);
            }
        }
        if channel.recipients.is_empty() {
            let known: Vec<User> = channel
                .recipient_ids
                .iter()
                .filter_map(|id| self.users.get(id).cloned())
                .collect();
            channel.recipients = known;
        }
        for user in &channel.recipients {
            if !user.username.is_empty() {
                self.users.insert(user.id, user.clone());
            }
        }
        if channel.kind.is_thread() {
            if let Some(parent) = channel.parent_id {
                let ids = self.threads.entry(parent).or_default();
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            self.channels.insert(id, channel);
            return;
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
        if channel.kind.is_thread() {
            if let Some(ids) = channel.parent_id.and_then(|p| self.threads.get_mut(&p)) {
                ids.retain(|other| *other != id);
            }
            return Some(channel);
        }
        for thread in self.threads.remove(&id).unwrap_or_default() {
            self.forget_channel(thread);
        }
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
        self.typing.remove(&id);
        self.channels.remove(&id)
    }

    fn on_message_create(&mut self, message: &Message) -> Vec<Change> {
        let channel_id = message.channel_id;
        let Some(channel) = self.channels.get_mut(&channel_id) else {
            return Vec::new();
        };
        channel.last_message_id = channel.last_message_id.max(Some(message.id));
        let guild = channel.guild_id;
        let private = channel.kind == ChannelKind::Dm || channel.kind == ChannelKind::GroupDm;

        self.remember_user(&message.author);
        if let (Some(guild), Some(member)) = (guild, &message.member) {
            self.remember_member_info(guild, message.author.id, member);
        }
        for user in &message.mentions {
            self.remember_user(user);
        }

        let mut changes = Vec::new();
        if let Some(buffer) = self.buffers.get_mut(&channel_id)
            && buffer.push_live(message.clone())
        {
            changes.push(Change::MessagesChanged(channel_id));
        }
        // Whoever sent a message is no longer typing.
        if let Some(typing) = self.typing.get_mut(&channel_id) {
            let before = typing.len();
            typing.retain(|(user, _)| *user != message.author.id);
            if typing.len() != before {
                changes.push(Change::TypingChanged(channel_id));
            }
        }

        let mentioned = self.mentions_me(message, guild);
        let own = self.is_me(message.author.id);
        let marker = self.read.entry(channel_id).or_default();
        if own {
            // Sending a message reads the channel up to it.
            marker.last_read = marker.last_read.max(Some(message.id));
        } else {
            if mentioned || private {
                marker.mentions += 1;
            }
            changes.push(Change::UnreadChanged(channel_id));
        }
        if private {
            // The DM list is ordered by recency.
            changes.push(Change::ChannelsChanged(None));
        }
        changes
    }
}

fn same_emoji(a: &Emoji, b: &Emoji) -> bool {
    match (a.id, b.id) {
        (Some(a), Some(b)) => a == b,
        (None, None) => a.name == b.name,
        _ => false,
    }
}

fn add_reaction(list: &mut Vec<Reaction>, emoji: &Emoji, count: u32, me: bool) {
    match list.iter_mut().find(|r| same_emoji(&r.emoji, emoji)) {
        Some(existing) => {
            existing.count += count;
            existing.me |= me;
        }
        None => list.push(Reaction {
            count,
            me,
            emoji: emoji.clone(),
        }),
    }
}

fn messages_changed(channel: Id, changed: bool) -> Vec<Change> {
    if changed {
        vec![Change::MessagesChanged(channel)]
    } else {
        Vec::new()
    }
}
