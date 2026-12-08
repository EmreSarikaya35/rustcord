//! Plugins. Three are built in and written in Rust; the rest are scripts
//! the user installs, one `.rhai` file each, kept in the `plugins` folder
//! next to the settings. Every plugin starts switched off.
//!
//! A script runs inside a sandbox: it has no access to files, the network,
//! the account's token or other programs, and each call is cut off after a
//! fixed amount of work so a script cannot freeze the app. What a script
//! may do is listed in `docs/plugins.md`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rhai::{AST, CallFnOptions, Dynamic, Engine, Map, Scope};
use rustcord_proto::Id;

use crate::i18n::t;

/// A plugin that ships with the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    MessageLogger,
    ShowHiddenChannels,
    FakeNitro,
}

impl Builtin {
    pub const ALL: [Self; 3] = [
        Self::MessageLogger,
        Self::ShowHiddenChannels,
        Self::FakeNitro,
    ];

    /// The name the plugin is saved under in the settings.
    pub fn key(self) -> &'static str {
        match self {
            Self::MessageLogger => "builtin:message-logger",
            Self::ShowHiddenChannels => "builtin:show-hidden-channels",
            Self::FakeNitro => "builtin:fake-nitro",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::MessageLogger => "MessageLogger",
            Self::ShowHiddenChannels => "ShowHiddenChannels",
            Self::FakeNitro => "FakeNitro",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::MessageLogger => t(
                "Keeps deleted messages on screen in red and shows what edited messages said before. Only while the app is open; nothing is saved.",
            ),
            Self::ShowHiddenChannels => t(
                "Lists the channels you have no permission to see, with a lock. You still cannot read their messages.",
            ),
            Self::FakeNitro => t(
                "Sends emoji you could only use with Nitro (animated, or from another server) as a picture link, and opens 1080p, 1440p, source resolution and 60 FPS for screen sharing.",
            ),
        }
    }

    /// What switching it on means for the account, if anything.
    pub fn risk(self) -> Option<&'static str> {
        match self {
            // Both only change what this app shows.
            Self::MessageLogger | Self::ShowHiddenChannels => None,
            Self::FakeNitro => Some(t(
                "Raises the risk for your account: it uses things Discord sells with Nitro, and Discord can see that.",
            )),
        }
    }
}

/// The key a script is saved under in the settings.
pub fn script_key(file: &str) -> String {
    format!("script:{file}")
}

/// Rewrites custom emoji the account may not use without Nitro into links
/// to their pictures, which Discord shows as a small image. `free` tells
/// whether an emoji (id, animated) can be sent as it is.
pub fn fake_nitro(content: &str, cdn: &str, free: impl Fn(Id, bool) -> bool) -> String {
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        match custom_emoji(tail) {
            Some((len, animated, name, id)) if !free(id, animated) => {
                let kind = if animated { "gif" } else { "webp" };
                // A link glued to a word would not be recognised.
                if !out.is_empty() && !out.ends_with(char::is_whitespace) {
                    out.push(' ');
                }
                out.push_str(&format!("{cdn}/emojis/{id}.{kind}?size=48&name={name}"));
                rest = &tail[len..];
                if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                    out.push(' ');
                }
            }
            _ => {
                out.push('<');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Reads `<:name:id>` or `<a:name:id>` at the start of the text: its
/// length, whether it is animated, its name and its id.
fn custom_emoji(text: &str) -> Option<(usize, bool, &str, Id)> {
    let end = text.find('>')?;
    let inner = &text[1..end];
    let (animated, inner) = match inner.strip_prefix("a:") {
        Some(inner) => (true, inner),
        None => (false, inner.strip_prefix(':')?),
    };
    let (name, id) = inner.split_once(':')?;
    let valid = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    let id: u64 = id.parse().ok()?;
    valid.then_some((end + 1, animated, name, Id(id)))
}

// ----- Scripts -----

/// Most work one call into a script may do before it is cut off.
const MAX_OPERATIONS: u64 = 200_000;
/// The largest script file that is loaded.
const MAX_SCRIPT_BYTES: u64 = 256 * 1024;
/// Most values one script may keep with `set`.
const MAX_KEPT_VALUES: usize = 256;

/// Something a script asked the app to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Show a line of text above the composer.
    Notice(String),
    /// Write a line to the log file.
    Log(String),
}

/// What scripts share with the functions the app gives them.
#[derive(Default)]
struct Shared {
    /// The file of the script that is running.
    current: String,
    requests: Vec<Request>,
    /// What each script kept with `set`, by script file.
    kept: HashMap<String, HashMap<String, Dynamic>>,
}

/// An installed script.
pub struct Script {
    /// The file name inside the plugins folder; this identifies the script.
    pub file: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub about: String,
    pub enabled: bool,
    /// Why the script could not be loaded or was stopped.
    pub error: Option<String>,
    ast: Option<AST>,
    on_send: bool,
    on_message: bool,
}

/// A message as scripts see it.
pub struct MessageInfo<'a> {
    pub id: Id,
    pub channel: Id,
    pub guild: Option<Id>,
    pub author: &'a str,
    pub author_id: Id,
    pub content: &'a str,
    pub own: bool,
}

