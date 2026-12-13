//! The song playing on this computer, read from the players themselves,
//! with no account linked anywhere:
//!
//! - Apple Music: the Music app on macOS (AppleScript), the Apple Music app
//!   on Windows (the system media controls), Cider on Linux (MPRIS).
//! - YouTube Music: music.youtube.com open in Safari or a Chromium browser
//!   on macOS, the YouTube Music desktop app by th-ch (its API server, on
//!   every system; Linux also through MPRIS).
//!
//! Every read starts a small helper program or opens a local connection,
//! so it is done off the UI thread, every few seconds at most.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The separator the helper scripts put between fields; it never appears
/// in a title.
const SEP: char = '\u{1f}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    AppleMusic,
    YouTubeMusic,
}

impl Source {
    /// The name shown after "Listening to".
    pub fn name(self) -> &'static str {
        match self {
            Self::AppleMusic => "Apple Music",
            Self::YouTubeMusic => "YouTube Music",
        }
    }
}

/// A song that is playing right now.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub source: Source,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// The length of the song and how far it is, in seconds, when known.
    pub duration: Option<f64>,
    pub position: Option<f64>,
}

/// Which players to look at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub apple_music: bool,
    pub youtube_music: bool,
}

impl Wanted {
    pub fn any(self) -> bool {
        self.apple_music || self.youtube_music
    }

    fn allows(self, source: Source) -> bool {
        match source {
            Source::AppleMusic => self.apple_music,
            Source::YouTubeMusic => self.youtube_music,
        }
    }
}

/// How long to wait between two looks. Starting PowerShell costs more
/// than AppleScript or playerctl, so Windows looks less often.
pub const INTERVAL: Duration = if cfg!(windows) {
    Duration::from_secs(15)
} else {
    Duration::from_secs(8)
};

/// The song playing now in one of the wanted players, Apple Music first.
/// Paused players are left out. Blocks for as long as the helpers run.
pub fn current(wanted: Wanted) -> Option<Track> {
    if !wanted.any() {
        return None;
    }
    let mut found = platform::playing(wanted);
    if wanted.youtube_music
        && !found.iter().any(|t| t.source == Source::YouTubeMusic)
        && let Some(track) = youtube_music_app()
    {
        found.push(track);
    }
    found.retain(|track| wanted.allows(track.source) && !track.title.trim().is_empty());
    found.sort_by_key(|track| track.source != Source::AppleMusic);
    found.into_iter().next()
}

/// The YouTube Music desktop app by th-ch ("Pear") answers on this port
/// when its "API Server" plugin is on with authorization set to none.
const YT_APP_PORT: u16 = 26538;

fn youtube_music_app() -> Option<Track> {
    let address = SocketAddr::from(([127, 0, 0, 1], YT_APP_PORT));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(250)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .ok()?;
    stream
        .write_all(
            b"GET /api/v1/song HTTP/1.0\r\nHost: 127.0.0.1\r\nAccept: application/json\r\n\r\n",
        )
        .ok()?;
    let mut response = Vec::new();
    stream.take(256 * 1024).read_to_end(&mut response).ok()?;
    parse_youtube_music_app(&String::from_utf8_lossy(&response))
}

