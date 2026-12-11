//! Discord-flavored Markdown.
//!
//! [`parse`] turns message text into a small tree the UI can draw. It never
//! fails: anything that is not valid markup is kept as literal text. Parsing
//! takes time linear in the length of the input, whatever the input is.

use crate::Id;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Text(String),
    Bold(Vec<Node>),
    Italic(Vec<Node>),
    Underline(Vec<Node>),
    Strikethrough(Vec<Node>),
    Spoiler(Vec<Node>),
    /// Inline code. Its content is never parsed.
    Code(String),
    /// A fenced code block. Its content is never parsed.
    CodeBlock {
        language: Option<String>,
        code: String,
    },
    Quote(Vec<Node>),
    Link {
        url: String,
    },
    UserMention(Id),
    ChannelMention(Id),
    RoleMention(Id),
    Emoji {
        name: String,
        id: Id,
        animated: bool,
    },
    /// A line starting with one to three `#`.
    Heading {
        level: u8,
        children: Vec<Node>,
    },
    /// A line starting with `-#`: small muted text.
    Subtext(Vec<Node>),
    /// A line of a list. `number` is set for numbered lists.
    ListItem {
        indent: u8,
        number: Option<u32>,
        children: Vec<Node>,
    },
    /// `[text](https://...)`
    MaskedLink {
        text: Vec<Node>,
        url: String,
    },
    /// `<t:seconds:style>`: a moment shown in the reader's own time.
    Timestamp {
        seconds: i64,
        style: char,
    },
    /// `@everyone` (`false`) or `@here` (`true`).
    Everyone(bool),
}

const FENCE: &str = "```";

/// Longest `<...>` construct that is examined. Bounds the look-ahead so that
/// input made of many `<` characters stays cheap.
const MAX_ANGLE_LEN: usize = 2100;

pub fn parse(input: &str) -> Vec<Node> {
    let mut out = Vec::new();
    let mut rest = 0;

    // Fenced code blocks are found first; nothing inside them is markup.
    while let Some(open) = find_from(input, FENCE, rest) {
        let Some(close) = find_from(input, FENCE, open + FENCE.len()) else {
            break;
        };
        let body = &input[open + FENCE.len()..close];
        let end = close + FENCE.len();
        if body.trim().is_empty() {
            push_blocks(&input[rest..end], at_line_start(input, rest), &mut out);
        } else {
            push_blocks(&input[rest..open], at_line_start(input, rest), &mut out);
            out.push(code_block(body));
        }
        rest = end;
    }
    push_blocks(&input[rest..], at_line_start(input, rest), &mut out);
    out
}

fn find_from(haystack: &str, needle: &str, from: usize) -> Option<usize> {
    haystack.get(from..)?.find(needle).map(|i| i + from)
}

fn at_line_start(input: &str, pos: usize) -> bool {
    pos == 0 || input.as_bytes()[pos - 1] == b'\n'
}

fn code_block(body: &str) -> Node {
    let (language, code) = match body.split_once('\n') {
        Some((first, rest)) if is_language_tag(first) => (Some(first.to_owned()), rest),
        Some(("", rest)) => (None, rest),
        _ => (None, body),
    };
    let code = code.strip_suffix('\n').unwrap_or(code);
    Node::CodeBlock {
        language,
        code: code.to_owned(),
    }
}

fn is_language_tag(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'#' | b'-' | b'.'))
}

