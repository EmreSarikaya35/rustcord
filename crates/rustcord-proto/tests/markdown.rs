use std::time::{Duration, Instant};

use rustcord_proto::Id;
use rustcord_proto::markdown::{Node, parse};

fn text(s: &str) -> Node {
    Node::Text(s.into())
}

#[test]
fn plain_text() {
    assert_eq!(parse("hello world"), vec![text("hello world")]);
    assert_eq!(parse(""), vec![]);
}

#[test]
fn bold() {
    assert_eq!(
        parse("a **b** c"),
        vec![text("a "), Node::Bold(vec![text("b")]), text(" c")]
    );
}

#[test]
fn italic_star_and_underscore() {
    assert_eq!(parse("*a*"), vec![Node::Italic(vec![text("a")])]);
    assert_eq!(parse("_a_"), vec![Node::Italic(vec![text("a")])]);
}

#[test]
fn underline_strikethrough_spoiler() {
    assert_eq!(parse("__a__"), vec![Node::Underline(vec![text("a")])]);
    assert_eq!(parse("~~a~~"), vec![Node::Strikethrough(vec![text("a")])]);
    assert_eq!(parse("||a||"), vec![Node::Spoiler(vec![text("a")])]);
}

#[test]
fn nested_bold_italic() {
    assert_eq!(
        parse("***x***"),
        vec![Node::Bold(vec![Node::Italic(vec![text("x")])])]
    );
    assert_eq!(
        parse("**a *b* c**"),
        vec![Node::Bold(vec![
            text("a "),
            Node::Italic(vec![text("b")]),
            text(" c")
        ])]
    );
    assert_eq!(
        parse("__**a**__"),
        vec![Node::Underline(vec![Node::Bold(vec![text("a")])])]
    );
}

#[test]
fn unterminated_bold_is_text() {
    assert_eq!(parse("**bold"), vec![text("**bold")]);
    assert_eq!(parse("a *b"), vec![text("a *b")]);
    assert_eq!(parse("~~a"), vec![text("~~a")]);
    assert_eq!(parse("||a"), vec![text("||a")]);
    assert_eq!(parse("****"), vec![text("****")]);
    assert_eq!(parse("a * b * c"), vec![text("a * b * c")]);
}

#[test]
fn misnested_delimiters_keep_the_outer_pair() {
    assert_eq!(
        parse("**a ~~b** c"),
        vec![Node::Bold(vec![text("a ~~b")]), text(" c")]
    );
}

#[test]
fn underscores_inside_words_are_literal() {
    assert_eq!(parse("snake_case_name"), vec![text("snake_case_name")]);
    assert_eq!(
        parse("a __init__ b"),
        vec![text("a "), Node::Underline(vec![text("init")]), text(" b")]
    );
}

#[test]
fn inline_code() {
    assert_eq!(
        parse("a `b` c"),
        vec![text("a "), Node::Code("b".into()), text(" c")]
    );
    assert_eq!(parse("``a ` b``"), vec![Node::Code("a ` b".into())]);
    assert_eq!(parse("`unterminated"), vec![text("`unterminated")]);
}

#[test]
fn code_suppresses_inner_markup() {
    assert_eq!(parse("`**a** <@1>`"), vec![Node::Code("**a** <@1>".into())]);
    assert_eq!(
        parse("```\n**a** _b_\n```"),
        vec![Node::CodeBlock {
            language: None,
            code: "**a** _b_".into()
        }]
    );
}

#[test]
fn code_block_with_language() {
    assert_eq!(
        parse("before\n```rust\nfn main() {}\n```after"),
        vec![
            text("before\n"),
            Node::CodeBlock {
                language: Some("rust".into()),
                code: "fn main() {}".into()
            },
            text("after"),
        ]
    );
    assert_eq!(
        parse("```one line```"),
        vec![Node::CodeBlock {
            language: None,
            code: "one line".into()
        }]
    );
    assert_eq!(
        parse("```unterminated\ncode"),
        vec![text("```unterminated\ncode")]
    );
}

#[test]
fn block_quote() {
    assert_eq!(
        parse("> quoted **b**\nnormal"),
        vec![
            Node::Quote(vec![text("quoted "), Node::Bold(vec![text("b")])]),
            text("normal")
        ]
    );
    assert_eq!(
        parse("> a\n> b\nc"),
        vec![Node::Quote(vec![text("a\nb")]), text("c")]
    );
    assert_eq!(parse("a > b"), vec![text("a > b")]);
    assert_eq!(parse(">no space"), vec![text(">no space")]);
    assert_eq!(
        parse("x\n>>> rest\nof it"),
        vec![text("x\n"), Node::Quote(vec![text("rest\nof it")])]
    );
}

#[test]
fn mentions() {
    assert_eq!(
        parse("hi <@123> and <@!456> in <#789> for <@&42>"),
        vec![
            text("hi "),
            Node::UserMention(Id(123)),
            text(" and "),
            Node::UserMention(Id(456)),
            text(" in "),
            Node::ChannelMention(Id(789)),
            text(" for "),
            Node::RoleMention(Id(42)),
        ]
    );
    assert_eq!(parse("<@abc> <@> <#12"), vec![text("<@abc> <@> <#12")]);
}

