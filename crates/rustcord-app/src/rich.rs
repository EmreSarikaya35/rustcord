//! Turns parsed message markup into text with style runs.

use std::ops::Range;

use gpui_kit::{
    FontStyle, FontWeight, HighlightStyle, Hsla, StrikethroughStyle, UnderlineStyle, px,
};
use rustcord_proto::Id;
use rustcord_proto::markdown::Node;

use crate::theme;

/// A message body ready to draw: plain text plus non-overlapping style runs
/// in text order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RichText {
    pub text: String,
    pub runs: Vec<(Range<usize>, HighlightStyle)>,
    /// Parts of the text that react to a click.
    pub clicks: Vec<(Range<usize>, Click)>,
    /// Server emoji drawn over the blank stretches of text reserved for them.
    pub emojis: Vec<(Range<usize>, InlineEmoji)>,
}

/// A server emoji inside message text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineEmoji {
    pub id: Id,
    pub name: String,
    pub animated: bool,
}

/// The blank text a server emoji is drawn over: wide enough for the picture
/// and never broken across lines in the middle.
pub const EMOJI_SPACE: &str = "\u{2003}\u{a0}";

/// A message body is a column of these.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Text(RichText),
    Heading(u8, RichText),
    /// Small muted text.
    Subtext(RichText),
    Item {
        indent: u8,
        marker: String,
        text: RichText,
    },
    Code {
        language: Option<String>,
        code: String,
    },
    Quote(RichText),
}

static CLOCK12: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether times inside messages use the 12-hour clock.
pub fn set_clock12(on: bool) {
    CLOCK12.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Splits a message into the blocks it is drawn as: paragraphs, headings,
/// list lines, code boxes and quotes.
pub fn blocks(nodes: &[Node], names: &dyn Names, reveal: bool, underline: bool) -> Vec<Block> {
    let mut walker = Walker {
        names,
        reveal,
        underline,
    };
    let plain = HighlightStyle::default();
    let mut out = Vec::new();
    let mut text = RichText::default();
    let lay = |walker: &mut Walker<'_>, children: &[Node]| {
        let mut rich = RichText::default();
        walker.walk(children, plain, &mut rich);
        trim_end(&mut rich);
        rich
    };
    for node in nodes {
        let block = match node {
            Node::Heading { level, children } => Block::Heading(*level, lay(&mut walker, children)),
            Node::Subtext(children) => Block::Subtext(lay(&mut walker, children)),
            Node::ListItem {
                indent,
                number,
                children,
            } => Block::Item {
                indent: *indent,
                marker: match number {
                    Some(number) => format!("{number}."),
                    None if indent % 2 == 0 => "•".to_owned(),
                    None => "◦".to_owned(),
                },
                text: lay(&mut walker, children),
            },
            Node::CodeBlock { language, code } => Block::Code {
                language: language.clone(),
                code: code.clone(),
            },
            Node::Quote(children) => Block::Quote(lay(&mut walker, children)),
            inline => {
                walker.walk(std::slice::from_ref(inline), plain, &mut text);
                continue;
            }
        };
        flush_text(&mut text, &mut out);
        out.push(block);
    }
    flush_text(&mut text, &mut out);
    out
}

/// Ends the paragraph collected so far. The line break that separated it
/// from a block is not drawn: blocks stand on their own lines anyway.
fn flush_text(text: &mut RichText, out: &mut Vec<Block>) {
    let mut done = std::mem::take(text);
    if out.is_empty() {
        trim_end(&mut done);
    } else {
        // Between two blocks, or after one: drop one line break on each side.
        if done.text.ends_with('\n') {
            let end = done.text.len() - 1;
            cut(&mut done, end);
        }
        if done.text.starts_with('\n') {
            shift(&mut done, 1);
        }
    }
    if !done.text.is_empty() {
        out.push(Block::Text(done));
    }
}

fn trim_end(rich: &mut RichText) {
    let trimmed = rich.text.trim_end_matches('\n').len();
    cut(rich, trimmed);
}

fn cut(rich: &mut RichText, end: usize) {
    rich.text.truncate(end);
    rich.runs.retain_mut(|(range, _)| {
        range.end = range.end.min(end);
        range.start < range.end
    });
    rich.clicks.retain_mut(|(range, _)| {
        range.end = range.end.min(end);
        range.start < range.end
    });
    rich.emojis.retain(|(range, _)| range.end <= end);
}

/// Removes the first `by` bytes.
fn shift(rich: &mut RichText, by: usize) {
    rich.text.drain(..by);
    let moved = |range: &mut Range<usize>| {
        range.start = range.start.saturating_sub(by);
        range.end = range.end.saturating_sub(by);
        range.start < range.end
    };
    rich.runs.retain_mut(|(range, _)| moved(range));
    rich.clicks.retain_mut(|(range, _)| moved(range));
    rich.emojis.retain_mut(|(range, _)| moved(range));
}