/// The installed scripts and the engine that runs them.
pub struct Scripts {
    engine: Engine,
    dir: Option<PathBuf>,
    list: Vec<Script>,
    shared: Arc<Mutex<Shared>>,
}

impl Scripts {
    /// Loads every script in the folder. `enabled` holds the settings keys
    /// of the plugins that are switched on.
    pub fn load(dir: Option<PathBuf>, enabled: &BTreeSet<String>) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let mut scripts = Self {
            engine: engine(&shared),
            dir,
            list: Vec::new(),
            shared,
        };
        let mut files: Vec<PathBuf> = scripts
            .dir
            .as_deref()
            .and_then(|dir| std::fs::read_dir(dir).ok())
            .into_iter()
            .flatten()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| path.extension().is_some_and(|e| e == "rhai"))
            .collect();
        files.sort();
        for path in files {
            if let Some(mut script) = scripts.read(&path) {
                script.enabled = enabled.contains(&script_key(&script.file));
                scripts.list.push(script);
            }
        }
        scripts
    }

    pub fn list(&self) -> &[Script] {
        &self.list
    }

    #[cfg(test)]
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    fn read(&self, path: &Path) -> Option<Script> {
        let file = path.file_name()?.to_str()?.to_owned();
        let mut script = Script {
            name: file.trim_end_matches(".rhai").to_owned(),
            file,
            author: String::new(),
            version: String::new(),
            about: String::new(),
            enabled: false,
            error: None,
            ast: None,
            on_send: false,
            on_message: false,
        };
        let too_big = std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_SCRIPT_BYTES);
        let source = match std::fs::read_to_string(path) {
            _ if too_big => {
                script.error = Some(t("The file is too large.").to_owned());
                return Some(script);
            }
            Ok(source) => source,
            Err(error) => {
                script.error = Some(error.to_string());
                return Some(script);
            }
        };
        for line in source.lines() {
            let Some(line) = line.trim().strip_prefix("//") else {
                break;
            };
            let Some((key, value)) = line
                .trim()
                .strip_prefix('@')
                .and_then(|l| l.split_once(' '))
            else {
                continue;
            };
            let value: String = value.trim().chars().take(300).collect();
            match key {
                "name" => script.name = value,
                "author" => script.author = value,
                "version" => script.version = value,
                "description" => script.about = value,
                _ => {}
            }
        }
        match self.engine.compile(&source) {
            Ok(ast) => {
                script.on_send = ast.iter_functions().any(|f| f.name == "on_send");
                script.on_message = ast.iter_functions().any(|f| f.name == "on_message");
                script.ast = Some(ast);
            }
            Err(error) => script.error = Some(error.to_string()),
        }
        Some(script)
    }

    /// Copies a script file into the plugins folder and loads it, switched
    /// off. A script of the same file name is replaced. Returns its file name.
    pub fn install(&mut self, from: &Path) -> Result<String, String> {
        let dir = self
            .dir
            .clone()
            .ok_or_else(|| t("There is no settings folder.").to_owned())?;
        if from.extension().is_none_or(|e| e != "rhai") {
            return Err(t("A plugin is a file ending in .rhai.").to_owned());
        }
        if std::fs::metadata(from).is_ok_and(|m| m.len() > MAX_SCRIPT_BYTES) {
            return Err(t("The file is too large.").to_owned());
        }
        let name = from
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| t("A plugin is a file ending in .rhai.").to_owned())?
            .to_owned();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let to = dir.join(&name);
        if from != to {
            std::fs::copy(from, &to).map_err(|e| e.to_string())?;
        }
        let script = self
            .read(&to)
            .ok_or_else(|| t("The file could not be read.").to_owned())?;
        self.forget(&name);
        self.list.push(script);
        self.list.sort_by(|a, b| a.file.cmp(&b.file));
        Ok(name)
    }

    fn forget(&mut self, file: &str) {
        self.list.retain(|s| s.file != file);
        if let Ok(mut shared) = self.shared.lock() {
            shared.kept.remove(file);
        }
    }

    /// Deletes a script from the plugins folder.
    pub fn remove(&mut self, file: &str) {
        // Only a plain file name is accepted, never a path.
        if let Some(dir) = &self.dir
            && self.list.iter().any(|s| s.file == file)
        {
            let _ = std::fs::remove_file(dir.join(file));
        }
        self.forget(file);
    }

    pub fn set_enabled(&mut self, file: &str, on: bool) {
        if let Some(script) = self.list.iter_mut().find(|s| s.file == file) {
            script.enabled = on;
        }
    }

    /// Runs one function of one script. A script that fails is stopped and
    /// keeps the reason, so a broken plugin costs one failed call only.
    fn call(&mut self, index: usize, function: &str, args: impl rhai::FuncArgs) -> Option<Dynamic> {
        let script = &mut self.list[index];
        let ast = script.ast.as_ref()?;
        if let Ok(mut shared) = self.shared.lock() {
            shared.current.clone_from(&script.file);
        }
        let options = CallFnOptions::new().eval_ast(true);
        match self.engine.call_fn_with_options::<Dynamic>(
            options,
            &mut Scope::new(),
            ast,
            function,
            args,
        ) {
            Ok(value) => Some(value),
            Err(error) => {
                script.error = Some(error.to_string());
                None
            }
        }
    }

    /// Passes a message that is about to be sent through every switched-on
    /// script. A script may return another text; an empty text means the
    /// message is not sent.
    pub fn on_send(&mut self, mut text: String, channel: Id, guild: Option<Id>) -> String {
        for index in 0..self.list.len() {
            let script = &self.list[index];
            if !script.enabled || !script.on_send || script.error.is_some() {
                continue;
            }
            let mut place = Map::new();
            place.insert("channel_id".into(), channel.to_string().into());
            place.insert(
                "guild_id".into(),
                guild.map_or(Dynamic::UNIT, |g| g.to_string().into()),
            );
            if let Some(value) = self.call(index, "on_send", (text.clone(), place))
                && let Ok(changed) = value.into_string()
            {
                text = changed;
                if text.is_empty() {
                    break;
                }
            }
        }
        text
    }

    /// Tells every switched-on script about a message that arrived.
    pub fn on_message(&mut self, message: &MessageInfo) {
        for index in 0..self.list.len() {
            let script = &self.list[index];
            if !script.enabled || !script.on_message || script.error.is_some() {
                continue;
            }
            let mut map = Map::new();
            map.insert("id".into(), message.id.to_string().into());
            map.insert("channel_id".into(), message.channel.to_string().into());
            map.insert(
                "guild_id".into(),
                message
                    .guild
                    .map_or(Dynamic::UNIT, |g| g.to_string().into()),
            );
            map.insert("author".into(), message.author.to_owned().into());
            map.insert("author_id".into(), message.author_id.to_string().into());
            map.insert("content".into(), message.content.to_owned().into());
            map.insert("own".into(), message.own.into());
            self.call(index, "on_message", (map,));
        }
    }

    /// Whether any switched-on script listens for arriving messages.
    pub fn wants_messages(&self) -> bool {
        self.list
            .iter()
            .any(|s| s.enabled && s.on_message && s.error.is_none())
    }

    /// What scripts asked for since the last call.
    pub fn take_requests(&mut self) -> Vec<Request> {
        self.shared
            .lock()
            .map(|mut shared| std::mem::take(&mut shared.requests))
            .unwrap_or_default()
    }
}

