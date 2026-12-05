//! The call on the main area of the window: a tile for everyone in it,
//! with their camera when it is on, a tile for every shared screen, and
//! the buttons that steer the call.

use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, FontWeight, ImageSource, ObjectFit, RenderImage, SharedString, Window,
    div, img, px,
};

use super::voice::Phase;
use super::widgets::{Handle, act, avatar, button, icon};
use super::{Action, AppView, dm_name};
use crate::backend::{StreamState, VideoSource};
use crate::cdn;
use crate::i18n::{fill, t};
use crate::icons::Icon;
use crate::theme;

const HEADER_HEIGHT: f32 = 48.0;
const CONTROLS_HEIGHT: f32 = 84.0;
const GAP: f32 = 8.0;
/// Height of the row of small tiles under a tile that is shown large.
const STRIP_HEIGHT: f32 = 112.0;
/// Tiles keep the proportions of a wide screen.
const ASPECT: f32 = 16.0 / 9.0;

/// What a tile shows when it has no picture.
enum Idle {
    /// The person's avatar.
    Avatar,
    /// A shared screen that can be watched.
    Watch,
    /// A shared screen, or the user's own camera or screen, on its way.
    Starting,
}

struct Tile {
    source: VideoSource,
    name: SharedString,
    avatar: Option<String>,
    picture: Option<Arc<RenderImage>>,
    idle: Idle,
    speaking: bool,
    muted: bool,
    /// The label under a shared screen names whose it is.
    screen: bool,
    /// A watched screen can be closed again.
    closable: bool,
}

/// How many columns show `count` tiles largest in an area, and how wide
/// each tile then is.
pub(crate) fn grid(count: usize, width: f32, height: f32) -> (usize, f32) {
    let count = count.max(1);
    let mut best = (1, 0.0f32);
    for columns in 1..=count {
        let rows = count.div_ceil(columns);
        let by_width = (width - GAP * (columns as f32 + 1.0)) / columns as f32;
        let by_height = (height - GAP * (rows as f32 + 1.0)) / rows as f32 * ASPECT;
        let tile = by_width.min(by_height);
        if tile > best.1 {
            best = (columns, tile);
        }
    }
    (best.0, best.1.max(80.0))
}

impl AppView {
    fn call_tiles(&self) -> Vec<Tile> {
        let Some(voice) = &self.voice else {
            return Vec::new();
        };
        let me = self.store.me().map(|me| me.id);
        let guild = voice.target.guild;
        let cdn_base = &self.endpoints.cdn;
        let mut people = Vec::new();
        let mut screens = Vec::new();
        for state in self.store.voice_states_in(voice.target.channel) {
            let user = state.user_id;
            let own = Some(user) == me;
            let name: SharedString = self
                .store
                .display_name(guild, user)
                .unwrap_or(t("Unknown"))
                .to_owned()
                .into();
            let avatar = self
                .store
                .user(user)
                .and_then(|user| cdn::avatar(cdn_base, user, 128));
            let camera = VideoSource::Camera(user);
            let camera_starting = own && voice.camera == Some(false);
            people.push(Tile {
                source: camera,
                name: name.clone(),
                avatar: avatar.clone(),
                picture: voice.pictures.get(&camera).cloned(),
                idle: if camera_starting {
                    Idle::Starting
                } else {
                    Idle::Avatar
                },
                speaking: voice.speaking.contains(&user),
                muted: state.self_mute || state.mute,
                screen: false,
                closable: false,
            });
            let sharing = if own {
                voice.sharing.is_some()
            } else {
                state.self_stream
            };
            if sharing {
                let screen = VideoSource::Screen(user);
                let watched = voice.streams.get(&user);
                screens.push(Tile {
                    source: screen,
                    name,
                    avatar,
                    picture: voice.pictures.get(&screen).cloned(),
                    idle: match (own, watched) {
                        (true, _) | (false, Some(StreamState::Connecting | StreamState::Live)) => {
                            Idle::Starting
                        }
                        _ => Idle::Watch,
                    },
                    speaking: false,
                    muted: false,
                    screen: true,
                    closable: !own && watched.is_some(),
                });
            }
        }
        // Shared screens first: they are what people come to look at.
        screens.extend(people);
        screens
    }

