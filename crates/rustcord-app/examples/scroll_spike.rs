//! Scrolling benchmark: 50,000 made-up messages in one virtualized list.
//!
//! Run with `cargo run --release -p rustcord-app --example scroll_spike`,
//! scroll hard, and watch the frame counter in the title bar area and the
//! process memory in Activity Monitor.

use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, AppContext, Bounds, Context, ListAlignment, ListState, Window, WindowBounds,
    WindowOptions, div, list, px, rgb, size,
};

const MESSAGES: usize = 50_000;

const LINES: [&str; 5] = [
    "Short one.",
    "Has anyone tried the new release yet? Compile times are noticeably better.",
    "A longer message to see how wrapping behaves when the text runs past the edge of the column, \
     because chat is mostly made of people who do not press enter very often.",
    "Line one\nline two\nline three",
    "ok",
];

struct Spike {
    list: ListState,
    frames: u32,
    window_start: Instant,
    fps: u32,
}

impl Render for Spike {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Count frames actually drawn, and keep drawing so the counter is live.
        self.frames += 1;
        let elapsed = self.window_start.elapsed();
        if elapsed.as_secs() >= 1 {
            self.fps = (f64::from(self.frames) / elapsed.as_secs_f64()).round() as u32;
            self.frames = 0;
            self.window_start = Instant::now();
        }
        window.request_animation_frame();
        let _ = cx;

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x313338))
            .text_color(rgb(0xdbdee1))
            .child(
                div()
                    .flex_shrink_0()
                    .px_4()
                    .py_2()
                    .bg(rgb(0x1e1f22))
                    .child(format!(
                        "{MESSAGES} messages · {} frames per second",
                        self.fps
                    )),
            )
            .child(
                div().flex_1().min_h_0().child(
                    list(self.list.clone(), |ix, _window, _cx| {
                        div()
                            .w_full()
                            .px_4()
                            .py_1()
                            .flex()
                            .gap_4()
                            .child(
                                div()
                                    .size(px(40.0))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(rgb(0x5865f2)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_color(rgb(0xf2f3f5))
                                            .child(format!("User {}", ix % 37)),
                                    )
                                    .child(format!("#{ix} {}", LINES[ix % LINES.len()])),
                            )
                            .into_any_element()
                    })
                    .size_full(),
                ),
            )
    }
}

fn main() {
    gpui_kit::application().run(|cx: &mut App| {
        gpui_kit::init(cx);
        let bounds = Bounds::centered(None, size(px(1000.0), px(800.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |_window, cx| {
            cx.new(|_| Spike {
                list: ListState::new(MESSAGES, ListAlignment::Bottom, px(800.0)),
                frames: 0,
                window_start: Instant::now(),
                fps: 0,
            })
        })
        .expect("failed to open the window");
        cx.activate(true);
    });
}