/// Splits a run of text without code blocks into block quotes and ordinary
/// text, and parses the inline markup of each.
fn push_blocks(segment: &str, mut line_start: bool, out: &mut Vec<Node>) {
    let mut plain_start = 0;
    let mut quote = String::new();
    let mut in_quote = false;
    let mut pos = 0;

    for line in segment.split_inclusive('\n') {
        let quoted = if line_start {
            line.strip_prefix("> ")
        } else {
            None
        };
        if line_start && line.starts_with(">>> ") {
            flush_quote(&mut quote, &mut in_quote, out);
            inline(&segment[plain_start..pos], out);
            let mut children = Vec::new();
            inline(&segment[pos + 4..], &mut children);
            out.push(Node::Quote(children));
            return;
        } else if let Some(content) = quoted {
            if !in_quote {
                inline(&segment[plain_start..pos], out);
                in_quote = true;
            }
            quote.push_str(content);
            plain_start = pos + line.len();
        } else if let Some(block) = line_start.then(|| block_line(line)).flatten() {
            flush_quote(&mut quote, &mut in_quote, out);
            inline(&segment[plain_start..pos], out);
            out.push(block);
            plain_start = pos + line.len();
        } else {
            flush_quote(&mut quote, &mut in_quote, out);
        }
        pos += line.len();
        line_start = true;
    }
    flush_quote(&mut quote, &mut in_quote, out);
    inline(&segment[plain_start..], out);
}

/// A heading, small-text or list line, if `line` is one.
fn block_line(line: &str) -> Option<Node> {
    let line = line.strip_suffix('\n').unwrap_or(line);
    let children = |content: &str| {
        let mut children = Vec::new();
        inline(content, &mut children);
        children
    };
    if let Some(content) = line.strip_prefix("-# ") {
        return (!content.trim().is_empty()).then(|| Node::Subtext(children(content)));
    }
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if (1..=3).contains(&hashes) {
        let content = line[hashes..].strip_prefix(' ')?;
        return (!content.trim().is_empty()).then(|| Node::Heading {
            level: hashes as u8,
            children: children(content.trim_end_matches(['#', ' '])),
        });
    }
    let spaces = line.bytes().take_while(|b| *b == b' ').count();
    if spaces > 12 {
        return None;
    }
    let rest = &line[spaces..];
    let indent = (spaces / 2) as u8;
    if let Some(content) = rest.strip_prefix("- ").or_else(|| rest.strip_prefix("* ")) {
        return (!content.trim().is_empty()).then(|| Node::ListItem {
            indent,
            number: None,
            children: children(content),
        });
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let content = rest[digits..].strip_prefix(". ")?;
        return (!content.trim().is_empty()).then(|| Node::ListItem {
            indent,
            number: rest[..digits].parse().ok(),
            children: children(content),
        });
    }
    None
}

fn flush_quote(quote: &mut String, in_quote: &mut bool, out: &mut Vec<Node>) {
    if !*in_quote {
        return;
    }
    let mut children = Vec::new();
    inline(quote.strip_suffix('\n').unwrap_or(quote), &mut children);
    out.push(Node::Quote(children));
    quote.clear();
    *in_quote = false;
}

fn push_text(nodes: &mut Vec<Node>, text: &str) {
    if text.is_empty() {
        return;
    }
    match nodes.last_mut() {
        Some(Node::Text(existing)) => existing.push_str(text),
        _ => nodes.push(Node::Text(text.to_owned())),
    }
}

fn push_node(nodes: &mut Vec<Node>, node: Node) {
    match node {
        Node::Text(text) => push_text(nodes, &text),
        other => nodes.push(other),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Delim {
    Star1,
    Star2,
    Under1,
    Under2,
    Tilde,
    Pipe,
}

impl Delim {
    const COUNT: usize = 6;

    fn literal(self) -> &'static str {
        match self {
            Self::Star1 => "*",
            Self::Star2 => "**",
            Self::Under1 => "_",
            Self::Under2 => "__",
            Self::Tilde => "~~",
            Self::Pipe => "||",
        }
    }

    fn wrap(self, children: Vec<Node>) -> Node {
        match self {
            Self::Star1 | Self::Under1 => Node::Italic(children),
            Self::Star2 => Node::Bold(children),
            Self::Under2 => Node::Underline(children),
            Self::Tilde => Node::Strikethrough(children),
            Self::Pipe => Node::Spoiler(children),
        }
    }
}

/// An opened delimiter and the nodes collected since it opened.
struct Frame {
    delim: Delim,
    children: Vec<Node>,
}

/// Inline parser. Delimiters are matched with a stack, so each node is moved
/// at most once per enclosing pair and unmatched openers cost nothing extra.
struct Inline<'a> {
    src: &'a str,
    root: Vec<Node>,
    frames: Vec<Frame>,
    /// For each delimiter kind, the indices of its open frames, innermost last.
    open: [Vec<usize>; Delim::COUNT],
    /// Set once a search for a closing backtick run of length 1 or 2 failed;
    /// later searches would fail too.
    no_closing_backticks: [bool; 2],
    /// Set once no `](` was found ahead; later searches would fail too.
    no_masked_link: bool,
}

