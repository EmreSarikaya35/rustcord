//! Reading the filters typed into the search box: `from:`, `mentions:`,
//! `in:` and `has:`, in English or as the Turkish client names them.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    From,
    Mentions,
    In,
    Has,
}

/// Every way a filter may be written, longest first.
const KEYWORDS: &[(&str, Filter)] = &[
    ("şu kullanıcıdan:", Filter::From),
    ("şundan bahseden:", Filter::Mentions),
    ("şunu içeren:", Filter::Has),
    ("şu kanalda:", Filter::In),
    ("mentions:", Filter::Mentions),
    ("from:", Filter::From),
    ("has:", Filter::Has),
    ("in:", Filter::In),
];

/// What `has:` may ask for, as Discord names it and as people type it.
pub const HAS: &[(&str, &[&str])] = &[
    ("link", &["link", "bağlantı"]),
    ("embed", &["embed", "gömülü"]),
    ("file", &["file", "dosya"]),
    ("video", &["video"]),
    ("image", &["image", "resim", "görsel"]),
    ("sound", &["sound", "ses"]),
    ("sticker", &["sticker", "çıkartma"]),
];

/// The value Discord expects for a typed `has:` word.
pub fn has_value(word: &str) -> Option<&'static str> {
    let word = word.to_lowercase();
    HAS.iter()
        .find(|(_, names)| names.contains(&word.as_str()))
        .map(|(value, _)| *value)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    /// The words that are not filters.
    pub content: String,
    /// Each filter with its value, and the text it was written as.
    pub filters: Vec<(Filter, String, String)>,
}

/// The first keyword at or after `from` that starts a word.
fn next_keyword(text: &str, from: usize) -> Option<(usize, &'static str, Filter)> {
    let lower = text.to_lowercase();
    // Lowercasing may change byte lengths; fall back to no filters then.
    if lower.len() != text.len() {
        return None;
    }
    KEYWORDS
        .iter()
        .filter_map(|(keyword, filter)| {
            let mut search = from;
            while let Some(found) = lower[search..].find(keyword) {
                let at = search + found;
                let starts_word = at == 0
                    || lower[..at]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_whitespace);
                if starts_word {
                    return Some((at, *keyword, *filter));
                }
                search = at + keyword.len();
            }
            None
        })
        .min_by_key(|(at, keyword, _)| (*at, std::cmp::Reverse(keyword.len())))
}

/// Splits a search into its words and its filters.
pub fn parse(text: &str) -> Parsed {
    let mut parsed = Parsed::default();
    let mut rest = 0;
    let mut content = String::new();
    while let Some((at, keyword, filter)) = next_keyword(text, rest) {
        content.push_str(&text[rest..at]);
        let after = at + keyword.len();
        let value_start = after + (text[after..].len() - text[after..].trim_start().len());
        let value_len = text[value_start..]
            .find(char::is_whitespace)
            .unwrap_or(text.len() - value_start);
        let value = &text[value_start..value_start + value_len];
        rest = value_start + value_len;
        if value.is_empty() {
            continue;
        }
        parsed
            .filters
            .push((filter, value.to_owned(), text[at..rest].to_owned()));
    }
    content.push_str(&text[rest..]);
    parsed.content = content.split_whitespace().collect::<Vec<_>>().join(" ");
    parsed
}

/// What the box under the search field should offer for this text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The list of filters.
    Filters,
    /// Values for the filter being typed, narrowed by what follows it.
    Values {
        filter: Filter,
        partial: String,
    },
    Nothing,
}

pub fn stage(text: &str) -> Stage {
    if text.trim().is_empty() {
        return Stage::Filters;
    }
    // The last keyword, if nothing but one unfinished word follows it.
    let mut last = None;
    let mut from = 0;
    while let Some((at, keyword, filter)) = next_keyword(text, from) {
        from = at + keyword.len();
        last = Some((from, filter));
    }
    match last {
        Some((after, filter)) => {
            let tail = text[after..].trim_start();
            if tail.contains(char::is_whitespace) {
                Stage::Nothing
            } else {
                Stage::Values {
                    filter,
                    partial: tail.to_lowercase(),
                }
            }
        }
        None => Stage::Nothing,
    }
}

/// The text with the value being typed replaced by a chosen one.
pub fn complete(text: &str, value: &str) -> String {
    let mut last = None;
    let mut from = 0;
    while let Some((at, keyword, _)) = next_keyword(text, from) {
        from = at + keyword.len();
        last = Some(from);
    }
    match last {
        Some(after) => format!("{} {value} ", &text[..after]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_filters_are_told_apart() {
        let parsed = parse("borrow from:linus checker has: link in:general");
        assert_eq!(parsed.content, "borrow checker");
        assert_eq!(
            parsed.filters,
            vec![
                (Filter::From, "linus".to_owned(), "from:linus".to_owned()),
                (Filter::Has, "link".to_owned(), "has: link".to_owned()),
                (Filter::In, "general".to_owned(), "in:general".to_owned()),
            ]
        );
    }

    #[test]
    fn a_keyword_inside_a_word_is_text() {
        let parsed = parse("fn main: plugin:x");
        assert_eq!(parsed.content, "fn main: plugin:x");
        assert!(parsed.filters.is_empty());
    }

    #[test]
    fn turkish_names_work() {
        let parsed = parse("şunu içeren: bağlantı şundan bahseden: ada");
        assert_eq!(parsed.filters[0].0, Filter::Has);
        assert_eq!(has_value(&parsed.filters[0].1), Some("link"));
        assert_eq!(parsed.filters[1].0, Filter::Mentions);
        assert_eq!(parsed.filters[1].1, "ada");
    }

    #[test]
    fn the_box_follows_the_typing() {
        assert_eq!(stage("  "), Stage::Filters);
        assert_eq!(stage("hello"), Stage::Nothing);
        assert_eq!(
            stage("hello from: li"),
            Stage::Values {
                filter: Filter::From,
                partial: "li".to_owned()
            }
        );
        assert_eq!(stage("from: linus "), Stage::Nothing);
        assert_eq!(complete("hello from: li", "linus"), "hello from: linus ");
    }
}
