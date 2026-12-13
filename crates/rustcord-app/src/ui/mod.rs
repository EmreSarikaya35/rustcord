//! The application window: its state, and what happens when something is
//! clicked, typed or received. Drawing lives in the submodules.

mod call;
mod chat;
mod inbox;
mod keybinds;
mod listening;
mod login;
mod manage;
mod memo;
mod moderation;
mod overlays;
mod panels;
mod picker;
pub mod rows;
mod settings;
mod share;
mod sidebar;
mod social;
mod update;
mod voice;
mod widgets;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Entity, FocusHandle, Focusable, Keystroke, ListAlignment,
    ListScrollEvent, ListState, PathPromptOptions, Pixels, Point, RenderImage, SharedString,
    Subscription, Task, Window, div, px,
};
use rustcord_proto::Id;
use rustcord_proto::gateway::conn::{ConnStatus, GatewayUpdate};
use rustcord_proto::gateway::{Event, FatalReason, GuildSubscription, Outgoing};
use rustcord_proto::model::{Channel, ChannelKind, Emoji, Message, Status};
use rustcord_proto::rest::SearchPage;
use rustcord_state::{Change, Store};
use rustcord_voice::sounds::Cue;

use crate::backend::{self, Backend, BackendEvent, Command, LoginOutcome, VideoSource};
use crate::config::{self, Endpoints, Settings};
use crate::i18n::{fill, t};
use crate::images::ImageCache;
use crate::keybinds::{Hotkeys, KeyAction, Keybinds};
use crate::theme;
use crate::theme::Palette;
use crate::voice::MicGate;
use rows::{Pending, Row, RowContext};
pub(crate) use social::Prompt;

/// Older history is requested when the first visible row is this close to
/// the top of what is loaded.
const LOAD_OLDER_THRESHOLD: usize = 5;

/// How often a typing notice is sent while the user keeps typing.
const TYPING_INTERVAL: Duration = Duration::from_secs(8);

/// Codes the login screen shows by itself after the first ran out.
const MAX_QR_RENEWALS: u32 = 5;

/// How long the login form stays shut after this many failed tries in a
/// row: 5 seconds, doubling up to five minutes.
fn login_lock(failures: u32) -> Duration {
    let doubled = 5u64.saturating_mul(1 << failures.saturating_sub(1).min(10));
    Duration::from_secs(doubled.min(300))
}

const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;

/// What the area right of the channel list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MainView {
    Chat,
    /// The call the user is in: everyone's tile, cameras and screens.
    Call,
    Friends(FriendsTab),
    /// A part of Discord that only its own web app serves.
    Store(StorePage),
}

/// The parts of Discord rustcord hands to the browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StorePage {
    Nitro,
    Shop,
    Quests,
}

impl StorePage {
    pub const ALL: [Self; 3] = [Self::Nitro, Self::Shop, Self::Quests];

    pub fn label(self) -> &'static str {
        match self {
            Self::Nitro => "Nitro",
            Self::Shop => t("Shop"),
            Self::Quests => t("Quests"),
        }
    }

    pub fn icon(self) -> crate::icons::Icon {
        use crate::icons::Icon;
        match self {
            Self::Nitro => Icon::Nitro,
            Self::Shop => Icon::Shop,
            Self::Quests => Icon::Quests,
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::Nitro => t("Subscribe to Nitro, manage your subscription and send gifts."),
            Self::Shop => t("Avatar decorations, profile effects and nameplates."),
            Self::Quests => t("Finish quests from games and claim their rewards."),
        }
    }

    /// Where the official web app shows this.
    pub fn url(self) -> &'static str {
        match self {
            Self::Nitro => "https://discord.com/store",
            Self::Shop => "https://discord.com/shop",
            Self::Quests => "https://discord.com/quest-home",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FriendsTab {
    Online,
    All,
    Pending,
    Blocked,
    /// The page that sends a friend request by username.
    Add,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoginMode {
    Password,
    Token,
}

/// Where the login by QR code stands.
#[derive(Clone)]
pub(crate) enum QrState {
    Loading,
    /// The code to scan: its width in modules and which of them are dark.
    Code(Rc<(usize, Vec<bool>)>),
    /// Scanned by this user, who has yet to approve on the phone.
    Scanned(SharedString),
    Failed(SharedString),
}

struct QrTask {
    abort: tokio::task::AbortHandle,
    _reader: gpui_kit::Task<()>,
}

impl Drop for QrTask {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

/// The modules of the QR code for a text.
fn qr_modules(text: &str) -> Option<(usize, Vec<bool>)> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let dark = code
        .to_colors()
        .into_iter()
        .map(|color| color == qrcode::Color::Dark)
        .collect();
    Some((code.width(), dark))
}

pub(crate) struct LoginForm {
    mode: LoginMode,
    email: Entity<InputState>,
    password: Entity<InputState>,
    token: Entity<InputState>,
    code: Entity<InputState>,
    /// Set while a second factor is being asked for.
    ticket: Option<String>,
    busy: bool,
    error: Option<SharedString>,
    /// The login by QR code that runs next to the form.
    pub(crate) qr: QrState,
    /// Abandons the QR code login when dropped or replaced.
    qr_task: Option<QrTask>,
    /// Codes shown one after the other without the user asking.
    qr_renewals: u32,
    /// Password or code logins that failed in a row.
    failures: u32,
    /// No password or code is sent before this.
    locked_until: Option<Instant>,
}

/// Something drawn above everything else until dismissed.
/// A list that flies out of the card above the user panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelfSub {
    Status,
    Accounts,
}

/// A page of the picker that opens from the composer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickerTab {
    Gifs,
    Stickers,
    Emoji,
}

/// A page of the inbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InboxTab {
    Unreads,
    Mentions,
}

pub(crate) enum Overlay {
    /// Unread channels and mentions, hanging from the title strip.
    Inbox(InboxTab),
    /// The card that opens above the user panel.
    SelfMenu(Option<SelfSub>),
    /// What is known about a channel the account cannot open.
    HiddenChannel(Id),
    /// What to share and how, before a screen share starts.
    ScreenShare,
    Menu {
        position: Point<Pixels>,
        items: Vec<MenuItem>,
    },
    EmojiPicker {
        position: Point<Pixels>,
        /// React to this message; `None` inserts into the composer.
        message: Option<Id>,
        tab: PickerTab,
    },
    ImageViewer {
        url: String,
        width: u32,
        height: u32,
    },
    Profile {
        user: Id,
        position: Point<Pixels>,
    },
    Switcher,
    Settings,
    /// The notification settings of a server (or of direct messages), or
    /// of one channel in it.
    Notifications {
        guild: Option<Id>,
        channel: Option<Id>,
    },
    /// Asks for the user's nickname in a server.
    Nickname(Id),
    /// A question answered by typing one line.
    Prompt(Prompt),
    /// How loud someone is played in calls.
    UserVolume(Id),
    /// Picks the voice channel someone is moved to.
    MoveUser {
        guild: Id,
        user: Id,
    },
    /// Asks for how long to mute a server or a channel.
    MuteFor {
        guild: Option<Id>,
        channel: Option<Id>,
    },
    /// Picks friends for a new conversation, or for the one given.
    GroupPicker(Option<Id>),
    EditChannel(Id),
    NewChannel {
        guild: Id,
        parent: Option<Id>,
    },
    EditGuild(Id),
    /// Roles, timeout, kick and ban of a member of a server.
    Member {
        guild: Id,
        user: Id,
    },
    /// An invite link that was just made.
    Invite(SharedString),
    /// Asks for the name of a server to create.
    NewGuild,
    /// Who is banned from a server.
    Bans(Id),
    AuditLog(Id),
    /// What a role or member may do in one channel.
    ChannelPermissions {
        channel: Id,
        target: Option<Id>,
    },
    /// The roles of a server, with one of them being changed.
    Roles {
        guild: Id,
        role: Option<Id>,
    },
    Confirm {
        text: SharedString,
        confirm_label: SharedString,
        action: Action,
    },
}

#[derive(Clone)]
pub(crate) struct MenuItem {
    label: SharedString,
    danger: bool,
    icon: Option<crate::icons::Icon>,
    action: Action,
}

impl MenuItem {
    fn new(label: impl Into<SharedString>, action: Action) -> Self {
        Self {
            label: label.into(),
            danger: false,
            icon: None,
            action,
        }
    }