/// Whether a message is nothing but a few emoji, which are then drawn large.
pub fn is_jumbo(nodes: &[Node]) -> bool {
    let mut count = 0;
    for node in nodes {
        match node {
            Node::Emoji { .. } => count += 1,
            Node::Text(text) => {
                for c in text.chars() {
                    if c.is_whitespace() || matches!(c, '\u{200d}' | '\u{fe0f}') {
                        continue;
                    }
                    let emoji = matches!(c as u32, 0xa9 | 0xae | 0x203c..=0x3299 | 0x1f000..=0x1faff | 0xe0020..=0xe007f);
                    if !emoji || c.is_alphanumeric() {
                        return false;
                    }
                    // Skin tones change the emoji before them.
                    if !matches!(c as u32, 0x1f3fb..=0x1f3ff | 0xe0020..=0xe007f) {
                        count += 1;
                    }
                }
            }
            _ => return false,
        }
    }
    (1..=30).contains(&count)
}

/// A moment written out the way its `<t:…>` style asks.
pub fn timestamp_text(seconds: i64, style: char) -> String {
    use chrono::{Local, TimeZone};
    let Some(time) = Local.timestamp_opt(seconds, 0).single() else {
        return seconds.to_string();
    };
    let clock12 = CLOCK12.load(std::sync::atomic::Ordering::Relaxed);
    let (short, long) = if clock12 {
        ("%-I:%M %p", "%-I:%M:%S %p")
    } else {
        ("%H:%M", "%H:%M:%S")
    };
    let date = crate::ui::rows::long_date(time.date_naive());
    match style {
        't' => time.format(short).to_string(),
        'T' => time.format(long).to_string(),
        'd' => time.format("%d.%m.%Y").to_string(),
        'D' => date,
        'R' => relative(seconds - Local::now().timestamp()),
        _ => format!("{date} {}", time.format(short)),
    }
}

/// "3 hours ago" or "in 2 days".
fn relative(delta: i64) -> String {
    use crate::i18n::{fill, t};
    let seconds = delta.unsigned_abs();
    let span = match seconds {
        0..60 => t("a few seconds").to_owned(),
        60..120 => t("a minute").to_owned(),
        120..3600 => fill(t("{count} minutes"), &[("count", &(seconds / 60))]),
        3600..7200 => t("an hour").to_owned(),
        7200..86_400 => fill(t("{count} hours"), &[("count", &(seconds / 3600))]),
        86_400..172_800 => t("a day").to_owned(),
        172_800..2_592_000 => fill(t("{count} days"), &[("count", &(seconds / 86_400))]),
        2_592_000..5_184_000 => t("a month").to_owned(),
        5_184_000..31_536_000 => fill(t("{count} months"), &[("count", &(seconds / 2_592_000))]),
        31_536_000..63_072_000 => t("a year").to_owned(),
        _ => fill(t("{count} years"), &[("count", &(seconds / 31_536_000))]),
    };
    if delta > 0 {
        fill(t("in {span}"), &[("span", &span)])
    } else {
        fill(t("{span} ago"), &[("span", &span)])
    }
}

/// What clicking a part of a message does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Click {
    Url(String),
    User(Id),
    Channel(Id),
    /// Reveals the spoilers of the message.
    Spoiler,
}

/// Resolves ids found in mentions to names.
pub trait Names {
    fn user(&self, id: Id) -> Option<String>;
    fn channel(&self, id: Id) -> Option<String>;
    /// A role's name and color (0 for none).
    fn role(&self, _id: Id) -> Option<(String, u32)> {
        None
    }
}

/// `reveal` shows spoilers instead of hiding them.
pub fn layout(nodes: &[Node], names: &dyn Names, reveal: bool, underline: bool) -> RichText {
    let mut out = RichText::default();
    let mut walker = Walker {
        names,
        reveal,
        underline,
    };
    walker.walk(nodes, HighlightStyle::default(), &mut out);
    // Blocks end with a line break; one at the very end would draw as an
    // empty line under the message.
    trim_end(&mut out);
    out
}

fn push_click(out: &mut RichText, text: &str, style: HighlightStyle, click: Click) {
    let start = out.text.len();
    push(out, text, style);
    if out.text.len() > start {
        out.clicks.push((start..out.text.len(), click));
    }
}

struct Walker<'a> {
    names: &'a dyn Names,
    reveal: bool,
    /// Whether links are underlined.
    underline: bool,
}

