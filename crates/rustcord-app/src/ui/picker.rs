//! The GIF and sticker pages of the picker that opens from the composer.

use gpui_kit::prelude::*;
use gpui_kit::{Div, FontWeight, ImageSource, ObjectFit, SharedString, div, img, px};
use rustcord_proto::model::Sticker;

use super::widgets::{Handle, act, picture, placeholder};
use super::{Action, AppView};
use crate::cdn;
use crate::i18n::t;
use crate::theme;

/// The width of one of the two columns of GIFs.
const GIF_COLUMN: f32 = 229.0;
const TILE_HEIGHT: f32 = 110.0;
const STICKER_CELL: f32 = 112.0;

impl AppView {
    /// A picture that fills its box, cropped at the edges.
    fn cover(&mut self, url: &str, width: f32, height: f32) -> Div {
        let frame = div()
            .w(px(width))
            .h(px(height))
            .flex_shrink_0()
            .rounded_md()
            .overflow_hidden()
            .bg(theme::bg_chat());
        match self.image(url, (width * 2.0) as u32, (height * 4.0) as u32) {
            Some(image) => frame.child(
                img(ImageSource::Render(image))
                    .w(px(width))
                    .h(px(height))
                    .object_fit(ObjectFit::Cover),
            ),
            None => frame,
        }
    }

    pub(super) fn render_gifs(&mut self, query: &str, handle: &Handle) -> Div {
        let mut page = div().id("gif-page").flex_1().min_h_0().overflow_y_scroll();
        let results = self
            .gif_results
            .as_ref()
            .filter(|_| !query.is_empty())
            .map(|(_, found)| found.clone());
        match results {
            // Searches the picker suggests, each on a tile.
            None => {
                let Some(trending) = self.gif_trending.clone() else {
                    return div()
                        .flex_1()
                        .min_h_0()
                        .child(placeholder(t("Loading GIFs…")));
                };
                let mut grid = div().flex().flex_wrap().gap_2();
                for (index, category) in trending.categories.iter().enumerate() {
                    let name: SharedString = category.name.clone().into();
                    grid = grid.child(
                        div()
                            .id(("gif-tile", index))
                            .relative()
                            .cursor_pointer()
                            .child(self.cover(&category.src, GIF_COLUMN, TILE_HEIGHT))
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full()
                                    .rounded_md()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(gpui_kit::black().opacity(0.5))
                                    .hover(|style| style.bg(gpui_kit::black().opacity(0.3)))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(gpui_kit::white())
                                    .child(name.clone()),
                            )
                            .on_click(act(handle, Action::GifCategory(name))),
                    );
                }
                page = page.child(grid);
            }
            Some(None) => {
                return div().flex_1().min_h_0().child(placeholder(t("Searching…")));
            }
            Some(Some(gifs)) if gifs.is_empty() => {
                return div()
                    .flex_1()
                    .min_h_0()
                    .child(placeholder(t("No GIFs found.")));
            }
            // Two columns; each picture goes where there is less so far.
            Some(Some(gifs)) => {
                let mut columns = [
                    div().flex().flex_col().gap_2(),
                    div().flex().flex_col().gap_2(),
                ];
                let mut heights = [0.0_f32; 2];
                for (index, gif) in gifs.iter().enumerate() {
                    let ratio = if gif.width == 0 {
                        1.0
                    } else {
                        gif.height as f32 / gif.width as f32
                    };
                    let height = (GIF_COLUMN * ratio).clamp(60.0, 400.0);
                    let side = usize::from(heights[1] < heights[0]);
                    heights[side] += height + 8.0;
                    let cell = div()
                        .id(("gif", index))
                        .cursor_pointer()
                        .rounded_md()
                        .border_2()
                        .border_color(gpui_kit::transparent_black())
                        .hover(|style| style.border_color(theme::accent()))
                        .child(self.cover(gif.picture(), GIF_COLUMN - 4.0, height))
                        .on_click(act(handle, Action::SendGif(gif.url.clone().into())));
                    let [left, right] = columns;
                    columns = if side == 0 {
                        [left.child(cell), right]
                    } else {
                        [left, right.child(cell)]
                    };
                }
                let [left, right] = columns;
                page = page.child(div().flex().items_start().gap_2().child(left).child(right));
            }
        }
        div().flex_1().min_h_0().flex().flex_col().child(page)
    }

    pub(super) fn render_stickers(&mut self, query: &str, handle: &Handle) -> Div {
        // A sticker of another server needs Nitro, so only those of the
        // open server are offered, then Discord's own packs.
        let mut groups: Vec<(String, Vec<Sticker>)> = Vec::new();
        if let Some(guild) = self.selected_guild.and_then(|id| self.store.guild(id)) {
            groups.push((guild.name.clone(), guild.stickers.clone()));
        }
        let loading = self.sticker_packs.is_none();
        for pack in self.sticker_packs.iter().flat_map(|packs| packs.iter()) {
            groups.push((pack.name.clone(), pack.stickers.clone()));
        }
        let matches = |sticker: &Sticker| {
            sticker.is_picture()
                && (query.is_empty()
                    || sticker.name.to_lowercase().contains(query)
                    || sticker.tags.to_lowercase().contains(query))
        };
        let cdn_base = self.endpoints.cdn.clone();
        let mut page = div()
            .id("sticker-page")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll();
        let mut shown = 0;
        for (name, stickers) in groups {
            let stickers: Vec<Sticker> = stickers.into_iter().filter(|s| matches(s)).collect();
            if stickers.is_empty() {
                continue;
            }
            let mut grid = div().flex().flex_wrap().flex_shrink_0();
            for sticker in stickers {
                let url = cdn::sticker_picture(&cdn_base, &sticker);
                let image = self.image(&url, 192, 192);
                grid = grid.child(
                    div()
                        .id(("sticker", sticker.id.0))
                        .size(px(STICKER_CELL))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::bg_selected()))
                        .child(picture(image, 96.0, 96.0))
                        .on_click(act(handle, Action::SendSticker(sticker.id))),
                );
                shown += 1;
            }
            page = page
                .child(
                    div()
                        .h(px(32.0))
                        .px_1()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_muted())
                        .child(name),
                )
                .child(grid);
        }
        if shown == 0 {
            return div().flex_1().min_h_0().child(placeholder(if loading {
                t("Loading stickers…")
            } else if query.is_empty() {
                t("No stickers to send here.")
            } else {
                t("No stickers found.")
            }));
        }
        div().flex_1().min_h_0().flex().flex_col().child(page)
    }
}
