//! The main window: login screen and the three-column workspace.

use std::rc::Rc;

use chrono::{DateTime, Local};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, FontWeight, ListAlignment, ListScrollEvent, ListState,
    SharedString, StyledText, Subscription, Task, Window, div, list, px,
};
use rustcord_proto::Id;
use rustcord_proto::gateway::conn::{ConnStatus, GatewayUpdate};
use rustcord_proto::gateway::{Event, FatalReason};
use rustcord_proto::markdown;
use rustcord_proto::model::{Channel, ChannelKind, Message, MessageKind};
use rustcord_state::{Change, Store};

use crate::backend::{self, Backend, BackendEvent, Command, PAGE_SIZE};
use crate::rich::{self, Names, RichText};
use crate::theme;

/// Messages from one author within this many milliseconds share a header.
const GROUP_WINDOW_MS: u64 = 7 * 60 * 1000;

/// Older history is requested when the first visible row is this close to
/// the top of what is loaded.
const LOAD_OLDER_THRESHOLD: usize = 5;

/// One drawn message.
struct Row {
    id: Id,
    /// Present on the first message of a group.
    header: Option<RowHeader>,
    body: RichText,
    /// One-line stand-ins for attachments, embeds and stickers.
    extras: Vec<SharedString>,
    edited: bool,
}

struct RowHeader {
    author: SharedString,
    author_id: Id,
    time: SharedString,
}

pub struct AppView {
    token_input: Entity<InputState>,
    composer: Entity<InputState>,
    backend: Option<Backend>,
    /// Shows the workspace with made-up data and no network.
    demo: bool,
    store: Store,
    status: Option<ConnStatus>,
    login_error: Option<SharedString>,
    /// The latest problem worth telling the user about.
    notice: Option<SharedString>,
    /// `None` shows direct messages.
    selected_guild: Option<Id>,
    selected_channel: Option<Id>,
    rows: Rc<Vec<Row>>,
    list: ListState,
    loading_channel: bool,
    loading_older: bool,
    _subscriptions: Vec<Subscription>,
    _events: Option<Task<()>>,
}

