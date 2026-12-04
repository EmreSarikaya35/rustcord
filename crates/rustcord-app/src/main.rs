//! rustcord: a native chat client.

mod app;
mod backend;
mod demo;
mod rich;
mod theme;

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::{App, AppContext, Bounds, WindowBounds, WindowOptions, px, size};

fn main() {
    gpui_kit::application().run(|cx: &mut App| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(720.0), px(480.0))),
            ..Default::default()
        };
        // `rustcord --demo` shows the interface with made-up data and no network.
        let demo = std::env::args().any(|arg| arg == "--demo");
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| {
                if demo {
                    app::AppView::demo(window, cx)
                } else {
                    app::AppView::new(window, cx)
                }
            })
        })
        .expect("failed to open the main window");
        cx.activate(true);
    });
}
