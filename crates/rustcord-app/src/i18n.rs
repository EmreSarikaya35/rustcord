//! The language of the interface.
//!
//! The source holds the English text. `t` looks a text up in the table of
//! the language in use and falls back on the English it was given, so a
//! missing translation shows English, never nothing.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

/// A language the interface can be shown in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    English,
    Turkish,
}

/// What the settings say about the language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LangChoice {
    /// The language of the system, where rustcord speaks it.
    #[default]
    Auto,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "tr")]
    Turkish,
}

impl LangChoice {
    pub const ALL: [Self; 3] = [Self::Auto, Self::English, Self::Turkish];

    /// The name of the choice, a language in its own words.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => t("System language"),
            Self::English => "English",
            Self::Turkish => "Türkçe",
        }
    }

    pub fn lang(self) -> Lang {
        match self {
            Self::Auto => {
                sys_locale::get_locale().map_or(Lang::English, |locale| lang_of_locale(&locale))
            }
            Self::English => Lang::English,
            Self::Turkish => Lang::Turkish,
        }
    }
}

/// The language for a locale such as `tr-TR` or `tr_TR.UTF-8`.
pub fn lang_of_locale(locale: &str) -> Lang {
    let code = locale
        .split(['-', '_', '.', '@'])
        .next()
        .unwrap_or_default();
    if code.eq_ignore_ascii_case("tr") {
        Lang::Turkish
    } else {
        Lang::English
    }
}

static LANG: AtomicU8 = AtomicU8::new(0);

/// Shows the interface in this language from now on.
pub fn set_lang(lang: Lang) {
    LANG.store(lang as u8, Ordering::Relaxed);
}

pub fn lang() -> Lang {
    if LANG.load(Ordering::Relaxed) == Lang::Turkish as u8 {
        Lang::Turkish
    } else {
        Lang::English
    }
}

const TURKISH: &str = include_str!("lang/tr.tsv");

fn turkish() -> &'static HashMap<&'static str, &'static str> {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| parse(TURKISH))
}

/// A table of a line per text: the English, a tab, the translation.
fn parse(table: &'static str) -> HashMap<&'static str, &'static str> {
    table
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .collect()
}

/// The text in the language in use.
pub fn t(english: &'static str) -> &'static str {
    match lang() {
        Lang::English => english,
        Lang::Turkish => turkish().get(english).copied().unwrap_or(english),
    }
}

/// Marks a text in a constant table as one to translate. The table's
/// reader passes it to `t`.
pub const fn tk(english: &'static str) -> &'static str {
    english
}

/// One line on what someone is doing, as shown under their name.
pub fn activity(activity: &rustcord_proto::model::Activity) -> String {
    let name = &activity.name;
    match activity.kind {
        0 => fill(t("Playing {name}"), &[("name", name)]),
        1 => fill(
            t("Streaming {name}"),
            &[("name", &activity.details.as_deref().unwrap_or(name))],
        ),
        2 => fill(t("Listening to {name}"), &[("name", name)]),
        3 => fill(t("Watching {name}"), &[("name", name)]),
        5 => fill(t("Competing in {name}"), &[("name", name)]),
        _ => activity.summary(),
    }
}

/// Puts values into the `{name}` places of a translated text. Languages
/// order their words differently, which is why the places have names.
pub fn fill(template: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut text = template.to_owned();
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), &value.to_string());
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_follows_the_locale_of_the_system() {
        assert_eq!(lang_of_locale("tr-TR"), Lang::Turkish);
        assert_eq!(lang_of_locale("tr_TR.UTF-8"), Lang::Turkish);
        assert_eq!(lang_of_locale("TR"), Lang::Turkish);
        assert_eq!(lang_of_locale("en-US"), Lang::English);
        assert_eq!(lang_of_locale("de-DE"), Lang::English);
        assert_eq!(lang_of_locale("tk-TM"), Lang::English);
        assert_eq!(lang_of_locale(""), Lang::English);
    }

    #[test]
    fn values_go_into_their_named_places() {
        assert_eq!(
            fill("{b} then {a}", &[("a", &1), ("b", &"two")]),
            "two then 1"
        );
    }

    /// Every text the source passes to `t` has a Turkish line, with the
    /// same places in it.
    #[test]
    fn every_text_is_translated() {
        let table = parse(TURKISH);
        let mut missing = Vec::new();
        let mut stack = vec![std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src"
        ))];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let source = std::fs::read_to_string(&path).unwrap();
                    for text in texts(&source) {
                        match table.get(text.as_str()) {
                            None => missing.push(text),
                            Some(turkish) => {
                                assert_eq!(places(&text), places(turkish), "places of {text:?}")
                            }
                        }
                    }
                }
            }
        }
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "not translated: {missing:#?}");
    }

    /// The `{name}` places of a text, sorted.
    fn places(text: &str) -> Vec<&str> {
        let mut places: Vec<&str> = text
            .split('{')
            .skip(1)
            .filter_map(|rest| rest.split_once('}').map(|(name, _)| name))
            .collect();
        places.sort_unstable();
        places
    }

    /// The literals handed to `t(` in a source file.
    fn texts(source: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut rest = source;
        while let Some(at) = rest.find('(') {
            // The name of the function the literal is handed to.
            let name: String = rest[..at]
                .chars()
                .rev()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            rest = &rest[at + 1..];
            if name != "t" && name != "kt" {
                continue;
            }
            let Some(literal) = rest.trim_start().strip_prefix('"') else {
                continue;
            };
            let mut text = String::new();
            let mut chars = literal.chars();
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => match chars.next() {
                        Some('\n') => {
                            // A line continuation swallows the indentation.
                            let tail = chars.as_str().trim_start();
                            chars = tail.chars();
                        }
                        Some('n') => text.push('\n'),
                        Some(other) => text.push(other),
                        None => break,
                    },
                    c => text.push(c),
                }
            }
            found.push(text);
        }
        found
    }
}