impl AppView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let token_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Account token")
                .masked(true)
        });
        let composer = cx.new(|cx| InputState::new(window, cx).placeholder("Message"));

        let subscriptions = vec![
            cx.subscribe_in(
                &token_input,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.log_in(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &composer,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                        this.send_message(window, cx);
                    }
                },
            ),
        ];

        let list = ListState::new(0, ListAlignment::Bottom, px(600.0));
        list.set_scroll_handler(cx.listener(|this, event: &ListScrollEvent, _window, cx| {
            this.on_scrolled(event.visible_range.start, cx);
        }));

        Self {
            token_input,
            composer,
            backend: None,
            demo: false,
            store: Store::new(),
            status: None,
            login_error: None,
            notice: None,
            selected_guild: None,
            selected_channel: None,
            rows: Rc::new(Vec::new()),
            list,
            loading_channel: false,
            loading_older: false,
            _subscriptions: subscriptions,
            _events: None,
        }
    }

    /// A view filled with made-up data, for trying the interface offline.
    pub fn demo(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = Self::new(window, cx);
        view.demo = true;
        view.status = Some(ConnStatus::Connected);
        view.store.apply(&crate::demo::ready());
        view.selected_guild = Some(crate::demo::GUILD);
        view.selected_channel = Some(crate::demo::CHANNEL);
        view.store
            .load_latest(crate::demo::CHANNEL, crate::demo::messages());
        view.sync_rows(true);
        view
    }

    // ----- Actions -----

    fn log_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = self
            .token_input
            .read(cx)
            .value()
            .trim()
            .trim_matches('"')
            .to_owned();
        if token.is_empty() {
            self.login_error = Some("Paste your account token first.".into());
            cx.notify();
            return;
        }
        match backend::start(token) {
            Ok((backend, mut events)) => {
                self.backend = Some(backend);
                self.status = Some(ConnStatus::Connecting);
                self.login_error = None;
                self._events = Some(cx.spawn(async move |this, cx| {
                    while let Some(event) = events.recv().await {
                        let alive = this.update(cx, |this, cx| this.on_backend_event(event, cx));
                        if alive.is_err() {
                            break;
                        }
                    }
                }));
                // The token must not stay in a text field.
                self.token_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            Err(error) => self.login_error = Some(error.into()),
        }
        cx.notify();
    }

    fn log_out(&mut self, error: Option<SharedString>, cx: &mut Context<Self>) {
        self.backend = None;
        self.demo = false;
        self._events = None;
        self.store = Store::new();
        self.status = None;
        self.notice = None;
        self.selected_guild = None;
        self.selected_channel = None;
        self.rows = Rc::new(Vec::new());
        self.list.reset(0);
        self.login_error = error;
        cx.notify();
    }

    fn select_guild(&mut self, guild: Option<Id>, cx: &mut Context<Self>) {
        self.selected_guild = guild;
        cx.notify();
    }

    fn select_channel(&mut self, channel: Id, cx: &mut Context<Self>) {
        if self.selected_channel == Some(channel) {
            return;
        }
        self.selected_channel = Some(channel);
        self.notice = None;
        self.rows = Rc::new(Vec::new());
        self.list.reset(0);
        self.loading_channel = self.backend.is_some();
        self.loading_older = false;
        if let Some(backend) = &self.backend {
            backend.send(Command::OpenChannel(channel));
        }
        cx.notify();
    }

    fn send_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let content = self.composer.read(cx).value().trim().to_owned();
        let (Some(channel), Some(backend)) = (self.selected_channel, &self.backend) else {
            return;
        };
        if content.is_empty() {
            return;
        }
        backend.send(Command::Send { channel, content });
        self.composer
            .update(cx, |input, cx| input.set_value("", window, cx));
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
        if let Some(backend) = &self.backend {
            self.loading_older = true;
            backend.send(Command::LoadOlder {
                channel,
                before: oldest,
            });
            cx.notify();
        }
    }

    /// Tells Discord the open channel has been read, if it has not been yet.
    fn mark_selected_read(&mut self) {
        let Some(channel) = self.selected_channel else {
            return;
        };
        if !self.store.is_at_latest(channel) || !self.store.is_unread(channel) {
            return;
        }
        let Some(message) = self.store.channel(channel).and_then(|c| c.last_message_id) else {
            return;
        };
        if let Some(backend) = &self.backend {
            backend.send(Command::Ack { channel, message });
        }
        // Reflect it right away; the gateway confirms later.
        self.store.apply(&Event::MessageAck {
            channel_id: channel,
            message_id: message,
            mention_count: Some(0),
        });
    }

    // ----- Backend events -----

    fn on_backend_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::Gateway(GatewayUpdate::Status(ConnStatus::Failed(reason))) => {
                let message = match reason {
                    FatalReason::AuthenticationFailed => "Discord rejected this token.".to_owned(),
                    other => format!("Discord closed the connection for good ({other:?})."),
                };
                self.log_out(Some(message.into()), cx);
                return;
            }
            BackendEvent::Gateway(GatewayUpdate::Status(status)) => self.status = Some(status),
            BackendEvent::Gateway(GatewayUpdate::Event(event)) => self.on_gateway_event(&event),
            BackendEvent::Latest { channel, result } => {
                let selected = self.selected_channel == Some(channel);
                match result {
                    Ok(messages) => {
                        let complete = messages.len() < usize::from(PAGE_SIZE);
                        self.store.load_latest(channel, messages);
                        if complete {
                            self.store.mark_history_start(channel);
                        }
                        if selected {
                            self.sync_rows(true);
                            self.mark_selected_read();
                        }
                    }
                    Err(error) if selected => self.notice = Some(error.into()),
                    Err(_) => {}
                }
                if selected {
                    self.loading_channel = false;
                }
            }
            BackendEvent::Older { channel, result } => {
                let selected = self.selected_channel == Some(channel);
                match result {
                    Ok(page) => {
                        if page.len() < usize::from(PAGE_SIZE) {
                            self.store.mark_history_start(channel);
                        }
                        self.store.prepend_older(channel, page);
                        if selected {
                            self.sync_rows(false);
                        }
                    }
                    Err(error) if selected => self.notice = Some(error.into()),
                    Err(_) => {}
                }
                if selected {
                    self.loading_older = false;
                }
            }
            BackendEvent::SendFailed { channel, error } => {
                if self.selected_channel == Some(channel) {
                    self.notice = Some(format!("Message not sent. {error}").into());
                }
            }
        }
        cx.notify();
    }

    fn on_gateway_event(&mut self, event: &Event) {
        let changes = self.store.apply(event);
        if matches!(event, Event::Ready(_)) {
            // A new session starts from an empty cache.
            match self
                .selected_channel
                .filter(|id| self.store.channel(*id).is_some())
            {
                Some(channel) => {
                    self.selected_channel = None;
                    self.reopen(channel);
                }
                None => {
                    self.selected_channel = None;
                    self.rows = Rc::new(Vec::new());
                    self.list.reset(0);
                }
            }
            if self
                .selected_guild
                .is_some_and(|g| !self.store.guilds().iter().any(|s| s.id == g))
            {
                self.selected_guild = None;
            }
            return;
        }
        let Some(selected) = self.selected_channel else {
            return;
        };
        if self.store.channel(selected).is_none() {
            self.selected_channel = None;
            self.rows = Rc::new(Vec::new());
            self.list.reset(0);
        } else if changes.contains(&Change::MessagesChanged(selected)) {
            self.sync_rows(false);
            self.mark_selected_read();
        }
    }

    fn reopen(&mut self, channel: Id) {
        self.selected_channel = Some(channel);
        self.rows = Rc::new(Vec::new());
        self.list.reset(0);
        self.loading_channel = true;
        self.loading_older = false;
        if let Some(backend) = &self.backend {
            backend.send(Command::OpenChannel(channel));
        }
    }

    /// Rebuilds the drawn rows from the store and tells the list what moved,
    /// so the scroll position survives.
    fn sync_rows(&mut self, reset: bool) {
        let Some(channel) = self.selected_channel else {
            return;
        };
        let rows = build_rows(&self.store, channel);
        let old: Vec<Id> = self.rows.iter().map(|row| row.id).collect();
        let new: Vec<Id> = rows.iter().map(|row| row.id).collect();

        if reset || old.is_empty() {
            self.list.reset(new.len());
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

    // ----- Rendering -----

    fn render_login(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .bg(theme::bg_chat())
            .text_color(theme::text())
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::text_bright())
                    .child("rustcord"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child("Log in with your account token."),
            )
            .child(Input::new(&self.token_input).w(px(360.0)))
            .child(
                Button::new("log-in")
                    .primary()
                    .label("Log in")
                    .on_click(cx.listener(|this, _, window, cx| this.log_in(window, cx))),
            )
            .children(self.login_error.clone().map(|error| {
                div()
                    .max_w(px(360.0))
                    .text_sm()
                    .text_color(theme::danger())
                    .child(error)
            }))
            .child(
                div()
                    .max_w(px(360.0))
                    .pt_4()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(
                        "Third-party clients are against Discord's Terms of Service and may get \
                         your account suspended. The token is kept in memory only.",
                    ),
            )
            .into_any_element()
    }

    fn render_guild_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let dm_unread = self
            .store
            .private_channels()
            .iter()
            .any(|c| self.store.is_unread(c.id));
        let dms = guild_pill(
            "DM".into(),
            theme::accent().into(),
            self.selected_guild.is_none(),
            dm_unread,
            0,
        )
        .id("guild-dms")
        .on_click(cx.listener(|this, _, _, cx| this.select_guild(None, cx)));

        let guilds = self.store.guilds().iter().map(|guild| {
            let id = guild.id;
            guild_pill(
                initials(&guild.name),
                theme::bg_chat().into(),
                self.selected_guild == Some(id),
                self.store.guild_is_unread(id),
                self.store.guild_mention_count(id),
            )
            .id(("guild", id.0))
            .when(guild.unavailable, |pill| pill.opacity(0.4))
            .on_click(cx.listener(move |this, _, _, cx| this.select_guild(Some(id), cx)))
        });

        div()
            .id("guild-bar")
            .w(px(theme::GUILD_BAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .py_3()
            .bg(theme::bg_darkest())
            .overflow_y_scroll()
            .child(dms)
            .child(
                div()
                    .w(px(32.0))
                    .h(px(2.0))
                    .flex_shrink_0()
                    .bg(theme::bg_hover()),
            )
            .children(guilds)
            .into_any_element()
    }

    fn render_channel_column(&self, cx: &mut Context<Self>) -> AnyElement {
        let title: SharedString = match self.selected_guild {
            Some(id) => self
                .store
                .guilds()
                .iter()
                .find(|guild| guild.id == id)
                .map_or_else(|| "Server".into(), |guild| guild.name.clone().into()),
            None => "Direct Messages".into(),
        };

        let mut entries: Vec<AnyElement> = Vec::new();
        match self.selected_guild {
            Some(guild) => {
                let channels = self.store.channels_in(guild);
                let is_category = |c: &&&Channel| c.kind == ChannelKind::GuildCategory;
                for channel in channels
                    .iter()
                    .filter(|c| !is_category(c) && c.parent_id.is_none())
                {
                    entries.push(self.render_channel_entry(channel, cx));
                }
                for category in channels.iter().filter(is_category) {
                    let children: Vec<_> = channels
                        .iter()
                        .filter(|c| c.parent_id == Some(category.id))
                        .collect();
                    if children.is_empty() {
                        continue;
                    }
                    entries.push(
                        div()
                            .px_2()
                            .pt_4()
                            .pb_1()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_muted())
                            .child(category.name.clone().unwrap_or_default().to_uppercase())
                            .into_any_element(),
                    );
                    for channel in children {
                        entries.push(self.render_channel_entry(channel, cx));
                    }
                }
            }
            None => {
                for channel in self.store.private_channels() {
                    entries.push(self.render_channel_entry(channel, cx));
                }
            }
        }

        let me = self
            .store
            .me()
            .map_or_else(String::new, |user| user.display_name().to_owned());
        let status: SharedString = match self.status {
            Some(ConnStatus::Connected) => "Online".into(),
            Some(ConnStatus::Reconnecting { .. }) => "Reconnecting…".into(),
            _ => "Connecting…".into(),
        };

        div()
            .w(px(theme::CHANNEL_LIST_WIDTH))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(theme::bg_sidebar())
            .child(
                div()
                    .h(px(48.0))
                    .flex_shrink_0()
                    .px_4()
                    .flex()
                    .items_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_bright())
                    .border_b_1()
                    .border_color(theme::bg_darkest())
                    .child(div().truncate().child(title)),
            )
            .child(
                div()
                    .id("channel-list")
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .pb_2()
                    .overflow_y_scroll()
                    .children(entries),
            )
            .child(
                div()
                    .h(px(52.0))
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .bg(theme::bg_darkest())
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .text_color(theme::text_bright())
                                    .child(me),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(status),
                            ),
                    )
                    .child(
                        Button::new("log-out")
                            .label("Log out")
                            .on_click(cx.listener(|this, _, _, cx| this.log_out(None, cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_channel_entry(&self, channel: &Channel, cx: &mut Context<Self>) -> AnyElement {
        let id = channel.id;
        let selected = self.selected_channel == Some(id);
        let unread = self.store.is_unread(id);
        let mentions = self.store.mention_count(id);
        let openable = matches!(
            channel.kind,
            ChannelKind::GuildText
                | ChannelKind::GuildAnnouncement
                | ChannelKind::Dm
                | ChannelKind::GroupDm
        );
        let label: SharedString = match channel.kind {
            ChannelKind::Dm | ChannelKind::GroupDm => dm_name(channel).into(),
            ChannelKind::GuildVoice | ChannelKind::GuildStageVoice => {
                format!("🔊 {}", channel.name.as_deref().unwrap_or("voice")).into()
            }
            _ => format!("# {}", channel.name.as_deref().unwrap_or("channel")).into(),
        };

        div()
            .id(("channel", id.0))
            .h(px(32.0))
            .px_2()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .rounded_md()
            .text_color(if selected || unread {
                theme::text_bright()
            } else {
                theme::text_muted()
            })
            .when(unread, |row| row.font_weight(FontWeight::SEMIBOLD))
            .when(selected, |row| row.bg(theme::bg_selected()))
            .when(openable, |row| {
                row.cursor_pointer()
                    .hover(|style| style.bg(theme::bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_channel(id, cx)))
            })
            .when(!openable, |row| row.opacity(0.6))
            .child(div().truncate().child(label))
            .children((mentions > 0).then(|| badge(mentions)))
            .into_any_element()
    }

    fn render_chat(&self) -> AnyElement {
        let channel = self.selected_channel.and_then(|id| self.store.channel(id));
        let title: SharedString = match channel {
            Some(c) if matches!(c.kind, ChannelKind::Dm | ChannelKind::GroupDm) => {
                dm_name(c).into()
            }
            Some(c) => format!("# {}", c.name.as_deref().unwrap_or("channel")).into(),
            None => "rustcord".into(),
        };
        let topic: SharedString = channel
            .and_then(|c| c.topic.as_deref())
            .and_then(|topic| topic.lines().next())
            .unwrap_or_default()
            .to_owned()
            .into();

        let banner: Option<(SharedString, gpui_kit::Rgba)> = match (&self.notice, self.status) {
            (Some(notice), _) => Some((notice.clone(), theme::danger())),
            (None, Some(ConnStatus::Reconnecting { attempt })) => Some((
                format!("Connection lost. Reconnecting (attempt {attempt})…").into(),
                theme::warning(),
            )),
            (None, Some(ConnStatus::Connecting)) => Some(("Connecting…".into(), theme::warning())),
            _ => None,
        };

        let body: AnyElement = if channel.is_none() {
            placeholder("Pick a channel to start reading.")
        } else if self.rows.is_empty() {
            placeholder(if self.loading_channel {
                "Loading…"
            } else {
                "No messages here yet."
            })
        } else {
            let rows = self.rows.clone();
            list(self.list.clone(), move |ix, _window, _cx| {
                match rows.get(ix) {
                    Some(row) => render_row(row),
                    None => div().into_any_element(),
                }
            })
            .size_full()
            .into_any_element()
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::bg_chat())
            .child(
                div()
                    .h(px(48.0))
                    .flex_shrink_0()
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_3()
                    .border_b_1()
                    .border_color(theme::bg_darkest())
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_bright())
                            .child(title),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .text_color(theme::text_muted())
                            .child(topic),
                    ),
            )
            .children(banner.map(|(text, color)| {
                div()
                    .flex_shrink_0()
                    .px_4()
                    .py_1()
                    .text_sm()
                    .text_color(theme::bg_darkest())
                    .bg(color)
                    .child(text)
            }))
            .children(self.loading_older.then(|| {
                div()
                    .flex_shrink_0()
                    .px_4()
                    .py_1()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child("Loading older messages…")
            }))
            .child(div().flex_1().min_h_0().child(body))
            .children(channel.is_some().then(|| {
                div()
                    .flex_shrink_0()
                    .px_4()
                    .pb_4()
                    .pt_1()
                    .child(Input::new(&self.composer))
            }))
            .into_any_element()
    }
}

impl Render for AppView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.backend.is_none() && !self.demo {
            return self.render_login(cx);
        }
        div()
            .size_full()
            .flex()
            .text_color(theme::text())
            .bg(theme::bg_chat())
            .child(self.render_guild_bar(cx))
            .child(self.render_channel_column(cx))
            .child(self.render_chat())
            .into_any_element()
    }
}

