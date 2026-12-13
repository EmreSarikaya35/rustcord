//! "Listening to": the song card on profiles (Spotify, and the songs this
//! client shares), and sharing what Apple Music or YouTube Music plays on
//! this computer, without linking any account.

use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, FontWeight, div, px};
use rustcord_proto::Id;
use rustcord_proto::gateway::Listening;
use rustcord_proto::model::{Activity, ActivityTimestamps};

use super::settings::{section, toggle};
use super::social::now_ms;
use super::widgets::{Handle, act, icon};
use super::{Action, AppView, Setting};
use crate::i18n::{fill, t};
use crate::icons::Icon;
use crate::nowplaying::{self, Track};
use crate::theme;

/// The least time between two changes of the song sent to Discord. A
/// presence change goes to everyone who can see the user, so it is kept
/// well under the gateway's limit, whatever the player does.
const MIN_GAP: Duration = Duration::from_secs(20);

/// A song moved by more than this was skipped through, and its times are
/// sent again.
const SEEK_SLACK_MS: u64 = 10_000;

/// The song as Discord is told about it, timed from `now_ms`.
fn listening_of(track: &Track, now_ms: u64) -> Listening {
    let position_ms = track.position.map_or(0, |p| (p * 1000.0) as u64);
    let start = now_ms.saturating_sub(position_ms);
    Listening {
        name: track.source.name().to_owned(),
        title: track.title.clone(),
        artist: track.artist.clone(),
        start_ms: track.position.map(|_| start),
        end_ms: track
            .duration
            .filter(|_| track.position.is_some())
            .map(|d| start + (d * 1000.0) as u64),
    }
}

/// Whether two songs are the same, played from the same point.
fn same_song(a: Option<&Listening>, b: Option<&Listening>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.name == b.name
                && a.title == b.title
                && a.artist == b.artist
                && match (a.start_ms, b.start_ms) {
                    (Some(x), Some(y)) => x.abs_diff(y) <= SEEK_SLACK_MS,
                    (x, y) => x.is_none() == y.is_none(),
                }
        }
        _ => false,
    }
}

