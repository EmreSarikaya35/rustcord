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
    let trimmed = out.text.trim_end_matches('\n').len();
    out.text.truncate(trimmed);
    out.runs.retain_mut(|(range, _)| {
        range.end = range.end.min(trimmed);
        range.start < range.end
    });
    out.clicks.retain_mut(|(range, _)| {
        range.end = range.end.min(trimmed);
        range.start < range.end
    });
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
                    // Hidden until revealing is implemented: text and background
                    // share one color.
                    let hidden: Hsla = theme::bg_darkest().into();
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
                Node::Emoji { name, .. } => push(out, &format!(":{name}:"), style),
            }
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
