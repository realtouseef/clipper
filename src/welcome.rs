//! The first-launch page: why Clipper asks for Screen Recording, the microphone and the
//! camera, a button for each, and where files go. It shows once, while Screen Recording
//! isn't allowed yet (`permissions::first_launch`); leaving it opens the Library.

use crate::art::{self, Drawing};
use crate::editor::icons;
use crate::permissions::{self, Access, Permission};
use crate::theme as tk;
use crate::{Clipper, Screen, motion, nav, ui};
use gpui_kit::prelude::*;
use gpui_kit::{ClickEvent, Context, Div, FontWeight, Window, div, img, px, rgb};
use std::time::Duration;

/// What the page shows: each permission, as last read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Welcome {
    access: [Access; 3],
    /// Screen Recording was asked for here. macOS asks only once, so the next press opens
    /// System Settings.
    asked_screen: bool,
}

impl Welcome {
    fn read(asked_screen: bool) -> Self {
        let access = Permission::ALL.map(|p| match p.access() {
            Access::NotAsked if p == Permission::Screen && asked_screen => Access::Denied,
            a => a,
        });
        Self { access, asked_screen }
    }

    fn of(&self, p: Permission) -> Access {
        self.access[Permission::ALL.iter().position(|&x| x == p).unwrap_or(0)]
    }
}