    /// Draws a picture before the label.
    fn icon(mut self, icon: crate::icons::Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

/// Everything a click can ask for. Keeping these as data lets menus, buttons
/// and shortcuts share one implementation.
#[derive(Clone, Debug)]
pub(crate) enum Action {
    SelectGuild(Option<Id>),
    /// Open or close a folder of the server bar.
    ToggleFolder(i64),
    /// Something dragged in the server bar was dropped.
    MoveInBar {
        dragged: sidebar::Dragged,
        to: rustcord_state::Place,
    },
    SelectChannel(Id),
    ShowFriends(FriendsTab),
    ShowStore(StorePage),
    ToggleCategory(Id),
    Reply(Id),
    /// Asks where to forward a message to.
    Forward(Id),
    /// Forwards the chosen message to this channel.
    ForwardTo(Id),
    /// Whether the reply notifies the author replied to.
    ToggleReplyPing,
    VotePoll {
        message: Id,
        answer: u32,
    },
    Edit(Id),
    AskDelete(Id),
    Delete(Id),
    CopyText(SharedString),
    OpenUrl(String),
    React {
        message: Id,
        emoji: Emoji,
        add: bool,
    },
    Pin {
        message: Id,
        pinned: bool,
    },
    MarkUnread(Id),
    JumpTo(Id),
    JumpToPresent,
    RevealSpoilers(Id),
    Retry(String),
    Discard(String),
    OpenDm(Id),
    SetFriend {
        user: Id,
        friend: bool,
    },
    /// Sends a friend request to the username that was typed.
    AddFriend,
    SetMuted {
        guild: Option<Id>,
        channel: Option<Id>,
        muted: bool,
    },
    MarkGuildRead(Id),
    MarkChannelRead(Id),
    MarkAllRead,
    OpenInbox(InboxTab),
    AskLeaveGuild(Id),
    LeaveGuild(Id),
    SetStatus(Status),
    ToggleMembers,
    MoreMembers,
    ShowPins,
    ShowSearch,
    ClosePanel,
    AttachFiles,
    RemoveAttachment(usize),
    InsertEmoji(SharedString),
    PickSuggestion(usize),
    CancelCompose,
    ToggleSetting(Setting),
    CheckForUpdates,
    InstallUpdate,
    DismissUpdate,
    LogOut,
    ShowOverlayProfile(Id),
    ViewImage {
        url: String,
        width: u32,
        height: u32,
    },
    OpenSwitcher,
    OpenSettings,
    StatusMenu,
    EmojiGroup(Option<u8>),
    /// Back (`false`) or forward (`true`) through the conversations visited.
    Travel(bool),
    AskBlock(Id),
    Block(Id),
    SelfSub(SelfSub),
    OpenEmojiPicker(Option<Id>),
    /// Opens the composer's picker on a page, or turns to it.
    OpenPicker(PickerTab),
    /// Searches the GIF picker for one of its suggestions.
    GifCategory(SharedString),
    SendGif(SharedString),
    /// Leaves this account logged in and shows the login screen for another.
    AddAccount,
    SwitchAccount(u64),
    /// Forgets a saved account and its token.
    RemoveAccount(u64),
    /// Switches a plugin on or off, by its settings key.
    TogglePlugin(String),
    InstallPlugin,
    RemovePlugin(String),
    /// Shows what is known about a channel the account cannot open.
    HiddenChannel(Id),
    /// Puts a chosen filter or value into the search field.
    SearchFill(String),
    SendSticker(Id),
    MessageMenu(Id),
    JumpToIn {
        channel: Id,
        message: Id,
    },
    InsertCustomEmoji(Emoji),
    AskLogOut,
    /// A voice channel was clicked.
    VoiceChannel(Id),
    /// Join or start the call of a private channel.
    Call(Id),
    DismissCall(Id),
    LeaveVoice,
    /// Shows the call the user is in.
    OpenCall,
    /// Opens the text chat that belongs to the call.
    OpenCallChat,
    ToggleCamera,
    ToggleScreenShare,
    ShareTab(share::ShareTab),
    /// Picks what to share, or goes back to the list.
    ShareChoose(Option<crate::capture::ScreenSource>),
    GoLive,
    WatchStream(Id),
    StopStream(Id),
    /// Shows one tile of the call large, or with `None` all the same size.
    FocusTile(Option<VideoSource>),
    ToggleMute,
    ToggleDeafen,
    OpenNotifications {
        guild: Option<Id>,
        channel: Option<Id>,
    },
    SetNotify {
        guild: Option<Id>,
        change: NotifyChange,
    },
    AskNickname(Id),
    SaveNickname(Id),
    /// Mutes a server or a channel for so many seconds, or until turned off.
    MuteFor {
        guild: Option<Id>,
        channel: Option<Id>,
        seconds: Option<u32>,
    },
    /// Silences someone in calls for the user alone, or stops doing so.
    ToggleUserMute(Id),
    AskUserVolume(Id),
    /// How loud someone is played in calls, in percent.
    SetUserVolume {
        user: Id,
        percent: u16,
    },
    /// A moderator's change to someone in a voice channel.
    EditVoice {
        guild: Id,
        user: Id,
        change: voice::VoiceChange,
    },
    AskMoveUser {
        guild: Id,
        user: Id,
    },
    AskPrompt(Prompt),
    SavePrompt(Prompt),
    ClearCustomStatus,
    /// Which entry of the "clear after" choices is picked.
    StatusClearAfter(u8),
    OpenGroupPicker(Option<Id>),
    TogglePick {
        channel: Option<Id>,
        user: Id,
    },
    ConfirmGroup(Option<Id>),
    /// Closes a direct conversation, or leaves a group.
    CloseDm(Id),
    AskLeaveGroup(Id),
    Manage(manage::ManageAction),
    SaveProfile,
    SetTheme(Palette),
    SetLanguage(crate::i18n::LangChoice),
    /// Makes message text larger or smaller by this many pixels.
    AdjustFontSize(i8),
    SetPushToTalk(bool),
    SetScreenShare {
        height: u16,
        fps: u8,
    },
    RecordKeybind(KeyAction),
    ClearKeybind(KeyAction),
    ResetKeybinds,
    SettingsPage(SettingsTab),
    SetAudioDevice {
        input: bool,
        name: Option<String>,
    },
    AdjustVolume(i8),
    AdjustInputVolume(i8),
    AdjustSensitivity(i8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Setting {
    DesktopNotifications,
    NotificationSound,
    Sounds,
    SendTyping,
    Compact,
    GlobalKeybinds,
    Clock12,
    RoleColors,
    UnderlineLinks,
    ShowMedia,
    ShowEmbeds,
    ShowReactions,
    SpoilersAlways,
    NotificationPreview,
    DeveloperMode,
    CheckForUpdates,
    SyncGuildOrder,
    ReduceMotion,
    PlayGifs,
    NoiseSuppression,
    ShareListening,
    ListenAppleMusic,
    ListenYouTubeMusic,
}

/// One change to the notification settings of a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotifyChange {
    Muted(bool),
    /// 0 all messages, 1 only mentions, 2 nothing.
    Level(u8),
    SuppressEveryone(bool),
    SuppressRoles(bool),
    ChannelMuted(Id, bool),
    /// As `Level`, and 3 for whatever the server is set to.
    ChannelLevel(Id, u8),
}

impl NotifyChange {
    /// The change as the settings request carries it.
    pub(crate) fn patch(self) -> serde_json::Value {
        use serde_json::json;
        match self {
            // A mute turned on here lasts until it is turned off: an old
            // end time must not end it at once.
            Self::Muted(true) => json!({"muted": true,
                "mute_config": {"selected_time_window": -1, "end_time": null}}),
            Self::Muted(false) => json!({"muted": false}),
            Self::Level(level) => json!({"message_notifications": level}),
            Self::SuppressEveryone(on) => json!({"suppress_everyone": on}),
            Self::SuppressRoles(on) => json!({"suppress_roles": on}),
            Self::ChannelMuted(channel, true) => json!({"channel_overrides": {
                channel.to_string(): {"muted": true,
                    "mute_config": {"selected_time_window": -1, "end_time": null}}}}),
            Self::ChannelMuted(channel, false) => {
                json!({"channel_overrides": {channel.to_string(): {"muted": false}}})
            }
            Self::ChannelLevel(channel, level) => json!({"channel_overrides": {
                channel.to_string(): {"message_notifications": level}}}),
        }
    }
}

/// Hands the chosen stream quality to the screen capture, held to what is
/// offered without Nitro unless the FakeNitro plugin lifts that.
fn apply_screen_quality(settings: &Settings) {
    let (height, rate) = crate::capture::allowed_quality(
        settings.screen_share_height,
        settings.screen_share_fps,
        settings.plugin(crate::plugins::Builtin::FakeNitro),
    );
    crate::capture::set_screen_quality(height, rate);
}

/// The pages of the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsTab {
    Account,
    DataPrivacy,
    Messaging,
    Notifications,
    Nitro,
    Boost,
    Subscriptions,
    Gifts,
    Billing,
    Voice,
    Appearance,
    Accessibility,
    Keybinds,
    Language,
    Plugins,
    ActivityPrivacy,
    Connections,
    Advanced,
}

/// A panel on the right side of the chat, in place of the member list.
pub(crate) enum SidePanel {
    Pins {
        loading: bool,
        rows: Rc<Vec<Row>>,
    },
    Search {
        loading: bool,
        total: u32,
        rows: Rc<Vec<(Id, Row)>>,
    },
}

/// Discord keeps at most three ranges of a member list in sync at once.
const MAX_MEMBER_CHUNKS: u32 = 3;
const MEMBER_CHUNK: u32 = 100;

/// The member list ranges to subscribe to: `[0, 99]`, `[100, 199]`, …
fn member_ranges(chunks: u32) -> Vec<(u32, u32)> {
    (0..chunks.clamp(1, MAX_MEMBER_CHUNKS))
        .map(|chunk| (chunk * MEMBER_CHUNK, (chunk + 1) * MEMBER_CHUNK - 1))
        .collect()
}

/// What was left unsent in a channel.
#[derive(Default)]
struct Draft {
    text: String,
    replacements: Vec<(String, String)>,
    attachments: Vec<PathBuf>,
    reply_to: Option<Id>,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.attachments.is_empty() && self.reply_to.is_none()
    }
}

/// Swaps the labels picked from completions (`@Anna`) for what is sent
/// (`<@123>`). A label only counts where it stands as a whole word, so
/// `@Ann` leaves `@Annabel` alone. `replacements` must be longest first.
fn apply_replacements(content: &str, replacements: &[(String, String)]) -> String {
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    'scan: while !rest.is_empty() {
        for (label, raw) in replacements {
            if !label.is_empty()
                && rest.starts_with(label.as_str())
                && !rest[label.len()..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                out.push_str(raw);
                rest = &rest[label.len()..];
                continue 'scan;
            }
        }
        let c = rest.chars().next().unwrap_or_default();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// A completion offered while typing `@`, `#` or `:` in the composer.
#[derive(Clone, Debug)]
pub(crate) struct Suggestion {
    /// Shown in the list and inserted into the composer.
    label: String,
    /// What is sent in place of the label.
    raw: String,
    detail: SharedString,
    avatar: Option<String>,
}

pub struct AppView {
    endpoints: Endpoints,
    settings: Settings,
    login: LoginForm,
    backend: Option<Backend>,
    store: Store,
    status: Option<ConnStatus>,
    /// The latest problem worth telling the user about.
    notice: Option<SharedString>,
    /// Whether a newer build is out, and how installing it is going.
    updater: update::Updater,
    /// Why the last plugin could not be installed.
    plugin_error: Option<SharedString>,
    scripts: crate::plugins::Scripts,
    /// The screen share picker, while it is open.
    share: Option<share::SharePicker>,
    /// `None` shows direct messages.
    selected_guild: Option<Id>,
    selected_channel: Option<Id>,
    /// The channel last open in each server, to return to it.
    last_channel: HashMap<Option<Id>, Id>,
    view: MainView,
    rows: Rc<Vec<Row>>,
    list: ListState,
    loading_channel: bool,
    loading_older: bool,
    /// Conversations visited, oldest first, and where in that list the user is.
    visited: Vec<Id>,
    visited_at: usize,
    /// The composer's hint is to be rewritten for the channel just opened.
    pending_hint: bool,
    /// The read marker as it was when the channel was opened; the "new"
    /// divider stays there while the channel is open.
    read_up_to: Option<Id>,
    /// A message to scroll to and highlight once its page has loaded.
    jump_target: Option<Id>,
    highlighted: Option<Id>,
    pending: Vec<Pending>,
    composer: Entity<TextareaState>,
    reply_to: Option<Id>,
    /// The message (its channel, its id) the switcher is choosing a
    /// destination for.
    pub(crate) forwarding: Option<(Id, Id)>,
    /// Whether the reply being written notifies the author replied to.
    reply_ping: bool,
    editing: Option<Id>,
    attachments: Vec<PathBuf>,
    /// Labels inserted by completion and what to send for them.
    replacements: Vec<(String, String)>,
    suggestions: Vec<Suggestion>,
    suggestion_selected: usize,
    last_typing_sent: Option<Instant>,
    /// How often each kind of unreadable event was seen.
    malformed: HashMap<String, u32>,
    /// Moves on whenever something happened that can change what the
    /// sidebars show; a plain redraw leaves it alone.
    epoch: u64,
    guild_bar_model: memo::Memo<u64, (Vec<sidebar::BarEntry>, u32)>,
    channel_model: memo::Memo<(u64, Id), Vec<sidebar::Entry>>,
    dm_model: memo::Memo<u64, Vec<sidebar::DmEntry>>,
    /// Set when the composer must be emptied at the next chance.
    pending_composer: Option<String>,
    /// Whether the backend was told that others' cameras are looked at.
    video_wanted: bool,
    /// How many hundreds of the member list are asked for.
    member_chunks: u32,
    /// What was being written in the channels left behind.
    drafts: HashMap<Id, Draft>,
    /// The call the user is in.
    voice: Option<voice::VoiceUi>,
    /// Incoming calls the user chose to ignore.
    dismissed_calls: HashSet<Id>,
    /// The ringing sound that is playing.
    ring: Option<Cue>,
    /// The sound devices, once the settings asked for them.
    audio_devices: Option<rustcord_voice::Devices>,
    /// Whether the settings show the audio page.
    settings_tab: SettingsTab,
    hotkeys: Hotkeys,
    /// The action whose shortcut the next key press becomes.
    recording: Option<KeyAction>,
    talk_held: bool,
    mute_held: bool,
    /// What the backend was last told about the held keys.
    gate: MicGate,
    _hotkeys: Task<()>,
    collapsed: HashSet<Id>,
    /// The folders of the server bar that are open.
    open_folders: HashSet<i64>,
    revealed: HashSet<Id>,
    images: ImageCache,
    overlay: Option<Overlay>,
    panel: Option<SidePanel>,
    /// The text box of whichever small dialog is open.
    prompt_input: Entity<InputState>,
    topic_input: Entity<InputState>,
    manage_form: manage::ManageForm,
    role_form: manage::RoleForm,
    /// When the user last sent a message in a channel, for slow mode.
    last_sent: HashMap<Id, Instant>,
    /// Allowed and denied bits of the channel permissions being changed.
    overwrite_form: (u64, u64),
    /// What a server's ban list and audit log answered; `None` while asked.
    bans: Option<Result<Vec<rustcord_proto::rest::Ban>, String>>,
    audit_log: Option<Result<Vec<rustcord_proto::rest::AuditEntry>, String>>,
    profile_name: Entity<InputState>,
    profile_pronouns: Entity<InputState>,
    profile_bio: Entity<InputState>,
    /// The "about me" and pronouns that arrived and are yet to be put in
    /// their text boxes.
    profile_fetched: Option<(String, String)>,
    /// The user's own "about me", banner and banner color, for the card above the user panel.
    own_profile: Option<rustcord_proto::rest::Profile>,
    /// Profiles of people whose card was opened, and who was asked for.
    profiles: HashMap<Id, Rc<rustcord_proto::rest::Profile>>,
    profiles_asked: HashSet<Id>,
    /// Private notes about people, and whose note was asked for.
    notes: HashMap<Id, String>,
    notes_asked: HashSet<Id>,
    /// Friends ticked in the group picker.
    picked: Vec<Id>,
    /// The "clear after" choice of the custom status dialog.
    status_clear: u8,
    /// The games of people's boards, once looked up.
    pub(crate) profile_games: HashMap<Id, Rc<Vec<rustcord_proto::rest::Game>>>,
    /// Set once a search ran, until the field changes: its box of
    /// filters stays away meanwhile.
    search_dismissed: bool,
    gif_trending: Option<Rc<rustcord_proto::rest::GifTrending>>,
    /// The GIFs found for a search; `None` inside while they load.
    gif_results: Option<(String, Option<Rc<Vec<rustcord_proto::rest::Gif>>>)>,
    /// Counts changes of the GIF search, so only the last one is looked up.
    gif_typed: u64,
    sticker_packs: Option<Rc<Vec<rustcord_proto::rest::StickerPack>>>,
    /// The token of the running session and of the others used since the
    /// app started; only ever kept in memory and in the token store.
    session_token: Option<String>,
    account_tokens: HashMap<u64, String>,
    /// The linked accounts of other services; `None` until they arrive.
    pub(crate) connections: Option<Rc<Vec<rustcord_proto::rest::Connection>>>,
    /// The messages that mention the user; `None` until they arrive.
    inbox_mentions: Option<Rc<Vec<(Id, Row)>>>,
    profile_note: Option<SharedString>,
    search_input: Entity<InputState>,
    /// Narrows the friends list by name.
    friends_search: Entity<InputState>,
    emoji_search: Entity<InputState>,
    /// The group of emoji the picker shows; `None` is the server's own and the usual ones.
    emoji_group: Option<u8>,
    /// The username a friend request goes to.
    friend_name: Entity<InputState>,
    /// The username the last friend request went to.
    friend_sent: Option<SharedString>,
    switcher_input: Entity<InputState>,
    focus: FocusHandle,
    last_mouse: Point<Pixels>,
    _subscriptions: Vec<Subscription>,
    _events: Option<Task<()>>,
    _ticker: Option<Task<()>>,
    /// The song read from this computer's players last, and the one told
    /// to Discord with when that was.
    now_playing: Option<crate::nowplaying::Track>,
    listening: Option<rustcord_proto::gateway::Listening>,
    listening_sent_at: Option<Instant>,
    /// Whether a song's progress bar is on screen, so the ticker redraws it.
    progress_shown: bool,
    _music: Option<Task<()>>,
}

fn new_nonce() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    (ms.saturating_sub(DISCORD_EPOCH_MS) << 22).to_string()
}

/// The typeface of the interface. Discord's own, gg sans, is not free to
/// hand out, so it is used where the user has it installed. Otherwise Inter,
/// which is close to it, where that is installed, and the system's typeface
/// where neither is.
fn ui_font(cx: &gpui_kit::App) -> Option<&'static str> {
    static FONT: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    *FONT.get_or_init(|| {
        let installed = cx.text_system().all_font_names();
        let mono = [
            "Menlo",
            "Consolas",
            "DejaVu Sans Mono",
            "Liberation Mono",
            "Noto Sans Mono",
            "Courier New",
        ]
        .into_iter()
        .find(|family| {
            installed
                .iter()
                .any(|name| name.eq_ignore_ascii_case(family))
        });
        let _ = MONO_FONT.set(mono);
        pick_font(&installed)
    })
}

static MONO_FONT: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();

/// A fixed-width typeface for code, where the system has one of the usual ones.
pub(crate) fn mono_font() -> Option<&'static str> {
    MONO_FONT.get().copied().flatten()
}

fn pick_font(installed: &[String]) -> Option<&'static str> {
    ["gg sans", "Inter"].into_iter().find(|family| {
        installed
            .iter()
            .any(|name| name.eq_ignore_ascii_case(family))
    })
}

/// Draws everything with these colors from now on, the text boxes of the
/// component library included.
fn apply_palette(palette: Palette, window: &mut Window, cx: &mut gpui_kit::App) {
    use gpui_kit::component::theme::{Theme, ThemeMode};
    theme::set_palette(palette);
    let mode = if palette.is_light() {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    };
    Theme::change(mode, Some(window), cx);
}

