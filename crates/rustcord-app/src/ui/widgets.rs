//! Small stateless pieces shared by every part of the window.

use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Hsla, ImageSource, MouseButton,
    MouseDownEvent, RenderImage, SharedString, Stateful, StyledText, Svg, WeakEntity, Window, div,
    img, px, svg,
};
use rustcord_proto::model::Status;

use super::{Action, AppView, MenuItem};
use crate::i18n::t;
use crate::icons::Icon;
use crate::rich::RichText;
use crate::theme;

pub(crate) type Handle = WeakEntity<AppView>;

/// A click handler that runs an action on the window.
pub(crate) fn act(
    handle: &Handle,
    action: Action,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let handle = handle.clone();
    move |_, window, cx| {
        cx.stop_propagation();
        let action = action.clone();
        let _ = handle.update(cx, |this, cx| this.run(action, window, cx));
    }
}

/// A right-click handler that opens a menu built when it is needed.
pub(crate) fn menu(
    handle: &Handle,
    build: impl Fn(&AppView) -> Vec<MenuItem> + 'static,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    let handle = handle.clone();
    move |event, _window, cx| {
        cx.stop_propagation();
        let _ = handle.update(cx, |this, cx| {
            this.last_mouse = event.position;
            let items = build(this);
            this.open_menu(items, cx);
        });
    }
}

pub(crate) fn icon(icon: Icon, size: f32, color: impl Into<Hsla>) -> Svg {
    svg()
        .path(icon.path())
        .size(px(size))
        .flex_shrink_0()
        .text_color(color.into())
}

/// A square button showing one icon.
pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    shape: Icon,
    handle: &Handle,
    action: Action,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(32.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded_lg()
        .cursor_pointer()
        .hover(|style| style.bg(theme::bg_selected()))
        .child(icon(shape, 20.0, theme::text_subtle()))
        .on_click(act(handle, action))
}

/// A filled text button.
pub(crate) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    color: impl Into<Hsla>,
) -> Stateful<Div> {
    let color: Hsla = color.into();
    div()
        .id(id)
        .h(px(34.0))
        .px_4()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .bg(color)
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        // Light buttons take dark text, colored ones white.
        .text_color(if color.l > 0.65 {
            theme::text()
        } else {
            theme::on_color()
        })
        .hover(|style| style.opacity(0.85))
        .child(label.into())
}

/// Up to two leading letters of the first two words.
pub(crate) fn initials(name: &str) -> SharedString {
    let letters: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .collect();
    if letters.is_empty() {
        "?".into()
    } else {
        letters.to_uppercase().into()
    }
}

/// A round picture, or initials on a color while it is missing.
pub(crate) fn avatar(image: Option<Arc<RenderImage>>, name: &str, seed: u64, size: f32) -> Div {
    let base = div()
        .size(px(size))
        .flex_shrink_0()
        .rounded_full()
        .overflow_hidden();
    match image {
        Some(image) => base.child(
            img(ImageSource::Render(image))
                .size(px(size))
                .rounded_full(),
        ),
        None => base
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::avatar_color(seed))
            .text_color(theme::on_color())
            .text_size(px((size * 0.4).max(9.0)))
            .font_weight(FontWeight::SEMIBOLD)
            .child(initials(name)),
    }
}

pub(crate) fn status_color(status: Status) -> Hsla {
    match status {
        Status::Online => theme::online().into(),
        Status::Idle => theme::warning().into(),
        Status::Dnd => theme::danger().into(),
        Status::Offline => theme::offline().into(),
    }
}

pub(crate) fn status_label(status: Status) -> &'static str {
    match status {
        Status::Online => t("Online"),
        Status::Idle => t("Idle"),
        Status::Dnd => t("Do Not Disturb"),
        Status::Offline => t("Offline"),
    }
}

/// An avatar with the status dot on its lower right.
pub(crate) fn avatar_with_status(
    image: Option<Arc<RenderImage>>,
    name: &str,
    seed: u64,
    size: f32,
    status: Status,
    ring: impl Into<Hsla>,
) -> Div {
    let dot = (size * 0.32).round();
    div()
        .relative()
        .size(px(size))
        .flex_shrink_0()
        .child(avatar(image, name, seed, size))
        .child(
            div()
                .absolute()
                .right(px(-2.0))
                .bottom(px(-2.0))
                .size(px(dot + 4.0))
                .rounded_full()
                .bg(ring.into())
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(dot)).rounded_full().bg(status_color(status))),
        )
}

pub(crate) fn badge(count: u32) -> Div {
    div()
        .flex_shrink_0()
        .px_1()
        .min_w(px(16.0))
        .h(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(theme::danger())
        .text_size(px(11.0))
        .font_weight(FontWeight::BOLD)
        .text_color(theme::text_bright())
        .child(if count > 99 {
            "99+".to_owned()
        } else {
            count.to_string()
        })
}

pub(crate) fn placeholder(text: impl Into<SharedString>) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_color(theme::text_muted())
        .child(text.into())
        .into_any_element()
}

/// A picture at a fixed size, or a quiet box while it loads.
pub(crate) fn picture(image: Option<Arc<RenderImage>>, width: f32, height: f32) -> Div {
    let frame = div()
        .w(px(width))
        .h(px(height))
        .flex_shrink_0()
        .rounded_md()
        .overflow_hidden();
    match image {
        Some(image) => frame.child(
            img(ImageSource::Render(image))
                .w(px(width))
                .h(px(height))
                .rounded_md(),
        ),
        None => frame.bg(theme::bg_sidebar()),
    }
}

/// Message text with its styles and without click handling.
pub(crate) fn styled(text: &RichText) -> StyledText {
    StyledText::new(text.text.clone()).with_highlights(text.runs.iter().cloned())
}

/// The backdrop of a modal: dims the window and swallows clicks.
pub(crate) fn backdrop(handle: &Handle, dim: f32) -> Div {
    let handle = handle.clone();
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .occlude()
        .bg(gpui_kit::black().opacity(dim))
        .on_mouse_down(MouseButton::Left, {
            let handle = handle.clone();
            move |_, _, cx| {
                let _ = handle.update(cx, |this, cx| this.close_overlay(cx));
            }
        })
        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
            let _ = handle.update(cx, |this, cx| this.close_overlay(cx));
        })
}

/// Keeps clicks inside a floating panel from reaching the backdrop.
pub(crate) fn swallow_clicks(panel: Div) -> Div {
    panel
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
}

/// Whether fades are played; off when the user asked for less motion.
static MOTION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub(crate) fn set_motion(on: bool) {
    MOTION.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Lets something appear with a short fade instead of at once. It plays
/// again whenever `key` changes; nothing is drawn again once it has ended.
pub(crate) fn fade_in(
    key: impl Into<ElementId>,
    element: impl IntoElement + gpui_kit::Styled + 'static,
) -> AnyElement {
    use gpui_kit::{Animation, AnimationExt};
    if !MOTION.load(std::sync::atomic::Ordering::Relaxed) {
        return element.into_any_element();
    }
    element
        .with_animation(
            key,
            Animation::new(std::time::Duration::from_millis(140))
                .with_easing(gpui_kit::ease_in_out),
            |element, delta| element.opacity(0.2 + 0.8 * delta),
        )
        .into_any_element()
}
