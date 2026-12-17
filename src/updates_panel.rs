//! Updates, as people see them: the Settings card that floats over the page (opened by the gear
//! in the sidebar), the "Update ready" toast, the dot on the gear and the menu bar icon, and
//! what the app is busy with (`Clipper::busy`), which is what an update waits for.
//!
//! The updater itself (`crate::updater`) knows nothing about windows.

use crate::editor::icons;
use crate::theme as tk;
use crate::ui::{self, Switch};
use crate::updater::{Busy, Channel, Problem, Saving, State, Then, Unavailable};
use crate::{Clipper, HeaderMenu, Stage, menubar, motion, nav, tools};
use gpui_kit::component::{Disableable, text::TextView};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClickEvent, Context, Div, FontWeight, KeyDownEvent, SharedString, Window, div, px, rgb};
use std::time::SystemTime;

const CARD_W: f32 = 360.0;

impl Stage {
    /// What this stage is in the middle of. (Every stage is spelled out: a new one has to say.)
    pub(crate) fn busy(&self) -> Option<Busy> {
        match self {
            Stage::Idle | Stage::Review | Stage::Error(_) => None,
            Stage::Starting => Some(Busy::Countdown),
            Stage::Recording => Some(Busy::Recording),
            Stage::Processing => Some(Busy::Processing),
            Stage::Exporting => Some(Busy::Exporting),
        }
    }
}