#[test]
fn custom_emoji() {
    assert_eq!(
        parse("<:ferris:111> <a:party:222>"),
        vec![
            Node::Emoji {
                name: "ferris".into(),
                id: Id(111),
                animated: false
            },
            text(" "),
            Node::Emoji {
                name: "party".into(),
                id: Id(222),
                animated: true
            },
        ]
    );
    assert_eq!(parse("<:bad name:1>"), vec![text("<:bad name:1>")]);
}

#[test]
fn links() {
    assert_eq!(
        parse("see https://example.com/a_b_c?x=1, ok"),
        vec![
            text("see "),
            Node::Link {
                url: "https://example.com/a_b_c?x=1".into()
            },
            text(", ok")
        ]
    );
    assert_eq!(
        parse("(https://en.wikipedia.org/wiki/Rust_(language))"),
        vec![
            text("("),
            Node::Link {
                url: "https://en.wikipedia.org/wiki/Rust_(language)".into()
            },
            text(")"),
        ]
    );
    assert_eq!(
        parse("<https://example.com>"),
        vec![Node::Link {
            url: "https://example.com".into()
        }]
    );
    assert_eq!(parse("https://"), vec![text("https://")]);
    assert_eq!(parse("xhttps://a.b"), vec![text("xhttps://a.b")]);
}

#[test]
fn backslash_escapes() {
    assert_eq!(parse(r"\*not italic\*"), vec![text("*not italic*")]);
    assert_eq!(parse(r"a\b"), vec![text(r"a\b")]);
}

#[test]
fn non_ascii_text_survives() {
    assert_eq!(
        parse("**çok** güzel 🎉 _şık_"),
        vec![
            Node::Bold(vec![text("çok")]),
            text(" güzel 🎉 "),
            Node::Italic(vec![text("şık")])
        ]
    );
}

#[test]
fn pathological_input_is_fast() {
    let cases = [
        "*".repeat(100_000),
        "**a ".repeat(25_000),
        "_a ".repeat(33_000),
        "`".repeat(100_000),
        "```a".repeat(25_000),
        "<".repeat(100_000),
        "<@".repeat(50_000),
        "||~~".repeat(25_000),
        "> ".repeat(50_000),
        "https://".repeat(12_500),
        "\\".repeat(100_000),
        "*_~|`<>".repeat(14_000),
    ];
    for case in cases {
        let start = Instant::now();
        let nodes = parse(&case);
        let elapsed = start.elapsed();
        assert!(!nodes.is_empty());
        // Generous bound for unoptimized test builds; quadratic behavior
        // takes many seconds on these inputs.
        assert!(
            elapsed < Duration::from_millis(500),
            "{:?} took {elapsed:?}",
            &case[..8]
        );
    }
}

#[test]
fn headings_lists_and_small_text_are_blocks() {
    let nodes = parse("intro\n# Title\n## Sub\n- one\n  - nested\n2. two\n-# small\nafter");
    assert_eq!(
        nodes,
        vec![
            Node::Text("intro\n".into()),
            Node::Heading {
                level: 1,
                children: vec![Node::Text("Title".into())]
            },
            Node::Heading {
                level: 2,
                children: vec![Node::Text("Sub".into())]
            },
            Node::ListItem {
                indent: 0,
                number: None,
                children: vec![Node::Text("one".into())]
            },
            Node::ListItem {
                indent: 1,
                number: None,
                children: vec![Node::Text("nested".into())]
            },
            Node::ListItem {
                indent: 0,
                number: Some(2),
                children: vec![Node::Text("two".into())]
            },
            Node::Subtext(vec![Node::Text("small".into())]),
            Node::Text("after".into()),
        ]
    );
}

#[test]
fn things_that_only_look_like_blocks_stay_text() {
    for text in [
        "#hashtag",
        "#### four",
        "-not a list",
        "1.5 is a number",
        "a # b",
        "- ",
        "#  ",
    ] {
        assert_eq!(parse(text), vec![Node::Text(text.into())], "{text}");
    }
}

#[test]
fn masked_links_timestamps_and_everyone() {
    assert_eq!(
        parse("see [the **docs**](https://docs.rs/x) at <t:1700000000:R> @everyone @here"),
        vec![
            Node::Text("see ".into()),
            Node::MaskedLink {
                text: vec![
                    Node::Text("the ".into()),
                    Node::Bold(vec![Node::Text("docs".into())])
                ],
                url: "https://docs.rs/x".into()
            },
            Node::Text(" at ".into()),
            Node::Timestamp {
                seconds: 1_700_000_000,
                style: 'R'
            },
            Node::Text(" ".into()),
            Node::Everyone(false),
            Node::Text(" ".into()),
            Node::Everyone(true),
        ]
    );
    assert_eq!(
        parse("<t:5>"),
        vec![Node::Timestamp {
            seconds: 5,
            style: 'f'
        }]
    );
    for text in [
        "[x](ftp://a)",
        "[x] (https://a)",
        "[](https://a)",
        "<t:abc>",
        "<t:5:Q>",
        "a@b",
    ] {
        assert!(
            !parse(text).iter().any(|n| matches!(
                n,
                Node::MaskedLink { .. } | Node::Timestamp { .. } | Node::Everyone(_)
            )),
            "{text}"
        );
    }
}

#[test]
fn many_open_brackets_stay_cheap() {
    let text = "[".repeat(200_000);
    let started = std::time::Instant::now();
    let _ = parse(&text);
    assert!(started.elapsed() < std::time::Duration::from_millis(500));
}
