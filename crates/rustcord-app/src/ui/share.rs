//! The window that asks what to share before a screen share starts: a
//! screen or a window first, then how sharp and how smooth.

use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    Context, FontWeight, ImageSource, ObjectFit, RenderImage, SharedString, div, img, px,
};

use super::overlays::floating;
use super::widgets::{Handle, act, backdrop, button, icon, swallow_clicks};
use super::{Action, AppView, Overlay};
use crate::backend::Command;
use crate::capture::{self, ScreenSource};
use crate::i18n::t;
use crate::icons::Icon;
use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShareTab {
    Windows,
    Screens,
}

/// A screen or window in the picker.
pub(crate) struct ShareSource {
    source: ScreenSource,
    name: SharedString,
    picture: Option<Arc<RenderImage>>,
}

/// What the picker knows while it is open.
pub(crate) struct SharePicker {
    tab: ShareTab,
    /// `None` while the screens and windows are being looked up.
    found: Option<(Vec<ShareSource>, Vec<ShareSource>)>,
    chosen: Option<ScreenSource>,
}

fn render_image(picture: image::RgbaImage) -> Arc<RenderImage> {
    let (width, height) = picture.dimensions();
    let mut bytes = picture.into_raw();
    for pixel in bytes.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let picture = image::RgbaImage::from_raw(width, height, bytes).unwrap_or_default();
    Arc::new(RenderImage::new(vec![image::Frame::new(picture)]))
}