    fn render_tile(
        &mut self,
        tile: Tile,
        width: f32,
        focused: bool,
        handle: &Handle,
    ) -> AnyElement {
        let height = width / ASPECT;
        let user = match tile.source {
            VideoSource::Camera(user) | VideoSource::Screen(user) => user,
        };
        let body: AnyElement = match (&tile.picture, &tile.idle) {
            (Some(picture), _) => img(ImageSource::Render(picture.clone()))
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            (None, Idle::Avatar) => {
                let image = tile
                    .avatar
                    .as_deref()
                    .and_then(|url| self.image(url, 160, 160));
                let size = (height * 0.42).clamp(32.0, 120.0);
                div()
                    .p(px(3.0))
                    .rounded_full()
                    .border_2()
                    .border_color(if tile.speaking {
                        theme::online()
                    } else {
                        theme::bg_sidebar()
                    })
                    .child(avatar(image, &tile.name, user.0, size))
                    .into_any_element()
            }
            (None, Idle::Watch) => div()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .child(icon(Icon::Screen, 28.0, theme::text_muted()))
                .child(
                    button(("watch", user.0), t("Watch Stream"), theme::accent())
                        .on_click(act(handle, Action::WatchStream(user))),
                )
                .into_any_element(),
            (None, Idle::Starting) => div()
                .text_sm()
                .text_color(theme::text_muted())
                .child(t("Connecting…"))
                .into_any_element(),
        };
        let label: SharedString = if tile.screen {
            fill(t("{name}'s screen"), &[("name", &tile.name)]).into()
        } else {
            tile.name.clone()
        };
        let toggled = if focused { None } else { Some(tile.source) };
        div()
            .id(("tile", user.0 * 2 + u64::from(tile.screen)))
            .w(px(width))
            .h(px(height))
            .flex_shrink_0()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .overflow_hidden()
            .bg(theme::bg_sidebar())
            .border_2()
            .border_color(if tile.speaking && tile.picture.is_some() {
                theme::online()
            } else {
                theme::bg_sidebar()
            })
            .cursor_pointer()
            .on_click(act(handle, Action::FocusTile(toggled)))
            .child(body)
            .child(
                div()
                    .absolute()
                    .left(px(8.0))
                    .bottom(px(8.0))
                    .max_w(px((width - 16.0).max(40.0)))
                    .px_2()
                    .py(px(2.0))
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded_md()
                    .bg(gpui_kit::rgba(0x0000_0099))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::text_bright())
                    .children(
                        tile.muted
                            .then(|| icon(Icon::MicOff, 12.0, theme::danger())),
                    )
                    .children(
                        tile.screen
                            .then(|| icon(Icon::Screen, 12.0, theme::text_bright())),
                    )
                    .child(div().truncate().child(label)),
            )
            .children(tile.closable.then(|| {
                div()
                    .id(("stop-watching", user.0))
                    .absolute()
                    .right(px(8.0))
                    .top(px(8.0))
                    .size(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(gpui_kit::rgba(0x0000_0099))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::danger()))
                    .child(icon(Icon::Close, 14.0, theme::text_bright()))
                    .on_click(act(handle, Action::StopStream(user)))
            }))
            .into_any_element()
    }

    fn render_call_controls(&self, handle: &Handle) -> AnyElement {
        let voice = self.voice.as_ref();
        let round = |id: &'static str, shape: Icon, lit: Option<gpui_kit::Rgba>, action: Action| {
            div()
                .id(id)
                .size(px(48.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .bg(lit.unwrap_or_else(theme::bg_selected))
                .hover(|style| style.opacity(0.85))
                .child(icon(shape, 22.0, theme::text_bright()))
                .on_click(act(handle, action))
        };
        let deafened = self.settings.self_deaf;
        let muted = self.settings.self_mute || deafened;
        let camera = voice.is_some_and(|voice| voice.camera.is_some());
        let sharing = voice.is_some_and(|voice| voice.sharing.is_some());
        div()
            .h(px(CONTROLS_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .gap_3()
            .child(round(
                "call-mute",
                if muted { Icon::MicOff } else { Icon::Mic },
                muted.then(theme::danger),
                Action::ToggleMute,
            ))
            .child(round(
                "call-deafen",
                if deafened {
                    Icon::HeadphonesOff
                } else {
                    Icon::Headphones
                },
                deafened.then(theme::danger),
                Action::ToggleDeafen,
            ))
            .child(round(
                "call-camera",
                if camera { Icon::Video } else { Icon::VideoOff },
                camera.then(theme::online),
                Action::ToggleCamera,
            ))
            .child(round(
                "call-screen",
                if sharing {
                    Icon::Screen
                } else {
                    Icon::ScreenOff
                },
                sharing.then(theme::online),
                Action::ToggleScreenShare,
            ))
            .child(round(
                "call-leave",
                Icon::PhoneOff,
                Some(theme::danger()),
                Action::LeaveVoice,
            ))
            .into_any_element()
    }

    pub(super) fn render_call(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let handle = cx.weak_entity();
        let Some(voice) = &self.voice else {
            return div().flex_1().into_any_element();
        };
        let title: SharedString = match self.store.channel(voice.target.channel) {
            Some(channel) if voice.target.guild.is_some() => {
                channel.name.clone().unwrap_or_default().into()
            }
            Some(channel) => dm_name(channel).into(),
            None => t("Call").into(),
        };
        let status: Option<SharedString> = match voice.phase {
            Phase::Connected => None,
            Phase::Connecting => Some(t("Connecting…").into()),
            Phase::Reconnecting => Some(t("Reconnecting…").into()),
        };
        let focused = voice.focused;
        let notice = self.notice.clone();

        let viewport = window.viewport_size();
        let width =
            (f32::from(viewport.width) - theme::GUILD_BAR_WIDTH - theme::CHANNEL_LIST_WIDTH)
                .max(200.0);
        let height = (f32::from(viewport.height) - HEADER_HEIGHT - CONTROLS_HEIGHT).max(120.0);

        let mut tiles = self.call_tiles();
        let large = focused.and_then(|source| {
            let index = tiles.iter().position(|tile| tile.source == source)?;
            Some(tiles.remove(index))
        });
        let body: AnyElement = match large {
            Some(large) => {
                let strip = if tiles.is_empty() { 0.0 } else { STRIP_HEIGHT };
                let (_, large_width) = grid(1, width, height - strip);
                let small_width = (STRIP_HEIGHT - GAP) * ASPECT;
                let large = self.render_tile(large, large_width, true, &handle);
                let mut row = div()
                    .id("call-strip")
                    .h(px(strip))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .gap(px(GAP))
                    .overflow_x_scroll();
                for tile in tiles {
                    row = row.child(self.render_tile(tile, small_width, false, &handle));
                }
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(large),
                    )
                    .child(row)
                    .into_any_element()
            }
            None => {
                let (_, tile_width) = grid(tiles.len(), width, height);
                let mut wrap = div()
                    .id("call-tiles")
                    .flex_1()
                    .min_h_0()
                    .p(px(GAP))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_center()
                    .content_center()
                    .gap(px(GAP))
                    .overflow_y_scroll();
                for tile in tiles {
                    wrap = wrap.child(self.render_tile(tile, tile_width, false, &handle));
                }
                wrap.into_any_element()
            }
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::bg_darkest())
            .child(
                div()
                    .h(px(HEADER_HEIGHT))
                    .flex_shrink_0()
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(Icon::Volume, 20.0, theme::text_muted()))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_bright())
                            .truncate()
                            .child(title),
                    )
                    .children(
                        status.map(|status| {
                            div().text_sm().text_color(theme::warning()).child(status)
                        }),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("call-chat")
                            .size(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::bg_hover()))
                            .child(icon(Icon::Message, 20.0, theme::text_muted()))
                            .on_click(act(&handle, Action::OpenCallChat)),
                    ),
            )
            .children(notice.map(|notice| {
                div()
                    .id("call-notice")
                    .flex_shrink_0()
                    .px_4()
                    .py_1()
                    .text_sm()
                    .text_color(theme::bg_darkest())
                    .bg(theme::danger())
                    .cursor_pointer()
                    .child(notice)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.notice = None;
                        cx.notify();
                    }))
            }))
            .child(body)
            .child(self.render_call_controls(&handle))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_fill_the_area_as_large_as_they_can() {
        // One tile is as wide as the area allows.
        let (columns, width) = grid(1, 1000.0, 800.0);
        assert_eq!(columns, 1);
        assert!((width - 984.0).abs() < 0.1);
        // Two tiles on a wide area sit side by side, on a tall one stacked.
        assert_eq!(grid(2, 1600.0, 500.0).0, 2);
        assert_eq!(grid(2, 600.0, 900.0).0, 1);
        // Four make a square, nine a three by three.
        assert_eq!(grid(4, 1200.0, 700.0).0, 2);
        assert_eq!(grid(9, 1200.0, 700.0).0, 3);
        // Everything fits: rows times tile height stays inside.
        for count in 1..=25 {
            let (columns, width) = grid(count, 968.0, 668.0);
            let rows = count.div_ceil(columns) as f32;
            assert!(columns as f32 * (width + GAP) + GAP <= 968.5, "{count}");
            assert!(rows * (width / ASPECT + GAP) + GAP <= 668.5, "{count}");
        }
        // Nothing to show is not a division by zero.
        assert!(grid(0, 0.0, 0.0).1 >= 80.0);
    }
}