fn inline(src: &str, out: &mut Vec<Node>) {
    if src.is_empty() {
        return;
    }
    let mut parser = Inline {
        src,
        root: Vec::new(),
        frames: Vec::new(),
        open: Default::default(),
        no_closing_backticks: [false; 2],
        no_masked_link: false,
    };
    parser.run();
    for node in parser.finish() {
        push_node(out, node);
    }
}

impl Inline<'_> {
    fn current(&mut self) -> &mut Vec<Node> {
        match self.frames.last_mut() {
            Some(frame) => &mut frame.children,
            None => &mut self.root,
        }
    }

    fn text(&mut self, text: &str) {
        push_text(self.current(), text);
    }

    fn run(&mut self) {
        let src = self.src;
        let bytes = src.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            i = match bytes[i] {
                b'\\' => self.escape(i),
                b'`' => self.backticks(i),
                b'<' => self.angle(i),
                b'h' => self.bare_link(i),
                b'[' => self.masked_link(i),
                b'@' => self.everyone(i),
                b'*' => self.emphasis_run(i, b'*', Delim::Star1, Delim::Star2),
                b'_' => self.emphasis_run(i, b'_', Delim::Under1, Delim::Under2),
                b'~' => self.paired(i, b'~', Delim::Tilde),
                b'|' => self.paired(i, b'|', Delim::Pipe),
                _ => {
                    let end = bytes[i..]
                        .iter()
                        .position(|b| {
                            matches!(
                                b,
                                b'\\'
                                    | b'`'
                                    | b'<'
                                    | b'h'
                                    | b'*'
                                    | b'_'
                                    | b'~'
                                    | b'|'
                                    | b'['
                                    | b'@'
                            )
                        })
                        .map_or(bytes.len(), |n| i + n);
                    self.text(&src[i..end]);
                    end
                }
            };
        }
    }

    fn finish(mut self) -> Vec<Node> {
        // Whatever is still open never closed: its delimiter is literal text.
        let frames = std::mem::take(&mut self.frames);
        for frame in frames {
            push_text(&mut self.root, frame.delim.literal());
            for child in frame.children {
                push_node(&mut self.root, child);
            }
        }
        self.root
    }

    fn escape(&mut self, i: usize) -> usize {
        match self.src.as_bytes().get(i + 1) {
            Some(next) if next.is_ascii_punctuation() => {
                self.text(&self.src[i + 1..i + 2]);
                i + 2
            }
            _ => {
                self.text("\\");
                i + 1
            }
        }
    }

    fn backticks(&mut self, i: usize) -> usize {
        let src = self.src;
        let run = src.as_bytes()[i..]
            .iter()
            .take_while(|b| **b == b'`')
            .count();
        if run > 2 || self.no_closing_backticks[run - 1] {
            self.text(&src[i..i + run]);
            return i + run;
        }
        let fence = &src[i..i + run];
        match find_from(src, fence, i + run) {
            Some(close) if close > i + run => {
                self.current()
                    .push(Node::Code(src[i + run..close].to_owned()));
                close + run
            }
            found => {
                if found.is_none() {
                    self.no_closing_backticks[run - 1] = true;
                }
                self.text(fence);
                i + run
            }
        }
    }

    fn angle(&mut self, i: usize) -> usize {
        let src = self.src;
        let bytes = src.as_bytes();
        let limit = bytes.len().min(i + MAX_ANGLE_LEN);
        let end = bytes[i + 1..limit]
            .iter()
            .position(|b| matches!(b, b'<' | b'>') || b.is_ascii_whitespace())
            .map(|n| i + 1 + n);
        if let Some(end) = end
            && bytes[end] == b'>'
            && let Some(node) = angle_node(&src[i + 1..end])
        {
            self.current().push(node);
            return end + 1;
        }
        self.text("<");
        i + 1
    }

    fn bare_link(&mut self, i: usize) -> usize {
        let src = self.src;
        let rest = &src[i..];
        let scheme = if rest.starts_with("https://") {
            8
        } else if rest.starts_with("http://") {
            7
        } else {
            0
        };
        let after_word = src[..i]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        if scheme == 0 || after_word {
            self.text("h");
            return i + 1;
        }

        let raw_len = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>'))
            .unwrap_or(rest.len());
        let raw = &rest[..raw_len];
        let mut open_parens = raw.bytes().filter(|b| *b == b'(').count();
        let mut close_parens = raw.bytes().filter(|b| *b == b')').count();
        let mut len = raw.len();
        // Trailing punctuation belongs to the sentence, not the link.
        while len > scheme {
            match raw.as_bytes()[len - 1] {
                b'.' | b',' | b';' | b':' | b'!' | b'?' | b'\'' | b'"' => {}
                b')' if close_parens > open_parens => close_parens -= 1,
                b'(' => open_parens -= 1,
                _ => break,
            }
            len -= 1;
        }
        if len <= scheme {
            self.text("h");
            return i + 1;
        }
        self.current().push(Node::Link {
            url: raw[..len].to_owned(),
        });
        i + len
    }

    /// `[text](https://...)`. Anything else starting with `[` is literal.
    fn masked_link(&mut self, i: usize) -> usize {
        let src = self.src;
        let literal = |this: &mut Self| {
            this.text("[");
            i + 1
        };
        if self.no_masked_link {
            return literal(self);
        }
        let Some(middle) = find_from(src, "](", i + 1) else {
            self.no_masked_link = true;
            return literal(self);
        };
        let label = &src[i + 1..middle];
        let after = &src[middle + 2..];
        let Some(close) = after.find(|c: char| c == ')' || c.is_whitespace()) else {
            return literal(self);
        };
        let url = after[..close].trim_matches(['<', '>']);
        let is_link = (url.starts_with("https://") && url.len() > 8)
            || (url.starts_with("http://") && url.len() > 7);
        if !after[close..].starts_with(')')
            || !is_link
            || label.is_empty()
            || label.len() > 1000
            || label.contains(['[', ']', '\n'])
        {
            return literal(self);
        }
        let mut text = Vec::new();
        inline(label, &mut text);
        self.current().push(Node::MaskedLink {
            text,
            url: url.to_owned(),
        });
        middle + 2 + close + 1
    }

    /// `@everyone` and `@here`.
    fn everyone(&mut self, i: usize) -> usize {
        let rest = &self.src[i..];
        for (word, here) in [("@everyone", false), ("@here", true)] {
            if rest.starts_with(word) {
                self.current().push(Node::Everyone(here));
                return i + word.len();
            }
        }
        self.text("@");
        i + 1
    }

    /// Handles `~~` and `||`, which open when closed and close when open.
    fn paired(&mut self, i: usize, byte: u8, delim: Delim) -> usize {
        if self.src.as_bytes().get(i + 1) != Some(&byte) {
            self.text(&self.src[i..i + 1]);
            return i + 1;
        }
        match self.open[delim as usize].last() {
            Some(&index) => self.close(index),
            None => self.open(delim),
        }
        i + 2
    }

    /// Handles a run of `*` or `_`, which may close and open several
    /// single- and double-character delimiters.
    fn emphasis_run(&mut self, i: usize, byte: u8, single: Delim, double: Delim) -> usize {
        let src = self.src;
        let run = src.as_bytes()[i..]
            .iter()
            .take_while(|b| **b == byte)
            .count();
        let end = i + run;
        let prev = src[..i].chars().next_back();
        let next = src[end..].chars().next();

        let mut can_open = next.is_some_and(|c| !c.is_whitespace());
        let mut can_close = prev.is_some_and(|c| !c.is_whitespace());
        if byte == b'_' {
            // Underscores inside words, as in snake_case, are not markup.
            can_open &= !prev.is_some_and(char::is_alphanumeric);
            can_close &= !next.is_some_and(char::is_alphanumeric);
        }

        let mut left = run;
        while left > 0 {
            let open_single = self.open[single as usize].last().copied();
            let open_double = self.open[double as usize].last().copied();
            let closing = if !can_close {
                None
            } else {
                match (open_single, open_double) {
                    (Some(s), Some(d)) if d > s && left >= 2 => Some((d, 2)),
                    (Some(s), _) => Some((s, 1)),
                    (None, Some(d)) if left >= 2 => Some((d, 2)),
                    _ => None,
                }
            };
            if let Some((index, width)) = closing {
                self.close(index);
                left -= width;
            } else if can_open && left >= 2 {
                self.open(double);
                left -= 2;
            } else if can_open {
                self.open(single);
                left -= 1;
            } else {
                self.text(&src[end - left..end]);
                left = 0;
            }
        }
        end
    }

    fn open(&mut self, delim: Delim) {
        self.open[delim as usize].push(self.frames.len());
        self.frames.push(Frame {
            delim,
            children: Vec::new(),
        });
    }

    /// Closes the frame at `index`. Frames opened after it were never closed,
    /// so their delimiters become literal text inside it.
    fn close(&mut self, index: usize) {
        for stack in &mut self.open {
            while stack.last().is_some_and(|open| *open >= index) {
                stack.pop();
            }
        }
        let unclosed: Vec<Frame> = self.frames.drain(index + 1..).collect();
        let Some(mut frame) = self.frames.pop() else {
            return;
        };
        for inner in unclosed {
            push_text(&mut frame.children, inner.delim.literal());
            for child in inner.children {
                push_node(&mut frame.children, child);
            }
        }
        if frame.children.is_empty() {
            let literal = frame.delim.literal();
            self.text(literal);
            self.text(literal);
        } else {
            let node = frame.delim.wrap(frame.children);
            self.current().push(node);
        }
    }
}