impl AppView {
    /// Gives the text boxes their hints again, in the language now in use.
    fn relabel_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let inputs = [
            (&self.login.email, t("Email or phone number")),
            (&self.login.password, t("Password")),
            (&self.login.token, t("Account token")),
            (&self.login.code, t("6-digit code")),
            (&self.search_input, t("Search")),
            (&self.friends_search, t("Search")),
            (&self.emoji_search, t("Find the perfect emoji")),
            (&self.friend_name, t("Enter a username")),
            (&self.topic_input, t("Topic")),
            (&self.profile_name, t("Display name")),
            (&self.profile_pronouns, t("Pronouns")),
            (&self.profile_bio, t("About me")),
            (&self.switcher_input, t("Where would you like to go?")),
        ];
        for (input, hint) in inputs {
            input.update(cx, |input, cx| input.set_placeholder(hint, window, cx));
        }
        self.pending_hint = true;
    }

    /// What the empty composer says: who or where the message goes.
    fn composer_hint(&self) -> String {
        let Some(channel) = self.selected_channel.and_then(|id| self.store.channel(id)) else {
            return t("Send a message").to_owned();
        };
        if channel.kind.is_private() {
            fill(t("Message @{name}"), &[("name", &dm_name(channel))])
        } else {
            let name = channel.name.as_deref().unwrap_or("channel");
            fill(t("Message #{name}"), &[("name", &name)])
        }
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Before anything is given its text.
        crate::i18n::set_lang(Settings::load().language.lang());
        let input = |placeholder: &'static str,
                     masked: bool,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .masked(masked)
            })
        };
        let login = LoginForm {
            mode: LoginMode::Password,
            email: input(t("Email or phone number"), false, window, cx),
            password: input(t("Password"), true, window, cx),
            token: input(t("Account token"), true, window, cx),
            code: input(t("6-digit code"), false, window, cx),
            ticket: None,
            busy: false,
            error: None,
            qr: QrState::Loading,
            qr_task: None,
            qr_renewals: 0,
            failures: 0,
            locked_until: None,
        };
        let composer = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx)
                .auto_grow(1, 12)
                .placeholder(t("Send a message"));
            state.set_submit_on_enter(true, cx);
            state
        });
        let search_input = input(t("Search"), false, window, cx);
        let friends_search = input(t("Search"), false, window, cx);
        let emoji_search = input(t("Find the perfect emoji"), false, window, cx);
        let friend_name = input(t("Enter a username"), false, window, cx);
        let prompt_input = input(t("Nickname"), false, window, cx);
        let topic_input = input(t("Topic"), false, window, cx);
        let profile_name = input(t("Display name"), false, window, cx);
        let profile_pronouns = input(t("Pronouns"), false, window, cx);
        let profile_bio = input(t("About me"), false, window, cx);
        let switcher_input = input(t("Where would you like to go?"), false, window, cx);

        let submit_login = |this: &mut Self,
                            _: &Entity<InputState>,
                            event: &InputEvent,
                            window: &mut Window,
                            cx: &mut Context<Self>| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_login(window, cx);
            }
        };
        let subscriptions = vec![
            cx.subscribe_in(&login.email, window, submit_login),
            cx.subscribe_in(&login.password, window, submit_login),
            cx.subscribe_in(&login.token, window, submit_login),
            cx.subscribe_in(&login.code, window, submit_login),
            cx.subscribe_in(
                &composer,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.submit_composer(window, cx),
                    InputEvent::Change => this.on_composer_changed(cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &emoji_search,
                window,
                |this, _, event: &InputEvent, _window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.on_picker_typed(cx);
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &friends_search,
                window,
                |_, _, event: &InputEvent, _window, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &friend_name,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.run(Action::AddFriend, window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &search_input,
                window,
                |this, _, event: &InputEvent, _window, cx| match event {
                    InputEvent::PressEnter { .. } => this.run_search(cx),
                    InputEvent::Change => {
                        this.search_dismissed = false;
                        cx.notify();
                    }
                    _ => cx.notify(),
                },
            ),
            cx.subscribe_in(
                &switcher_input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.accept_switcher(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
        ];

        let mut subscriptions = subscriptions;
        let this = cx.weak_entity();
        subscriptions.push(cx.intercept_keystrokes(move |event, window, cx| {
            let handled = this
                .update(cx, |this, cx| {
                    this.intercept_key(&event.keystroke, window, cx)
                })
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        }));

        let list = ListState::new(0, ListAlignment::Bottom, px(800.0));
        list.set_scroll_handler(cx.listener(|this, event: &ListScrollEvent, _window, cx| {
            this.on_scrolled(event.visible_range.start, cx);
        }));

        let (hotkey_sender, mut hotkey_events) = tokio::sync::mpsc::unbounded_channel();
        let hotkeys = Hotkeys::new(hotkey_sender);
        let hotkey_task = cx.spawn(async move |this, cx| {
            while let Some(event) = hotkey_events.recv().await {
                let alive = this.update(cx, |this, cx| this.on_hotkey(event, cx));
                if alive.is_err() {
                    break;
                }
            }
        });

        let endpoints = Endpoints::from_env();
        let mut settings = Settings::load();
        widgets::set_motion(!settings.reduce_motion);
        crate::images::set_animated(settings.play_gifs);
        crate::rich::set_clock12(settings.clock12);
        if !endpoints.is_custom() {
            backend::refresh_build_number(&mut settings);
        }
        apply_palette(settings.theme, window, cx);
        apply_screen_quality(&settings);
        let mut store = Store::new();
        store.set_message_log(settings.plugin(crate::plugins::Builtin::MessageLogger));
        let scripts = crate::plugins::Scripts::load(config::plugins_dir(), &settings.plugins);
        let mut view = Self {
            endpoints,
            settings,
            login,
            backend: None,
            store,
            scripts,
            share: None,
            status: None,
            notice: None,
            updater: update::Updater::new(),
            plugin_error: None,
            selected_guild: None,
            selected_channel: None,
            last_channel: HashMap::new(),
            view: MainView::Friends(FriendsTab::Online),
            rows: Rc::new(Vec::new()),
            list,
            loading_channel: false,
            loading_older: false,
            visited: Vec::new(),
            visited_at: 0,
            pending_hint: true,
            read_up_to: None,
            jump_target: None,
            highlighted: None,
            pending: Vec::new(),
            composer,
            reply_to: None,
            forwarding: None,
            reply_ping: true,
            editing: None,
            attachments: Vec::new(),
            replacements: Vec::new(),
            suggestions: Vec::new(),
            suggestion_selected: 0,
            last_typing_sent: None,
            member_chunks: 1,
            malformed: HashMap::new(),
            epoch: 0,
            guild_bar_model: memo::Memo::default(),
            channel_model: memo::Memo::default(),
            dm_model: memo::Memo::default(),
            pending_composer: None,
            video_wanted: false,
            drafts: HashMap::new(),
            voice: None,
            dismissed_calls: HashSet::new(),
            ring: None,
            audio_devices: None,
            settings_tab: SettingsTab::Account,
            hotkeys,
            recording: None,
            talk_held: false,
            mute_held: false,
            gate: MicGate::default(),
            _hotkeys: hotkey_task,
            collapsed: HashSet::new(),
            open_folders: HashSet::new(),
            revealed: HashSet::new(),
            images: ImageCache::default(),
            overlay: None,
            panel: None,
            prompt_input,
            topic_input,
            manage_form: manage::ManageForm::default(),
            role_form: manage::RoleForm::default(),
            last_sent: HashMap::new(),
            overwrite_form: (0, 0),
            bans: None,
            audit_log: None,
            profile_name,
            profile_pronouns,
            profile_bio,
            profile_fetched: None,
            own_profile: None,
            profiles: HashMap::new(),
            profiles_asked: HashSet::new(),
            notes: HashMap::new(),
            notes_asked: HashSet::new(),
            picked: Vec::new(),
            status_clear: 0,
            profile_games: HashMap::new(),
            inbox_mentions: None,
            session_token: None,
            account_tokens: HashMap::new(),
            connections: None,
            search_dismissed: false,
            gif_trending: None,
            gif_results: None,
            gif_typed: 0,
            sticker_packs: None,
            profile_note: None,
            search_input,
            friends_search,
            emoji_search,
            emoji_group: None,
            friend_name,
            friend_sent: None,
            switcher_input,
            focus: cx.focus_handle(),
            last_mouse: Point::default(),
            _subscriptions: subscriptions,
            _events: None,
            _ticker: None,
            now_playing: None,
            listening: None,
            listening_sent_at: None,
            progress_shown: false,
            _music: None,
        };

        view.apply_keybinds();
        view.watch_for_updates(cx);

        // A token in the environment is for development against the mock
        // server; otherwise use the one remembered from the last login.
        let token = std::env::var("RUSTCORD_TOKEN")
            .ok()
            .filter(|token| !token.is_empty())
            .or_else(|| {
                (!view.endpoints.is_custom())
                    .then(config::token::load)
                    .flatten()
            });
        match token {
            Some(token) => view.start_session(token, false, cx),
            None => {
                view.login
                    .email
                    .update(cx, |input, cx| input.focus(window, cx));
                view.start_qr_login(cx);
            }
        }
        view
    }

    pub(crate) fn logged_in(&self) -> bool {
        self.backend.is_some()
    }

    // ----- Logging in and out -----

    /// Shows a fresh QR code to log in with and follows what the phone does.
    pub(crate) fn start_qr_login(&mut self, cx: &mut Context<Self>) {
        self.login.qr_renewals = 0;
        self.show_qr_code(cx);
    }

    /// Shows the next code after one ran out, a few times only: a login
    /// screen left open must not keep asking Discord for codes all day.
    fn renew_qr_code(&mut self, cx: &mut Context<Self>) {
        if self.login.qr_renewals >= MAX_QR_RENEWALS {
            self.login.qr_task = None;
            self.login.qr = QrState::Failed(t("The QR code has expired.").into());
            return;
        }
        self.login.qr_renewals += 1;
        self.show_qr_code(cx);
    }

    fn show_qr_code(&mut self, cx: &mut Context<Self>) {
        use rustcord_proto::remote_auth::Update;
        let (mut updates, abort) = backend::qr_login(&self.endpoints, &self.settings);
        self.login.qr = QrState::Loading;
        let reader = cx.spawn(async move |this, cx| {
            while let Some(update) = updates.recv().await {
                let alive = this.update(cx, |this, cx| {
                    match update {
                        Update::Code(url) => match qr_modules(&url) {
                            Some(modules) => this.login.qr = QrState::Code(Rc::new(modules)),
                            None => {
                                this.login.qr =
                                    QrState::Failed(t("The QR code could not be drawn.").into());
                            }
                        },
                        Update::Scanned(user) => {
                            this.login.qr = QrState::Scanned(user.username.into());
                        }
                        Update::Token(token) => {
                            this.login.error = None;
                            this.start_session(token, true, cx);
                        }
                        // A code is good for one try: show the next one.
                        Update::Cancelled | Update::Expired => this.renew_qr_code(cx),
                        Update::CaptchaRequired => {
                            this.login.qr = QrState::Failed(
                                t("Discord asked for a captcha. Try again in a little while.")
                                    .into(),
                            );
                        }
                        Update::Failed(error) => {
                            crate::log::line(&format!("qr login failed: {error}"));
                            this.login.qr = QrState::Failed(
                                t("The QR code login is not available right now.").into(),
                            );
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        self.login.qr_task = Some(QrTask {
            abort,
            _reader: reader,
        });
        cx.notify();
    }

    fn submit_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.login.busy {
            return;
        }
        // Wrong passwords in a row are what gets a login blocked or an
        // account locked, so each one makes the next wait longer.
        let wait = self
            .login
            .locked_until
            .map(|until| until.saturating_duration_since(Instant::now()))
            .filter(|left| !left.is_zero());
        if let Some(left) = wait
            && (self.login.ticket.is_some() || self.login.mode == LoginMode::Password)
        {
            self.login.error = Some(
                fill(
                    t("Too many failed tries. Wait {seconds} seconds before trying again."),
                    &[("seconds", &(left.as_secs() + 1))],
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let value = |input: &Entity<InputState>, cx: &Context<Self>| {
            input.read(cx).value().trim().to_owned()
        };
        if let Some(ticket) = self.login.ticket.clone() {
            let code = value(&self.login.code, cx);
            if code.is_empty() {
                return;
            }
            let outcome = backend::login_code(&self.endpoints, &self.settings, ticket, code);
            self.await_login(outcome, window, cx);
            return;
        }
        match self.login.mode {
            LoginMode::Token => {
                let token = value(&self.login.token, cx);
                if token.is_empty() {
                    self.login.error = Some(t("Enter your account token.").into());
                } else {
                    self.login
                        .token
                        .update(cx, |input, cx| input.set_value("", window, cx));
                    self.start_session(token, true, cx);
                }
                cx.notify();
            }
            LoginMode::Password => {
                let (email, password) = (
                    value(&self.login.email, cx),
                    value(&self.login.password, cx),
                );
                if email.is_empty() || password.is_empty() {
                    self.login.error = Some(t("Enter your email and password.").into());
                    cx.notify();
                    return;
                }
                let outcome = backend::login(&self.endpoints, &self.settings, email, password);
                self.await_login(outcome, window, cx);
            }
        }
    }

    fn await_login(
        &mut self,
        outcome: tokio::sync::oneshot::Receiver<LoginOutcome>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.login.busy = true;
        self.login.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = outcome
                .await
                .unwrap_or_else(|_| LoginOutcome::Failed(t("The login was interrupted.").into()));
            let _ = this.update_in(cx, |this, window, cx| {
                this.login.busy = false;
                match outcome {
                    LoginOutcome::Token(token) => {
                        this.login.failures = 0;
                        this.login.locked_until = None;
                        this.login.ticket = None;
                        for input in [&this.login.password, &this.login.code] {
                            input.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        this.start_session(token, true, cx);
                    }
                    LoginOutcome::NeedsCode { ticket } => {
                        this.login.ticket = Some(ticket);
                        this.login
                            .code
                            .update(cx, |input, cx| input.focus(window, cx));
                    }
                    LoginOutcome::Failed(error) => {
                        this.login.failures += 1;
                        this.login.locked_until =
                            Some(Instant::now() + login_lock(this.login.failures));
                        this.login.error = Some(error.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Connects with a token. `remember` stores it for the next start.
    fn start_session(&mut self, token: String, remember: bool, cx: &mut Context<Self>) {
        match backend::start(token.clone(), &self.endpoints, &self.settings) {
            Ok((backend, mut events)) => {
                if remember && !self.endpoints.is_custom() && !config::token::store(&token) {
                    self.notice = Some(
                        t("The token could not be saved, so you will have to log in again next time.")
                            .into(),
                    );
                }
                self.backend = Some(backend);
                self.session_token = Some(token);
                self.login.qr_task = None;
                self.gate = MicGate::default();
                self.sync_gate();
                self.status = Some(ConnStatus::Connecting);
                self.login.error = None;
                self._events = Some(cx.spawn(async move |this, cx| {
                    while let Some(event) = events.recv().await {
                        // Take everything that is already waiting, so a burst
                        // of events costs one redraw.
                        let mut batch = vec![event];
                        while let Ok(event) = events.try_recv() {
                            batch.push(event);
                        }
                        let alive = this.update(cx, |this, cx| {
                            for event in batch {
                                this.on_backend_event(event, cx);
                            }
                            cx.notify();
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                }));
                self.look_for_music(cx);
                self._ticker = Some(cx.spawn(async move |this, cx| {
                    for second in 0u64.. {
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        let alive = this.update(cx, |this, cx| {
                            // A song's progress bar moves every second.
                            if this.progress_shown {
                                this.progress_shown = false;
                                cx.notify();
                            }
                            if second % 2 == 1 {
                                return;
                            }
                            // Whatever changed without passing an event or
                            // an action shows in the sidebars by now.
                            this.epoch += 1;
                            // Typing notices expire without an event.
                            let typing = this.selected_channel.is_some_and(|channel| {
                                !this.store.typing_users(channel, Instant::now()).is_empty()
                            });
                            if typing || this.highlighted.is_some() {
                                this.highlighted = None;
                                cx.notify();
                            }
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                }));
            }
            Err(error) => self.login.error = Some(error.into()),
        }
    }

    /// Lists the signed-in account in the switcher and keeps its token for
    /// coming back to it.
    fn remember_account(&mut self) {
        let Some(me) = self.store.me() else {
            return;
        };
        let saved = config::SavedAccount {
            id: me.id.0,
            name: me.display_name().to_owned(),
            username: me.username.clone(),
            avatar: me.avatar.clone(),
        };
        if let Some(token) = &self.session_token
            && self.account_tokens.get(&saved.id) != Some(token)
        {
            self.account_tokens.insert(saved.id, token.clone());
            if !self.endpoints.is_custom() {
                config::token::store_for(saved.id, token);
            }
        }
        match self.settings.accounts.iter_mut().find(|a| a.id == saved.id) {
            Some(known) if *known == saved => {}
            Some(known) => {
                *known = saved;
                self.settings.save();
            }
            None => {
                self.settings.accounts.push(saved);
                self.settings.save();
            }
        }
    }

    fn account_token(&self, account: u64) -> Option<String> {
        self.account_tokens.get(&account).cloned().or_else(|| {
            (!self.endpoints.is_custom())
                .then(|| config::token::load_for(account))
                .flatten()
        })
    }

    fn switch_account(&mut self, account: u64, cx: &mut Context<Self>) {
        if self.store.me().is_some_and(|me| me.id.0 == account) {
            return;
        }
        match self.account_token(account) {
            Some(token) => {
                self.log_out(None, false, cx);
                self.start_session(token, true, cx);
            }
            None => {
                // Its token is gone: it has to log in again.
                self.forget_account(account);
                self.log_out(
                    Some(t("That account has to log in again.").into()),
                    false,
                    cx,
                );
            }
        }
    }

    fn forget_account(&mut self, account: u64) {
        self.account_tokens.remove(&account);
        if !self.endpoints.is_custom() {
            config::token::forget_for(account);
        }
        self.settings.accounts.retain(|a| a.id != account);
        self.settings.save();
    }

    fn log_out(&mut self, error: Option<SharedString>, forget: bool, cx: &mut Context<Self>) {
        if forget {
            if !self.endpoints.is_custom() {
                config::token::forget();
            }
            if let Some(me) = self.store.me().map(|me| me.id.0) {
                self.forget_account(me);
            }
        }
        self.session_token = None;
        self.profiles.clear();
        self.profiles_asked.clear();
        self.notes.clear();
        self.notes_asked.clear();
        self.own_profile = None;
        self.connections = None;
        self.inbox_mentions = None;
        self.backend = None;
        self._events = None;
        self._ticker = None;
        self._music = None;
        self.now_playing = None;
        self.listening = None;
        self.listening_sent_at = None;
        self.store = Store::new();
        self.store
            .set_message_log(self.settings.plugin(crate::plugins::Builtin::MessageLogger));
        self.status = None;
        self.notice = None;
        self.selected_guild = None;
        self.selected_channel = None;
        self.last_channel.clear();
        self.view = MainView::Friends(FriendsTab::Online);
        self.rows = Rc::new(Vec::new());
        self.list.reset(0);
        self.pending.clear();
        self.overlay = None;
        self.panel = None;
        self.voice = None;
        self.dismissed_calls.clear();
        self.login.error = error;
        self.login.ticket = None;
        self.images.clear();
        self.start_qr_login(cx);
        cx.notify();
    }

    // ----- Talking to the backend -----

    fn command(&self, command: Command) {
        if let Some(backend) = &self.backend {
            backend.send(command);
        }
    }

    /// The decoded picture for a URL, requesting it on first use.
    pub(crate) fn image(
        &mut self,
        url: &str,
        max_width: u32,
        max_height: u32,
    ) -> Option<Arc<RenderImage>> {
        let (image, request) = self.images.get(url);
        if request {
            self.command(Command::FetchImage {
                url: url.to_owned(),
                max_width,
                max_height,
            });
        }
        image
    }

    fn on_backend_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        self.epoch += 1;
        match event {
            BackendEvent::Gateway(update) => match *update {
                GatewayUpdate::Status(ConnStatus::Failed(reason)) => {
                    let (message, forget) = match reason {
                        FatalReason::AuthenticationFailed => {
                            (t("Your login is no longer valid. Log in again."), true)
                        }
                        _ => (t("The connection was refused."), false),
                    };
                    self.log_out(Some(message.into()), forget, cx);
                }
                GatewayUpdate::Status(status) => {
                    self.status = Some(status);
                    if status == ConnStatus::Connected {
                        self.images.retry_failed();
                        self.subscribe_to_selected();
                    }
                }
                GatewayUpdate::Event(event) => self.on_gateway_event(&event, cx),
            },
            BackendEvent::Latest { channel, result } => {
                if self.selected_channel != Some(channel) {
                    return;
                }
                self.loading_channel = false;
                match result {
                    Ok(messages) => {
                        let full = messages.len() >= usize::from(backend::PAGE_SIZE);
                        self.read_up_to = self.store.last_read(channel);
                        self.store.load_latest(channel, messages);
                        if !full {
                            self.store.mark_history_start(channel);
                        }
                        self.sync_rows(true);
                        self.mark_selected_read();
                        if let Some(message) = self.jump_target.take() {
                            self.jump_to(message, cx);
                        }
                    }
                    Err(error) => self.notice = Some(error.into()),
                }
            }
            BackendEvent::Older { channel, result } => {
                if self.selected_channel != Some(channel) {
                    return;
                }
                self.loading_older = false;
                match result {
                    Ok(messages) => {
                        if messages.len() < usize::from(backend::PAGE_SIZE) {
                            self.store.mark_history_start(channel);
                        }
                        self.store.prepend_older(channel, messages);
                        self.sync_rows(false);
                    }
                    Err(error) => self.notice = Some(error.into()),
                }
            }
            BackendEvent::Around {
                channel,
                message,
                result,
            } => {
                if self.selected_channel != Some(channel) {
                    return;
                }
                self.loading_channel = false;
                match result {
                    Ok(messages) => {
                        self.store.load_window(channel, messages);
                        self.sync_rows(true);
                        self.scroll_to_message(message);
                    }
                    Err(error) => self.notice = Some(error.into()),
                }
            }
            BackendEvent::Sent { nonce, error } => {
                match error {
                    Some(error) => {
                        if let Some(pending) = self.pending.iter_mut().find(|p| p.nonce == nonce) {
                            pending.failed = Some(error);
                        }
                    }
                    None => self.pending.retain(|pending| pending.nonce != nonce),
                }
                self.sync_rows(false);
            }
            BackendEvent::Pins { channel, result } => {
                if self.selected_channel != Some(channel) {
                    return;
                }
                let built = match result {
                    Ok(messages) => Some(self.detached_rows(channel, messages)),
                    Err(error) => {
                        self.notice = Some(error.into());
                        None
                    }
                };
                if let Some(SidePanel::Pins { loading, rows }) = &mut self.panel {
                    *loading = false;
                    if let Some(built) = built {
                        *rows = Rc::new(built.into_iter().map(|(_, row)| row).collect());
                    }
                }
            }
            BackendEvent::GifsTrending(result) => match result {
                Ok(trending) => self.gif_trending = Some(Rc::new(trending)),
                Err(error) => {
                    self.gif_trending = Some(Rc::default());
                    self.notice = Some(error.into());
                }
            },
            BackendEvent::Gifs { query, result } => {
                if let Some((wanted, found)) = &mut self.gif_results
                    && *wanted == query
                {
                    match result {
                        Ok(gifs) => *found = Some(Rc::new(gifs)),
                        Err(error) => {
                            *found = Some(Rc::default());
                            self.notice = Some(error.into());
                        }
                    }
                }
            }
            BackendEvent::StickerPacks(result) => {
                // Without them the servers' own stickers still show.
                self.sticker_packs = Some(Rc::new(result.unwrap_or_default()));
            }
            BackendEvent::Connections(result) => {
                self.connections = Some(Rc::new(result.unwrap_or_default()));
            }
            BackendEvent::Mentions(result) => match result {
                Ok(messages) => {
                    self.inbox_mentions = Some(Rc::new(self.detached_rows(Id(0), messages)));
                }
                Err(error) => {
                    self.inbox_mentions = Some(Rc::new(Vec::new()));
                    self.notice = Some(error.into());
                }
            },
            BackendEvent::SearchResults { query, result } => {
                if self.search_input.read(cx).value().trim() != query {
                    return;
                }
                let found = match result {
                    Ok(SearchPage { total, messages }) => Some((total, messages)),
                    Err(error) => {
                        self.notice = Some(error.into());
                        None
                    }
                };
                let built = found.map(|(total, messages)| {
                    let channel = self.selected_channel.unwrap_or(Id(0));
                    (total, self.detached_rows(channel, messages))
                });
                if let Some(SidePanel::Search {
                    loading,
                    total,
                    rows,
                }) = &mut self.panel
                {
                    *loading = false;
                    if let Some((count, built)) = built {
                        *total = count;
                        *rows = Rc::new(built);
                    }
                }
            }
            BackendEvent::DmOpened(result) => match result {
                Ok(channel) => {
                    let id = channel.id;
                    self.store.apply(&Event::ChannelCreate(*channel));
                    self.selected_guild = None;
                    self.select_channel(id, cx);
                }
                Err(error) => self.notice = Some(error.into()),
            },
            BackendEvent::Image { url, image } => {
                for evicted in self.images.insert(url, image) {
                    cx.drop_image(evicted, None);
                }
            }
            BackendEvent::Games { user, games } => {
                self.profile_games.insert(user, Rc::new(games));
            }
            BackendEvent::Profile(profile) => {
                if !profile.games.is_empty() {
                    self.command(Command::LoadGames(profile.user, profile.games.clone()));
                }
                self.profiles.insert(profile.user, Rc::new(profile.clone()));
                if self.store.me().is_some_and(|me| me.id == profile.user) {
                    self.profile_fetched = Some((profile.bio.clone(), profile.pronouns.clone()));
                    self.own_profile = Some(profile);
                }
            }
            BackendEvent::Note { user, note } => {
                self.notes.insert(user, note);
            }
            BackendEvent::ProfileSaved => self.profile_note = Some(t("Saved.").into()),
            BackendEvent::Bans { guild, bans } => {
                if matches!(self.overlay, Some(Overlay::Bans(open)) if open == guild) {
                    self.bans = Some(bans);
                }
            }
            BackendEvent::AuditLog { guild, entries } => {
                if matches!(self.overlay, Some(Overlay::AuditLog(open)) if open == guild) {
                    self.audit_log = Some(entries);
                }
            }
            BackendEvent::FriendRequested(name) => {
                self.notice = None;
                self.friend_sent = Some(name.into());
            }
            BackendEvent::Invite(code) => {
                self.overlay = Some(Overlay::Invite(format!("https://discord.gg/{code}").into()));
            }
            BackendEvent::ActionFailed(error) => {
                crate::log::line(&format!("request failed: {error}"));
                self.notice = Some(error.into());
            }
            BackendEvent::GuildFoldersSaved(result) => self.on_guild_folders_saved(result),
            BackendEvent::VoiceJoining(target) => self.on_voice_joining(target),
            BackendEvent::Voice(event) => self.on_voice_event(event, cx),
            BackendEvent::AudioDevices(devices) => self.audio_devices = Some(devices),
            BackendEvent::PictureReady(source) => self.on_picture(source, cx),
            BackendEvent::Stream { user, state } => self.on_stream(user, state, cx),
            BackendEvent::Capture { kind, on, error } => self.on_capture(kind, on, error, cx),
        }
        self.sync_ring();
        self.remember_account();
        self.sync_video_wanted(cx);
    }

    /// What is known of a user's profile; asks Discord for it the first
    /// time a card needs it.
    pub(crate) fn profile_of(&mut self, user: Id) -> Option<Rc<rustcord_proto::rest::Profile>> {
        if self.profiles_asked.insert(user) {
            self.command(Command::FetchProfile(user, self.selected_guild));
        }
        self.profiles.get(&user).cloned()
    }

    /// Marks whole channels as read, here and on the server.
    fn mark_read(&mut self, channels: &[Id]) {
        for &channel in channels {
            let Some(message) = self.store.channel(channel).and_then(|c| c.last_message_id) else {
                continue;
            };
            self.command(Command::Ack { channel, message });
            self.store.apply(&Event::MessageAck {
                channel_id: channel,
                message_id: message,
                mention_count: Some(0),
            });
        }
        self.epoch += 1;
    }

    /// Rows for messages that are not part of the open channel's buffer,
    /// such as pins and search hits. Each comes with its channel.
    fn detached_rows(&self, fallback_channel: Id, messages: Vec<Message>) -> Vec<(Id, Row)> {
        // Reuse the row builder by running it over a scratch store that
        // shares names and roles with the real one would be costly; instead
        // build each message on its own through a one-message buffer.
        let mut built = Vec::with_capacity(messages.len());
        for message in messages {
            let channel = if self.store.channel(message.channel_id).is_some() {
                message.channel_id
            } else {
                fallback_channel
            };
            built.push((
                message.channel_id,
                rows::single(
                    &self.store,
                    &self.endpoints.cdn,
                    channel,
                    &message,
                    self.display(),
                ),
            ));
        }
        built
    }

    fn on_gateway_event(&mut self, event: &Event, cx: &mut Context<Self>) {
        if let Event::MessageCreate(message) = event {
            if let Some(nonce) = &message.nonce {
                self.pending.retain(|pending| &pending.nonce != nonce);
            }
            self.maybe_notify(message, cx);
            if self.scripts.wants_messages() {
                self.scripts.on_message(&crate::plugins::MessageInfo {
                    id: message.id,
                    channel: message.channel_id,
                    guild: message.guild_id,
                    author: message.author.display_name(),
                    author_id: message.author.id,
                    content: &message.content,
                    own: self.store.me().is_some_and(|me| me.id == message.author.id),
                });
                self.plugin_requests();
            }
        }
        if let Event::Malformed { name, error } = event {
            // Each kind is logged a few times at most: a broken event tends
            // to repeat forever.
            let seen = self.malformed.entry(name.clone()).or_insert(0);
            *seen += 1;
            if *seen <= 3 {
                crate::log::line(&format!("could not read {name}: {error}"));
            }
            if name == "READY" {
                let place = crate::log::path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.notice = Some(
                    fill(
                        t("Discord sent login data this version cannot read. Details were written to {place}"),
                        &[("place", &place)],
                    )
                    .into(),
                );
            }
            return;
        }
        self.voice_change_sound(event);
        let changes = self.store.apply(event);
        if matches!(event, Event::GuildFoldersUpdate(_)) && !self.settings.sync_guild_order {
            // The order of this computer stays when it is not shared.
            self.apply_local_guild_order();
        }

        if matches!(event, Event::Ready(_)) {
            self.on_ready(cx);
            return;
        }
        // A renamed conversation is addressed by its new name.
        if matches!(event, Event::ChannelUpdate(_)) {
            self.pending_hint = true;
        }
        // The open channel may have been deleted or become invisible.
        if let Some(channel) = self.selected_channel
            && (self.store.channel(channel).is_none() || !self.store.can_view(channel))
        {
            self.selected_channel = None;
            self.rows = Rc::new(Vec::new());
            self.list.reset(0);
        }
        if let Some(guild) = self.selected_guild
            && self.store.guild(guild).is_none()
        {
            self.selected_guild = None;
            self.selected_channel = None;
            self.view = MainView::Friends(FriendsTab::Online);
        }
        let Some(channel) = self.selected_channel else {
            return;
        };
        let people_changed = changes.contains(&Change::PeopleChanged);
        if changes.contains(&Change::MessagesChanged(channel))
            || (people_changed && self.rows.len() < 60)
        {
            self.sync_rows(false);
        }
        if changes.contains(&Change::UnreadChanged(channel))
            && self.at_bottom()
            && cx.active_window().is_some()
        {
            self.mark_selected_read();
        }
    }

    /// The key the order of the server bar is kept under on this computer.
    fn guild_order_key(&self) -> Option<String> {
        self.store.me().map(|me| me.id.to_string())
    }

    /// Moves a server or a folder in the server bar and keeps the new order:
    /// in the Discord account when that is switched on, else on this
    /// computer.
    fn move_in_bar(&mut self, dragged: sidebar::Dragged, to: rustcord_state::Place) {
        let mut folders = self.store.arrangement();
        let moved = match dragged {
            sidebar::Dragged::Guild(guild) => rustcord_state::move_guild(&mut folders, guild, to),
            sidebar::Dragged::Folder(folder) => {
                rustcord_state::move_folder(&mut folders, folder, to)
            }
        };
        if !moved {
            return;
        }
        let folders = match self.store.guild_folders() {
            Some(known) => known.with_folders(folders),
            None => rustcord_proto::folders::GuildFolders::new(folders),
        };
        self.store.set_guild_folders(Some(folders.clone()));
        if self.settings.sync_guild_order {
            self.command(Command::SaveGuildFolders(folders));
        } else {
            self.keep_guild_order_here();
        }
    }

    /// Writes the order of the server bar to the settings file.
    fn keep_guild_order_here(&mut self) {
        let (Some(key), Some(folders)) = (self.guild_order_key(), self.store.guild_folders())
        else {
            return;
        };
        let saved = crate::config::SavedFolder::from_folders(&folders.folders);
        self.settings.guild_orders.insert(key, saved);
        self.settings.save();
    }

    fn on_guild_folders_saved(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                // The account has it now; the copy on this computer would
                // only hide later changes made in the official apps.
                if let Some(key) = self.guild_order_key()
                    && self.settings.guild_orders.remove(&key).is_some()
                {
                    self.settings.save();
                }
            }
            Err(error) => {
                crate::log::line(&format!("server order not saved on Discord: {error}"));
                self.keep_guild_order_here();
                self.notice = Some(
                    fill(
                        t("The server order could not be saved to your Discord account, so it is kept on this computer only. ({error})"),
                        &[("error", &error)],
                    )
                    .into(),
                );
            }
        }
    }

    /// Puts the order kept on this computer over the one Discord sent.
    /// Returns whether there was one.
    fn apply_local_guild_order(&mut self) -> bool {
        let Some(saved) = self
            .guild_order_key()
            .and_then(|key| self.settings.guild_orders.get(&key))
        else {
            return false;
        };
        let folders = crate::config::SavedFolder::to_folders(saved);
        let folders = match self.store.guild_folders() {
            Some(known) => known.with_folders(folders),
            None => rustcord_proto::folders::GuildFolders::new(folders),
        };
        self.store.set_guild_folders(Some(folders));
        true
    }

    fn on_ready(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        // A new session starts without the song: the next look tells it.
        self.listening = None;
        self.listening_sent_at = None;
        if self.apply_local_guild_order()
            && self.settings.sync_guild_order
            && let Some(folders) = self.store.guild_folders()
        {
            // An order that could not be saved in the account earlier, or
            // was made while that was switched off: try once more.
            self.command(Command::SaveGuildFolders(folders.clone()));
        }
        // Return to where the user was: after a reconnect, or last run.
        let guild = self
            .selected_guild
            .or(self.settings.last_guild.map(Id))
            .filter(|guild| self.store.guild(*guild).is_some());
        let channel = self
            .selected_channel
            .or(self.settings.last_channel.map(Id))
            .filter(|channel| {
                self.store
                    .channel(*channel)
                    .is_some_and(|c| c.guild_id == guild && self.store.can_view(c.id))
            });
        self.selected_guild = guild;
        self.selected_channel = None;
        match channel {
            Some(channel) => self.select_channel(channel, cx),
            None if guild.is_some() => self.select_guild(guild, cx),
            None => self.view = MainView::Friends(FriendsTab::Online),
        }
    }

    /// The user's choices about how messages look.
    fn display(&self) -> rows::Display {
        let settings = &self.settings;
        rows::Display {
            clock12: settings.clock12,
            show_media: settings.show_media,
            show_embeds: settings.show_embeds,
            show_reactions: settings.show_reactions,
            spoilers_always: settings.spoilers_always,
            role_colors: settings.role_colors,
            underline_links: settings.underline_links,
        }
    }

    fn maybe_notify(&mut self, message: &Message, cx: &mut Context<Self>) {
        if !self.settings.desktop_notifications || !self.store.should_notify(message) {
            return;
        }
        let watching = cx.active_window().is_some()
            && self.selected_channel == Some(message.channel_id)
            && self.at_bottom();
        if watching {
            return;
        }
        let channel = self.store.channel(message.channel_id);
        let guild = channel.and_then(|c| c.guild_id);
        let author = self
            .store
            .display_name(guild, message.author.id)
            .unwrap_or(message.author.display_name())
            .to_owned();
        let title = match channel {
            Some(c) if c.guild_id.is_some() => {
                format!("{author} (#{})", c.name.as_deref().unwrap_or("channel"))
            }
            _ => author,
        };
        let body = if !self.settings.notification_preview {
            t("Sent a message").to_owned()
        } else if message.content.is_empty() {
            t("Sent an attachment").to_owned()
        } else {
            message.content.chars().take(200).collect()
        };
        crate::notify::show(title, body, self.settings.notification_sound);
    }

    // ----- Navigation -----

    fn select_guild(&mut self, guild: Option<Id>, cx: &mut Context<Self>) {
        self.selected_guild = guild;
        self.overlay = None;
        let channel = self
            .last_channel
            .get(&guild)
            .copied()
            .filter(|c| self.store.channel(*c).is_some())
            .or_else(|| {
                let guild = guild?;
                self.store
                    .channels_in(guild)
                    .into_iter()
                    .find(|c| is_text(c.kind) && self.store.can_view(c.id))
                    .map(|c| c.id)
            });
        match channel {
            Some(channel) => self.select_channel(channel, cx),
            None => {
                self.selected_channel = None;
                self.rows = Rc::new(Vec::new());
                self.list.reset(0);
                self.view = if guild.is_none() {
                    MainView::Friends(FriendsTab::Online)
                } else {
                    MainView::Chat
                };
            }
        }
        cx.notify();
    }

    fn select_channel(&mut self, channel: Id, cx: &mut Context<Self>) {
        self.view = MainView::Chat;
        self.overlay = None;
        if self.selected_channel == Some(channel) {
            cx.notify();
            return;
        }
        if self.visited.get(self.visited_at) != Some(&channel) {
            // Going somewhere new drops what lay ahead.
            self.visited.truncate(self.visited_at + 1);
            self.visited.push(channel);
            if self.visited.len() > 100 {
                self.visited.remove(0);
            }
            self.visited_at = self.visited.len() - 1;
        }
        let guild = self.store.channel(channel).and_then(|c| c.guild_id);
        let previous = self.selected_channel;
        self.selected_guild = guild;
        self.selected_channel = Some(channel);
        self.last_channel.insert(guild, channel);
        self.settings.last_guild = guild.map(|id| id.0);
        self.settings.last_channel = Some(channel.0);
        self.settings.save();
        self.notice = None;
        self.panel = None;
        // The composer holds the text of a message of the channel being
        // left when editing; that is dropped rather than kept as a draft.
        let editing = self.editing.take().is_some();
        let left = Draft {
            text: if editing {
                String::new()
            } else {
                self.composer_text(cx)
            },
            replacements: std::mem::take(&mut self.replacements),
            attachments: std::mem::take(&mut self.attachments),
            reply_to: self.reply_to.take(),
        };
        if let Some(previous) = previous {
            if left.is_empty() {
                self.drafts.remove(&previous);
            } else {
                self.drafts.insert(previous, left);
            }
        }
        let draft = self.drafts.remove(&channel).unwrap_or_default();
        self.replacements = draft.replacements;
        self.attachments = draft.attachments;
        self.reply_to = draft.reply_to;
        self.pending_composer = Some(draft.text);
        self.pending_hint = true;
        self.suggestions.clear();
        self.jump_target = None;
        self.highlighted = None;
        self.rows = Rc::new(Vec::new());
        self.list.reset(0);
        self.loading_channel = true;
        self.loading_older = false;
        self.member_chunks = 1;
        self.read_up_to = self.store.last_read(channel);
        self.command(Command::OpenChannel(channel));
        self.subscribe_to_selected();
        cx.notify();
    }

    /// Asks the gateway for live events of the open server: large servers
    /// send messages, typing and the member list only on request.
    fn subscribe_to_selected(&self) {
        let (Some(guild), Some(channel)) = (self.selected_guild, self.selected_channel) else {
            return;
        };
        let subscription = GuildSubscription {
            typing: true,
            activities: true,
            threads: true,
            channels: vec![(channel, member_ranges(self.member_chunks))],
        };
        self.command(Command::Gateway(Outgoing::GuildSubscriptions(vec![(
            guild,
            subscription,
        )])));
    }

    fn jump_to(&mut self, message: Id, cx: &mut Context<Self>) {
        let Some(channel) = self.selected_channel else {
            return;
        };
        if self.rows.iter().any(|row| row.id == message) {
            self.scroll_to_message(message);
        } else {
            self.loading_channel = true;
            self.rows = Rc::new(Vec::new());
            self.list.reset(0);
            self.command(Command::LoadAround { channel, message });
        }
        cx.notify();
    }

    fn scroll_to_message(&mut self, message: Id) {
        if let Some(index) = self.rows.iter().position(|row| row.id == message) {
            self.list.scroll_to_reveal_item(index);
            self.highlighted = Some(message);
        }
    }

    fn at_bottom(&self) -> bool {
        let count = self.rows.len();
        count == 0 || self.list.logical_scroll_top().item_ix + 30 >= count
    }

    fn on_scrolled(&mut self, first_visible: usize, cx: &mut Context<Self>) {
        let Some(channel) = self.selected_channel else {
            return;
        };
        let Some(oldest) = self.rows.first().map(|row| row.id) else {
            return;
        };
        if first_visible >= LOAD_OLDER_THRESHOLD
            || self.loading_older
            || self.loading_channel
            || !self.store.has_older(channel)
        {
            return;
        }
        self.loading_older = true;
        self.command(Command::LoadOlder {
            channel,
            before: oldest,
        });
        cx.notify();
    }

    /// Tells Discord the open channel has been read, if it has not been yet.
    fn mark_selected_read(&mut self) {
        let Some(channel) = self.selected_channel else {
            return;
        };
        if !self.store.is_at_latest(channel) || !self.store.is_unread(channel) {
            return;
        }
        self.epoch += 1;
        let Some(message) = self.store.channel(channel).and_then(|c| c.last_message_id) else {
            return;
        };
        self.command(Command::Ack { channel, message });
        // Reflect it right away; the gateway confirms later.
        self.store.apply(&Event::MessageAck {
            channel_id: channel,
            message_id: message,
            mention_count: Some(0),
        });
    }

    /// Rebuilds the drawn rows from the store and tells the list what moved,
    /// so the scroll position survives.
    fn sync_rows(&mut self, reset: bool) {
        let Some(channel) = self.selected_channel else {
            return;
        };
        let rows = rows::build(&RowContext {
            store: &self.store,
            cdn: &self.endpoints.cdn,
            channel,
            read_up_to: self.read_up_to,
            revealed: &self.revealed,
            pending: &self.pending,
            display: self.display(),
        });
        let old: Vec<Id> = self.rows.iter().map(|row| row.id).collect();
        let new: Vec<Id> = rows.iter().map(|row| row.id).collect();

        if reset || old.is_empty() {
            self.list.reset(new.len());
        } else if new == old {
            // Same messages, possibly different content: measure them again
            // without moving.
            self.list.remeasure_items(0..old.len());
        } else if new.len() > old.len() && new.starts_with(&old) {
            // The row before the new ones may lose or keep its grouping, so
            // it is measured again too.
            let from = old.len() - 1;
            self.list.splice(from..old.len(), new.len() - from);
        } else if new.len() > old.len() && new.ends_with(&old) {
            let added = new.len() - old.len();
            // The previously first row may now be grouped under a new one.
            self.list.splice(0..1, added + 1);
        } else {
            self.list.splice(0..old.len(), new.len());
        }
        self.rows = Rc::new(rows);
    }

    // ----- Composing -----

    fn composer_text(&self, cx: &Context<Self>) -> String {
        self.composer.read(cx).value().to_string()
    }

    fn set_composer(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.composer.update(cx, |input, cx| {
            // Inserting, unlike setting, leaves the cursor after the text.
            input.set_value("", window, cx);
            if !text.is_empty() {
                input.insert(text, window, cx);
            }
            input.focus(window, cx);
        });
    }

    fn submit_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.selected_channel else {
            return;
        };
        let mut content = self.composer_text(cx).trim().to_owned();
        // Longest labels first, so `@Ann` does not clip `@Anna`.
        self.replacements
            .sort_by_key(|(label, _)| std::cmp::Reverse(label.len()));
        content = apply_replacements(&content, &self.replacements);

        if let Some(message) = self.editing.take() {
            if content.is_empty() {
                self.overlay = Some(Overlay::Confirm {
                    text: t("Delete this message?").into(),
                    confirm_label: t("Delete").into(),
                    action: Action::Delete(message),
                });
            } else {
                self.command(Command::Edit {
                    channel,
                    message,
                    content,
                });
            }
        } else {
            if content.is_empty() && self.attachments.is_empty() {
                return;
            }
            let content = self.through_plugins(content, channel);
            if content.is_empty() && self.attachments.is_empty() {
                // A plugin kept the message from being sent.
                self.set_composer("", window, cx);
                self.replacements.clear();
                self.suggestions.clear();
                cx.notify();
                return;
            }
            if content.chars().count() > 2000 {
                self.notice = Some(t("Messages can be at most 2000 characters long.").into());
                cx.notify();
                return;
            }
            let since = self.last_sent.get(&channel).map(Instant::elapsed);
            if let Some(left) = manage::slowmode_wait(self.store.slowmode(channel), since) {
                self.notice = Some(
                    fill(
                        t("Slow mode is on. You can write again in {span}."),
                        &[("span", &manage::span(left))],
                    )
                    .into(),
                );
                cx.notify();
                return;
            }
            self.last_sent.insert(channel, Instant::now());
            let pending = Pending {
                nonce: new_nonce(),
                channel,
                content,
                reply_to: self.reply_to.take(),
                attachments: std::mem::take(&mut self.attachments),
                stickers: Vec::new(),
                silent_reply: !std::mem::replace(&mut self.reply_ping, true),
                forward: None,
                failed: None,
            };
            self.send_pending(&pending);
            self.pending.push(pending);
            self.sync_rows(false);
            self.list.scroll_to_end();
        }
        self.replacements.clear();
        self.suggestions.clear();
        self.last_typing_sent = None;
        self.set_composer("", window, cx);
        cx.notify();
    }

    /// Sends a message that was picked, not typed: a GIF or a sticker. What
    /// is being written in the composer stays there.
    fn send_now(&mut self, content: String, stickers: Vec<Id>, cx: &mut Context<Self>) {
        let Some(channel) = self.selected_channel else {
            return;
        };
        if !self.store.can_send(channel) {
            return;
        }
        let since = self.last_sent.get(&channel).map(Instant::elapsed);
        if let Some(left) = manage::slowmode_wait(self.store.slowmode(channel), since) {
            self.notice = Some(
                fill(
                    t("Slow mode is on. You can write again in {span}."),
                    &[("span", &manage::span(left))],
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let content = self.through_plugins(content, channel);
        if content.is_empty() && stickers.is_empty() {
            // A plugin kept the message from being sent.
            cx.notify();
            return;
        }
        self.last_sent.insert(channel, Instant::now());
        let pending = Pending {
            nonce: new_nonce(),
            channel,
            content,
            reply_to: self.reply_to.take(),
            attachments: Vec::new(),
            stickers,
            silent_reply: !std::mem::replace(&mut self.reply_ping, true),
            forward: None,
            failed: None,
        };
        self.send_pending(&pending);
        self.pending.push(pending);
        self.sync_rows(false);
        self.list.scroll_to_end();
    }

    /// What the plugins make of a message that is about to be sent.
    fn through_plugins(&mut self, mut content: String, channel: Id) -> String {
        if content.is_empty() {
            return content;
        }
        let guild = self.store.channel(channel).and_then(|c| c.guild_id);
        if self.settings.plugin(crate::plugins::Builtin::FakeNitro) {
            // Without Nitro only the still emoji of the server itself work.
            let own: std::collections::HashSet<Id> = guild
                .and_then(|g| self.store.guilds().iter().find(|s| s.id == g))
                .map(|g| g.emojis.iter().filter_map(|e| e.id).collect())
                .unwrap_or_default();
            content = crate::plugins::fake_nitro(&content, &self.endpoints.cdn, |id, animated| {
                !animated && own.contains(&id)
            });
        }
        let content = self.scripts.on_send(content, channel, guild);
        self.plugin_requests();
        content
    }

    /// Carries out what plugin scripts asked for.
    fn plugin_requests(&mut self) {
        for request in self.scripts.take_requests() {
            match request {
                crate::plugins::Request::Notice(text) => self.notice = Some(text.into()),
                crate::plugins::Request::Log(text) => crate::log::line(&format!("plugin {text}")),
            }
        }
    }

    fn install_plugin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update(cx, |this, cx| {
                    for path in paths {
                        this.plugin_error = this.scripts.install(&path).err().map(Into::into);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The language Discord is asked in for GIFs and sticker packs.
    fn discord_locale() -> String {
        match crate::i18n::lang() {
            crate::i18n::Lang::Turkish => "tr".to_owned(),
            crate::i18n::Lang::English => "en-US".to_owned(),
        }
    }

    /// Prepares a page of the picker: its hint, an empty search, and what
    /// it needs from Discord.
    fn turn_picker(&mut self, tab: PickerTab, window: &mut Window, cx: &mut Context<Self>) {
        let hint = match tab {
            PickerTab::Gifs => t("Search Klipy"),
            PickerTab::Stickers => t("Find the perfect sticker"),
            PickerTab::Emoji => t("Find the perfect emoji"),
        };
        self.emoji_group = None;
        self.gif_results = None;
        self.emoji_search.update(cx, |input, cx| {
            input.set_placeholder(hint, window, cx);
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        match tab {
            PickerTab::Gifs if self.gif_trending.is_none() => {
                self.command(Command::LoadGifs(Self::discord_locale()));
            }
            PickerTab::Stickers if self.sticker_packs.is_none() => {
                self.command(Command::LoadStickerPacks(Self::discord_locale()));
            }
            _ => {}
        }
    }

    /// The picker's search changed. GIFs are looked up once typing pauses.
    fn on_picker_typed(&mut self, cx: &mut Context<Self>) {
        if !matches!(
            self.overlay,
            Some(Overlay::EmojiPicker {
                tab: PickerTab::Gifs,
                ..
            })
        ) {
            return;
        }
        self.gif_typed += 1;
        let typed = self.gif_typed;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(350))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.gif_typed == typed {
                    this.search_gifs(cx);
                }
            });
        })
        .detach();
    }

    fn search_gifs(&mut self, cx: &mut Context<Self>) {
        let query = self.emoji_search.read(cx).value().trim().to_owned();
        if query.is_empty() {
            self.gif_results = None;
        } else if self
            .gif_results
            .as_ref()
            .is_none_or(|(now, _)| *now != query)
        {
            self.gif_results = Some((query.clone(), None));
            self.command(Command::SearchGifs {
                query,
                locale: Self::discord_locale(),
            });
        }
        cx.notify();
    }

    fn send_pending(&self, pending: &Pending) {
        self.command(Command::Send {
            channel: pending.channel,
            content: pending.content.clone(),
            nonce: pending.nonce.clone(),
            reply_to: pending.reply_to,
            attachments: pending.attachments.clone(),
            stickers: pending.stickers.clone(),
            silent_reply: pending.silent_reply,
            forward: pending.forward,
        });
    }

    fn on_composer_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.composer_text(cx);
        self.suggestions = self.suggest(&text);
        self.suggestion_selected = 0;
        if let Some(channel) = self.selected_channel
            && self.settings.send_typing
            && self.editing.is_none()
            && !text.trim().is_empty()
            && self
                .last_typing_sent
                .is_none_or(|sent| sent.elapsed() >= TYPING_INTERVAL)
        {
            self.last_typing_sent = Some(Instant::now());
            self.command(Command::Typing(channel));
        }
        cx.notify();
    }

    /// Completions for the word being typed at the end of the composer.
    fn suggest(&self, text: &str) -> Vec<Suggestion> {
        let word = &text[last_word_start(text)..];
        let mut chars = word.chars();
        let (Some(sigil), query) = (chars.next(), chars.as_str().to_lowercase()) else {
            return Vec::new();
        };
        let guild = self.selected_guild;
        let cdn = &self.endpoints.cdn;
        let mut found = Vec::new();
        match sigil {
            '@' => {
                let mut seen = HashSet::new();
                let mut offer = |id: Id, found: &mut Vec<Suggestion>| {
                    let Some(user) = self.store.user(id) else {
                        return;
                    };
                    let name = self
                        .store
                        .display_name(guild, id)
                        .unwrap_or(user.display_name());
                    let matches = name.to_lowercase().contains(&query)
                        || user.username.to_lowercase().contains(&query);
                    if matches && seen.insert(id) {
                        found.push(Suggestion {
                            label: format!("@{name}"),
                            raw: format!("<@{id}>"),
                            detail: user.username.clone().into(),
                            avatar: crate::cdn::avatar(cdn, user, 24),
                        });
                    }
                };
                // People seen in this conversation first, then the member list.
                for row in self.rows.iter().rev() {
                    offer(row.author_id, &mut found);
                }
                if let Some(list) = guild.and_then(|g| self.store.member_list(g)) {
                    for row in &list.rows {
                        if let rustcord_state::MemberRow::Member(id) = row {
                            offer(*id, &mut found);
                        }
                    }
                }
                if let Some(channel) = self.selected_channel.and_then(|c| self.store.channel(c)) {
                    for user in &channel.recipients {
                        offer(user.id, &mut found);
                    }
                }
                if let Some(guild) = guild.and_then(|g| self.store.guild(g)) {
                    for role in &guild.roles {
                        if role.id != guild.id && role.name.to_lowercase().contains(&query) {
                            found.push(Suggestion {
                                label: format!("@{}", role.name),
                                raw: format!("<@&{}>", role.id),
                                detail: t("Role").into(),
                                avatar: None,
                            });
                        }
                    }
                }
            }
            '#' => {
                for channel in guild.into_iter().flat_map(|g| self.store.channels_in(g)) {
                    let name = channel.name.as_deref().unwrap_or("");
                    if is_text(channel.kind)
                        && self.store.can_view(channel.id)
                        && name.to_lowercase().contains(&query)
                    {
                        found.push(Suggestion {
                            label: format!("#{name}"),
                            raw: format!("<#{}>", channel.id),
                            detail: t("Channel").into(),
                            avatar: None,
                        });
                    }
                }
            }
            ':' if query.len() >= 2 => {
                for guild in self.store.guilds() {
                    for emoji in &guild.emojis {
                        let name = emoji.name.as_deref().unwrap_or("");
                        if name.to_lowercase().contains(&query) {
                            let prefix = if emoji.animated { "a" } else { "" };
                            found.push(Suggestion {
                                label: format!(":{name}:"),
                                raw: format!("<{prefix}:{name}:{}>", emoji.id.unwrap_or(Id(0))),
                                detail: guild.name.clone().into(),
                                avatar: crate::cdn::emoji(cdn, emoji, 24),
                            });
                        }
                    }
                }
            }
            _ => {}
        }
        found.truncate(8);
        found
    }

    fn pick_suggestion(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(suggestion) = self.suggestions.get(index).cloned() else {
            return;
        };
        let text = self.composer_text(cx);
        let start = last_word_start(&text);
        let completed = format!("{}{} ", &text[..start], suggestion.label);
        self.replacements.push((suggestion.label, suggestion.raw));
        self.suggestions.clear();
        self.set_composer(&completed, window, cx);
    }

    fn insert_into_composer(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.composer.update(cx, |input, cx| {
            input.focus(window, cx);
            input.insert(text, window, cx);
        });
    }

    fn start_edit(&mut self, message: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.iter().find(|row| row.id == message && row.own) else {
            return;
        };
        let raw = row.raw.to_string();
        self.editing = Some(message);
        self.reply_to = None;
        self.set_composer(&raw, window, cx);
        cx.notify();
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update(cx, |this, cx| {
                    for path in paths {
                        if this.attachments.len() < 10 && !this.attachments.contains(&path) {
                            this.attachments.push(path);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    // ----- Search and the quick switcher -----

    /// The id inside a mention such as `<@12>` or `<#34>`.
    fn mention_id(raw: &str) -> Option<Id> {
        raw.trim_matches(|c: char| !c.is_ascii_digit())
            .parse()
            .ok()
            .map(Id)
    }

    /// The person a typed name stands for: an exact username first, then
    /// the closest match among the people of this conversation.
    fn user_named(&self, name: &str) -> Option<Id> {
        let found = self.suggest(&format!("@{name}"));
        found
            .iter()
            .filter(|s| s.raw.starts_with("<@") && !s.raw.starts_with("<@&"))
            .find(|s| s.detail.eq_ignore_ascii_case(name))
            .or_else(|| {
                found
                    .iter()
                    .find(|s| s.raw.starts_with("<@") && !s.raw.starts_with("<@&"))
            })
            .and_then(|s| Self::mention_id(&s.raw))
    }

    fn channel_named(&self, name: &str) -> Option<Id> {
        let name = name.trim_start_matches('#');
        let found = self.suggest(&format!("#{name}"));
        found
            .iter()
            .find(|s| s.label[1..].eq_ignore_ascii_case(name))
            .or(found.first())
            .and_then(|s| Self::mention_id(&s.raw))
    }

    /// Turns the text of the search box into what Discord is asked. A
    /// filter whose value names nobody stays in the words, as typed.
    fn search_filters(&self, text: &str) -> rustcord_proto::rest::SearchFilters {
        use crate::search::Filter;
        let parsed = crate::search::parse(text);
        let mut filters = rustcord_proto::rest::SearchFilters {
            content: parsed.content,
            ..Default::default()
        };
        for (filter, value, written) in parsed.filters {
            let understood = match filter {
                Filter::From => self.user_named(&value).map(|id| filters.authors.push(id)),
                Filter::Mentions => self.user_named(&value).map(|id| filters.mentions.push(id)),
                Filter::In => self
                    .channel_named(&value)
                    .map(|id| filters.channels.push(id)),
                Filter::Has => {
                    crate::search::has_value(&value).map(|has| filters.has.push(has.to_owned()))
                }
            };
            if understood.is_none() {
                if !filters.content.is_empty() {
                    filters.content.push(' ');
                }
                filters.content.push_str(&written);
            }
        }
        filters
    }

    fn run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            return;
        }
        let channel = self.selected_channel;
        self.panel = Some(SidePanel::Search {
            loading: true,
            total: 0,
            rows: Rc::new(Vec::new()),
        });
        self.search_dismissed = true;
        self.command(Command::Search {
            guild: self.selected_guild,
            // Servers are searched whole; private channels on their own.
            channel: if self.selected_guild.is_some() {
                None
            } else {
                channel
            },
            filters: self.search_filters(&query),
            query,
        });
        cx.notify();
    }

    /// What the box under the search field offers: each row is what it
    /// shows, a quiet note beside it, and the text the field gets when the
    /// row is chosen.
    pub(crate) fn search_hints(
        &self,
        window: &Window,
        cx: &gpui_kit::App,
    ) -> Vec<(SharedString, SharedString, String)> {
        use crate::search::{Filter, Stage};
        use gpui_kit::Focusable;
        let focused = self
            .search_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        if !focused || self.search_dismissed {
            return Vec::new();
        }
        let text = self.search_input.read(cx).value().to_string();
        match crate::search::stage(&text) {
            Stage::Nothing => Vec::new(),
            Stage::Filters => {
                let mut rows = vec![
                    (t("From a specific user"), t("from: user"), "from: "),
                    (
                        t("Includes a specific type of data"),
                        t("has: link, embed or file"),
                        "has: ",
                    ),
                    (
                        t("Mentions a specific user"),
                        t("mentions: user"),
                        "mentions: ",
                    ),
                ];
                if self.selected_guild.is_some() {
                    rows.insert(
                        1,
                        (t("Sent in a specific channel"), t("in: channel"), "in: "),
                    );
                }
                rows.into_iter()
                    .map(|(title, note, insert)| (title.into(), note.into(), insert.to_owned()))
                    .collect()
            }
            Stage::Values { filter, partial } => {
                let complete = |value: &str| crate::search::complete(&text, value);
                match filter {
                    Filter::Has => crate::search::HAS
                        .iter()
                        .filter(|(value, names)| {
                            value.starts_with(&partial)
                                || names.iter().any(|name| name.starts_with(&partial))
                        })
                        .map(|(value, _)| {
                            ((*value).into(), SharedString::default(), complete(value))
                        })
                        .collect(),
                    Filter::From | Filter::Mentions => self
                        .suggest(&format!("@{partial}"))
                        .into_iter()
                        .filter(|s| !s.raw.starts_with("<@&"))
                        .map(|s| {
                            let insert = complete(&s.detail);
                            (s.label[1..].to_owned().into(), s.detail, insert)
                        })
                        .collect(),
                    Filter::In => self
                        .suggest(&format!("#{partial}"))
                        .into_iter()
                        .map(|s| {
                            let insert = complete(&s.label[1..]);
                            (s.label.into(), SharedString::default(), insert)
                        })
                        .collect(),
                }
            }
        }
    }

    /// Channels and DMs matching the quick switcher's text, best first.
    pub(crate) fn switcher_results(
        &self,
        cx: &gpui_kit::App,
    ) -> Vec<(Id, SharedString, SharedString)> {
        let query = self.switcher_input.read(cx).value().trim().to_lowercase();
        let mut results = Vec::new();
        for channel in self.store.private_channels() {
            let name = dm_name(channel);
            if query.is_empty() || name.to_lowercase().contains(&query) {
                results.push((
                    channel.id,
                    format!("@ {name}").into(),
                    SharedString::from(t("Direct message")),
                ));
            }
        }
        for guild in self.store.guilds() {
            for channel in self.store.channels_in(guild.id) {
                let name = channel.name.as_deref().unwrap_or("");
                if is_text(channel.kind)
                    && self.store.can_view(channel.id)
                    && (self.forwarding.is_none() || self.store.can_send(channel.id))
                    && (query.is_empty() || name.to_lowercase().contains(&query))
                {
                    results.push((
                        channel.id,
                        format!("# {name}").into(),
                        guild.name.clone().into(),
                    ));
                }
            }
        }
        // Unread conversations first, as they are the likeliest destination.
        results.sort_by_key(|(id, _, _)| !self.store.is_unread(*id));
        results.truncate(12);
        results
    }

    fn open_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Some(Overlay::Switcher);
        self.switcher_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn accept_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((channel, _, _)) = self.switcher_results(cx).first().cloned() {
            self.switcher_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            if self.forwarding.is_some() {
                self.run(Action::ForwardTo(channel), window, cx);
            } else {
                self.select_channel(channel, cx);
            }
        }
    }

    // ----- Actions -----

    pub(crate) fn run(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.epoch += 1;
        let channel = self.selected_channel;
        let mut close_overlay = true;
        match action {
            Action::SelectGuild(guild) => self.select_guild(guild, cx),
            Action::ToggleFolder(folder) => {
                if !self.open_folders.remove(&folder) {
                    self.open_folders.insert(folder);
                }
            }
            Action::MoveInBar { dragged, to } => self.move_in_bar(dragged, to),
            Action::SelectChannel(channel) => {
                self.select_channel(channel, cx);
                self.composer
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            Action::ShowFriends(tab) => {
                self.selected_guild = None;
                self.selected_channel = None;
                self.rows = Rc::new(Vec::new());
                self.view = MainView::Friends(tab);
            }
            Action::ShowStore(page) => {
                self.selected_guild = None;
                self.selected_channel = None;
                self.rows = Rc::new(Vec::new());
                self.view = MainView::Store(page);
            }
            Action::ToggleCategory(category) => {
                if !self.collapsed.remove(&category) {
                    self.collapsed.insert(category);
                }
            }
            Action::ToggleReplyPing => self.reply_ping = !self.reply_ping,
            Action::VotePoll { message, answer } => {
                let Some(channel) = self.selected_channel else {
                    return;
                };
                let Some(poll) = self
                    .rows
                    .iter()
                    .find(|row| row.id == message)
                    .and_then(|row| row.poll.as_ref())
                else {
                    return;
                };
                let mut answers = poll.mine.clone();
                if answers.contains(&answer) {
                    answers.retain(|id| *id != answer);
                } else if poll.multiple {
                    answers.push(answer);
                } else {
                    answers = vec![answer];
                }
                self.command(Command::VotePoll {
                    channel,
                    message,
                    answers,
                });
            }
            Action::Reply(message) => {
                self.reply_to = Some(message);
                self.reply_ping = true;
                self.editing = None;
                self.composer
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            Action::Edit(message) => self.start_edit(message, window, cx),
            Action::AskDelete(message) => {
                close_overlay = false;
                self.overlay = Some(Overlay::Confirm {
                    text: t("Delete this message? This cannot be undone.").into(),
                    confirm_label: t("Delete").into(),
                    action: Action::Delete(message),
                });
            }
            Action::Delete(message) => {
                if let Some(channel) = channel {
                    self.command(Command::Delete { channel, message });
                }
            }
            Action::CopyText(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()))
            }
            Action::OpenUrl(url) => {
                if url.starts_with("https://") || url.starts_with("http://") {
                    cx.open_url(&url);
                }
            }
            Action::React {
                message,
                emoji,
                add,
            } => {
                if let Some(channel) = channel {
                    self.command(Command::React {
                        channel,
                        message,
                        emoji,
                        add,
                    });
                }
            }
            Action::Pin { message, pinned } => {
                if let Some(channel) = channel {
                    self.command(Command::Pin {
                        channel,
                        message,
                        pinned,
                    });
                }
            }
            Action::MarkUnread(message) => {
                if let Some(channel) = channel {
                    // Reading "up to the message before" makes this one unread.
                    let before = Id(message.0.saturating_sub(1));
                    self.command(Command::Ack {
                        channel,
                        message: before,
                    });
                    self.store.apply(&Event::MessageAck {
                        channel_id: channel,
                        message_id: before,
                        // A private conversation is unread by its count.
                        mention_count: self
                            .store
                            .channel(channel)
                            .filter(|c| c.guild_id.is_none())
                            .map(|_| 1),
                    });
                    self.read_up_to = Some(before);
                    self.sync_rows(false);
                }
            }
            Action::JumpTo(message) => self.jump_to(message, cx),
            Action::JumpToPresent => {
                if let Some(channel) = channel {
                    if self.store.is_at_latest(channel) {
                        self.list.scroll_to_end();
                    } else {
                        self.selected_channel = None;
                        self.select_channel(channel, cx);
                    }
                }
            }
            Action::RevealSpoilers(message) => {
                self.revealed.insert(message);
                self.sync_rows(false);
            }
            Action::Retry(nonce) => {
                if let Some(pending) = self.pending.iter_mut().find(|p| p.nonce == nonce) {
                    pending.failed = None;
                    let pending = pending.clone();
                    self.send_pending(&pending);
                    self.sync_rows(false);
                }
            }
            Action::Discard(nonce) => {
                self.pending.retain(|pending| pending.nonce != nonce);
                self.sync_rows(false);
            }
            Action::OpenDm(user) => {
                let existing = self
                    .store
                    .private_channels()
                    .into_iter()
                    .find(|c| {
                        c.kind == ChannelKind::Dm
                            && c.recipients.first().is_some_and(|r| r.id == user)
                    })
                    .map(|c| c.id);
                match existing {
                    Some(channel) => {
                        self.selected_guild = None;
                        self.select_channel(channel, cx);
                    }
                    None => self.command(Command::OpenDm(user)),
                }
            }
            Action::SetFriend { user, friend } => self.command(Command::SetFriend { user, friend }),
            Action::AddFriend => {
                let name = self.friend_name.read(cx).value().trim().to_owned();
                if !name.is_empty() {
                    self.friend_sent = None;
                    self.notice = None;
                    self.friend_name
                        .update(cx, |input, cx| input.set_value("", window, cx));
                    self.command(Command::AddFriend(name));
                }
            }
            // Muting first asks for how long.
            Action::SetMuted {
                guild,
                channel,
                muted: true,
            } => {
                close_overlay = false;
                self.overlay = Some(Overlay::MuteFor { guild, channel });
            }
            Action::SetMuted {
                guild,
                channel,
                muted: false,
            } => self.command(Command::SetMuted {
                guild,
                channel,
                muted: false,
                seconds: None,
            }),
            Action::MuteFor {
                guild,
                channel,
                seconds,
            } => self.command(Command::SetMuted {
                guild,
                channel,
                muted: true,
                seconds,
            }),
            Action::OpenInbox(tab) => {
                close_overlay = false;
                if tab == InboxTab::Mentions
                    && !matches!(self.overlay, Some(Overlay::Inbox(InboxTab::Mentions)))
                {
                    self.inbox_mentions = None;
                    self.command(Command::LoadMentions);
                }
                self.overlay = Some(Overlay::Inbox(tab));
            }
            Action::MarkChannelRead(channel) => {
                close_overlay = false;
                self.mark_read(&[channel]);
            }
            Action::MarkAllRead => {
                close_overlay = false;
                let unread = self.store.unread_channels();
                self.mark_read(&unread);
            }
            Action::MarkGuildRead(guild) => {
                let unread: Vec<(Id, Id)> = self
                    .store
                    .channels_in(guild)
                    .into_iter()
                    .filter(|c| self.store.is_unread(c.id))
                    .filter_map(|c| Some((c.id, c.last_message_id?)))
                    .collect();
                for (channel, message) in unread {
                    self.command(Command::Ack { channel, message });
                    self.store.apply(&Event::MessageAck {
                        channel_id: channel,
                        message_id: message,
                        mention_count: Some(0),
                    });
                }
            }
            Action::AskLeaveGuild(guild) => {
                close_overlay = false;
                let name = self
                    .store
                    .guild(guild)
                    .map(|g| g.name.clone())
                    .unwrap_or_default();
                self.overlay = Some(Overlay::Confirm {
                    text: fill(
                        t("Leave {name}? You will need an invite to come back."),
                        &[("name", &name)],
                    )
                    .into(),
                    confirm_label: t("Leave server").into(),
                    action: Action::LeaveGuild(guild),
                });
            }
            Action::LeaveGuild(guild) => self.command(Command::LeaveGuild(guild)),
            Action::SetStatus(status) => self.set_status(status),
            Action::AskPrompt(prompt) => {
                close_overlay = false;
                self.ask(prompt, window, cx);
            }
            Action::ToggleUserMute(user) => self.toggle_user_mute(user),
            Action::AskUserVolume(user) => {
                close_overlay = false;
                self.overlay = Some(Overlay::UserVolume(user));
            }
            Action::SetUserVolume { user, percent } => {
                close_overlay = false;
                self.set_user_volume(user, percent);
            }
            Action::EditVoice {
                guild,
                user,
                change,
            } => self.command(Command::EditVoice {
                guild,
                user,
                patch: change.patch(),
            }),
            Action::AskMoveUser { guild, user } => {
                close_overlay = false;
                self.overlay = Some(Overlay::MoveUser { guild, user });
            }
            Action::SavePrompt(prompt) => self.save_prompt(prompt, cx),
            Action::ClearCustomStatus => self.clear_custom_status(),
            Action::StatusClearAfter(index) => {
                close_overlay = false;
                self.status_clear = index;
            }
            Action::OpenGroupPicker(channel) => {
                close_overlay = false;
                self.picked.clear();
                self.prompt_input.update(cx, |input, cx| {
                    input.set_placeholder(t("Type the username of a friend"), window, cx);
                    input.set_value("", window, cx);
                    input.focus(window, cx);
                });
                self.overlay = Some(Overlay::GroupPicker(channel));
            }
            Action::TogglePick { channel, user } => {
                close_overlay = false;
                self.toggle_pick(channel, user);
            }
            Action::ConfirmGroup(channel) => self.confirm_group(channel),
            Action::CloseDm(channel) => self.command(Command::CloseDm(channel)),
            Action::AskLeaveGroup(channel) => {
                close_overlay = false;
                let name = self.store.channel(channel).map(dm_name).unwrap_or_default();
                self.overlay = Some(Overlay::Confirm {
                    text: fill(
                        t("Leave {name}? You cannot come back unless someone adds you again."),
                        &[("name", &name)],
                    )
                    .into(),
                    confirm_label: t("Leave group").into(),
                    action: Action::CloseDm(channel),
                });
            }
            Action::MoreMembers => {
                self.member_chunks = (self.member_chunks + 1).min(MAX_MEMBER_CHUNKS);
                self.subscribe_to_selected();
            }
            Action::ToggleMembers => {
                if self.panel.is_some() {
                    self.panel = None;
                    self.settings.show_member_list = true;
                } else {
                    self.settings.show_member_list = !self.settings.show_member_list;
                }
                self.settings.save();
            }
            Action::ShowPins => {
                if let Some(channel) = channel {
                    self.panel = Some(SidePanel::Pins {
                        loading: true,
                        rows: Rc::new(Vec::new()),
                    });
                    self.command(Command::LoadPins(channel));
                }
            }
            Action::ShowSearch => {
                self.search_input
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            Action::ClosePanel => self.panel = None,
            Action::AttachFiles => self.pick_files(window, cx),
            Action::RemoveAttachment(index) => {
                if index < self.attachments.len() {
                    self.attachments.remove(index);
                }
            }
            Action::InsertEmoji(text) => self.insert_into_composer(&text, window, cx),
            Action::PickSuggestion(index) => self.pick_suggestion(index, window, cx),
            Action::CancelCompose => {
                if self.editing.take().is_some() {
                    self.set_composer("", window, cx);
                }
                self.reply_to = None;
            }
            Action::ToggleSetting(setting) => {
                close_overlay = false;
                let flag = match setting {
                    Setting::DesktopNotifications => &mut self.settings.desktop_notifications,
                    Setting::NotificationSound => &mut self.settings.notification_sound,
                    Setting::Sounds => &mut self.settings.sounds,
                    Setting::SendTyping => &mut self.settings.send_typing,
                    Setting::Compact => &mut self.settings.compact,
                    Setting::GlobalKeybinds => &mut self.settings.global_keybinds,
                    Setting::Clock12 => &mut self.settings.clock12,
                    Setting::RoleColors => &mut self.settings.role_colors,
                    Setting::UnderlineLinks => &mut self.settings.underline_links,
                    Setting::ShowMedia => &mut self.settings.show_media,
                    Setting::ShowEmbeds => &mut self.settings.show_embeds,
                    Setting::ShowReactions => &mut self.settings.show_reactions,
                    Setting::SpoilersAlways => &mut self.settings.spoilers_always,
                    Setting::NotificationPreview => &mut self.settings.notification_preview,
                    Setting::DeveloperMode => &mut self.settings.developer_mode,
                    Setting::CheckForUpdates => &mut self.settings.check_for_updates,
                    Setting::SyncGuildOrder => &mut self.settings.sync_guild_order,
                    Setting::ReduceMotion => &mut self.settings.reduce_motion,
                    Setting::PlayGifs => &mut self.settings.play_gifs,
                    Setting::NoiseSuppression => &mut self.settings.noise_suppression,
                    Setting::ShareListening => &mut self.settings.share_listening,
                    Setting::ListenAppleMusic => &mut self.settings.listen_apple_music,
                    Setting::ListenYouTubeMusic => &mut self.settings.listen_youtube_music,
                };
                *flag = !*flag;
                self.settings.save();
                crate::rich::set_clock12(self.settings.clock12);
                match setting {
                    Setting::NoiseSuppression => {
                        self.command(Command::VoicePrefs(self.settings.voice_prefs()));
                    }
                    Setting::GlobalKeybinds => self.apply_keybinds(),
                    Setting::ShareListening
                    | Setting::ListenAppleMusic
                    | Setting::ListenYouTubeMusic => self.look_for_music(cx),
                    Setting::ReduceMotion => widgets::set_motion(!self.settings.reduce_motion),
                    Setting::PlayGifs => {
                        crate::images::set_animated(self.settings.play_gifs);
                        // Pictures already decoded are fetched again as asked.
                        for evicted in self.images.clear() {
                            cx.drop_image(evicted, None);
                        }
                    }
                    Setting::Compact
                    | Setting::Clock12
                    | Setting::ShowMedia
                    | Setting::ShowEmbeds
                    | Setting::ShowReactions
                    | Setting::SpoilersAlways
                    | Setting::RoleColors
                    | Setting::UnderlineLinks => self.sync_rows(false),
                    _ => {}
                }
                self.epoch += 1;
            }
            Action::LogOut => {
                self.log_out(None, true, cx);
                // Another saved account takes over, if there is one.
                if let Some(next) = self.settings.accounts.first().map(|a| a.id) {
                    self.switch_account(next, cx);
                }
            }
            Action::AddAccount => self.log_out(None, false, cx),
            Action::SwitchAccount(account) => self.switch_account(account, cx),
            Action::TogglePlugin(key) => {
                close_overlay = false;
                if !self.settings.plugins.remove(&key) {
                    self.settings.plugins.insert(key.clone());
                }
                let on = self.settings.plugins.contains(&key);
                self.settings.save();
                if let Some(file) = key.strip_prefix("script:") {
                    self.scripts.set_enabled(file, on);
                } else if key == crate::plugins::Builtin::MessageLogger.key() {
                    self.store.set_message_log(on);
                    self.sync_rows(false);
                } else if key == crate::plugins::Builtin::FakeNitro.key() {
                    apply_screen_quality(&self.settings);
                }
                self.epoch += 1;
            }
            Action::InstallPlugin => {
                close_overlay = false;
                self.install_plugin(window, cx);
            }
            Action::RemovePlugin(file) => {
                close_overlay = false;
                self.settings
                    .plugins
                    .remove(&crate::plugins::script_key(&file));
                self.settings.save();
                self.scripts.remove(&file);
            }
            Action::HiddenChannel(channel) => {
                close_overlay = false;
                self.overlay = Some(Overlay::HiddenChannel(channel));
            }
            Action::RemoveAccount(account) => {
                close_overlay = false;
                self.forget_account(account);
            }
            Action::ShowOverlayProfile(user) => {
                close_overlay = false;
                self.overlay = Some(Overlay::Profile {
                    user,
                    position: self.last_mouse,
                });
            }
            Action::ViewImage { url, width, height } => {
                close_overlay = false;
                self.overlay = Some(Overlay::ImageViewer { url, width, height });
            }
            Action::Forward(message) => {
                self.forwarding = self.selected_channel.map(|channel| (channel, message));
                close_overlay = false;
                self.open_switcher(window, cx);
            }
            Action::ForwardTo(target) => {
                if let Some(forward) = self.forwarding.take() {
                    let pending = Pending {
                        nonce: new_nonce(),
                        channel: target,
                        content: String::new(),
                        reply_to: None,
                        attachments: Vec::new(),
                        stickers: Vec::new(),
                        silent_reply: false,
                        forward: Some(forward),
                        failed: None,
                    };
                    self.send_pending(&pending);
                    self.pending.push(pending);
                    self.sync_rows(false);
                    self.notice = Some(t("Message forwarded.").into());
                }
            }
            Action::OpenSwitcher => {
                self.forwarding = None;
                close_overlay = false;
                self.open_switcher(window, cx);
            }
            Action::OpenSettings => {
                close_overlay = false;
                self.settings_tab = SettingsTab::Account;
                self.overlay = Some(Overlay::Settings);
                self.profile_note = None;
                if let Some(me) = self.store.me() {
                    let name = me.display_name().to_owned();
                    let id = me.id;
                    self.profile_name
                        .update(cx, |input, cx| input.set_value(name, window, cx));
                    self.command(Command::FetchProfile(id, None));
                }
            }
            Action::OpenNotifications { guild, channel } => {
                close_overlay = false;
                self.overlay = Some(Overlay::Notifications { guild, channel });
            }
            Action::SetNotify { guild, change } => {
                close_overlay = false;
                self.command(Command::NotifySettings {
                    guild,
                    patch: change.patch(),
                });
            }
            Action::AskNickname(guild) => {
                close_overlay = false;
                let nick = self
                    .store
                    .me()
                    .and_then(|me| self.store.member(guild, me.id))
                    .and_then(|member| member.nick.clone())
                    .unwrap_or_default();
                self.prompt_input.update(cx, |input, cx| {
                    input.set_placeholder(t("Nickname"), window, cx);
                    input.set_value(nick, window, cx);
                    input.focus(window, cx);
                });
                self.overlay = Some(Overlay::Nickname(guild));
            }
            Action::Manage(action) => close_overlay = self.run_manage(action, window, cx),
            Action::SaveNickname(guild) => {
                let nick = self.prompt_input.read(cx).value().trim().to_owned();
                self.command(Command::SetNick {
                    guild,
                    nick: (!nick.is_empty()).then_some(nick),
                });
            }
            Action::SaveProfile => {
                close_overlay = false;
                let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
                let name = text(&self.profile_name);
                let unchanged = self.store.me().is_some_and(|me| me.display_name() == name);
                let bio = text(&self.profile_bio);
                let pronouns = text(&self.profile_pronouns);
                self.profile_note = Some(t("Saving…").into());
                self.command(Command::SaveProfile {
                    name: (!unchanged).then(|| (!name.is_empty()).then_some(name)),
                    bio,
                    pronouns,
                });
            }
            Action::SettingsPage(tab) => {
                close_overlay = false;
                self.settings_tab = tab;
                self.recording = None;
                if tab == SettingsTab::Voice {
                    self.command(Command::ListAudioDevices);
                }
                if tab == SettingsTab::Connections {
                    self.command(Command::LoadConnections);
                }
            }
            Action::SetTheme(palette) => {
                close_overlay = false;
                self.settings.theme = palette;
                self.settings.save();
                apply_palette(palette, window, cx);
                self.epoch += 1;
                self.sync_rows(false);
            }
            Action::SetLanguage(choice) => {
                close_overlay = false;
                self.settings.language = choice;
                self.settings.save();
                crate::i18n::set_lang(choice.lang());
                self.relabel_inputs(window, cx);
                self.epoch += 1;
                self.sync_rows(false);
            }
            Action::AdjustFontSize(steps) => {
                close_overlay = false;
                let size = i16::from(self.settings.chat_font_size) + i16::from(steps);
                self.settings.chat_font_size = size.clamp(12, 24) as u8;
                self.settings.save();
                self.sync_rows(false);
            }
            Action::SetPushToTalk(on) => {
                close_overlay = false;
                self.settings.push_to_talk = on;
                self.settings.save();
                self.sync_gate();
            }
            Action::SetScreenShare { height, fps } => {
                close_overlay = false;
                self.settings.screen_share_height = height;
                self.settings.screen_share_fps = fps;
                self.settings.save();
                apply_screen_quality(&self.settings);
            }
            Action::RecordKeybind(action) => {
                close_overlay = false;
                self.recording = (self.recording != Some(action)).then_some(action);
                self.hotkeys.capture_mouse(self.recording.is_some());
            }
            Action::ClearKeybind(action) => {
                close_overlay = false;
                self.recording = None;
                self.settings.keybinds.clear(action);
                self.save_keybinds();
            }
            Action::ResetKeybinds => {
                close_overlay = false;
                self.recording = None;
                self.settings.keybinds = Keybinds::default();
                self.save_keybinds();
            }
            Action::SetAudioDevice { input, name } => {
                close_overlay = false;
                self.set_audio_device(input, name);
            }
            Action::AdjustInputVolume(steps) => {
                close_overlay = false;
                self.adjust_input_volume(steps);
            }
            Action::AdjustVolume(steps) => {
                close_overlay = false;
                self.adjust_volume(steps);
            }
            Action::AdjustSensitivity(steps) => {
                close_overlay = false;
                self.adjust_sensitivity(steps);
            }
            Action::VoiceChannel(channel) => self.click_voice_channel(channel, cx),
            Action::Call(channel) => {
                self.dismissed_calls.insert(channel);
                self.call(channel);
                self.sync_ring();
            }
            Action::DismissCall(channel) => {
                close_overlay = false;
                self.dismissed_calls.insert(channel);
                self.sync_ring();
            }
            Action::LeaveVoice => self.command(Command::LeaveVoice),
            Action::OpenCall => {
                if self.voice.is_some() {
                    self.view = MainView::Call;
                }
            }
            Action::OpenCallChat => {
                if let Some(channel) = self.voice.as_ref().map(|voice| voice.target.channel) {
                    self.select_channel(channel, cx);
                }
            }
            Action::ToggleCamera => self.toggle_camera(),
            Action::ToggleScreenShare => {
                close_overlay = false;
                self.toggle_screen_share(cx);
            }
            Action::ShareTab(tab) => {
                close_overlay = false;
                self.share_tab(tab);
            }
            Action::ShareChoose(source) => {
                close_overlay = false;
                self.share_choose(source);
            }
            Action::GoLive => {
                close_overlay = false;
                self.go_live(cx);
            }
            Action::WatchStream(user) => self.command(Command::WatchStream(user)),
            Action::StopStream(user) => self.command(Command::StopStream(user)),
            Action::FocusTile(source) => {
                if let Some(voice) = &mut self.voice {
                    voice.focused = source;
                }
            }
            Action::ToggleMute => {
                close_overlay = false;
                self.toggle_mute();
            }
            Action::ToggleDeafen => {
                close_overlay = false;
                self.toggle_deafen();
            }
            Action::Travel(forward) => {
                let target = if forward {
                    self.visited_at + 1
                } else {
                    self.visited_at.wrapping_sub(1)
                };
                // Conversations that are gone by now are stepped over.
                if let Some(&channel) = self.visited.get(target) {
                    self.visited_at = target;
                    if self.store.channel(channel).is_some() {
                        self.select_channel(channel, cx);
                    }
                }
            }
            Action::AskBlock(user) => {
                close_overlay = false;
                let name = self
                    .store
                    .user(user)
                    .map_or_else(String::new, |known| known.display_name().to_owned());
                self.overlay = Some(Overlay::Confirm {
                    text: fill(
                        t("Block {name}? They will not be able to message you."),
                        &[("name", &name)],
                    )
                    .into(),
                    confirm_label: t("Block").into(),
                    action: Action::Block(user),
                });
            }
            Action::Block(user) => self.command(Command::Block(user)),
            Action::StatusMenu => {
                close_overlay = false;
                self.overlay = Some(Overlay::SelfMenu(None));
                if let Some(me) = self.store.me() {
                    self.command(Command::FetchProfile(me.id, None));
                }
            }
            Action::SelfSub(sub) => {
                close_overlay = false;
                let open = matches!(self.overlay, Some(Overlay::SelfMenu(Some(now))) if now == sub);
                self.overlay = Some(Overlay::SelfMenu((!open).then_some(sub)));
            }
            Action::EmojiGroup(group) => {
                close_overlay = false;
                self.emoji_group = group;
            }
            Action::OpenEmojiPicker(message) => {
                close_overlay = false;
                self.overlay = Some(Overlay::EmojiPicker {
                    position: self.last_mouse,
                    message,
                    tab: PickerTab::Emoji,
                });
                self.turn_picker(PickerTab::Emoji, window, cx);
            }
            Action::OpenPicker(tab) => {
                close_overlay = false;
                // Turning the page keeps the picker where it stands.
                let position = match self.overlay {
                    Some(Overlay::EmojiPicker { position, .. }) => position,
                    _ => self.last_mouse,
                };
                self.overlay = Some(Overlay::EmojiPicker {
                    position,
                    message: None,
                    tab,
                });
                self.turn_picker(tab, window, cx);
            }
            Action::GifCategory(name) => {
                close_overlay = false;
                self.emoji_search.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                    input.insert(name.to_string(), window, cx);
                });
                self.search_gifs(cx);
            }
            Action::SearchFill(text) => {
                close_overlay = false;
                self.search_input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                    input.insert(text, window, cx);
                    input.focus(window, cx);
                });
                self.search_dismissed = false;
            }
            Action::SendGif(url) => self.send_now(url.to_string(), Vec::new(), cx),
            Action::SendSticker(sticker) => self.send_now(String::new(), vec![sticker], cx),
            Action::MessageMenu(message) => {
                let items = self.message_menu(message);
                if !items.is_empty() {
                    close_overlay = false;
                    self.overlay = Some(Overlay::Menu {
                        position: self.last_mouse,
                        items,
                    });
                }
            }
            Action::JumpToIn { channel, message } => {
                if self.selected_channel == Some(channel) {
                    self.jump_to(message, cx);
                } else if self.store.channel(channel).is_some() {
                    self.select_channel(channel, cx);
                    self.jump_target = Some(message);
                }
            }
            Action::InsertCustomEmoji(emoji) => {
                let name = emoji.name.clone().unwrap_or_default();
                let label = format!(":{name}:");
                let prefix = if emoji.animated { "a" } else { "" };
                let raw = format!("<{prefix}:{name}:{}>", emoji.id.unwrap_or(Id(0)));
                self.replacements.push((label.clone(), raw));
                self.insert_into_composer(&format!("{label} "), window, cx);
            }
            Action::CheckForUpdates => {
                close_overlay = false;
                if crate::update::supported() {
                    self.check_for_updates(true, cx);
                }
            }
            Action::InstallUpdate => {
                close_overlay = false;
                self.install_update(cx);
            }
            Action::DismissUpdate => {
                close_overlay = false;
                self.dismiss_update(cx);
            }
            Action::AskLogOut => {
                close_overlay = false;
                self.overlay = Some(Overlay::Confirm {
                    text: t("Log out of this account?").into(),
                    confirm_label: t("Log Out").into(),
                    action: Action::LogOut,
                });
            }
        }
        if close_overlay {
            self.overlay = None;
        }
        self.sync_video_wanted(cx);
        cx.notify();
    }

    pub(crate) fn close_overlay(&mut self, cx: &mut Context<Self>) {
        self.overlay = None;
        cx.notify();
    }

    pub(crate) fn open_menu(&mut self, mut items: Vec<MenuItem>, cx: &mut Context<Self>) {
        if !self.settings.developer_mode {
            // Ids are for people who build things; the rest are spared them.
            items.retain(|item| !(item.label.starts_with("Copy") && item.label.ends_with(" ID")));
        }
        if items.is_empty() {
            return;
        }
        self.overlay = Some(Overlay::Menu {
            position: self.last_mouse,
            items,
        });
        cx.notify();
    }

    fn message_menu(&self, message: Id) -> Vec<MenuItem> {
        let Some(row) = self.rows.iter().find(|row| row.id == message) else {
            return Vec::new();
        };
        if row.state != rows::SendState::Sent {
            return Vec::new();
        }
        let channel = self.selected_channel.unwrap_or(Id(0));
        let can_manage = self
            .store
            .permissions(channel)
            .contains(rustcord_proto::model::Permissions::MANAGE_MESSAGES);
        let private = self.selected_guild.is_none();
        let mut items = vec![
            MenuItem::new(t("Reply"), Action::Reply(message)),
            MenuItem::new(t("Forward"), Action::Forward(message)),
        ];
        if row.own && !row.forwarded {
            items.push(MenuItem::new(t("Edit message"), Action::Edit(message)));
        }
        items.push(MenuItem::new(
            t("Copy text"),
            Action::CopyText(row.raw.clone()),
        ));
        if can_manage || private {
            items.push(MenuItem::new(
                if row.pinned {
                    t("Unpin message")
                } else {
                    t("Pin message")
                },
                Action::Pin {
                    message,
                    pinned: !row.pinned,
                },
            ));
        }
        items.push(MenuItem::new(t("Mark unread"), Action::MarkUnread(message)));
        let guild = self
            .selected_guild
            .map_or("@me".to_owned(), |id| id.to_string());
        items.push(MenuItem::new(
            t("Copy message link"),
            Action::CopyText(
                format!("https://discord.com/channels/{guild}/{channel}/{message}").into(),
            ),
        ));
        items.push(MenuItem::new(
            t("Copy message ID"),
            Action::CopyText(message.to_string().into()),
        ));
        if row.own || (can_manage && !private) {
            items.push(MenuItem::new(t("Delete message"), Action::AskDelete(message)).danger());
        }
        items
    }

    fn channel_menu(&self, channel: &Channel) -> Vec<MenuItem> {
        let muted = self.store.is_muted(channel.id);
        let mut items = Vec::new();
        if let Some(last) = channel
            .last_message_id
            .filter(|_| self.store.is_unread(channel.id))
        {
            let _ = last;
            items.push(MenuItem::new(
                t("Mark as read"),
                Action::SelectChannel(channel.id),
            ));
        }
        items.push(MenuItem::new(
            if muted {
                t("Unmute channel")
            } else {
                t("Mute channel")
            },
            Action::SetMuted {
                guild: channel.guild_id,
                channel: Some(channel.id),
                muted: !muted,
            },
        ));
        if channel.guild_id.is_some() {
            items.push(MenuItem::new(
                t("Notification settings"),
                Action::OpenNotifications {
                    guild: channel.guild_id,
                    channel: Some(channel.id),
                },
            ));
        }
        items.extend(self.manage_channel_items(channel));
        items.push(MenuItem::new(
            t("Copy channel ID"),
            Action::CopyText(channel.id.to_string().into()),
        ));
        items
    }

    fn guild_menu(&self, guild: Id) -> Vec<MenuItem> {
        use crate::icons::Icon;
        let muted = self.store.guild_is_muted(guild);
        let mut items = vec![
            MenuItem::new(t("Mark as read"), Action::MarkGuildRead(guild)).icon(Icon::Check),
            MenuItem::new(
                if muted {
                    t("Unmute server")
                } else {
                    t("Mute server")
                },
                Action::SetMuted {
                    guild: Some(guild),
                    channel: None,
                    muted: !muted,
                },
            )
            .icon(if muted { Icon::Bell } else { Icon::BellOff }),
            MenuItem::new(
                t("Notification settings"),
                Action::OpenNotifications {
                    guild: Some(guild),
                    channel: None,
                },
            )
            .icon(Icon::Bell),
            MenuItem::new(t("Change nickname"), Action::AskNickname(guild)).icon(Icon::Edit),
        ];
        items.extend(self.manage_guild_items(guild));
        items.push(
            MenuItem::new(
                t("Copy server ID"),
                Action::CopyText(guild.to_string().into()),
            )
            .icon(Icon::IdCard),
        );
        items.push(
            MenuItem::new(t("Leave server"), Action::AskLeaveGuild(guild))
                .icon(Icon::Logout)
                .danger(),
        );
        items
    }

    /// What Enter does in the dialog that is open: the same as its button.
    fn dialog_save(&self) -> Option<Action> {
        use manage::ManageAction;
        Some(match *self.overlay.as_ref()? {
            Overlay::Nickname(guild) => Action::SaveNickname(guild),
            Overlay::Prompt(prompt) => Action::SavePrompt(prompt),
            Overlay::GroupPicker(channel) => Action::ConfirmGroup(channel),
            Overlay::EditChannel(channel) => Action::Manage(ManageAction::SaveChannel(channel)),
            Overlay::NewChannel { guild, parent } => {
                Action::Manage(ManageAction::SaveNewChannel { guild, parent })
            }
            Overlay::EditGuild(guild) => Action::Manage(ManageAction::SaveGuild(guild)),
            Overlay::NewGuild => Action::Manage(ManageAction::SaveNewGuild),
            Overlay::Roles {
                guild,
                role: Some(role),
            } => Action::Manage(ManageAction::SaveRole { guild, role }),
            Overlay::Member { guild, user } => {
                Action::Manage(ManageAction::SaveMemberNick { guild, user })
            }
            _ => return None,
        })
    }

    /// The menu of a category heading: only what its managers may do.
    pub(crate) fn category_menu(&self, category: Id) -> Vec<MenuItem> {
        let mut items = self
            .store
            .channel(category)
            .map(|channel| self.manage_channel_items(channel))
            .unwrap_or_default();
        items.push(MenuItem::new(
            t("Copy channel ID"),
            Action::CopyText(category.to_string().into()),
        ));
        items
    }

    /// Handles a key before the focused input sees it. Returns whether the
    /// key was used up.
    fn intercept_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.logged_in() {
            return false;
        }
        self.epoch += 1;
        let chord = keybinds::chord_of(keystroke);
        if self.recording.is_some() {
            if self.recording_keybind() {
                self.record_keybind(chord);
                cx.notify();
                return true;
            }
            self.recording = None;
            self.hotkeys.capture_mouse(false);
        }
        if let Some((action, bound)) = self.settings.keybinds.action_for(&chord) {
            // A key people type with still has to reach the text box.
            let passes = bound.types_text();
            // The listener reports the ones it watches; acting here as well
            // would do everything twice.
            if !self.hotkeys.watches(bound) {
                self.key_action(action, true);
                cx.notify();
            }
            if !passes {
                return true;
            }
        }
        let modifiers = keystroke.modifiers;
        let command = modifiers.platform || modifiers.control;
        let plain = !command && !modifiers.alt && !modifiers.shift;
        let composing = self.composer.read(cx).focus_handle(cx).is_focused(window);
        let suggesting =
            composing && plain && !self.suggestions.is_empty() && self.overlay.is_none();
        match keystroke.key.as_str() {
            "escape" => {
                if self.overlay.take().is_some() {
                    self.focus_composer(window, cx);
                } else if !self.suggestions.is_empty() {
                    self.suggestions.clear();
                } else if self.editing.is_some() || self.reply_to.is_some() {
                    self.run(Action::CancelCompose, window, cx);
                } else if self.panel.take().is_some() {
                } else if let Some(channel) = self.selected_channel {
                    // Like the official client: Escape marks the channel read
                    // and returns to the newest message.
                    if self.store.is_at_latest(channel) {
                        self.list.scroll_to_end();
                        self.mark_selected_read();
                    }
                }
            }
            "enter" if plain && self.dialog_save().is_some() => {
                if let Some(action) = self.dialog_save() {
                    self.run(action, window, cx);
                }
            }
            "k" if command => self.open_switcher(window, cx),
            "f" if command => self.run(Action::ShowSearch, window, cx),
            "tab" | "enter" if suggesting => {
                self.pick_suggestion(self.suggestion_selected, window, cx)
            }
            "up" if suggesting => {
                self.suggestion_selected = self
                    .suggestion_selected
                    .checked_sub(1)
                    .unwrap_or(self.suggestions.len() - 1);
            }
            "down" if suggesting => {
                self.suggestion_selected = (self.suggestion_selected + 1) % self.suggestions.len();
            }
            "up" if composing
                && plain
                && self.editing.is_none()
                && self.composer_text(cx).is_empty() =>
            {
                let last_own = self
                    .rows
                    .iter()
                    .rev()
                    .find(|row| row.own && row.state == rows::SendState::Sent)
                    .map(|row| row.id);
                match last_own {
                    Some(message) => self.start_edit(message, window, cx),
                    None => return false,
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_channel.is_some() && self.view == MainView::Chat {
            self.composer
                .update(cx, |input, cx| input.focus(window, cx));
        }
    }
}

/// Where the word at the end of `text` begins, as a byte offset.
pub(crate) fn last_word_start(text: &str) -> usize {
    text.char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(index, space)| index + space.len_utf8())
}

pub(crate) fn is_text(kind: ChannelKind) -> bool {
    matches!(
        kind,
        ChannelKind::GuildText
            | ChannelKind::GuildAnnouncement
            | ChannelKind::Dm
            | ChannelKind::GroupDm
            | ChannelKind::PublicThread
            | ChannelKind::PrivateThread
            | ChannelKind::AnnouncementThread
    ) || kind.is_voice()
}

pub(crate) fn dm_name(channel: &Channel) -> String {
    if let Some(name) = channel.name.as_deref().filter(|name| !name.is_empty()) {
        return name.to_owned();
    }
    let names: Vec<&str> = channel
        .recipients
        .iter()
        .map(|user| user.display_name())
        .collect();
    if names.is_empty() {
        t("Direct message").to_owned()
    } else {
        names.join(", ")
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.logged_in() {
            let login = self.render_login(cx);
            return self.frame("rustcord".into(), None, login, cx);
        }
        if let Some(text) = self.pending_composer.take()
            && text != self.composer_text(cx)
        {
            self.set_composer(&text, window, cx);
        }
        if std::mem::take(&mut self.pending_hint) {
            let hint = self.composer_hint();
            self.composer
                .update(cx, |input, cx| input.set_placeholder(hint, window, cx));
        }
        let main: AnyElement = match self.view {
            MainView::Chat => self.render_chat(window, cx),
            MainView::Call => self.render_call(window, cx),
            MainView::Friends(tab) => self.render_friends(tab, window, cx),
            MainView::Store(page) => self.render_store(page, cx),
        };
        // Going somewhere else fades the new page in.
        let place = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            std::mem::discriminant(&self.view).hash(&mut hasher);
            if self.view == MainView::Chat {
                self.selected_channel.hash(&mut hasher);
            }
            hasher.finish()
        };
        let main = widgets::fade_in(
            ("page", place),
            div().flex_1().min_w_0().h_full().flex().child(main),
        );
        let (title, title_icon) = self.window_title();
        let body = div()
            .id("rustcord")
            .size_full()
            .flex()
            .relative()
            .track_focus(&self.focus)
            .on_key_up(cx.listener(|this, event: &gpui_kit::KeyUpEvent, _, cx| {
                this.on_key_released(&event.keystroke.key);
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, event: &gpui_kit::MouseMoveEvent, _, _| {
                this.last_mouse = event.position;
            }))
            .child(self.render_left(cx))
            .child(
                // Everything right of the servers is one bordered sheet.
                div().flex_1().min_w_0().h_full().flex().child(main),
            )
            .children({
                let calls = self.render_incoming_calls(&cx.weak_entity());
                (!calls.is_empty()).then(|| {
                    div()
                        .absolute()
                        .top(px(60.0))
                        .right(px(16.0))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .children(calls)
                })
            })
            .children(self.render_overlay(window, cx))
            .into_any_element();
        self.frame(title, title_icon, body, cx)
    }
}

impl AppView {
    /// What the title bar says: where the user is.
    fn window_title(&self) -> (SharedString, Option<crate::icons::Icon>) {
        use crate::icons::Icon;
        match (self.selected_guild, &self.view) {
            (None, MainView::Friends(_)) => (t("Friends").into(), Some(Icon::FriendsFill)),
            (None, MainView::Store(page)) => (page.label().into(), Some(page.icon())),
            (Some(guild), _) => (
                self.store
                    .guild(guild)
                    .map(|guild| guild.name.clone())
                    .unwrap_or_default()
                    .into(),
                None,
            ),
            (None, _) => (
                self.selected_channel
                    .and_then(|channel| self.store.channel(channel))
                    .map(dm_name)
                    .unwrap_or_default()
                    .into(),
                Some(Icon::MessageFill),
            ),
        }
    }

    /// The window: the title bar, which also moves it, above everything else.
    fn frame(
        &mut self,
        title: SharedString,
        title_icon: Option<crate::icons::Icon>,
        body: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let handle = cx.weak_entity();
        let bar = div()
            .id("title-bar")
            .h(px(theme::TITLE_BAR_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .text_sm()
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .text_color(theme::text())
            .relative()
            .children(self.logged_in().then(|| {
                let arrow = |id: &'static str, shape, forward: bool, live: bool| {
                    widgets::icon_button(id, shape, &handle, Action::Travel(forward))
                        .when(!live, |button| button.opacity(0.35))
                };
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    // Clear of the window buttons, which macOS draws on this side.
                    .left(px(if cfg!(target_os = "macos") {
                        78.0
                    } else {
                        10.0
                    }))
                    .flex()
                    .items_center()
                    .gap_1()
                    .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation()
                    })
                    .child(arrow(
                        "go-back",
                        crate::icons::Icon::ArrowLeft,
                        false,
                        self.visited_at > 0,
                    ))
                    .child(arrow(
                        "go-forward",
                        crate::icons::Icon::ArrowRight,
                        true,
                        self.visited_at + 1 < self.visited.len(),
                    ))
            }))
            .children(self.logged_in().then(|| {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(px(10.0))
                    .flex()
                    .items_center()
                    .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation()
                    })
                    .child(widgets::icon_button(
                        "inbox",
                        crate::icons::Icon::Inbox,
                        &handle,
                        Action::OpenInbox(InboxTab::Unreads),
                    ))
                    .child(widgets::icon_button(
                        "help",
                        crate::icons::Icon::Help,
                        &handle,
                        Action::OpenUrl("https://support.discord.com".to_owned()),
                    ))
            }))
            .children(title_icon.map(|shape| widgets::icon(shape, 16.0, theme::text_muted())))
            .child(title)
            .on_mouse_down(gpui_kit::MouseButton::Left, |event, window, _| {
                if event.click_count == 2 {
                    window.titlebar_double_click();
                } else {
                    window.start_window_move();
                }
            });
        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .text_color(theme::text())
            .bg(theme::bg_darkest());
        let root = match ui_font(cx) {
            Some(family) => root.font_family(family),
            None => root,
        };
        root.child(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(body)
                    .children(self.render_update_prompt(&handle)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discords_typeface_is_used_only_where_it_is_installed() {
        let fonts = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            pick_font(&fonts(&["Arial", "Inter", "GG Sans"])),
            Some("gg sans")
        );
        assert_eq!(pick_font(&fonts(&["Arial", "Inter"])), Some("Inter"));
        assert_eq!(pick_font(&fonts(&["Arial"])), None);
    }

    #[test]
    fn the_last_word_is_found_after_any_kind_of_space() {
        assert_eq!(last_word_start("@bo"), 0);
        assert_eq!(&"hello @bo"[last_word_start("hello @bo")..], "@bo");
        assert_eq!(last_word_start("hello "), 6);
        // Spaces that take more than one byte: no-break, ideographic, em.
        for space in ['\u{a0}', '\u{3000}', '\u{2003}'] {
            let text = format!("hello{space}@bo");
            assert_eq!(&text[last_word_start(&text)..], "@bo");
        }
        assert_eq!(last_word_start(""), 0);
    }

    #[test]
    fn a_picked_name_is_swapped_only_as_a_whole_word() {
        let picked = vec![("@Ann".to_owned(), "<@1>".to_owned())];
        assert_eq!(
            apply_replacements("@Ann meet @Annabel, @Ann!", &picked),
            "<@1> meet @Annabel, <@1>!"
        );
    }

    #[test]
    fn the_longer_of_two_picked_names_wins() {
        let picked = vec![
            ("@Ann Lee".to_owned(), "<@2>".to_owned()),
            ("@Ann".to_owned(), "<@1>".to_owned()),
        ];
        assert_eq!(
            apply_replacements("hi @Ann Lee ünlü", &picked),
            "hi <@2> ünlü"
        );
    }

    #[test]
    fn a_draft_with_only_spaces_is_not_kept() {
        let draft = Draft {
            text: "  \n".into(),
            ..Draft::default()
        };
        assert!(draft.is_empty());
        let draft = Draft {
            reply_to: Some(Id(1)),
            ..Draft::default()
        };
        assert!(!draft.is_empty());
    }

    #[test]
    fn member_ranges_grow_by_hundreds_up_to_three() {
        assert_eq!(member_ranges(1), [(0, 99)]);
        assert_eq!(member_ranges(3), [(0, 99), (100, 199), (200, 299)]);
        assert_eq!(member_ranges(9).len(), 3);
        assert_eq!(member_ranges(0), [(0, 99)]);
    }
}
