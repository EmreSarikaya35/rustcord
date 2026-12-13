//! rustcord: a native chat client.

// No console window next to the app on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod backend;
mod capture;
mod cdn;
mod config;
mod i18n;
mod icons;
mod images;
mod keybinds;
mod keystate;
mod log;
mod notify;
mod nowplaying;
mod plugins;
mod rich;
mod search;
mod theme;
mod ui;
mod update;
mod voice;

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::{App, AppContext, Bounds, WindowBounds, WindowOptions, px, size};

fn main() {
    gpui_kit::application()
        .with_assets(icons::Assets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
            let options = WindowOptions {
                // The app draws its own title bar; on macOS the window's
                // buttons sit on it.
                titlebar: Some(gpui_kit::TitlebarOptions {
                    title: Some("rustcord".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(gpui_kit::point(px(13.0), px(10.0))),
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(940.0), px(500.0))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| ui::AppView::new(window, cx))
            })
            .expect("failed to open the main window");
            cx.activate(true);
        });
}