fn push(out: &mut RichText, text: &str, style: HighlightStyle) {
    if text.is_empty() {
        return;
    }
    let start = out.text.len();
    out.text.push_str(text);
    if style != HighlightStyle::default() {
        out.runs.push((start..out.text.len(), style));
    }
}

impl Walker<'_> {
    fn walk(&mut self, nodes: &[Node], style: HighlightStyle, out: &mut RichText) {
        let names = self.names;
        for node in nodes {
            match node {
                Node::Text(text) => push(out, text, style),
                Node::Bold(children) => self.walk(
                    children,
                    HighlightStyle {
                        font_weight: Some(FontWeight::BOLD),
                        ..style
                    },
                    out,
                ),
                Node::Italic(children) => self.walk(
                    children,
                    HighlightStyle {
                        font_style: Some(FontStyle::Italic),
                        ..style
                    },
                    out,
                ),
                Node::Underline(children) => {
                    let underline = UnderlineStyle {
                        thickness: px(1.0),
                        color: None,
                        wavy: false,
                    };
                    self.walk(
                        children,
                        HighlightStyle {
                            underline: Some(underline),
                            ..style
                        },
                        out,
                    )
                }
                Node::Strikethrough(children) => {
                    let strikethrough = StrikethroughStyle {
                        thickness: px(1.0),
                        color: None,
                    };
                    self.walk(
                        children,
                        HighlightStyle {
                            strikethrough: Some(strikethrough),
                            ..style
                        },
                        out,
                    )
                }
                Node::Spoiler(children) => {
                    // Hidden: text and background share one color, a grey
                    // that stands out on every theme's chat background.
                    let hidden: Hsla = theme::text_muted().into();
                    let style = if self.reveal {
                        HighlightStyle {
                            background_color: Some(theme::bg_hover().into()),
                            ..style
                        }
                    } else {
                        HighlightStyle {
                            color: Some(hidden),
                            background_color: Some(hidden),
                            ..style
                        }
                    };
                    let start = out.text.len();
                    self.walk(children, style, out);
                    if !self.reveal && out.text.len() > start {
                        out.clicks.push((start..out.text.len(), Click::Spoiler));
                    }
                }
                Node::Code(code) => push(out, code, code_style(style)),
                Node::CodeBlock { code, .. } => {
                    if !out.text.is_empty() && !out.text.ends_with('\n') {
                        push(out, "\n", style);
                    }
                    push(out, code, code_style(style));
                    push(out, "\n", style);
                }
                Node::Quote(children) => {
                    let quoted = HighlightStyle {
                        color: Some(theme::text_muted().into()),
                        ..style
                    };
                    if !out.text.is_empty() && !out.text.ends_with('\n') {
                        push(out, "\n", style);
                    }
                    push(out, "▎ ", quoted);
                    self.walk(children, quoted, out);
                    push(out, "\n", style);
                }
                Node::Link { url } => push_click(
                    out,
                    url,
                    HighlightStyle {
                        color: Some(theme::link().into()),
                        underline: self.underline.then(|| UnderlineStyle {
                            thickness: px(1.0),
                            ..UnderlineStyle::default()
                        }),
                        ..style
                    },
                    Click::Url(url.clone()),
                ),
                Node::UserMention(id) => {
                    let name = names.user(*id).unwrap_or_else(|| "unknown-user".into());
                    push_click(
                        out,
                        &format!("@{name}"),
                        mention_style(style),
                        Click::User(*id),
                    );
                }
                Node::ChannelMention(id) => {
                    let name = names
                        .channel(*id)
                        .unwrap_or_else(|| "unknown-channel".into());
                    push_click(
                        out,
                        &format!("#{name}"),
                        mention_style(style),
                        Click::Channel(*id),
                    );
                }
                Node::RoleMention(id) => match names.role(*id) {
                    Some((name, color)) if color != 0 => {
                        let color: Hsla = gpui_kit::rgb(color).into();
                        let style = HighlightStyle {
                            color: Some(color),
                            background_color: Some(color.opacity(0.15)),
                            ..style
                        };
                        push(out, &format!("@{name}"), style);
                    }
                    Some((name, _)) => push(out, &format!("@{name}"), mention_style(style)),
                    None => push(out, "@unknown-role", mention_style(style)),
                },
                Node::Emoji { name, id, animated } => {
                    let start = out.text.len();
                    push(out, EMOJI_SPACE, HighlightStyle::default());
                    out.emojis.push((
                        start..out.text.len(),
                        InlineEmoji {
                            id: *id,
                            name: name.clone(),
                            animated: *animated,
                        },
                    ));
                }
                Node::Heading { children, .. } => {
                    self.own_line(out, style);
                    self.walk(
                        children,
                        HighlightStyle {
                            font_weight: Some(FontWeight::BOLD),
                            ..style
                        },
                        out,
                    );
                    push(out, "\n", style);
                }
                Node::Subtext(children) => {
                    self.own_line(out, style);
                    self.walk(
                        children,
                        HighlightStyle {
                            color: Some(theme::text_muted().into()),
                            ..style
                        },
                        out,
                    );
                    push(out, "\n", style);
                }
                Node::ListItem {
                    indent,
                    number,
                    children,
                } => {
                    self.own_line(out, style);
                    let marker = match number {
                        Some(number) => format!("{number}. "),
                        None => "• ".to_owned(),
                    };
                    push(out, &"  ".repeat(usize::from(*indent)), style);
                    push(out, &marker, style);
                    self.walk(children, style, out);
                    push(out, "\n", style);
                }
                Node::MaskedLink { text, url } => {
                    let start = out.text.len();
                    self.walk(
                        text,
                        HighlightStyle {
                            color: Some(theme::link().into()),
                            underline: self.underline.then(|| UnderlineStyle {
                                thickness: px(1.0),
                                ..UnderlineStyle::default()
                            }),
                            ..style
                        },
                        out,
                    );
                    if out.text.len() > start {
                        out.clicks
                            .push((start..out.text.len(), Click::Url(url.clone())));
                    }
                }
                Node::Timestamp {
                    seconds,
                    style: kind,
                } => push(
                    out,
                    &timestamp_text(*seconds, *kind),
                    HighlightStyle {
                        background_color: Some(theme::bg_hover().into()),
                        ..style
                    },
                ),
                Node::Everyone(here) => push(
                    out,
                    if *here { "@here" } else { "@everyone" },
                    mention_style(style),
                ),
            }
        }
    }
}