// ----- Row building -----

struct StoreNames<'a> {
    store: &'a Store,
    message: &'a Message,
}

impl Names for StoreNames<'_> {
    fn user(&self, id: Id) -> Option<String> {
        self.message
            .mentions
            .iter()
            .find(|user| user.id == id)
            .or_else(|| self.store.me().filter(|me| me.id == id))
            .map(|user| user.display_name().to_owned())
    }

    fn channel(&self, id: Id) -> Option<String> {
        self.store
            .channel(id)
            .and_then(|channel| channel.name.clone())
    }
}

fn build_rows(store: &Store, channel: Id) -> Vec<Row> {
    let today = Local::now().date_naive();
    let mut rows = Vec::new();
    let mut previous: Option<&Message> = None;

    for message in store.messages(channel) {
        let grouped = previous.is_some_and(|prev| {
            prev.author.id == message.author.id
                && message.kind == MessageKind::Default
                && message
                    .id
                    .timestamp_ms()
                    .saturating_sub(prev.id.timestamp_ms())
                    < GROUP_WINDOW_MS
        });
        let header = (!grouped).then(|| RowHeader {
            author: message.author.display_name().to_owned().into(),
            author_id: message.author.id,
            time: format_time(message.id.timestamp_ms(), today).into(),
        });

        let names = StoreNames { store, message };
        let mut body = rich::layout(&markdown::parse(&message.content), &names);
        if let Some(text) = system_text(message.kind)
            && body.text.is_empty()
        {
            body.text = text.to_owned();
        }

        let mut extras: Vec<SharedString> = Vec::new();
        if let Some(reply) = &message.referenced_message {
            let preview: String = reply.content.chars().take(80).collect();
            extras.push(format!("↪ {}: {preview}", reply.author.display_name()).into());
        }
        for attachment in &message.attachments {
            extras.push(format!("📎 {}", attachment.filename).into());
        }
        for embed in &message.embeds {
            let label = embed.title.as_deref().or(embed.url.as_deref());
            if let Some(label) = label.filter(|label| !message.content.contains(*label)) {
                extras.push(format!("🔗 {label}").into());
            }
        }
        for sticker in &message.sticker_items {
            extras.push(format!("Sticker: {}", sticker.name).into());
        }

        rows.push(Row {
            id: message.id,
            header,
            body,
            extras,
            edited: message.edited_timestamp.is_some(),
        });
        previous = Some(message);
    }
    rows
}

