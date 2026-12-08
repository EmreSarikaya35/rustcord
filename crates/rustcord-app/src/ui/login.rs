//! The login screen.

use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, FontWeight, div, px};

use super::widgets::button;
use super::{AppView, LoginMode, QrState};
use crate::i18n::{fill, t};
use crate::theme;

const QR_SIZE: f32 = 176.0;

/// A QR code on white, as scanners expect it, drawn as runs of dark modules.
fn qr_picture(width: usize, dark: &[bool]) -> gpui_kit::Div {
    let quiet = 8.0;
    let module = ((QR_SIZE - 2.0 * quiet) / width.max(1) as f32)
        .floor()
        .max(1.0);
    let mut rows = div().flex().flex_col();
    for row in dark.chunks(width.max(1)) {
        let mut line = div().h(px(module)).flex();
        let mut start = 0;
        while start < row.len() {
            let color = row[start];
            let run = row[start..]
                .iter()
                .take_while(|cell| **cell == color)
                .count();
            let cell = div().w(px(module * run as f32)).h_full();
            line = line.child(if color {
                cell.bg(gpui_kit::black())
            } else {
                cell
            });
            start += run;
        }
        rows = rows.child(line);
    }
    div()
        .size(px(QR_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .rounded_lg()
        .bg(gpui_kit::white())
        .child(rows)
}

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
        if !asking_code {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .pb_2()
                    .child(t(
                        "rustcord is not an official Discord app. Discord's terms do not allow other apps, and an account that uses one can be suspended. Try it with a spare account first.",
                    )),
            );
        }

        // Accounts already logged in on this computer: one click away.
        if !asking_code && !self.settings.accounts.is_empty() {
            let handle = cx.weak_entity();
            let mut saved = div().flex().flex_col().gap_1().pb_2();
            for account in &self.settings.accounts {
                saved = saved.child(
                    div()
                        .id(("saved-account", account.id))
                        .h(px(44.0))
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_3()
                        .rounded_lg()
                        .bg(theme::bg_input())
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::bg_selected()))
                        .child(super::widgets::avatar(
                            None,
                            &account.name,
                            account.id,
                            28.0,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::text_bright())
                                .child(account.name.clone()),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme::text_muted())
                                .child(account.username.clone()),
                        )
                        .on_click(super::widgets::act(
                            &handle,
                            super::Action::SwitchAccount(account.id),
                        )),
                );
            }
            card = card.child(label(t("SAVED ACCOUNTS"))).child(saved);
        }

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
                    card = card
                        .child(label(t("ACCOUNT TOKEN")))
                        .child(Input::new(&form.token))
                        .child(div().text_xs().text_color(theme::text_muted()).child(t(
                            "The token is kept on this computer and is only ever sent to Discord.",
                        )));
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

        // Next to the form, as in Discord: the code to scan with the phone.
        let qr = div()
            .w(px(240.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(match &self.login.qr {
                QrState::Code(modules) => qr_picture(modules.0, &modules.1).into_any_element(),
                QrState::Loading | QrState::Scanned(_) | QrState::Failed(_) => div()
                    .size(px(QR_SIZE))
                    .rounded_lg()
                    .bg(theme::bg_tile())
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_3xl()
                    .text_color(theme::text_muted())
                    .child(match &self.login.qr {
                        QrState::Scanned(_) => "✓",
                        QrState::Failed(_) => "!",
                        _ => "…",
                    })
                    .into_any_element(),
            })
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_bright())
                    .text_center()
                    .child(match &self.login.qr {
                        QrState::Scanned(_) => t("Check your phone!"),
                        _ => t("Log in with QR Code"),
                    }),
            )
            .child(
                div()
                    .text_sm()
                    .text_center()
                    .text_color(theme::text_muted())
                    .child(match &self.login.qr {
                        QrState::Scanned(name) => fill(
                            t("Confirm the login as {name} in the Discord app."),
                            &[("name", name)],
                        ),
                        QrState::Failed(error) => error.to_string(),
                        _ => t("Scan this with the Discord mobile app to log in instantly.")
                            .to_owned(),
                    }),
            )
            .when(
                matches!(self.login.qr, QrState::Scanned(_) | QrState::Failed(_)),
                |column| {
                    column.child(
                        div()
                            .id("qr-again")
                            .text_sm()
                            .text_color(theme::link())
                            .cursor_pointer()
                            .child(t("Show a new code"))
                            .on_click(cx.listener(|this, _, _, cx| this.start_qr_login(cx))),
                    )
                },
            );

        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::bg_darkest())
            .text_color(theme::text())
            .child(
                div()
                    .flex()
                    .items_center()
                    .rounded_lg()
                    .bg(theme::bg_chat())
                    .border_1()
                    .border_color(theme::divider())
                    .child(card)
                    .child(div().w(px(1.0)).h(px(280.0)).bg(theme::divider()))
                    .child(div().p_8().child(qr)),
            )
            .into_any_element()
    }
}