/// The engine scripts run in: no files, no modules, no `eval`, and limits
/// on work, depth and sizes.
fn engine(shared: &Arc<Mutex<Shared>>) -> Engine {
    let mut engine = Engine::new();
    engine.set_module_resolver(rhai::module_resolvers::DummyModuleResolver::new());
    engine.disable_symbol("eval");
    engine.set_max_operations(MAX_OPERATIONS);
    engine.set_max_call_levels(32);
    engine.set_max_expr_depths(64, 32);
    engine.set_max_string_size(64 * 1024);
    engine.set_max_array_size(10_000);
    engine.set_max_map_size(10_000);

    let ask = |shared: &Arc<Mutex<Shared>>, make: fn(String) -> Request| {
        let shared = shared.clone();
        move |text: &str| {
            if let Ok(mut shared) = shared.lock()
                && shared.requests.len() < 100
            {
                let line = format!(
                    "[{}] {}",
                    shared.current,
                    text.chars().take(500).collect::<String>()
                );
                shared.requests.push(make(line));
            }
        }
    };
    engine.register_fn("notice", {
        let shared = shared.clone();
        move |text: &str| {
            if let Ok(mut shared) = shared.lock()
                && shared.requests.len() < 100
            {
                shared
                    .requests
                    .push(Request::Notice(text.chars().take(500).collect()));
            }
        }
    });
    engine.register_fn("log", ask(shared, Request::Log));
    // `print` and `debug` would write to the terminal; they go to the log.
    engine.on_print(ask(shared, Request::Log));
    engine.on_debug({
        let log = ask(shared, Request::Log);
        move |text, _, _| log(text)
    });
    engine.register_fn("set", {
        let shared = shared.clone();
        move |key: &str, value: Dynamic| {
            if let Ok(mut shared) = shared.lock() {
                let current = shared.current.clone();
                let kept = shared.kept.entry(current).or_default();
                if kept.len() < MAX_KEPT_VALUES || kept.contains_key(key) {
                    kept.insert(key.to_owned(), value);
                }
            }
        }
    });
    engine.register_fn("get", {
        let shared = shared.clone();
        move |key: &str| -> Dynamic {
            shared
                .lock()
                .ok()
                .and_then(|shared| shared.kept.get(&shared.current)?.get(key).cloned())
                .unwrap_or(Dynamic::UNIT)
        }
    });
    engine
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_nitro_links_only_what_needs_nitro() {
        let cdn = "https://cdn.example";
        let free = |id: Id, animated: bool| id == Id(1) && !animated;
        assert_eq!(
            fake_nitro("hi <:ok:1> there", cdn, free),
            "hi <:ok:1> there"
        );
        assert_eq!(
            fake_nitro("hi <:far:2>", cdn, free),
            "hi https://cdn.example/emojis/2.webp?size=48&name=far"
        );
        assert_eq!(
            fake_nitro("a<a:dance:3>b", cdn, free),
            "a https://cdn.example/emojis/3.gif?size=48&name=dance b"
        );
        // Mentions, broken emoji and plain angle brackets stay as written.
        for text in [
            "<@12> <#34> 1 < 2 > 0",
            "<:bad name:5>",
            "<:x:notanumber>",
            "<",
            "<<:x",
        ] {
            assert_eq!(fake_nitro(text, cdn, free), text);
        }
    }

    fn scripts_with(files: &[(&str, &str)], name: &str) -> Scripts {
        let dir =
            std::env::temp_dir().join(format!("rustcord-plugins-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut enabled = BTreeSet::new();
        for (file, source) in files {
            std::fs::write(dir.join(file), source).unwrap();
            enabled.insert(script_key(file));
        }
        Scripts::load(Some(dir), &enabled)
    }

    #[test]
    fn a_script_changes_and_cancels_outgoing_messages() {
        let mut scripts = scripts_with(
            &[(
                "shout.rhai",
                "// @name Shout\n// @author me\n// @version 1.2\n// @description Upper case.\n\
                 fn on_send(text, place) {\n if text == \"/stop\" { notice(\"stopped\"); return \"\"; }\n text.to_upper()\n}",
            )],
            "send",
        );
        let script = &scripts.list()[0];
        assert_eq!(
            (
                script.name.as_str(),
                script.author.as_str(),
                script.version.as_str()
            ),
            ("Shout", "me", "1.2")
        );
        assert_eq!(scripts.on_send("hello".to_owned(), Id(1), None), "HELLO");
        assert_eq!(scripts.on_send("/stop".to_owned(), Id(1), Some(Id(2))), "");
        assert_eq!(
            scripts.take_requests(),
            [Request::Notice("stopped".to_owned())]
        );
        // Switched off, the script is not asked.
        scripts.set_enabled("shout.rhai", false);
        assert_eq!(scripts.on_send("hello".to_owned(), Id(1), None), "hello");
    }

    #[test]
    fn a_script_sees_messages_and_keeps_values() {
        let mut scripts = scripts_with(
            &[(
                "count.rhai",
                "fn on_message(m) {\n let n = get(\"n\");\n if n == () { n = 0; }\n n += 1;\n set(\"n\", n);\n \
                 if m.content.contains(\"ping\") && !m.own { notice(m.author + \" pinged, message \" + n); }\n}",
            )],
            "message",
        );
        assert!(scripts.wants_messages());
        let message = |content: &'static str| MessageInfo {
            id: Id(9),
            channel: Id(1),
            guild: None,
            author: "Ada",
            author_id: Id(2),
            content,
            own: false,
        };
        scripts.on_message(&message("hello"));
        scripts.on_message(&message("ping"));
        assert_eq!(
            scripts.take_requests(),
            [Request::Notice("Ada pinged, message 2".to_owned())]
        );
    }

    #[test]
    fn a_runaway_or_broken_script_is_stopped() {
        let mut scripts = scripts_with(
            &[
                ("a-loop.rhai", "fn on_send(text, place) { loop { } }"),
                (
                    "b-broken.rhai",
                    "fn on_send(text, place) { this is not code",
                ),
                (
                    "c-files.rhai",
                    "import \"other\" as o;\nfn on_send(text, place) { text + \"!\" }",
                ),
            ],
            "limits",
        );
        assert!(scripts.list()[1].error.is_some());
        // The endless loop is cut off, and loading another file is refused:
        // both scripts are stopped and the text goes on unchanged.
        assert_eq!(scripts.on_send("hi".to_owned(), Id(1), None), "hi");
        assert!(scripts.list().iter().all(|s| s.error.is_some()));
    }

    #[test]
    fn installing_takes_only_script_files_and_removing_deletes_them() {
        let mut scripts = scripts_with(&[], "install");
        let outside = std::env::temp_dir().join(format!("rustcord-outside-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(
            outside.join("hello.rhai"),
            "// @name Hello\nfn on_send(t, p) { t }",
        )
        .unwrap();
        std::fs::write(outside.join("notes.txt"), "x").unwrap();
        assert!(scripts.install(&outside.join("notes.txt")).is_err());
        assert_eq!(
            scripts.install(&outside.join("hello.rhai")).unwrap(),
            "hello.rhai"
        );
        let script = &scripts.list()[0];
        assert_eq!(script.name, "Hello");
        // A newly installed plugin starts switched off.
        assert!(!script.enabled);
        let kept = scripts.dir().unwrap().join("hello.rhai");
        assert!(kept.exists());
        scripts.remove("hello.rhai");
        assert!(scripts.list().is_empty() && !kept.exists());
    }
}

#[cfg(test)]
mod example_tests {
    use super::*;

    /// The plugins shipped as examples load and behave as their text says.
    #[test]
    fn the_example_plugins_work() {
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins");
        let dir =
            std::env::temp_dir().join(format!("rustcord-plugins-examples-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut scripts = Scripts::load(Some(dir), &BTreeSet::new());
        for file in ["shrug.rhai", "keyword-alert.rhai"] {
            scripts.install(&examples.join(file)).unwrap();
            scripts.set_enabled(file, true);
        }
        assert!(scripts.list().iter().all(|s| s.error.is_none()));
        assert_eq!(
            scripts.on_send("/shrug".to_owned(), Id(1), None),
            "¯\\_(ツ)_/¯"
        );
        assert_eq!(
            scripts.on_send("/shrug fine".to_owned(), Id(1), None),
            "fine ¯\\_(ツ)_/¯"
        );
        assert_eq!(
            scripts.on_send("/upper hello".to_owned(), Id(1), None),
            "HELLO"
        );
        assert_eq!(scripts.on_send("plain".to_owned(), Id(1), None), "plain");
        scripts.on_message(&MessageInfo {
            id: Id(1),
            channel: Id(1),
            guild: None,
            author: "Ada",
            author_id: Id(2),
            content: "The Release is out",
            own: false,
        });
        assert_eq!(
            scripts.take_requests(),
            [Request::Notice(
                "Ada mentioned \"release\" (1 so far)".to_owned()
            )]
        );
        assert!(scripts.list().iter().all(|s| s.error.is_none()));
    }
}