/// Text for message kinds that carry no content of their own.
fn system_text(kind: MessageKind) -> Option<&'static str> {
    Some(match kind {
        MessageKind::Default | MessageKind::Reply => return None,
        MessageKind::UserJoin => "joined the server.",
        MessageKind::ChannelPinnedMessage => "pinned a message.",
        MessageKind::Call => "started a call.",
        MessageKind::RecipientAdd => "added someone to the group.",
        MessageKind::RecipientRemove => "removed someone from the group.",
        MessageKind::ChannelNameChange => "changed the channel name.",
        MessageKind::ChannelIconChange => "changed the channel icon.",
        MessageKind::GuildBoost => "boosted the server.",
        MessageKind::ThreadCreated => "started a thread.",
        _ => "(unsupported message)",
    })
}

fn format_time(timestamp_ms: u64, today: chrono::NaiveDate) -> String {
    let Some(utc) = i64::try_from(timestamp_ms)
        .ok()
        .and_then(DateTime::from_timestamp_millis)
    else {
        return String::new();
    };
    let local = utc.with_timezone(&Local);
    if local.date_naive() == today {
        local.format("%H:%M").to_string()
    } else {
        local.format("%d.%m.%Y %H:%M").to_string()
    }
}

fn dm_name(channel: &Channel) -> String {
    if let Some(name) = channel.name.as_deref().filter(|name| !name.is_empty()) {
        return name.to_owned();
    }
    let names: Vec<&str> = channel
        .recipients
        .iter()
        .map(|user| user.display_name())
        .collect();
    if names.is_empty() {
        "Direct message".to_owned()
    } else {
        names.join(", ")
    }
}

