//! Turns the messages of a channel into rows ready to draw.
//!
//! Everything expensive (markup parsing, name and color lookups, time
//! formatting) happens here, once per change, so drawing a row during
//! scrolling only assembles elements.

use chrono::{DateTime, Local, NaiveDate};
use gpui_kit::{Hsla, SharedString, rgb};
use rustcord_proto::Id;
use rustcord_proto::markdown;
use rustcord_proto::model::{Emoji, FLAG_VOICE_MESSAGE, Message, MessageKind, User};
use rustcord_state::Store;

use crate::cdn;
use crate::i18n::{fill, t, tk};
use crate::rich::{self, Block, Names, RichText};

/// Messages from one author within this many milliseconds share a header.
const GROUP_WINDOW_MS: u64 = 7 * 60 * 1000;

/// Largest drawn size of an attached picture, in points.
pub const MEDIA_MAX_WIDTH: f32 = 400.0;
pub const MEDIA_MAX_HEIGHT: f32 = 300.0;

/// One drawn message.
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub id: Id,
    pub author_id: Id,
    /// Present on the first message of a group.
    pub header: Option<RowHeader>,
    /// Shown above the row when the day changes.
    pub date: Option<SharedString>,
    /// The red line above the first unread message.
    pub new_divider: bool,
    pub reply: Option<ReplyPreview>,
    /// The body as it is drawn: paragraphs, headings, lists, code and quotes.
    pub blocks: Vec<Block>,
    /// Nothing but a few emoji, which are drawn large.
    pub jumbo: bool,
    /// The content is another message, passed on.
    pub forwarded: bool,
    pub poll: Option<PollCard>,
    /// A system message (join, pin, call) drawn in muted text instead.
    pub system: bool,
    /// The message announces a call: drawn with a phone in front.
    pub call: bool,
    pub media: Vec<Media>,
    pub files: Vec<FileCard>,
    pub embeds: Vec<EmbedCard>,
    pub reactions: Vec<ReactionChip>,
    pub edited: bool,
    /// Deleted, and kept on screen by the MessageLogger plugin.
    pub deleted: bool,
    /// What the message said before it was edited, oldest first.
    pub earlier: Vec<SharedString>,
    /// Highlighted because it mentions the user.
    pub mentioned: bool,
    pub pinned: bool,
    pub own: bool,
    pub state: SendState,
    /// Short time shown in the gutter of grouped rows on hover.
    pub time: SharedString,
    /// The raw text, for copying and editing.
    pub raw: SharedString,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SendState {
    #[default]
    Sent,
    Sending,
    Failed,
}

#[derive(Clone, Debug)]
pub struct RowHeader {
    pub author: SharedString,
    pub color: Option<Hsla>,
    pub time: SharedString,
    pub avatar: Option<String>,
    pub bot: bool,
}

#[derive(Clone, Debug)]
pub struct ReplyPreview {
    pub message: Id,
    pub author: SharedString,
    pub color: Option<Hsla>,
    pub text: SharedString,
}

/// A picture drawn inline.
#[derive(Clone, Debug)]
pub struct Media {
    /// Downscaled address used for the inline preview.
    pub preview: String,
    /// Original address, opened in the viewer.
    pub full: String,
    pub width: f32,
    pub height: f32,
    pub source_width: u32,
    pub source_height: u32,
    /// A video: the preview is a still of it and a click plays it.
    pub video: bool,
}

#[derive(Clone, Debug)]
pub struct FileCard {
    pub name: SharedString,
    pub size: SharedString,
    pub url: String,
    /// A sound file or a voice message.
    pub audio: bool,
}

