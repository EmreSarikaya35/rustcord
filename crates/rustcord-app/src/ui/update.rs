//! Offering a newer build, and installing it when the user says yes.

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, FontWeight, SharedString, Task, div, px};

use super::overlays::floating;
use super::settings::{section, setting_row, toggle};
use super::widgets::{Handle, act, button, swallow_clicks};
use super::{Action, AppView, Setting};
use crate::i18n::{fill, t};
use crate::theme;
use crate::update::{self, Available, Progress};

/// How long after the start the first look for a newer build happens.
const FIRST_CHECK: Duration = Duration::from_secs(8);
/// How often a running app looks again.
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
const BAR_WIDTH: f32 = 380.0;

pub(crate) enum UpdateState {
    /// Nothing is known, or nothing newer was there when last asked.
    Idle,
    /// The user asked and the answer is on its way.
    Checking,
    /// The user asked and this is the newest build.
    UpToDate,
    Available(Available),
    Downloading {
        done: u64,
        total: u64,
    },
    Installing,
    Failed(SharedString),
}

pub(crate) struct Updater {
    pub(crate) state: UpdateState,
    /// Whether the window about the update is showing.
    prompt: bool,
    /// The build the user said "later" to; it is not offered again until
    /// the next start.
    later: Option<u64>,
    _watch: Option<Task<()>>,
    _job: Option<Task<()>>,
}

impl Updater {
    pub(crate) fn new() -> Self {
        Self {
            state: UpdateState::Idle,
            prompt: false,
            later: None,
            _watch: None,
            _job: None,
        }
    }

    fn busy(&self) -> bool {
        matches!(
            self.state,
            UpdateState::Checking | UpdateState::Downloading { .. } | UpdateState::Installing
        )
    }
}

impl AppView {
    /// Looks for a newer build shortly after the start and every hour
    /// after that, for as long as the setting is on.
    pub(crate) fn watch_for_updates(&mut self, cx: &mut Context<Self>) {
        if !update::supported() {
            return;
        }
        update::clean_up();
        self.updater._watch = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK).await;
            loop {
                let alive = this.update(cx, |this, cx| {
                    if this.settings.check_for_updates && !this.updater.busy() {
                        this.check_for_updates(false, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(CHECK_EVERY).await;
            }
        }));
    }