/// Decodes the inside of a `<...>` construct.
fn angle_node(inner: &str) -> Option<Node> {
    if let Some(rest) = inner.strip_prefix("@&") {
        return snowflake(rest).map(Node::RoleMention);
    }
    if let Some(rest) = inner.strip_prefix('@') {
        return snowflake(rest.strip_prefix('!').unwrap_or(rest)).map(Node::UserMention);
    }
    if let Some(rest) = inner.strip_prefix('#') {
        return snowflake(rest).map(Node::ChannelMention);
    }
    if let Some(rest) = inner.strip_prefix("a:") {
        return emoji(rest, true);
    }
    if let Some(rest) = inner.strip_prefix("t:") {
        let (seconds, style) = rest.split_once(':').unwrap_or((rest, "f"));
        let mut style_chars = style.chars();
        let style = style_chars.next().filter(|c| "tTdDfFR".contains(*c))?;
        if style_chars.next().is_some() || seconds.len() > 13 {
            return None;
        }
        return seconds
            .parse()
            .ok()
            .map(|seconds| Node::Timestamp { seconds, style });
    }
    if let Some(rest) = inner.strip_prefix(':') {
        return emoji(rest, false);
    }
    let scheme = if inner.starts_with("https://") {
        8
    } else if inner.starts_with("http://") {
        7
    } else {
        return None;
    };
    (inner.len() > scheme).then(|| Node::Link {
        url: inner.to_owned(),
    })
}

fn snowflake(s: &str) -> Option<Id> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok().map(Id)
}

fn emoji(rest: &str, animated: bool) -> Option<Node> {
    let (name, id) = rest.split_once(':')?;
    let valid_name = (2..=32).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !valid_name {
        return None;
    }
    Some(Node::Emoji {
        name: name.to_owned(),
        id: snowflake(id)?,
        animated,
    })
}
