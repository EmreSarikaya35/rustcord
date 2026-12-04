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
}

/// Resolves ids found in mentions to names.
pub trait Names {
    fn user(&self, id: Id) -> Option<String>;
    fn channel(&self, id: Id) -> Option<String>;
}

pub fn layout(nodes: &[Node], names: &dyn Names) -> RichText {
    let mut out = RichText::default();
    walk(nodes, HighlightStyle::default(), names, &mut out);
    // Blocks end with a line break; one at the very end would draw as an
    // empty line under the message.
    let trimmed = out.text.trim_end_matches('\n').len();
    out.text.truncate(trimmed);
    out.runs.retain_mut(|(range, _)| {
        range.end = range.end.min(trimmed);
        range.start < range.end
    });
    out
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

fn walk(nodes: &[Node], style: HighlightStyle, names: &dyn Names, out: &mut RichText) {
    for node in nodes {
        match node {
            Node::Text(text) => push(out, text, style),
            Node::Bold(children) => walk(
                children,
                HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    ..style
                },
                names,
                out,
            ),
            Node::Italic(children) => walk(
                children,
                HighlightStyle {
                    font_style: Some(FontStyle::Italic),
                    ..style
                },
                names,
                out,
            ),
            Node::Underline(children) => {
                let underline = UnderlineStyle {
                    thickness: px(1.0),
                    color: None,
                    wavy: false,
                };
                walk(
                    children,
                    HighlightStyle {
                        underline: Some(underline),
                        ..style
                    },
                    names,
                    out,
                )
            }
            Node::Strikethrough(children) => {
                let strikethrough = StrikethroughStyle {
                    thickness: px(1.0),
                    color: None,
                };
                walk(
                    children,
                    HighlightStyle {
                        strikethrough: Some(strikethrough),
                        ..style
                    },
                    names,
                    out,
                )
            }
            Node::Spoiler(children) => {
                // Hidden until revealing is implemented: text and background
                // share one color.
                let hidden: Hsla = theme::bg_darkest().into();
                let style = HighlightStyle {
                    color: Some(hidden),
                    background_color: Some(hidden),
                    ..style
                };
                walk(children, style, names, out)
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
                walk(children, quoted, names, out);
                push(out, "\n", style);
            }
            Node::Link { url } => push(
                out,
                url,
                HighlightStyle {
                    color: Some(theme::link().into()),
                    ..style
                },
            ),
            Node::UserMention(id) => {
                let name = names.user(*id).unwrap_or_else(|| "unknown-user".into());
                push(out, &format!("@{name}"), mention_style(style));
            }
            Node::ChannelMention(id) => {
                let name = names
                    .channel(*id)
                    .unwrap_or_else(|| "unknown-channel".into());
                push(out, &format!("#{name}"), mention_style(style));
            }
            Node::RoleMention(_) => push(out, "@role", mention_style(style)),
            Node::Emoji { name, .. } => push(out, &format!(":{name}:"), style),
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
        let rich = layout(&parse("hello"), &NoNames);
        assert_eq!(rich.text, "hello");
        assert!(rich.runs.is_empty());
    }

    #[test]
    fn runs_are_ordered_and_do_not_overlap() {
        let rich = layout(
            &parse("a **b *c* d** <@1> <#9> `x` ~~y~~ https://e.example"),
            &NoNames,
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
        let rich = layout(&parse("```\ncode\n```"), &NoNames);
        assert_eq!(rich.text, "code");
        assert_eq!(rich.runs.len(), 1);
        assert_eq!(rich.runs[0].0, 0..4);
        assert_eq!(layout(&parse("> quoted"), &NoNames).text, "▎ quoted");
    }

    #[test]
    fn nested_styles_combine() {
        let rich = layout(&parse("***x***"), &NoNames);
        assert_eq!(rich.runs.len(), 1);
        let style = rich.runs[0].1;
        assert_eq!(style.font_weight, Some(FontWeight::BOLD));
        assert_eq!(style.font_style, Some(FontStyle::Italic));
    }

    #[test]
    fn quote_and_code_block_get_their_own_lines() {
        let rich = layout(&parse("a\n> q\nb ```code``` c"), &NoNames);
        assert_eq!(rich.text, "a\n▎ q\nb \ncode\n c");
    }
}
