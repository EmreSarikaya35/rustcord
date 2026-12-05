//! The login screen.

use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, FontWeight, div, px};

use super::widgets::button;
use super::{AppView, LoginMode};
use crate::i18n::t;
use crate::theme;

impl AppView {
    pub(super) fn render_login(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.login;
        let asking_code = form.ticket.is_some();
        let label = |text: &'static str| {
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::text_muted())
                .child(text)
        };

        let mut card = div()
            .w(px(440.0))
            .p_8()
            .flex()
            .flex_col()
            .gap_3()
            .rounded_lg()
            .bg(theme::bg_chat())
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_bright())
                    .child(if asking_code {
                        t("Two-factor authentication")
                    } else {
                        t("Welcome back!")
                    }),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .pb_2()
                    .child(if asking_code {
                        t("Enter the 6-digit code from your authenticator app.")
                    } else {
                        t("Log in with your Discord account.")
                    }),
            );

        if asking_code {
            card = card
                .child(label(t("AUTHENTICATION CODE")))
                .child(Input::new(&form.code));
        } else {
            match form.mode {
                LoginMode::Password => {
                    card = card
                        .child(label(t("EMAIL OR PHONE NUMBER")))
                        .child(Input::new(&form.email))
                        .child(label(t("PASSWORD")))
                        .child(Input::new(&form.password));
                }
                LoginMode::Token => {
                    card = card.child(label(t("ACCOUNT TOKEN"))).child(Input::new(&form.token)).child(
                        div().text_xs().text_color(theme::text_muted()).child(
                            t("The token is kept in the system keychain and is only ever sent to Discord."),
                        ),
                    );
                }
            }
        }

        card = card.children(
            form.error
                .clone()
                .map(|error| div().text_sm().text_color(theme::danger()).child(error)),
        );

        let submit_label = if form.busy {
            t("Logging in…")
        } else if asking_code {
            t("Confirm")
        } else {
            t("Log In")
        };
        card = card.child(
            button("login-submit", submit_label, theme::accent())
                .mt_2()
                .h(px(40.0))
                .when(form.busy, |button| button.opacity(0.6))
                .on_click(cx.listener(|this, _, window, cx| this.submit_login(window, cx))),
        );

        let (switch_label, switch_to) = if asking_code {
            (t("Back to login"), form.mode)
        } else {
            match form.mode {
                LoginMode::Password => (t("Log in with a token instead"), LoginMode::Token),
                LoginMode::Token => (
                    t("Log in with email and password instead"),
                    LoginMode::Password,
                ),
            }
        };
        card = card.child(
            div()
                .id("login-switch")
                .text_sm()
                .text_color(theme::link())
                .cursor_pointer()
                .child(switch_label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.login.mode = switch_to;
                    this.login.ticket = None;
                    this.login.error = None;
                    cx.notify();
                })),
        );

        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::bg_darkest())
            .text_color(theme::text())
            .child(card)
            .into_any_element()
    }
}