/// A poll with its answers and votes so far.
#[derive(Clone, Debug)]
pub struct PollCard {
    pub question: SharedString,
    pub answers: Vec<PollRow>,
    pub total: u32,
    pub multiple: bool,
    pub closed: bool,
    /// The answers the user voted for.
    pub mine: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct PollRow {
    pub id: u32,
    pub text: SharedString,
    /// A unicode emoji shown before the text.
    pub emoji: Option<SharedString>,
    pub count: u32,
    /// Share of all votes, 0 to 1.
    pub share: f32,
    pub voted: bool,
}

#[derive(Clone, Debug, Default)]
pub struct EmbedCard {
    pub color: Option<Hsla>,
    pub provider: Option<SharedString>,
    pub author: Option<SharedString>,
    pub title: Option<SharedString>,
    pub url: Option<String>,
    pub description: Option<RichText>,
    pub fields: Vec<(SharedString, SharedString, bool)>,
    pub footer: Option<SharedString>,
    pub thumbnail: Option<Media>,
    pub image: Option<Media>,
}

#[derive(Clone, Debug)]
pub struct ReactionChip {
    pub emoji: Emoji,
    /// The emoji itself for unicode, `:name:` for custom ones.
    pub label: SharedString,
    pub image: Option<String>,
    pub count: u32,
    pub me: bool,
}

/// A message being sent that the server has not confirmed yet.
#[derive(Clone, Debug)]
pub struct Pending {
    pub nonce: String,
    pub channel: Id,
    pub content: String,
    pub reply_to: Option<Id>,
    pub attachments: Vec<std::path::PathBuf>,
    pub stickers: Vec<Id>,
    /// Reply without notifying the author replied to.
    pub silent_reply: bool,
    /// The message being forwarded (its channel, its id).
    pub forward: Option<(Id, Id)>,
    pub failed: Option<String>,
}

/// The user's choices about how messages look.
#[derive(Clone, Copy, Debug)]
pub struct Display {
    pub clock12: bool,
    pub show_media: bool,
    pub show_embeds: bool,
    pub show_reactions: bool,
    pub spoilers_always: bool,
    pub role_colors: bool,
    pub underline_links: bool,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            clock12: false,
            show_media: true,
            show_embeds: true,
            show_reactions: true,
            spoilers_always: false,
            role_colors: true,
            underline_links: false,
        }
    }
}

/// What the builder needs besides the store.
pub struct RowContext<'a> {
    pub store: &'a Store,
    pub cdn: &'a str,
    pub channel: Id,
    /// The newest message that was read when the channel was opened.
    pub read_up_to: Option<Id>,
    pub revealed: &'a std::collections::HashSet<Id>,
    pub pending: &'a [Pending],
    pub display: Display,
}

struct StoreNames<'a> {
    store: &'a Store,
    guild: Option<Id>,
    message: Option<&'a Message>,
}

impl Names for StoreNames<'_> {
    fn user(&self, id: Id) -> Option<String> {
        if let Some(name) = self.store.display_name(self.guild, id) {
            return Some(name.to_owned());
        }
        self.message?
            .mentions
            .iter()
            .find(|user| user.id == id)
            .map(|user| user.display_name().to_owned())
    }

    fn channel(&self, id: Id) -> Option<String> {
        self.store.channel(id).and_then(|c| c.name.clone())
    }

    fn role(&self, id: Id) -> Option<(String, u32)> {
        let role = self.store.role(self.guild?, id)?;
        Some((role.name.clone(), role.color))
    }
}

fn color(rgb_value: u32) -> Hsla {
    rgb(rgb_value).into()
}

#[cfg(test)]
impl Row {
    /// The body as plain text, blocks joined by line breaks.
    pub fn text(&self) -> String {
        let parts: Vec<&str> = self
            .blocks
            .iter()
            .map(|block| match block {
                Block::Text(text)
                | Block::Heading(_, text)
                | Block::Subtext(text)
                | Block::Quote(text)
                | Block::Item { text, .. } => text.text.as_str(),
                Block::Code { code, .. } => code.as_str(),
            })
            .collect();
        parts.join("\n")
    }
}

