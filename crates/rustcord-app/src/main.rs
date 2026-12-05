//! rustcord: a native chat client.

mod backend;
mod capture;
mod cdn;
mod config;
mod icons;
mod images;
mod keybinds;
mod keystate;
mod log;
mod notify;
mod rich;
mod theme;
mod ui;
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
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(720.0), px(480.0))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| ui::AppView::new(window, cx))
            })
            .expect("failed to open the main window");
            cx.activate(true);
        });
}