/// Up to two leading letters of the first two words.
fn initials(name: &str) -> SharedString {
    let letters: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(2)
        .collect();
    if letters.is_empty() {
        "?".into()
    } else {
        letters.to_uppercase().into()
    }
}

// ----- Stateless elements -----

fn placeholder(text: &'static str) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_color(theme::text_muted())
        .child(text)
        .into_any_element()
}

fn badge(count: u32) -> gpui_kit::Div {
    div()
        .flex_shrink_0()
        .px_1()
        .min_w(px(16.0))
        .h(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(theme::danger())
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .text_color(theme::text_bright())
        .child(if count > 99 {
            "99+".to_owned()
        } else {
            count.to_string()
        })
}

fn guild_pill(
    label: SharedString,
    color: gpui_kit::Hsla,
    selected: bool,
    unread: bool,
    mentions: u32,
) -> gpui_kit::Div {
    let icon = div()
        .size(px(48.0))
        .flex()
        .items_center()
        .justify_center()
        .text_color(theme::text_bright())
        .font_weight(FontWeight::SEMIBOLD)
        .bg(if selected {
            theme::accent().into()
        } else {
            color
        })
        .when(selected, |icon| icon.rounded_xl())
        .when(!selected, |icon| icon.rounded_full())
        .child(label);

    div()
        .relative()
        .w_full()
        .flex_shrink_0()
        .flex()
        .justify_center()
        .cursor_pointer()
        .children((selected || unread).then(|| {
            // The marker on the left edge: tall when selected, a dot when unread.
            div()
                .absolute()
                .left_0()
                .top(px(if selected { 4.0 } else { 20.0 }))
                .w(px(4.0))
                .h(px(if selected { 40.0 } else { 8.0 }))
                .rounded_r_md()
                .bg(theme::text_bright())
        }))
        .child(icon)
        .children((mentions > 0).then(|| {
            div()
                .absolute()
                .right(px(8.0))
                .bottom_0()
                .child(badge(mentions))
        }))
}

fn render_row(row: &Row) -> AnyElement {
    let body =
        StyledText::new(row.body.text.clone()).with_highlights(row.body.runs.iter().cloned());
    let content = div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .children(row.header.as_ref().map(|header| {
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_bright())
                        .child(header.author.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(header.time.clone()),
                )
        }))
        .children((!row.body.text.is_empty()).then(|| div().child(body)))
        .children(row.extras.iter().map(|extra| {
            div()
                .text_sm()
                .text_color(theme::text_muted())
                .truncate()
                .child(extra.clone())
        }))
        .children(row.edited.then(|| {
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child("(edited)")
        }));

    let gutter = match &row.header {
        Some(header) => div()
            .size(px(theme::AVATAR_SIZE))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(theme::avatar_color(header.author_id.0))
            .text_color(theme::text_bright())
            .font_weight(FontWeight::SEMIBOLD)
            .child(initials(&header.author)),
        None => div().w(px(theme::AVATAR_SIZE)).flex_shrink_0(),
    };

    div()
        .w_full()
        .px_4()
        .when(row.header.is_some(), |row| row.pt_3())
        .pb(px(2.0))
        .flex()
        .gap_4()
        .hover(|style| style.bg(theme::bg_hover()))
        .child(gutter)
        .child(content)
        .into_any_element()
}