impl Clipper {
    pub(crate) fn show_welcome(&mut self, cx: &mut Context<Self>) {
        self.screen = Screen::Welcome(Welcome::read(false));
        cx.notify();
        // The answers are given outside the app (macOS's alerts, System Settings).
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(700)).await;
                let on = this.update(cx, |c, cx| {
                    let Screen::Welcome(was) = c.screen else { return false };
                    let now = Welcome::read(was.asked_screen);
                    if now != was {
                        c.screen = Screen::Welcome(now);
                        cx.notify();
                    }
                    true
                });
                if !matches!(on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn leave_welcome(&mut self, page: nav::Page, cx: &mut Context<Self>) {
        permissions::welcomed();
        self.go_to(page, cx);
    }

    /// Asks for a permission, or opens its switch in System Settings once it was turned down.
    fn allow(&mut self, p: Permission, cx: &mut Context<Self>) {
        let Screen::Welcome(mut w) = self.screen else { return };
        match w.of(p) {
            Access::Allowed => return,
            Access::NotAsked => p.ask(),
            Access::Denied => cx.open_url(p.settings_url()),
        }
        w.asked_screen |= p == Permission::Screen;
        self.screen = Screen::Welcome(Welcome::read(w.asked_screen));
        cx.notify();
    }

    pub(crate) fn welcome_page(&self, w: Welcome, window: &Window, cx: &mut Context<Self>) -> Div {
        let logo = div()
            .flex()
            .items_center()
            .gap(px(tk::S2 + 2.0))
            .child(img(art::image(Drawing::Logo, false)).w(px(art::LOGO_W)).h(px(art::LOGO_H)))
            .child(div().font_family(tk::display()).text_size(px(tk::T25)).line_height(px(30.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tk::accent())).child(crate::APP_NAME.to_lowercase()));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(ui::page_header(logo, div().text_size(px(tk::T13)).text_color(rgb(tk::text_soft())).child("First launch")))
            .child(self.welcome_hero(w, window, cx))
            .child(ui::split_page(self.welcome_rows(w, cx), welcome_files()))
    }

    fn welcome_hero(&self, w: Welcome, window: &Window, cx: &mut Context<Self>) -> Div {
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let ready = w.of(Permission::Screen) == Access::Allowed;
        let main = if ready {
            ui::primary_button("welcome-go").label("Start recording").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.leave_welcome(nav::Page::Record, cx)))
        } else {
            let label = if w.of(Permission::Screen) == Access::Denied { "Open System Settings" } else { "Allow Screen Recording" };
            ui::primary_button("welcome-allow").label(label).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.allow(Permission::Screen, cx)))
        };
        let skip = ui::hero_button("welcome-skip", cx)
            .label(if ready { "Open the Library" } else { "Skip for now" })
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.leave_welcome(nav::Page::Library, cx)));
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(tk::S3))
            .child(motion::enter(
                "welcome-head",
                motion::welcome_words(0),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(tk::S3))
                    .child(ui::hero_eyebrow(format!("Welcome to {}", crate::APP_NAME)))
                    .child(ui::headline("Three permissions,\nthen you're recording", if vw < 1240.0 { tk::T36 } else { tk::T44 })),
            ))
            .child(motion::enter(
                "welcome-why",
                motion::welcome_words(1),
                div().max_w(px(440.)).text_size(px(tk::T14)).line_height(px(20.)).text_color(rgb(tk::hero_text())).child("macOS asks once for each. Nothing leaves your Mac: no account, no analytics, no cloud."),
            ))
            .child(motion::enter("welcome-do", motion::welcome_words(2), div().pt(px(tk::S2)).flex().gap(px(tk::S3)).child(main).child(skip)));
        // The tiles do what the rows below do; the next one to allow is orange.
        let next = Permission::ALL.into_iter().find(|&p| w.of(p) != Access::Allowed);
        let tiles = [(Permission::Screen, "Screen\nRecording", Drawing::Screen), (Permission::Microphone, "Microphone", Drawing::Microphone), (Permission::Camera, "Camera", Drawing::Camera)]
            .into_iter()
            .enumerate()
            .map(|(i, (p, name, d))| {
                let tile = ui::tile(("welcome-tile", i), i + 1, name, d, next == Some(p)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.allow(p, cx)));
                motion::enter(("welcome-tile-in", i), motion::welcome_tile(i), tile)
            });
        ui::hero().h(px(if vh < 800.0 { 260.0 } else { 310.0 })).pl(px(ui::HERO_PAD)).child(text).child(ui::tiles("welcome-tiles", ui::tiles_w(3, vw < 1240.0), tiles))
    }

    fn welcome_rows(&self, w: Welcome, cx: &mut Context<Self>) -> Div {
        let rows = [
            (Permission::Screen, icons::monitor(), "Screen Recording", "Recordings and screenshots. macOS may reopen Clipper."),
            (Permission::Microphone, icons::mic(), "Microphone", "Your voice in recordings. Without it: video only."),
            (Permission::Camera, icons::video(), "Camera", "The webcam track. Without it: no webcam."),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (p, icon, name, why))| {
            let a = w.of(p);
            let control = match a {
                Access::Allowed => ui::tag("Allowed", Some(tk::accent())).bg(rgb(tk::card())).into_any_element(),
                Access::NotAsked => ui::paper_button(("welcome-ask", i), cx).label("Allow").tooltip(format!("Allow {name}")).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.allow(p, cx))).into_any_element(),
                Access::Denied => ui::small_button(("welcome-ask", i), cx).label("Open Settings").tooltip(format!("Turn {name} on in System Settings")).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.allow(p, cx))).into_any_element(),
            };
            ui::setting_row(icon, a == Access::Allowed, name, why, control)
        });
        use gpui_kit::component::scroll::ScrollableElement;
        div().flex_1().min_w_0().h_full().child(
            div().id("welcome-rows").size_full().overflow_y_scrollbar().child(
                div()
                    .px(px(tk::PAGE_X))
                    .pt(px(tk::S6))
                    .pb(px(tk::S6))
                    .flex()
                    .flex_col()
                    .child(ui::hint("Permissions"))
                    .child(ui::heading("Why Clipper asks"))
                    .child(div().pt(px(tk::S3)).children(rows))
                    .child(div().pt(px(tk::S3)).text_size(px(tk::T12)).text_color(rgb(tk::text_soft())).child("Said no by mistake? Turn it on in System Settings › Privacy & Security, then restart Clipper.")),
            ),
        )
    }
}

fn welcome_files() -> Div {
    let dot = Some(tk::accent());
    ui::aside(
        "welcome-files",
        ui::heading("Where files go"),
        None::<Div>,
        div()
            .flex()
            .flex_col()
            .gap(px(tk::S3))
            .child(ui::info_card("Exported videos and GIFs", Some(ui::tag("Videos", dot)), "Movies › Clipper", false))
            .child(ui::info_card("Screenshots and edits", Some(ui::tag("Pictures", dot)), "Pictures › Clipper", false))
            .child(ui::info_card("Settings, shortcuts and models", Some(ui::tag("App", Some(tk::text_soft()))), "Application Support › Clipper", false)),
    )
}