impl AppView {
    /// Stops the screen share, or opens the picker to start one.
    pub(super) fn toggle_screen_share(&mut self, cx: &mut Context<Self>) {
        let Some(voice) = &mut self.voice else {
            return;
        };
        if voice.sharing.is_some() {
            voice.sharing = None;
            self.command(Command::ShareScreen(false));
            return;
        }
        self.forget_share(cx);
        self.share = Some(SharePicker {
            tab: ShareTab::Windows,
            found: None,
            chosen: None,
        });
        self.overlay = Some(Overlay::ScreenShare);
        cx.spawn(async move |this, cx| {
            let (screens, windows) = cx
                .background_executor()
                .spawn(async { capture::list_sources() })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(picker) = &mut this.share else {
                    return;
                };
                let ready = |sources: Vec<capture::SourceInfo>| -> Vec<ShareSource> {
                    sources
                        .into_iter()
                        .map(|info| ShareSource {
                            source: info.source,
                            name: info.name.into(),
                            picture: info.thumbnail.map(render_image),
                        })
                        .collect()
                };
                let (screens, windows) = (ready(screens), ready(windows));
                if windows.is_empty() {
                    picker.tab = ShareTab::Screens;
                }
                picker.found = Some((screens, windows));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// For a shortcut, which may arrive while another window is in front:
    /// stops the share, or starts one of what was shared last (the main
    /// screen at first) without asking.
    pub(super) fn toggle_screen_share_now(&mut self) {
        let Some(voice) = &mut self.voice else {
            return;
        };
        let on = voice.sharing.is_none();
        voice.sharing = on.then_some(false);
        self.command(Command::ShareScreen(on));
    }

    /// Lets go of the picker and its pictures.
    pub(super) fn forget_share(&mut self, cx: &mut Context<Self>) {
        if let Some(picker) = self.share.take()
            && let Some((screens, windows)) = picker.found
        {
            for source in screens.into_iter().chain(windows) {
                if let Some(picture) = source.picture {
                    cx.drop_image(picture, None);
                }
            }
        }
    }

    pub(super) fn share_tab(&mut self, tab: ShareTab) {
        if let Some(picker) = &mut self.share {
            picker.tab = tab;
        }
    }

    pub(super) fn share_choose(&mut self, source: Option<ScreenSource>) {
        if let Some(picker) = &mut self.share {
            picker.chosen = source;
        }
    }

    /// Starts sharing what was chosen in the picker.
    pub(super) fn go_live(&mut self, cx: &mut Context<Self>) {
        let Some(source) = self.share.as_ref().and_then(|picker| picker.chosen) else {
            return;
        };
        self.forget_share(cx);
        self.overlay = None;
        let Some(voice) = &mut self.voice else {
            return;
        };
        if voice.sharing.is_none() {
            capture::set_screen_source(source);
            voice.sharing = Some(false);
            self.command(Command::ShareScreen(true));
        }
    }

    pub(super) fn render_share_picker(&self, handle: &Handle) -> gpui_kit::Div {
        let Some(picker) = &self.share else {
            return div();
        };
        let all = picker.found.as_ref();
        let chosen = picker.chosen.and_then(|source| {
            let (screens, windows) = all?;
            screens.iter().chain(windows).find(|s| s.source == source)
        });
        let thumbnail = |source: &ShareSource, width: f32, height: f32| {
            let frame = div()
                .w(px(width))
                .h(px(height))
                .rounded_md()
                .overflow_hidden()
                .bg(theme::bg_sidebar())
                .flex()
                .items_center()
                .justify_center();
            match &source.picture {
                Some(picture) => frame.child(
                    img(ImageSource::Render(picture.clone()))
                        .w(px(width))
                        .h(px(height))
                        .object_fit(ObjectFit::Contain),
                ),
                None => frame.child(icon(Icon::Screen, 28.0, theme::text_muted())),
            }
        };

        let title = div()
            .text_xl()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::text_bright());
        let cancel = button("share-cancel", t("Cancel"), theme::bg_selected()).on_click({
            let handle = handle.clone();
            move |_, _, cx| {
                let _ = handle.update(cx, |this, cx| {
                    this.forget_share(cx);
                    this.close_overlay(cx);
                });
            }
        });

        let body = if let Some(source) = chosen {
            // The second step: how the stream is sent.
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(title.child(t("Screen Share")))
                .child(
                    div()
                        .p_3()
                        .rounded_lg()
                        .bg(theme::bg_sidebar())
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(thumbnail(source, 96.0, 54.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(theme::text_bright())
                                .child(source.name.clone()),
                        )
                        .child(
                            button("share-change", t("Change"), theme::bg_button())
                                .on_click(act(handle, Action::ShareChoose(None))),
                        ),
                )
                .child(
                    div()
                        .pt_2()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child(t("STREAM QUALITY")),
                )
                .child(self.render_stream_quality(handle))
                .child(
                    div()
                        .pt_2()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            button("share-back", t("Back"), theme::bg_selected())
                                .on_click(act(handle, Action::ShareChoose(None))),
                        )
                        .child(
                            button("share-go", t("Go Live"), theme::accent())
                                .on_click(act(handle, Action::GoLive)),
                        ),
                )
        } else {
            // The first step: what to show.
            let tab = |label: &'static str, tab: ShareTab| {
                let selected = picker.tab == tab;
                div()
                    .id(label)
                    .pb_2()
                    .cursor_pointer()
                    .font_weight(FontWeight::MEDIUM)
                    .border_b_2()
                    .border_color(if selected {
                        theme::accent()
                    } else {
                        gpui_kit::transparent_black().into()
                    })
                    .text_color(if selected {
                        theme::text_bright()
                    } else {
                        theme::text_muted()
                    })
                    .hover(|style| style.text_color(theme::text_bright()))
                    .child(label)
                    .on_click(act(handle, Action::ShareTab(tab)))
            };
            let mut grid = div()
                .id("share-grid")
                .h(px(380.0))
                .overflow_y_scroll()
                .flex()
                .flex_wrap()
                .content_start()
                .gap_3();
            match all {
                None => {
                    grid = grid.child(
                        div()
                            .w_full()
                            .pt_8()
                            .text_center()
                            .text_color(theme::text_muted())
                            .child(t("Looking for screens and windows…")),
                    );
                }
                Some((screens, windows)) => {
                    let sources = match picker.tab {
                        ShareTab::Windows => windows,
                        ShareTab::Screens => screens,
                    };
                    if sources.is_empty() {
                        grid = grid.child(
                            div()
                                .w_full()
                                .pt_8()
                                .text_center()
                                .text_color(theme::text_muted())
                                .child(t("Nothing to share was found here.")),
                        );
                    }
                    for source in sources {
                        let id = match source.source {
                            ScreenSource::Primary => 0,
                            ScreenSource::Monitor(id) => u64::from(id) + 1,
                            ScreenSource::Window(id) => u64::from(id) + (1 << 40),
                        };
                        grid = grid.child(
                            div()
                                .id(("share-source", id))
                                .w(px(264.0))
                                .p_2()
                                .rounded_lg()
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::bg_hover()))
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(thumbnail(source, 248.0, 140.0))
                                .child(
                                    div()
                                        .truncate()
                                        .text_sm()
                                        .text_color(theme::text())
                                        .child(source.name.clone()),
                                )
                                .on_click(act(handle, Action::ShareChoose(Some(source.source)))),
                        );
                    }
                }
            }
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(title.child(t("Screen Share")))
                .child(
                    div()
                        .flex()
                        .gap_5()
                        .border_b_1()
                        .border_color(theme::divider())
                        .child(tab(t("Applications"), ShareTab::Windows))
                        .child(tab(t("Screens"), ShareTab::Screens)),
                )
                .child(grid)
                .child(div().flex().justify_end().child(cancel))
        };

        backdrop(handle, 0.7)
            .flex()
            .items_center()
            .justify_center()
            .child(swallow_clicks(
                floating()
                    .w(px(592.0))
                    .p_5()
                    .bg(theme::bg_chat())
                    .child(body),
            ))
    }
}