/// `m:ss`, or `h:mm:ss` from an hour on.
fn clock(ms: u64) -> String {
    let seconds = ms / 1000;
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

impl AppView {
    /// Starts or stops looking at the music players, as the settings say.
    pub(super) fn look_for_music(&mut self, cx: &mut Context<Self>) {
        let wanted = self.settings.listening_sources();
        if !wanted.any() || self.backend.is_none() {
            self._music = None;
            self.now_playing = None;
            if self.listening.take().is_some() {
                self.listening_sent_at = Some(Instant::now());
                self.send_presence();
            }
            return;
        }
        if self._music.is_some() {
            // Running already; it reads the settings on every look.
            return;
        }
        self._music = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(wanted) = this.update(cx, |this, _| this.settings.listening_sources())
                else {
                    break;
                };
                let track = cx
                    .background_executor()
                    .spawn(async move { nowplaying::current(wanted) })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    if this.on_now_playing(track) {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(nowplaying::INTERVAL).await;
            }
        }));
    }

    /// Takes in what the players play now and tells Discord when the song
    /// changed. Returns whether anything on screen changes.
    fn on_now_playing(&mut self, track: Option<Track>) -> bool {
        if !self.settings.listening_sources().any() {
            return false;
        }
        let shown_before = self
            .now_playing
            .as_ref()
            .map(|t| (t.source, t.title.clone(), t.artist.clone()));
        let shown_now = track
            .as_ref()
            .map(|t| (t.source, t.title.clone(), t.artist.clone()));
        let wanted = track.as_ref().map(|t| listening_of(t, now_ms()));
        self.now_playing = track;
        // Only a session that is up may change its presence; READY clears
        // what was sent, so the song is told again after a reconnect.
        let connected = matches!(
            self.status,
            Some(rustcord_proto::gateway::conn::ConnStatus::Connected)
        ) && self.store.me().is_some();
        if connected
            && !same_song(wanted.as_ref(), self.listening.as_ref())
            && self
                .listening_sent_at
                .is_none_or(|sent| sent.elapsed() >= MIN_GAP)
        {
            self.listening = wanted;
            self.listening_sent_at = Some(Instant::now());
            self.send_presence();
            return true;
        }
        shown_before != shown_now
    }

    /// The song a user listens to: Discord's word for others, and for the
    /// user also what this client shares.
    pub(super) fn listening_activity(&self, user: Id) -> Option<Activity> {
        let from_discord = self.store.presence(user).and_then(|presence| {
            presence
                .activities
                .iter()
                .find(|activity| activity.kind == 2)
                .cloned()
        });
        if from_discord.is_some() {
            return from_discord;
        }
        let is_me = self.store.me().is_some_and(|me| me.id == user);
        let listening = self.listening.as_ref().filter(|_| is_me)?;
        Some(Activity {
            name: listening.name.clone(),
            kind: 2,
            details: Some(listening.title.clone()),
            state: listening.artist.clone(),
            timestamps: Some(ActivityTimestamps {
                start: listening.start_ms,
                end: listening.end_ms,
            }),
            ..Activity::default()
        })
    }

    /// The "Listening to Spotify" card of a profile: the cover, the song,
    /// its artist and album, and how far it is.
    pub(super) fn render_listening_card(&mut self, user: Id) -> Option<Div> {
        let activity = self.listening_activity(user)?;
        let cover_url = activity.large_image_url(&self.endpoints.cdn);
        let cover = cover_url.and_then(|url| self.image(&url, 128, 128));
        let progress = activity.progress(now_ms());
        if progress.is_some() {
            self.progress_shown = true;
        }
        let album = activity
            .assets
            .as_ref()
            .and_then(|assets| assets.large_text.clone());
        let spotify = activity.is_spotify();
        let title = activity
            .details
            .clone()
            .unwrap_or_else(|| activity.name.clone());

        let cover = match cover {
            Some(image) => div()
                .size(px(64.0))
                .flex_shrink_0()
                .rounded_md()
                .overflow_hidden()
                .child(
                    gpui_kit::img(gpui_kit::ImageSource::Render(image))
                        .size(px(64.0))
                        .object_fit(gpui_kit::ObjectFit::Cover),
                ),
            None => div()
                .size(px(64.0))
                .flex_shrink_0()
                .rounded_md()
                .flex()
                .items_center()
                .justify_center()
                .bg(if spotify {
                    gpui_kit::rgb(0x1db954)
                } else {
                    theme::accent()
                })
                .child(icon(Icon::Music, 30.0, theme::on_color())),
        };
        let line = |text: String, bright: bool| {
            div()
                .text_sm()
                .when(bright, |line| {
                    line.font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_bright())
                })
                .when(!bright, |line| line.text_color(theme::text_muted()))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(text)
        };
        let mut about = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .justify_center()
            .child(line(title, true));
        if let Some(artist) = activity.state.clone().filter(|a| !a.is_empty()) {
            about = about.child(line(fill(t("by {artist}"), &[("artist", &artist)]), false));
        }
        if let Some(album) = album.filter(|a| !a.is_empty()) {
            about = about.child(line(fill(t("on {album}"), &[("album", &album)]), false));
        }

        let bar = progress.map(|(done, length)| {
            let share = done as f32 / length as f32;
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(theme::text_muted())
                .child(clock(done))
                .child(
                    div()
                        .flex_1()
                        .h(px(4.0))
                        .rounded_full()
                        .bg(theme::divider())
                        .child(
                            div()
                                .h_full()
                                .w(gpui_kit::relative(share.clamp(0.0, 1.0)))
                                .rounded_full()
                                .bg(theme::text_bright()),
                        ),
                )
                .child(clock(length))
        });

        Some(
            div()
                .mt_3()
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(theme::divider())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::text_bright())
                        .child(fill(t("Listening to {name}"), &[("name", &activity.name)]))
                        .when(spotify, |header| {
                            header.child(
                                div()
                                    .size(px(8.0))
                                    .rounded_full()
                                    .bg(gpui_kit::rgb(0x1db954)),
                            )
                        }),
                )
                .child(div().flex().gap_3().child(cover).child(about))
                .children(bar),
        )
    }

    /// Settings → Activity Privacy: sharing the song, and the settings
    /// Discord keeps on its servers.
    pub(super) fn render_activity_privacy(&self, handle: &Handle) -> Div {
        let settings = &self.settings;
        let now = match (&self.now_playing, settings.share_listening) {
            (_, false) => t("Sharing is off.").to_owned(),
            (Some(track), true) => {
                let song = match &track.artist {
                    Some(artist) => format!("{} — {artist}", track.title),
                    None => track.title.clone(),
                };
                fill(
                    t("Now: listening to {name}: {song}"),
                    &[("name", &track.source.name()), ("song", &song)],
                )
            }
            (None, true) => t("Nothing is playing in Apple Music or YouTube Music.").to_owned(),
        };
        let platform_hint = if cfg!(target_os = "macos") {
            t(
                "macOS asks once whether rustcord may read the Music app and your browser. For the artist and the time of a YouTube Music tab, turn on \"Allow JavaScript from Apple Events\" in the browser's developer menu; without it only the song title is shown.",
            )
        } else if cfg!(windows) {
            t(
                "Read from the Windows media controls: the Apple Music app and the YouTube Music desktop app. Browsers do not tell which site plays, so a YouTube Music tab is not shown.",
            )
        } else {
            t(
                "Read through MPRIS with playerctl, which must be installed: Cider for Apple Music, the YouTube Music app or a browser tab for YouTube Music.",
            )
        };
        div()
            .child(section(t("Listening")))
            .child(toggle(
                handle,
                t("Share what I listen to"),
                t(
                    "Show the song playing on this computer as \"Listening to\" on your profile. No account is linked: the players on this computer are asked. Spotify is shown by Discord itself once linked in Connections.",
                ),
                settings.share_listening,
                Setting::ShareListening,
            ))
            .when(settings.share_listening, |page| {
                page.child(toggle(
                    handle,
                    t("Apple Music"),
                    t("The Music app on macOS, the Apple Music app on Windows."),
                    settings.listen_apple_music,
                    Setting::ListenAppleMusic,
                ))
                .child(toggle(
                    handle,
                    t("YouTube Music"),
                    t(
                        "music.youtube.com in a browser, or the YouTube Music desktop app with its API server plugin on (no authorization).",
                    ),
                    settings.listen_youtube_music,
                    Setting::ListenYouTubeMusic,
                ))
            })
            .child(
                div()
                    .pt_2()
                    .text_sm()
                    .text_color(theme::text_bright())
                    .child(now),
            )
            .child(
                div()
                    .pt_1()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(platform_hint),
            )
            .child(section(t("Game Activity")))
            .child(
                div()
                    .pb_4()
                    .text_sm()
                    .text_color(theme::text_subtle())
                    .child(t(
                        "Whether others see the game you play, and which servers may show it.",
                    )),
            )
            .child(
                div().flex().child(
                    super::widgets::button(
                        "settings-activity-web",
                        t("Open in browser"),
                        theme::accent(),
                    )
                    .on_click(act(
                        handle,
                        Action::OpenUrl("https://discord.com/settings/activity-privacy".to_owned()),
                    )),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nowplaying::Source;

    fn track(position: Option<f64>) -> Track {
        Track {
            source: Source::AppleMusic,
            title: "Song".into(),
            artist: Some("Artist".into()),
            album: None,
            duration: Some(200.0),
            position,
        }
    }

    #[test]
    fn times_the_song_from_its_position() {
        let listening = listening_of(&track(Some(63.0)), 1_000_000);
        assert_eq!(listening.name, "Apple Music");
        assert_eq!(listening.start_ms, Some(937_000));
        assert_eq!(listening.end_ms, Some(1_137_000));
        // With no position there are no times at all.
        let untimed = listening_of(&track(None), 1_000_000);
        assert_eq!((untimed.start_ms, untimed.end_ms), (None, None));
    }

    #[test]
    fn the_same_song_a_little_later_is_not_sent_again() {
        let first = listening_of(&track(Some(10.0)), 1_000_000);
        let later = listening_of(&track(Some(18.0)), 1_008_400);
        assert!(same_song(Some(&first), Some(&later)));
        let skipped = listening_of(&track(Some(120.0)), 1_008_400);
        assert!(!same_song(Some(&first), Some(&skipped)));
        let mut other = later.clone();
        other.title = "Other".into();
        assert!(!same_song(Some(&first), Some(&other)));
        assert!(!same_song(Some(&first), None));
        assert!(same_song(None, None));
    }

    #[test]
    fn clock_reads_like_a_player() {
        assert_eq!(clock(63_000), "1:03");
        assert_eq!(clock(3_725_000), "1:02:05");
    }
}