pub fn build(context: &RowContext<'_>) -> Vec<Row> {
    let store = context.store;
    let guild = store.channel(context.channel).and_then(|c| c.guild_id);
    let me = store.me().map(|me| me.id);
    let today = Local::now().date_naive();
    let mut rows = Vec::new();
    let mut previous: Option<&Message> = None;
    let mut previous_day: Option<NaiveDate> = None;
    let mut divider_placed = context.read_up_to.is_none();

    let name_of = |user: &User| -> SharedString {
        store
            .display_name(guild, user.id)
            .unwrap_or(user.display_name())
            .to_owned()
            .into()
    };
    let display = context.display;
    let color_of = |user: Id| {
        guild
            .filter(|_| display.role_colors)
            .and_then(|g| store.member_color(g, user))
            .map(color)
    };

    for message in store.messages(context.channel) {
        let timestamp = message.id.timestamp_ms();
        let day = local(timestamp).map(|time| time.date_naive());
        let new_day = day != previous_day;
        let system = system_text(message).is_some();
        let new_divider = !divider_placed
            && context.read_up_to.is_some_and(|read| message.id > read)
            && Some(message.author.id) != me;
        divider_placed |= new_divider || context.read_up_to.is_some_and(|read| message.id > read);

        let grouped = !new_day
            && !new_divider
            && !system
            && message.referenced_message.is_none()
            && message.kind == MessageKind::Default
            && previous.is_some_and(|prev| {
                prev.author.id == message.author.id
                    && prev.kind == MessageKind::Default
                    && timestamp.saturating_sub(prev.id.timestamp_ms()) < GROUP_WINDOW_MS
            });

        let mut row = message_row(
            store,
            context.cdn,
            guild,
            today,
            message,
            display.spoilers_always || context.revealed.contains(&message.id),
            display,
        );
        if grouped {
            row.header = None;
        }
        row.date = new_day.then(|| day.map(|d| long_date(d).into())).flatten();
        row.new_divider = new_divider;
        rows.push(row);
        previous = Some(message);
        previous_day = day;
    }

    // Messages still on their way are drawn last, dimmed.
    if store.is_at_latest(context.channel)
        && let Some(me) = store.me()
    {
        let names = StoreNames {
            store,
            guild,
            message: None,
        };
        for (index, pending) in context
            .pending
            .iter()
            .filter(|pending| pending.channel == context.channel)
            .enumerate()
        {
            let mut body = rich::layout(
                &markdown::parse(&pending.content),
                &names,
                false,
                display.underline_links,
            );
            if pending.forward.is_some() {
                body.text = t("Forwarded").to_owned();
            }
            if !pending.attachments.is_empty() {
                if !body.text.is_empty() {
                    body.text.push('\n');
                }
                let names: Vec<String> = pending
                    .attachments
                    .iter()
                    .filter_map(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .collect();
                body.text.push_str(&fill(
                    t("Uploading {names}…"),
                    &[("names", &names.join(", "))],
                ));
            }
            let own_previous = index > 0 || previous.is_some_and(|prev| prev.author.id == me.id);
            rows.push(Row {
                // Pending rows need distinct ids that cannot collide with
                // real ones; real ids never have the top bit set.
                id: Id(u64::MAX - index as u64),
                author_id: me.id,
                header: (!own_previous).then(|| RowHeader {
                    author: name_of(me),
                    color: color_of(me.id),
                    time: "now".into(),
                    avatar: cdn::avatar(context.cdn, me, 40),
                    bot: false,
                }),
                blocks: vec![Block::Text(body)],
                own: true,
                state: if pending.failed.is_some() {
                    SendState::Failed
                } else {
                    SendState::Sending
                },
                raw: pending.content.clone().into(),
                ..Row::default()
            });
        }
    }
    rows
}

/// One message as a row with its header, as if it stood alone.
fn message_row(
    store: &Store,
    cdn: &str,
    guild: Option<Id>,
    today: NaiveDate,
    message: &Message,
    revealed: bool,
    display: Display,
) -> Row {
    let me = store.me().map(|me| me.id);
    let timestamp = message.id.timestamp_ms();
    let system = system_text(message).is_some();
    let name_of = |user: &User| -> SharedString {
        store
            .display_name(guild, user.id)
            .unwrap_or(user.display_name())
            .to_owned()
            .into()
    };
    let color_of = |user: Id| {
        guild
            .filter(|_| display.role_colors)
            .and_then(|g| store.member_color(g, user))
            .map(color)
    };
    let names = StoreNames {
        store,
        guild,
        message: Some(message),
    };
    // A forwarded message shows what it forwards.
    let snapshot = message.message_snapshots.first().map(|s| &s.message);
    let (content, attachments, embed_list, sticker_items) = match snapshot {
        Some(inner) => (
            &inner.content,
            &inner.attachments,
            &inner.embeds,
            &inner.sticker_items,
        ),
        None => (
            &message.content,
            &message.attachments,
            &message.embeds,
            &message.sticker_items,
        ),
    };
    let nodes = markdown::parse(content);
    let jumbo = rich::is_jumbo(&nodes);
    let mut blocks = rich::blocks(&nodes, &names, revealed, display.underline_links);
    if let Some(text) = system_text(message) {
        let name = name_of(&message.author);
        let lasted = message
            .call
            .as_ref()
            .and_then(|call| call.ended_timestamp.as_deref())
            .and_then(|ended| DateTime::parse_from_rfc3339(ended).ok())
            .map(|ended| {
                let seconds = (ended.timestamp_millis() - timestamp as i64).max(0) / 1000;
                call_length(seconds as u64)
            });
        let body = RichText {
            text: match lasted {
                Some(length) if message.kind == MessageKind::Call => fill(
                    t("{name} started a call that lasted {length}."),
                    &[("name", &name), ("length", &length)],
                ),
                _ => format!("{name} {text}"),
            },
            ..RichText::default()
        };
        blocks = vec![Block::Text(body)];
    }

    let reply = message.referenced_message.as_ref().map(|reply| {
        let text: String = reply
            .content
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(120)
            .collect();
        ReplyPreview {
            message: reply.id,
            author: name_of(&reply.author),
            color: color_of(reply.author.id),
            text: if text.is_empty() {
                t("Click to see attachment").into()
            } else {
                text.into()
            },
        }
    });

    let mut media = Vec::new();
    let mut files = Vec::new();
    for attachment in attachments {
        let kind = attachment.content_type.as_deref().unwrap_or("");
        let video = kind.starts_with("video/");
        match (
            (kind.starts_with("image/") || video) && display.show_media,
            attachment.width,
            attachment.height,
        ) {
            (true, Some(width), Some(height)) => {
                let (w, h) = cdn::fit(width, height, MEDIA_MAX_WIDTH, MEDIA_MAX_HEIGHT);
                media.push(Media {
                    preview: cdn::attachment_preview(attachment, w as u32 * 2, h as u32 * 2),
                    full: attachment.url.clone(),
                    width: w,
                    height: h,
                    source_width: width,
                    source_height: height,
                    video,
                });
            }
            _ => files.push(FileCard {
                name: if message.flags & FLAG_VOICE_MESSAGE != 0 {
                    t("Voice message").into()
                } else {
                    attachment.filename.clone().into()
                },
                size: human_size(attachment.size).into(),
                url: attachment.url.clone(),
                audio: kind.starts_with("audio/"),
            }),
        }
    }
    for sticker in sticker_items {
        media.push(Media {
            preview: cdn::sticker(cdn, sticker.id),
            full: cdn::sticker(cdn, sticker.id),
            width: 160.0,
            height: 160.0,
            source_width: 320,
            source_height: 320,
            video: false,
        });
    }

    let mut embeds = Vec::new();
    let shown_embeds: &[_] = if display.show_embeds { embed_list } else { &[] };
    for embed in shown_embeds {
        let picture =
            |source: &Option<rustcord_proto::model::EmbedMedia>, max_w: f32, max_h: f32| {
                let source = source.as_ref()?;
                let url = source.proxy_url.as_deref().or(source.url.as_deref())?;
                let (width, height) = (source.width.unwrap_or(0), source.height.unwrap_or(0));
                let (w, h) = cdn::fit(width, height, max_w, max_h);
                Some(Media {
                    preview: cdn::scaled(url, w as u32 * 2, h as u32 * 2),
                    full: source.url.clone().unwrap_or_else(|| url.to_owned()),
                    width: w,
                    height: h,
                    source_width: width,
                    source_height: height,
                    video: false,
                })
            };
        let kind = embed.kind.as_deref().unwrap_or("rich");
        // A bare picture link is drawn as the picture alone.
        if matches!(kind, "image" | "gifv") {
            if let Some(picture) = picture(&embed.thumbnail, MEDIA_MAX_WIDTH, MEDIA_MAX_HEIGHT)
                .or_else(|| picture(&embed.image, MEDIA_MAX_WIDTH, MEDIA_MAX_HEIGHT))
            {
                media.push(picture);
            }
            continue;
        }
        // A bare video link is drawn as its still with a play button.
        if kind == "video"
            && embed.provider.is_none()
            && embed.title.is_none()
            && let Some(mut still) = picture(&embed.thumbnail, MEDIA_MAX_WIDTH, MEDIA_MAX_HEIGHT)
        {
            still.video = true;
            still.full = embed
                .video
                .as_ref()
                .and_then(|video| video.url.clone())
                .or_else(|| embed.url.clone())
                .unwrap_or(still.full);
            media.push(still);
            continue;
        }
        let large_thumbnail = matches!(kind, "video" | "article") && embed.image.is_none();
        let card = EmbedCard {
            color: embed.color.map(color),
            provider: embed
                .provider
                .as_ref()
                .and_then(|p| p.name.clone())
                .map(Into::into),
            author: embed.author.as_ref().map(|a| a.name.clone().into()),
            title: embed.title.clone().map(Into::into),
            url: embed.url.clone(),
            description: embed.description.as_deref().map(|text| {
                rich::layout(
                    &markdown::parse(text),
                    &names,
                    true,
                    display.underline_links,
                )
            }),
            fields: embed
                .fields
                .iter()
                .map(|f| (f.name.clone().into(), f.value.clone().into(), f.inline))
                .collect(),
            footer: embed.footer.as_ref().map(|f| f.text.clone().into()),
            thumbnail: if large_thumbnail {
                None
            } else {
                picture(&embed.thumbnail, 80.0, 80.0)
            },
            image: picture(&embed.image, MEDIA_MAX_WIDTH, MEDIA_MAX_HEIGHT).or_else(|| {
                large_thumbnail
                    .then(|| picture(&embed.thumbnail, MEDIA_MAX_WIDTH, MEDIA_MAX_HEIGHT))
                    .flatten()
            }),
        };
        let empty = card.title.is_none()
            && card.description.is_none()
            && card.image.is_none()
            && card.thumbnail.is_none()
            && card.fields.is_empty()
            && card.author.is_none();
        if !empty {
            embeds.push(card);
        }
    }

    let reactions = message
        .reactions
        .iter()
        .filter(|_| display.show_reactions)
        .map(|reaction| ReactionChip {
            label: emoji_label(&reaction.emoji),
            image: cdn::emoji(cdn, &reaction.emoji, 16),
            emoji: reaction.emoji.clone(),
            count: reaction.count,
            me: reaction.me,
        })
        .collect();

    let poll = message.poll.as_ref().map(|poll| {
        let counts = poll.results.as_ref();
        let count_of = |id: u32| {
            counts
                .and_then(|results| results.answer_counts.iter().find(|c| c.id == id))
                .map_or((0, false), |c| (c.count, c.me_voted))
        };
        let total: u32 = poll.answers.iter().map(|a| count_of(a.answer_id).0).sum();
        let expired = poll
            .expiry
            .as_deref()
            .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
            .is_some_and(|at| at.timestamp() <= Local::now().timestamp());
        PollCard {
            question: poll.question.text.clone().unwrap_or_default().into(),
            answers: poll
                .answers
                .iter()
                .map(|answer| {
                    let (count, voted) = count_of(answer.answer_id);
                    PollRow {
                        id: answer.answer_id,
                        text: answer.poll_media.text.clone().unwrap_or_default().into(),
                        emoji: answer
                            .poll_media
                            .emoji
                            .as_ref()
                            .filter(|emoji| emoji.id.is_none())
                            .and_then(|emoji| emoji.name.clone())
                            .map(Into::into),
                        count,
                        share: if total == 0 {
                            0.0
                        } else {
                            count as f32 / total as f32
                        },
                        voted,
                    }
                })
                .collect(),
            total,
            multiple: poll.allow_multiselect,
            closed: expired || counts.is_some_and(|results| results.is_finalized),
            mine: poll
                .answers
                .iter()
                .filter(|a| count_of(a.answer_id).1)
                .map(|a| a.answer_id)
                .collect(),
        }
    });

    let mentioned = !system
        && Some(message.author.id) != me
        && (message.mention_everyone
            || message.mentions.iter().any(|user| Some(user.id) == me)
            || guild
                .zip(me)
                .and_then(|(g, me)| store.member(g, me))
                .is_some_and(|member| {
                    message
                        .mention_roles
                        .iter()
                        .any(|r| member.roles.contains(r))
                }));

    Row {
        id: message.id,
        author_id: message.author.id,
        header: (!system).then(|| RowHeader {
            author: name_of(&message.author),
            color: color_of(message.author.id),
            time: format_time(timestamp, today, display.clock12).into(),
            avatar: cdn::avatar(cdn, &message.author, 40),
            bot: message.author.bot,
        }),
        date: None,
        new_divider: false,
        reply,
        blocks,
        jumbo: jumbo && !system,
        forwarded: snapshot.is_some(),
        poll,
        system,
        call: message.kind == MessageKind::Call,
        media,
        files,
        embeds,
        reactions,
        edited: message.edited_timestamp.is_some(),
        deleted: store.is_deleted(message.id),
        earlier: store
            .earlier_texts(message.id)
            .iter()
            .map(|text| text.clone().into())
            .collect(),
        mentioned,
        pinned: message.pinned,
        own: Some(message.author.id) == me,
        state: SendState::Sent,
        time: local(timestamp)
            .map(|time| time.format(clock(display.clock12)).to_string())
            .unwrap_or_default()
            .into(),
        raw: message.content.clone().into(),
    }
}

/// A row for a message outside the open channel's buffer: a pin or a search hit.
pub fn single(store: &Store, cdn: &str, channel: Id, message: &Message, display: Display) -> Row {
    let guild = store.channel(channel).and_then(|c| c.guild_id);
    let today = Local::now().date_naive();
    message_row(store, cdn, guild, today, message, true, display)
}

pub fn emoji_label(emoji: &Emoji) -> SharedString {
    let name = emoji.name.as_deref().unwrap_or("?");
    if emoji.id.is_some() {
        format!(":{name}:").into()
    } else {
        name.to_owned().into()
    }
}

/// Text for message kinds that carry no content of their own.
fn system_text(message: &Message) -> Option<&'static str> {
    Some(match message.kind {
        MessageKind::Default | MessageKind::Reply => return None,
        MessageKind::ChatInputCommand | MessageKind::ContextMenuCommand => return None,
        MessageKind::UserJoin => t("joined the server."),
        MessageKind::ChannelPinnedMessage => t("pinned a message to this channel."),
        MessageKind::Call => t("started a call."),
        MessageKind::RecipientAdd => t("added someone to the group."),
        MessageKind::RecipientRemove => t("left the group."),
        MessageKind::ChannelNameChange => t("changed the channel name."),
        MessageKind::ChannelIconChange => t("changed the channel icon."),
        MessageKind::GuildBoost => t("boosted the server!"),
        MessageKind::ThreadCreated => t("started a thread."),
        MessageKind::PollResult => t("'s poll has closed."),
        _ if message.content.is_empty() => t("sent something rustcord cannot show yet."),
        _ => return None,
    })
}