/// Reads the app's answer: an HTTP response with the song as JSON.
fn parse_youtube_music_app(response: &str) -> Option<Track> {
    let (head, body) = response.split_once("\r\n\r\n")?;
    let status = head.lines().next()?;
    if !status
        .split_whitespace()
        .nth(1)
        .is_some_and(|code| code == "200")
    {
        return None;
    }
    let song: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    if song["isPaused"].as_bool().unwrap_or(false) {
        return None;
    }
    let text = |key: &str| {
        song[key]
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    Some(Track {
        source: Source::YouTubeMusic,
        title: text("title")?,
        artist: text("artist"),
        album: text("album"),
        duration: song["songDuration"].as_f64().filter(|d| *d > 0.0),
        position: song["elapsedSeconds"].as_f64(),
    })
}

/// Runs a helper program and returns what it printed, or nothing when it
/// failed or is missing.
fn run(program: &str, args: &[&str], input: Option<&str>) -> Option<String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window flashing up every few seconds.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().ok()?;
    if let Some(input) = input
        && let Some(mut stdin) = child.stdin.take()
    {
        stdin.write_all(input.as_bytes()).ok()?;
    }
    let output = child.wait_with_output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Splits one helper line into its fields.
fn fields(line: &str) -> Vec<&str> {
    line.trim_end_matches(['\r', '\n']).split(SEP).collect()
}

fn non_empty(text: Option<&&str>) -> Option<String> {
    text.map(|text| text.trim())
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn seconds(text: Option<&&str>) -> Option<f64> {
    text?
        .trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0)
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
/// What a YouTube Music tab title says: "Song - YouTube Music", or only
/// "YouTube Music" when nothing plays.
fn title_from_tab(title: &str) -> Option<String> {
    let title = title.trim();
    let song = title
        .strip_suffix("- YouTube Music")
        .or_else(|| title.strip_suffix("– YouTube Music"))
        .unwrap_or(title)
        .trim();
    (!song.is_empty() && song != "YouTube Music").then(|| song.to_owned())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
/// Reads a line printed for a browser tab: its title, then what the page
/// itself reported, when the browser let the script ask.
fn parse_tab(line: &str) -> Option<(Track, Option<bool>)> {
    let parts = fields(line);
    let tab_title = parts.first()?;
    // The page's own media session: title, artist, album, length,
    // position, paused.
    if parts.len() >= 7
        && let Some(title) = non_empty(parts.get(1))
    {
        let paused = parts.get(6).map(|p| p.trim() == "1");
        return Some((
            Track {
                source: Source::YouTubeMusic,
                title,
                artist: non_empty(parts.get(2)),
                album: non_empty(parts.get(3)),
                duration: seconds(parts.get(4)).filter(|d| *d > 0.0),
                position: seconds(parts.get(5)),
            },
            paused,
        ));
    }
    let title = title_from_tab(tab_title)?;
    Some((
        Track {
            source: Source::YouTubeMusic,
            title,
            artist: None,
            album: None,
            duration: None,
            position: None,
        },
        None,
    ))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
/// Picks the tab to show: one known to play, else one that may play.
fn pick_tab(tabs: Vec<(Track, Option<bool>)>) -> Option<Track> {
    let mut maybe = None;
    for (track, paused) in tabs {
        match paused {
            Some(false) => return Some(track),
            Some(true) => {}
            None => {
                maybe.get_or_insert(track);
            }
        }
    }
    maybe
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    /// Chromium browsers that answer AppleScript like Chrome does.
    const CHROMIUM: [&str; 7] = [
        "Google Chrome",
        "Brave Browser",
        "Microsoft Edge",
        "Arc",
        "Vivaldi",
        "Chromium",
        "Opera",
    ];

    /// Reads the page's media session. Only works when the browser allows
    /// JavaScript from Apple Events; the tab title is used otherwise.
    const PAGE_SCRIPT: &str = "(function(){var m=navigator.mediaSession&&navigator.mediaSession.metadata;var v=document.querySelector('video');var s=String.fromCharCode(31);return [m?m.title:'',m?m.artist:'',m?m.album:'',v?Math.round(v.duration||0):0,v?Math.round(v.currentTime||0):0,v&&!v.paused?0:1].join(s);})()";

    pub fn playing(wanted: Wanted) -> Vec<Track> {
        // The process list is read first: AppleScript would start a player
        // that is not running, and ask where an app that is missing is.
        let Some(processes) = run("/bin/ps", &["-axco", "command"], None) else {
            return Vec::new();
        };
        let running = |name: &str| processes.lines().any(|line| line.trim() == name);
        let mut found = Vec::new();
        if wanted.apple_music && running("Music") {
            found.extend(music_app());
        }
        if wanted.youtube_music {
            let mut tabs = Vec::new();
            if running("Safari") {
                tabs.extend(safari_tabs());
            }
            for browser in CHROMIUM {
                if running(browser) {
                    tabs.extend(chromium_tabs(browser));
                }
            }
            found.extend(pick_tab(tabs));
        }
        found
    }

    fn osascript(script: &str) -> Option<String> {
        run("/usr/bin/osascript", &["-"], Some(script))
    }

    fn music_app() -> Option<Track> {
        let script = r#"
set s to character id 31
tell application "Music"
    if player state is not playing then return ""
    set t to current track
    set d to ""
    try
        set d to ((duration of t) as integer) as text
    end try
    set p to ""
    try
        set p to ((player position) as integer) as text
    end try
    return (name of t) & s & (artist of t) & s & (album of t) & s & d & s & p
end tell"#;
        let output = osascript(script)?;
        let parts = fields(&output);
        Some(Track {
            source: Source::AppleMusic,
            title: non_empty(parts.first())?,
            artist: non_empty(parts.get(1)),
            album: non_empty(parts.get(2)),
            duration: seconds(parts.get(3)).filter(|d| *d > 0.0),
            position: seconds(parts.get(4)),
        })
    }

    fn quoted(script: &str) -> String {
        script.replace('\\', "\\\\").replace('"', "\\\"")
    }

    fn chromium_tabs(browser: &str) -> Vec<(Track, Option<bool>)> {
        let script = format!(
            r#"
set s to character id 31
set out to ""
tell application "{browser}"
    repeat with w in windows
        repeat with t in tabs of w
            if (URL of t) contains "music.youtube.com" then
                set info to ""
                try
                    set info to execute t javascript "{page}"
                end try
                set out to out & (title of t) & s & info & linefeed
            end if
        end repeat
    end repeat
end tell
return out"#,
            page = quoted(PAGE_SCRIPT)
        );
        osascript(&script)
            .map(|out| out.lines().filter_map(parse_tab).collect())
            .unwrap_or_default()
    }

    fn safari_tabs() -> Vec<(Track, Option<bool>)> {
        let script = format!(
            r#"
set s to character id 31
set out to ""
tell application "Safari"
    repeat with w in windows
        repeat with t in tabs of w
            if (URL of t) contains "music.youtube.com" then
                set info to ""
                try
                    set info to do JavaScript "{page}" in t
                end try
                set out to out & (name of t) & s & info & linefeed
            end if
        end repeat
    end repeat
end tell
return out"#,
            page = quoted(PAGE_SCRIPT)
        );
        osascript(&script)
            .map(|out| out.lines().filter_map(parse_tab).collect())
            .unwrap_or_default()
    }
}

#[cfg(windows)]
mod platform {
    use super::*;

    /// Asks the system media controls, which every modern player feeds,
    /// for the sessions that are playing.
    const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($op, $type) { $t = $asTask.MakeGenericMethod($type).Invoke($null, @($op)); $t.Wait(-1) | Out-Null; $t.Result }
$null = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType = WindowsRuntime]
$manager = Await ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]::RequestAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager])
$s = [char]31
foreach ($session in $manager.GetSessions()) {
    if ($session.GetPlaybackInfo().PlaybackStatus -ne 'Playing') { continue }
    $info = Await ($session.TryGetMediaPropertiesAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties])
    $time = $session.GetTimelineProperties()
    [Console]::Out.WriteLine($session.SourceAppUserModelId + $s + $info.Title + $s + $info.Artist + $s + $info.AlbumTitle + $s + [int]$time.EndTime.TotalSeconds + $s + [int]$time.Position.TotalSeconds)
}
"#;

    pub fn playing(_wanted: Wanted) -> Vec<Track> {
        let Some(output) = run(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-Command", "-"],
            Some(SCRIPT),
        ) else {
            return Vec::new();
        };
        output.lines().filter_map(parse_session).collect()
    }

    /// Which player a media session belongs to, by the id of its app.
    /// Browsers are left out: their sessions do not say which site plays.
    fn source(app: &str) -> Option<Source> {
        let app = app.to_ascii_lowercase();
        if app.contains("applemusic") || app.contains("apple music") || app.contains("itunes") {
            Some(Source::AppleMusic)
        } else if app.contains("youtube-music")
            || app.contains("youtubemusic")
            || app.contains("ytmusic")
            || app.contains("pear")
        {
            Some(Source::YouTubeMusic)
        } else {
            None
        }
    }

    fn parse_session(line: &str) -> Option<Track> {
        let parts = fields(line);
        Some(Track {
            source: source(parts.first()?)?,
            title: non_empty(parts.get(1))?,
            artist: non_empty(parts.get(2)),
            album: non_empty(parts.get(3)),
            duration: seconds(parts.get(4)).filter(|d| *d > 0.0),
            position: seconds(parts.get(5)),
        })
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use super::*;

    /// Asks every MPRIS player through playerctl, when it is installed.
    pub fn playing(_wanted: Wanted) -> Vec<Track> {
        let Some(players) = run("playerctl", &["--list-all"], None) else {
            return Vec::new();
        };
        let format = [
            "{{status}}",
            "{{xesam:title}}",
            "{{xesam:artist}}",
            "{{xesam:album}}",
            "{{mpris:length}}",
            "{{position}}",
            "{{xesam:url}}",
        ]
        .join(&SEP.to_string());
        players
            .lines()
            .map(str::trim)
            .filter(|player| !player.is_empty())
            .filter_map(|player| {
                let line = run(
                    "playerctl",
                    &["--player", player, "metadata", "--format", &format],
                    None,
                )?;
                parse_player(player, &line)
            })
            .collect()
    }

    /// Which service a player plays, by its name or the address it plays.
    fn source(player: &str, url: &str) -> Option<Source> {
        let player = player.to_ascii_lowercase();
        if url.contains("music.youtube.com")
            || player.contains("youtube")
            || player.contains("ytmusic")
            || player.contains("pear")
        {
            Some(Source::YouTubeMusic)
        } else if player.contains("cider") || player.contains("applemusic") {
            Some(Source::AppleMusic)
        } else {
            None
        }
    }

    pub(super) fn parse_player(player: &str, line: &str) -> Option<Track> {
        let parts = fields(line);
        if parts.first()?.trim() != "Playing" {
            return None;
        }
        let micros = |index: usize| seconds(parts.get(index)).map(|us| us / 1_000_000.0);
        Some(Track {
            source: source(player, parts.get(6).copied().unwrap_or_default())?,
            title: non_empty(parts.get(1))?,
            artist: non_empty(parts.get(2)),
            album: non_empty(parts.get(3)),
            duration: micros(4).filter(|d| *d > 0.0),
            position: micros(5),
        })
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    use super::*;

    pub fn playing(_wanted: Wanted) -> Vec<Track> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_youtube_music_app() {
        let response = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\r\n\
            {\"title\":\"Blinding Lights\",\"artist\":\"The Weeknd\",\"album\":\"After Hours\",\
            \"songDuration\":200,\"elapsedSeconds\":63,\"isPaused\":false}";
        let track = parse_youtube_music_app(response).unwrap();
        assert_eq!(track.source, Source::YouTubeMusic);
        assert_eq!(track.title, "Blinding Lights");
        assert_eq!(track.artist.as_deref(), Some("The Weeknd"));
        assert_eq!(track.duration, Some(200.0));
        assert_eq!(track.position, Some(63.0));

        let paused = response.replace("\"isPaused\":false", "\"isPaused\":true");
        assert_eq!(parse_youtube_music_app(&paused), None);
        let refused = response.replace("200 OK", "401 Unauthorized");
        assert_eq!(parse_youtube_music_app(&refused), None);
    }

    #[test]
    fn reads_a_browser_tab() {
        let s = SEP;
        // With the page's own report.
        let line = format!("Song - YouTube Music{s}Song{s}Artist{s}Album{s}215{s}12{s}0");
        let (track, paused) = parse_tab(&line).unwrap();
        assert_eq!(track.title, "Song");
        assert_eq!(track.artist.as_deref(), Some("Artist"));
        assert_eq!(track.duration, Some(215.0));
        assert_eq!(paused, Some(false));
        // Only the title, when the browser does not run scripts.
        let (track, paused) = parse_tab(&format!("Song - YouTube Music{s}")).unwrap();
        assert_eq!(track.title, "Song");
        assert_eq!(track.artist, None);
        assert_eq!(paused, None);
        assert!(parse_tab(&format!("YouTube Music{s}")).is_none());
    }

    #[test]
    fn a_playing_tab_wins_over_a_paused_one() {
        let s = SEP;
        let paused = parse_tab(&format!("A{s}A{s}X{s}{s}100{s}1{s}1")).unwrap();
        let unknown = parse_tab(&format!("B - YouTube Music{s}")).unwrap();
        let playing = parse_tab(&format!("C{s}C{s}Y{s}{s}100{s}1{s}0")).unwrap();
        let picked = pick_tab(vec![paused.clone(), unknown.clone(), playing]).unwrap();
        assert_eq!(picked.title, "C");
        assert_eq!(pick_tab(vec![paused.clone(), unknown]).unwrap().title, "B");
        assert_eq!(pick_tab(vec![paused]), None);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn reads_an_mpris_player() {
        let s = SEP;
        let line = format!(
            "Playing{s}Song{s}Artist{s}Album{s}200000000{s}5000000{s}https://music.youtube.com/watch?v=x"
        );
        let track = platform::parse_player("chromium.instance42", &line).unwrap();
        assert_eq!(track.source, Source::YouTubeMusic);
        assert_eq!(track.duration, Some(200.0));
        assert_eq!(track.position, Some(5.0));
        let cider = format!("Playing{s}Song{s}Artist{s}{s}{s}{s}");
        assert_eq!(
            platform::parse_player("cider", &cider).unwrap().source,
            Source::AppleMusic
        );
        assert!(platform::parse_player("vlc", &cider).is_none());
        let paused = line.replacen("Playing", "Paused", 1);
        assert!(platform::parse_player("chromium", &paused).is_none());
    }
}