impl Clipper {
    /// Everything going on that a restart would cut short, in any window.
    pub(crate) fn busy(&self, cx: &App) -> Vec<Busy> {
        let when = |on: bool, b: Busy| on.then_some(b);
        [
            self.stage.busy(),
            when(self.recorder.is_some(), Busy::Recording),
            when(self.stt.is_some(), Busy::Transcribing),
            when(self.download.is_some(), Busy::Downloading),
            self.tools.read(cx).busy(),
            tools::window_busy(cx),
            when(self.shot_busy || self.selector.is_some(), Busy::Capturing),
            when(Saving::any(), Busy::Saving),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub(crate) fn tick_updates(&mut self, cx: &mut Context<Self>) {
        let busy = self.busy(cx);
        if self.updates.tick(SystemTime::now(), &busy) {
            cx.notify();
        }
        // The other windows draw the same gear.
        if menubar::set_badge(self.updates.ready()) {
            cx.refresh_windows();
        }
    }

    /// "Restart to update". The gate has the last word: the button may be older than what's
    /// going on now.
    fn restart_to_update(&mut self, cx: &mut Context<Self>) {
        crate::editor::view::save_all(cx);
        match self.updates.apply(Then::Restart, &self.busy(cx)) {
            Ok(true) => return cx.quit(),
            // It didn't work out: the card says why.
            Ok(false) | Err(_) => self.header_menu = HeaderMenu::Settings,
        }
        cx.notify();
    }

    /// The app is quitting: install a waiting update on the way out. Not when that cut something
    /// short: then it's still there next time.
    pub(crate) fn update_on_quit(&mut self, cx: &App) {
        let _ = self.updates.apply(Then::Quit, &self.busy(cx));
    }

    pub(crate) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.header_menu == HeaderMenu::Settings {
            return self.close_settings(window, cx);
        }
        self.header_menu = HeaderMenu::Settings;
        window.focus(&self.settings_focus, cx);
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.header_menu = HeaderMenu::None;
        // Back to the page (`focus_page` hands it the keyboard).
        window.blur(cx);
        cx.notify();
    }

    /// The Settings card, beside the gear that opens it.
    pub(crate) fn settings_card(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if self.header_menu != HeaderMenu::Settings {
            return None;
        }
        let close = ui::icon_button("settings-close", icons::close(), "Close").size(px(tk::CONTROL_H)).on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_settings(window, cx)));
        let card = ui::popover()
            .id("settings-card")
            .track_focus(&self.settings_focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    this.close_settings(window, cx);
                }
                // The page under the card takes no keys.
                cx.stop_propagation();
            }))
            .w(px(CARD_W))
            .p(px(tk::S5))
            .flex()
            .flex_col()
            .gap(px(tk::S4))
            .child(div().flex().items_start().justify_between().child(div().flex().flex_col().child(ui::eyebrow("Settings")).child(ui::heading("Updates"))).child(close))
            .children(self.updates_body(window, cx));
        let rail = nav::width(window) == tk::RAIL_W;
        let at = div().absolute().left(px(nav::width(window) + tk::S2));
        // The gear is at the top of the sidebar, or at the bottom of the rail.
        let at = if rail { at.bottom(px(tk::S4)) } else { at.top(px(tk::TRAFFIC_H - tk::S2)) };
        Some(
            div()
                .absolute()
                .inset_0()
                .child(div().id("settings-dismiss").absolute().inset_0().on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_settings(window, cx))))
                .child(at.occlude().child(motion::enter("settings-in", motion::ASIDE, card))),
        )
    }

    fn updates_body(&self, window: &Window, cx: &mut Context<Self>) -> Vec<Div> {
        let up = &self.updates;
        let now = up.installed();
        let version = div().text_size(px(tk::T14)).font_weight(FontWeight::MEDIUM).child(format!("{} {}", crate::APP_NAME, now.version));
        let line = |s: SharedString| div().text_size(px(tk::T13)).line_height(px(19.)).text_color(rgb(tk::text_soft())).child(s);
        if let Some(why) = up.unavailable() {
            let why = match why {
                Unavailable::Development => "Updates are unavailable in development builds",
                Unavailable::ReadOnly => "Move Clipper to your Applications folder to get updates",
            };
            return vec![div().flex().flex_col().gap(px(tk::S1)).child(version).child(line(why.into()))];
        }
        let busy = self.busy(cx).first().copied();
        let state = up.state();
        let action = match state {
            State::Checking { .. } | State::Downloading { .. } => None,
            State::Ready(_) => Some(
                ui::primary_button("update-restart")
                    .h(px(tk::CONTROL_H))
                    .px(px(tk::S4))
                    .label("Restart to update")
                    .disabled(busy.is_some())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.restart_to_update(cx))),
            ),
            State::Idle { offered: Some(_) } => Some(ui::paper_button("update-download", cx).label("Download").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.updates.download();
                cx.notify();
            }))),
            State::Idle { offered: None } | State::Failed(_) | State::UpToDate => Some(ui::small_button("update-check", cx).label("Check now").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.updates.check(true, SystemTime::now());
                cx.notify();
            }))),
        };
        let status = div()
            .flex()
            .flex_col()
            .gap(px(tk::S3))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(tk::S3))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).child(version).child(line(status_line(state, busy))))
                    .children(action),
            )
            .children(match state {
                State::Downloading { percent, .. } => Some(ui::step_bar("update-percent", *percent as f32 / 100.0)),
                _ => None,
            });
        let settings = up.settings();
        let automatic = Switch::new("update-auto").checked(settings.automatic).label("Download updates automatically").on_click(cx.listener(|this, on: &bool, _, cx| {
            this.updates.set_automatic(*on);
            cx.notify();
        }));
        let channels = Channel::ALL
            .map(|c| {
                let pick: ui::OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.updates.set_channel(c, SystemTime::now());
                    cx.notify();
                }));
                (c.label().into(), settings.channel == c, pick)
            })
            .into_iter()
            .collect();
        let channel = div()
            .flex()
            .flex_col()
            .gap(px(tk::S2))
            .child(
                div().flex().items_center().justify_between().gap(px(tk::S4)).child(div().text_size(px(tk::T14)).font_weight(FontWeight::MEDIUM).child("Versions")).child(div().w(px(160.)).child(ui::segmented("update-channel", channels))),
            )
            .child(ui::hint(match settings.channel {
                Channel::Stable => "Finished versions only.",
                Channel::Beta => "New features early, with rough edges.",
            }));
        let newest = up.newest();
        let notes = (!newest.notes.trim().is_empty()).then(|| {
            use gpui_kit::component::scroll::ScrollableElement;
            // What's left of the window, so the card never runs off it.
            let room = (f32::from(window.viewport_size().height) - 420.0).clamp(90.0, 240.0);
            div()
                .flex()
                .flex_col()
                .gap(px(tk::S2))
                .pt(px(tk::S4))
                .border_t_1()
                .border_color(ui::hairline())
                .child(div().text_size(px(tk::T14)).font_weight(FontWeight::MEDIUM).child(format!("What's new in {}", newest.version)))
                .child(
                    div().max_h(px(room)).flex().flex_col().child(
                        div()
                            .id("update-notes")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .text_size(px(tk::T13))
                            .line_height(px(19.))
                            .text_color(rgb(tk::text_soft()))
                            .child(TextView::markdown(SharedString::from(format!("notes-{}", newest.version)), newest.notes)),
                    ),
                )
        });
        [status, div().pt(px(tk::S4)).border_t_1().border_color(ui::hairline()).child(automatic), channel].into_iter().chain(notes).collect()
    }

    /// "Update ready", on the app's pages. Not over a recording being edited, or anything that's
    /// going on: the dot says it there.
    pub(crate) fn update_toast(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !matches!(self.stage, Stage::Idle) || self.header_menu == HeaderMenu::Settings || !self.updates.announce(&self.busy(cx)) {
            return None;
        }
        let restart = ui::paper_button("toast-restart", cx).label("Restart to update").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.restart_to_update(cx)));
        let later = ui::ghost_button("toast-later").h(px(tk::CONTROL_H)).px(px(tk::S3)).label("Later").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.updates.later();
            cx.notify();
        }));
        Some(ui::toast_layer("update-toast", ui::toast_pill().occlude().child("Update ready").child(div().flex().items_center().gap(px(tk::S1)).child(later).child(restart)), None))
    }
}