fn local(timestamp_ms: u64) -> Option<DateTime<Local>> {
    let utc = i64::try_from(timestamp_ms)
        .ok()
        .and_then(DateTime::from_timestamp_millis)?;
    Some(utc.with_timezone(&Local))
}

const MONTHS: [&str; 12] = [
    tk("January"),
    tk("February"),
    tk("March"),
    tk("April"),
    tk("May"),
    tk("June"),
    tk("July"),
    tk("August"),
    tk("September"),
    tk("October"),
    tk("November"),
    tk("December"),
];

/// A day written out, as on the line between two days of messages.
pub fn long_date(date: NaiveDate) -> String {
    use chrono::Datelike;
    fill(
        t("{month} {day}, {year}"),
        &[
            ("month", &t(MONTHS[date.month0() as usize])),
            ("day", &date.day()),
            ("year", &date.year()),
        ],
    )
}

/// The day an id was made, for "member since".
pub fn date_of(timestamp_ms: u64) -> String {
    local(timestamp_ms).map_or_else(String::new, |time| long_date(time.date_naive()))
}

/// How long a call lasted, in words.
fn call_length(seconds: u64) -> String {
    match seconds {
        0..60 => t("a few seconds").to_owned(),
        60..120 => t("a minute").to_owned(),
        120..3600 => fill(t("{count} minutes"), &[("count", &(seconds / 60))]),
        3600..7200 => t("an hour").to_owned(),
        _ => fill(t("{count} hours"), &[("count", &(seconds / 3600))]),
    }
}