impl Walker<'_> {
    /// Starts a new line unless the text is at the start of one.
    fn own_line(&self, out: &mut RichText, style: HighlightStyle) {
        if !out.text.is_empty() && !out.text.ends_with('\n') {
            push(out, "\n", style);
        }
    }
}

fn code_style(style: HighlightStyle) -> HighlightStyle {
    HighlightStyle {
        background_color: Some(theme::bg_code().into()),
        ..style
    }
}

fn mention_style(style: HighlightStyle) -> HighlightStyle {
    HighlightStyle {
        color: Some(theme::mention_text().into()),
        background_color: Some(theme::mention_bg().into()),
        ..style
    }
}

#[cfg(test)]
mod tests {
    use rustcord_proto::markdown::parse;

    use super::*;

    fn layout_test(nodes: &[Node], names: &dyn Names) -> RichText {
        layout(nodes, names, false, false)
    }

    struct NoNames;
    impl Names for NoNames {
        fn user(&self, id: Id) -> Option<String> {
            (id == Id(1)).then(|| "ada".to_owned())
        }
        fn channel(&self, _: Id) -> Option<String> {
            None
        }
    }

    #[test]
    fn plain_text_has_no_runs() {
        let rich = layout_test(&parse("hello"), &NoNames);
        assert_eq!(rich.text, "hello");
        assert!(rich.runs.is_empty());
    }

    #[test]
    fn runs_are_ordered_and_do_not_overlap() {
        let rich = layout(
            &parse("a **b *c* d** <@1> <#9> `x` ~~y~~ https://e.example"),
            &NoNames,
            false,
            false,
        );
        assert_eq!(
            rich.text,
            "a b c d @ada #unknown-channel x y https://e.example"
        );
        let mut end = 0;
        for (range, _) in &rich.runs {
            assert!(
                range.start >= end && range.end > range.start,
                "{:?}",
                rich.runs
            );
            assert!(
                rich.text.is_char_boundary(range.start) && rich.text.is_char_boundary(range.end)
            );
            end = range.end;
        }
        assert!(end <= rich.text.len());
    }

    #[test]
    fn trailing_block_leaves_no_empty_line() {
        let rich = layout_test(&parse("```\ncode\n```"), &NoNames);
        assert_eq!(rich.text, "code");
        assert_eq!(rich.runs.len(), 1);
        assert_eq!(rich.runs[0].0, 0..4);
        assert_eq!(layout_test(&parse("> quoted"), &NoNames).text, "▎ quoted");
    }

    #[test]
    fn nested_styles_combine() {
        let rich = layout_test(&parse("***x***"), &NoNames);
        assert_eq!(rich.runs.len(), 1);
        let style = rich.runs[0].1;
        assert_eq!(style.font_weight, Some(FontWeight::BOLD));
        assert_eq!(style.font_style, Some(FontStyle::Italic));
    }

    #[test]
    fn quote_and_code_block_get_their_own_lines() {
        let rich = layout_test(&parse("a\n> q\nb ```code``` c"), &NoNames);
        assert_eq!(rich.text, "a\n▎ q\nb \ncode\n c");
    }
}