    /// Asks whether a newer build is out. When the user asked, the answer
    /// is shown whatever it is; otherwise only a newer build is.
    pub(crate) fn check_for_updates(&mut self, asked: bool, cx: &mut Context<Self>) {
        if self.updater.busy() {
            return;
        }
        if asked {
            self.updater.state = UpdateState::Checking;
            cx.notify();
        }
        let answer = update::check();
        self.updater._job = Some(cx.spawn(async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            let _ = this.update(cx, |this, cx| {
                let updater = &mut this.updater;
                // The user started something else in the meantime.
                if matches!(
                    updater.state,
                    UpdateState::Downloading { .. } | UpdateState::Installing
                ) {
                    return;
                }
                match answer {
                    Ok(Some(available)) => {
                        updater.prompt = asked || updater.later != Some(available.build);
                        updater.state = UpdateState::Available(available);
                    }
                    Ok(None) if asked => updater.state = UpdateState::UpToDate,
                    Ok(None) => updater.state = UpdateState::Idle,
                    Err(_) if asked => {
                        updater.state =
                            UpdateState::Failed(t("Could not look for a newer version.").into());
                    }
                    // A check nobody asked for fails quietly.
                    Err(_) => {}
                }
                cx.notify();
            });
        }));
    }

    /// Downloads the build that was offered, puts it in place and starts
    /// it.
    pub(crate) fn install_update(&mut self, cx: &mut Context<Self>) {
        let UpdateState::Available(available) = &self.updater.state else {
            return;
        };
        let total = available.size();
        let mut steps = update::install(available.clone());
        self.updater.state = UpdateState::Downloading { done: 0, total };
        self.updater.prompt = true;
        cx.notify();
        self.updater._job = Some(cx.spawn(async move |this, cx| {
            while let Some(step) = steps.recv().await {
                let alive = this.update(cx, |this, cx| {
                    match step {
                        Progress::Downloading { done, total } => {
                            this.updater.state = UpdateState::Downloading { done, total };
                        }
                        Progress::Installing => this.updater.state = UpdateState::Installing,
                        Progress::Ready(relaunch) => match update::relaunch(&relaunch) {
                            Ok(()) => cx.quit(),
                            Err(error) => {
                                crate::log::line(&format!("could not start again: {error}"));
                                this.updater.state = UpdateState::Failed(
                                    t("The update is installed. Close rustcord and open it again.")
                                        .into(),
                                );
                            }
                        },
                        Progress::Failed(error) => {
                            this.updater.state = UpdateState::Failed(error.into());
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Closes the window about the update without installing anything.
    pub(crate) fn dismiss_update(&mut self, cx: &mut Context<Self>) {
        if self.updater.busy() {
            return;
        }
        self.updater.prompt = false;
        match &self.updater.state {
            UpdateState::Available(available) => self.updater.later = Some(available.build),
            UpdateState::Failed(_) => self.updater.state = UpdateState::Idle,
            _ => {}
        }
        cx.notify();
    }

    /// The window that offers an update and shows it being installed. It
    /// lies over everything else, the login screen included.
    pub(crate) fn render_update_prompt(&self, handle: &Handle) -> Option<AnyElement> {
        if !self.updater.prompt {
            return None;
        }
        let title = |text: &'static str| {
            div()
                .text_size(px(20.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_bright())
                .child(text)
        };
        let buttons = || div().flex().justify_end().gap_2();
        let panel = || {
            swallow_clicks(
                floating()
                    .w(px(BAR_WIDTH + 40.0))
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .bg(theme::bg_chat()),
            )
        };
        let panel = match &self.updater.state {
            UpdateState::Available(available) => panel()
                .child(title(t("A new version of rustcord is here")))
                .child(div().child(fill(
                    t("Build {new} is out. You have build {old}."),
                    &[
                        ("new", &available.build),
                        ("old", &update::build().unwrap_or_default()),
                    ],
                )))
                .children((!available.notes.is_empty()).then(|| {
                    div()
                        .p_3()
                        .rounded_md()
                        .bg(theme::bg_input())
                        .text_sm()
                        .text_color(theme::text())
                        .child(available.notes.clone())
                }))
                .child(
                    div()
                        .text_sm()
                        .text_color(theme::text_muted())
                        .child(t("rustcord closes, updates and opens again by itself.")),
                )
                .child(
                    buttons()
                        .child(
                            button("update-later", t("Later"), theme::bg_selected())
                                .on_click(act(handle, Action::DismissUpdate)),
                        )
                        .child(
                            button("update-now", t("Update now"), theme::accent())
                                .on_click(act(handle, Action::InstallUpdate)),
                        ),
                ),
            UpdateState::Downloading { done, total } => {
                let part = if *total == 0 {
                    0.0
                } else {
                    (*done as f32 / *total as f32).clamp(0.0, 1.0)
                };
                panel()
                    .child(title(t("Downloading the update")))
                    .child(progress_bar(part))
                    .child(div().text_sm().text_color(theme::text_muted()).child(fill(
                        t("{done} of {total} MB"),
                        &[("done", &megabytes(*done)), ("total", &megabytes(*total))],
                    )))
            }
            UpdateState::Installing => panel()
                .child(title(t("Installing the update")))
                .child(progress_bar(1.0))
                .child(
                    div()
                        .text_sm()
                        .text_color(theme::text_muted())
                        .child(t("rustcord opens again in a moment.")),
                ),
            UpdateState::Failed(error) => panel()
                .child(title(t("The update did not work")))
                .child(div().child(error.clone()))
                .child(
                    buttons()
                        .child(
                            button("update-close", t("Close"), theme::bg_selected())
                                .on_click(act(handle, Action::DismissUpdate)),
                        )
                        .child(
                            button("update-page", t("Open the downloads page"), theme::accent())
                                .on_click(act(
                                    handle,
                                    Action::OpenUrl(update::DOWNLOADS_PAGE.to_owned()),
                                )),
                        ),
                ),
            UpdateState::Idle | UpdateState::Checking | UpdateState::UpToDate => return None,
        };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .bg(gpui_kit::black().opacity(0.7))
                .flex()
                .items_center()
                .justify_center()
                .child(panel)
                .into_any_element(),
        )
    }

    /// The part of the settings about updates.
    pub(super) fn render_update_settings(&self, handle: &Handle) -> Div {
        let version = match (update::build(), update::commit()) {
            (Some(build), Some(commit)) => fill(
                t("Build {build} ({commit})"),
                &[("build", &build), ("commit", &commit)],
            ),
            (Some(build), None) => fill(t("Build {build}"), &[("build", &build)]),
            (None, _) => t("A build made by hand; it does not update itself.").to_owned(),
        };
        let status: SharedString = match &self.updater.state {
            UpdateState::Idle => version.into(),
            UpdateState::Checking => t("Looking for a newer version…").into(),
            UpdateState::UpToDate => {
                format!("{version}. {}", t("This is the newest version.")).into()
            }
            UpdateState::Available(available) => fill(
                t("Build {new} is out. You have build {old}."),
                &[
                    ("new", &available.build),
                    ("old", &update::build().unwrap_or_default()),
                ],
            )
            .into(),
            UpdateState::Downloading { .. } => t("Downloading the update").into(),
            UpdateState::Installing => t("Installing the update").into(),
            UpdateState::Failed(error) => error.clone(),
        };
        let control = match &self.updater.state {
            UpdateState::Available(_) => button("update-install", t("Update now"), theme::accent())
                .on_click(act(handle, Action::InstallUpdate)),
            _ => button("update-check", t("Check for updates"), theme::bg_selected())
                .when(!update::supported(), |button| button.opacity(0.5))
                .on_click(act(handle, Action::CheckForUpdates)),
        };
        div()
            .child(section(t("Updates")))
            .child(setting_row(t("Version"), status, control))
            .child(toggle(
                handle,
                t("Check for updates automatically"),
                t("Ask when a new version is out. Nothing is installed without your yes."),
                self.settings.check_for_updates,
                Setting::CheckForUpdates,
            ))
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
}

fn progress_bar(part: f32) -> Div {
    div()
        .w(px(BAR_WIDTH))
        .h(px(8.0))
        .rounded_full()
        .bg(theme::bg_input())
        .child(
            div()
                .w(px(BAR_WIDTH * part))
                .h_full()
                .rounded_full()
                .bg(theme::accent()),
        )
}