/// How the time of day is written.
fn clock(clock12: bool) -> &'static str {
    if clock12 { "%-I:%M %p" } else { "%H:%M" }
}

pub fn format_time(timestamp_ms: u64, today: NaiveDate, clock12: bool) -> String {
    let Some(time) = local(timestamp_ms) else {
        return String::new();
    };
    let date = time.date_naive();
    let clock = time.format(clock(clock12));
    if date == today {
        clock.to_string()
    } else if today.pred_opt() == Some(date) {
        fill(t("Yesterday at {clock}"), &[("clock", &clock)])
    } else {
        format!("{} {clock}", time.format("%d.%m.%Y"))
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["bytes", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        fill(t("{bytes} bytes"), &[("bytes", &bytes)])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use rustcord_proto::gateway::Event;
    use serde_json::{Value, json};

    use super::*;

    const DAY_MS: u64 = 86_400_000;
    const EPOCH: u64 = 1_420_070_400_000;

    fn id_at(ms: u64, n: u64) -> u64 {
        ((ms - EPOCH) << 22) | n
    }

    fn store() -> Store {
        let mut store = Store::new();
        store.apply(&Event::from_dispatch(
            "READY",
            json!({
                "session_id": "s", "user": {"id": "1", "username": "me"},
                "guilds": [{"id": "100", "name": "G",
                    "roles": [{"id": "100", "name": "@everyone", "permissions": "3072"},
                        {"id": "7", "name": "Mods", "color": 255, "position": 1}],
                    "channels": [{"id": "101", "type": 0, "name": "general"}]}],
                "merged_members": [[{"user_id": "1", "roles": ["7"]}]]
            }),
        ));
        store.load_latest(Id(101), Vec::new());
        store
    }

    fn add(store: &mut Store, id: u64, author: u64, extra: Value) {
        let mut d = json!({"id": id.to_string(), "channel_id": "101",
            "author": {"id": author.to_string(), "username": format!("user{author}")}, "content": "hello"});
        for (key, value) in extra.as_object().unwrap() {
            d[key] = value.clone();
        }
        store.apply(&Event::from_dispatch("MESSAGE_CREATE", d));
    }

    fn rows(store: &Store, read_up_to: Option<Id>, pending: &[Pending]) -> Vec<Row> {
        rows_shown(store, read_up_to, pending, Display::default())
    }

    fn rows_shown(
        store: &Store,
        read_up_to: Option<Id>,
        pending: &[Pending],
        display: Display,
    ) -> Vec<Row> {
        build(&RowContext {
            store,
            cdn: "https://cdn",
            channel: Id(101),
            read_up_to,
            revealed: &HashSet::new(),
            pending,
            display,
        })
    }

    #[test]
    fn display_choices_decide_what_a_message_shows() {
        let mut store = store();
        add(
            &mut store,
            id_at(EPOCH + DAY_MS, 1),
            1,
            json!({"content": "||secret|| https://e.example",
                "attachments": [{"id": "1", "filename": "a.png", "size": 2048,
                    "url": "https://x/a.png", "content_type": "image/png",
                    "width": 1600, "height": 1200}],
                "embeds": [{"title": "A page", "url": "https://e.example"}],
                "reactions": [{"count": 2, "me": true, "emoji": {"id": null, "name": "👍"}}]}),
        );
        let shown = &rows(&store, None, &[])[0];
        assert_eq!((shown.media.len(), shown.files.len()), (1, 0));
        assert_eq!((shown.embeds.len(), shown.reactions.len()), (1, 1));
        assert!(shown.header.as_ref().unwrap().color.is_some());

        let plain = Display {
            clock12: true,
            show_media: false,
            show_embeds: false,
            show_reactions: false,
            spoilers_always: true,
            role_colors: false,
            underline_links: true,
        };
        let hidden = &rows_shown(&store, None, &[], plain)[0];
        assert_eq!((hidden.media.len(), hidden.files.len()), (0, 1));
        assert_eq!((hidden.embeds.len(), hidden.reactions.len()), (0, 0));
        assert!(hidden.header.as_ref().unwrap().color.is_none());
        assert!(hidden.time.ends_with("AM") || hidden.time.ends_with("PM"));
        assert!(
            hidden
                .blocks
                .iter()
                .any(|block| matches!(block, Block::Text(text)
                if text.runs.iter().any(|(_, style)| style.underline.is_some())))
        );
    }

    #[test]
    fn groups_by_author_time_and_day() {
        let mut store = store();
        let base = EPOCH + 400 * DAY_MS + DAY_MS / 2;
        add(&mut store, id_at(base, 1), 2, json!({}));
        add(&mut store, id_at(base + 60_000, 2), 2, json!({}));
        add(&mut store, id_at(base + 120_000, 3), 3, json!({}));
        add(&mut store, id_at(base + 30 * 60_000, 4), 3, json!({}));
        add(&mut store, id_at(base + 2 * DAY_MS, 5), 3, json!({}));
        let rows = rows(&store, None, &[]);
        let headers: Vec<bool> = rows.iter().map(|row| row.header.is_some()).collect();
        assert_eq!(headers, vec![true, false, true, true, true]);
        assert!(rows[4].date.is_some(), "a new day gets a separator");
        assert!(rows[0].date.is_some(), "the first row names its day too");
    }

    #[test]
    fn new_divider_sits_above_first_unread_message_of_someone_else() {
        let mut store = store();
        let base = EPOCH + 400 * DAY_MS;
        let ids: Vec<u64> = (0..4).map(|n| id_at(base + n * 1000, n)).collect();
        add(&mut store, ids[0], 2, json!({}));
        add(&mut store, ids[1], 1, json!({}));
        add(&mut store, ids[2], 2, json!({}));
        add(&mut store, ids[3], 2, json!({}));
        let rows = rows(&store, Some(Id(ids[0])), &[]);
        let dividers: Vec<bool> = rows.iter().map(|row| row.new_divider).collect();
        assert_eq!(
            dividers,
            vec![false, false, false, false],
            "own message after the marker means it was read"
        );

        let mut store = self::store();
        add(&mut store, ids[0], 2, json!({}));
        add(&mut store, ids[2], 2, json!({}));
        add(&mut store, ids[3], 2, json!({}));
        let rows = self::rows(&store, Some(Id(ids[0])), &[]);
        let dividers: Vec<bool> = rows.iter().map(|row| row.new_divider).collect();
        assert_eq!(dividers, vec![false, true, false]);
        assert!(rows[1].header.is_some(), "the divider breaks grouping");
    }

    #[test]
    fn attachments_split_into_pictures_and_files() {
        let mut store = store();
        add(
            &mut store,
            id_at(EPOCH + DAY_MS, 1),
            2,
            json!({"attachments": [
            {"id": "1", "filename": "a.png", "size": 2048, "url": "https://x/a.png", "content_type": "image/png", "width": 1600, "height": 1200},
            {"id": "2", "filename": "b.zip", "size": 5_242_880, "url": "https://x/b.zip"}
        ], "mentions": [{"id": "1", "username": "me"}],
        "reactions": [{"count": 2, "me": true, "emoji": {"id": "9", "name": "blob"}}]}),
        );
        let row = &rows(&store, None, &[])[0];
        assert_eq!((row.media[0].width, row.media[0].height), (400.0, 300.0));
        assert!(row.media[0].preview.contains("width=800"));
        assert_eq!(row.files[0].size, "5.0 MB");
        assert!(row.mentioned);
        assert_eq!(row.reactions[0].label, ":blob:");
        assert!(
            row.reactions[0]
                .image
                .as_deref()
                .unwrap()
                .contains("/emojis/9.")
        );
    }

    #[test]
    fn role_mention_highlights_and_resolves_name() {
        let mut store = store();
        add(
            &mut store,
            id_at(EPOCH + DAY_MS, 1),
            2,
            json!({"content": "<@&7> hi", "mention_roles": ["7"]}),
        );
        let row = &rows(&store, None, &[])[0];
        assert_eq!(row.text(), "@Mods hi");
        assert!(row.mentioned);
    }

    #[test]
    fn pending_messages_come_last_and_carry_state() {
        let mut store = store();
        add(&mut store, id_at(EPOCH + DAY_MS, 1), 2, json!({}));
        let pending = [
            Pending {
                nonce: "a".into(),
                channel: Id(101),
                content: "one".into(),
                reply_to: None,
                attachments: vec![],
                stickers: vec![],
                silent_reply: false,
                forward: None,
                failed: None,
            },
            Pending {
                nonce: "b".into(),
                channel: Id(101),
                content: "two".into(),
                reply_to: None,
                attachments: vec![],
                stickers: vec![],
                silent_reply: false,
                forward: None,
                failed: Some("no".into()),
            },
            Pending {
                nonce: "c".into(),
                channel: Id(999),
                content: "elsewhere".into(),
                reply_to: None,
                attachments: vec![],
                stickers: vec![],
                silent_reply: false,
                forward: None,
                failed: None,
            },
        ];
        let rows = rows(&store, None, &pending);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].state, SendState::Sending);
        assert!(rows[1].header.is_some());
        assert_eq!(rows[2].state, SendState::Failed);
        assert!(rows[2].header.is_none());
        assert_ne!(rows[1].id, rows[2].id);
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(human_size(512), "512 bytes");
        assert_eq!(human_size(1536), "1.5 KB");
    }
}