fn status_line(state: &State, busy: Option<Busy>) -> SharedString {
    match (state, busy) {
        (State::Idle { offered: None }, _) => "Checks for updates twice a day".into(),
        (State::Idle { offered: Some(r) }, _) => format!("Version {} is available", r.version).into(),
        (State::Checking { .. }, _) => "Checking for updates".into(),
        (State::Downloading { release, percent, .. }, _) => format!("Downloading {}, {percent}%", release.version).into(),
        (State::Ready(r), None) => format!("Version {} is ready", r.version).into(),
        (State::Ready(r), Some(b)) => format!("Version {} can install when {}", r.version, b.label()).into(),
        (State::UpToDate, _) => "You're up to date".into(),
        (State::Failed(p), _) => match p {
            Problem::Offline => "You're offline. Connect and try again.",
            Problem::Feed => "Can't check right now. Try again later.",
            Problem::Damaged => "The download was damaged, so it was deleted. Try again.",
            Problem::Disk => "Couldn't install the update. Check your free space and try again.",
        }
        .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::{Release, Version};

    /// With the updater's own gate test: these stages hand the gate something to hold on to.
    #[test]
    fn recording_and_exporting_keep_updates_out() {
        assert_eq!(Stage::Starting.busy(), Some(Busy::Countdown));
        assert_eq!(Stage::Recording.busy(), Some(Busy::Recording));
        assert_eq!(Stage::Processing.busy(), Some(Busy::Processing));
        assert_eq!(Stage::Exporting.busy(), Some(Busy::Exporting));
        for s in [Stage::Idle, Stage::Review, Stage::Error("x".into())] {
            assert_eq!(s.busy(), None);
        }
    }

    #[test]
    fn the_status_line_is_short_and_plain() {
        let r = Release { version: Version::new(1, 0, 1), notes: String::new() };
        let states = [
            State::Idle { offered: None },
            State::Idle { offered: Some(r.clone()) },
            State::Checking { asked: true },
            State::Downloading { release: r.clone(), percent: 7, asked: false },
            State::Ready(r.clone()),
            State::UpToDate,
            State::Failed(Problem::Offline),
            State::Failed(Problem::Feed),
            State::Failed(Problem::Damaged),
            State::Failed(Problem::Disk),
        ];
        for s in &states {
            for busy in [None].into_iter().chain(Busy::ALL.map(Some)) {
                let line = status_line(s, busy);
                assert!(!line.is_empty() && line.len() <= 70, "{line}");
                assert!(line.chars().next().unwrap().is_uppercase() && !line.contains(['!', '—']), "{line}");
            }
        }
        assert_eq!(status_line(&State::Ready(r), Some(Busy::Exporting)), "Version 1.0.1 can install when your export is done");
    }
}
