//! The sidebar every window shares: the logo, the five places (Library, Record, Screenshots,
//! Image tools, Teleprompter) and the "Everything stays on this Mac" card. On a narrow
//! window it's a rail of icons.
//!
//! The places are pages of the main window. Other windows (the screenshot editor, an Image
//! tools window opened during a recording) draw the same sidebar and reach the main window
//! through `go`.

use crate::editor::icons;
use crate::theme as tk;
use crate::{Clipper, art, mascot, menubar, ui};
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{AnyWindowHandle, App, ClickEvent, Div, FontWeight, Global, SharedString, WeakEntity, Window, div, img, px, rgb};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Library,
    Record,
    /// The Library, showing screenshots only.
    Screenshots,
    Tools,
    Teleprompter,
}

impl Page {
    const ALL: [Page; 5] = [Page::Library, Page::Record, Page::Screenshots, Page::Tools, Page::Teleprompter];

    fn label(self) -> &'static str {
        match self {
            Page::Library => "Library",
            Page::Record => "Record",
            Page::Screenshots => "Screenshots",
            Page::Tools => "Image tools",
            Page::Teleprompter => "Teleprompter",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Page::Library => icons::library(),
            Page::Record => icons::record(),
            Page::Screenshots => icons::screenshot(),
            Page::Tools => icons::tools(),
            Page::Teleprompter => icons::script(),
        }
    }
}

/// The main window and its view, for the other windows.
struct Main(WeakEntity<Clipper>, AnyWindowHandle);
impl Global for Main {}

/// Called once by the main window.
pub fn register(clipper: WeakEntity<Clipper>, window: AnyWindowHandle, cx: &mut App) {
    cx.set_global(Main(clipper, window));
}

/// Runs `f` on the main window's view with its window, once the current update is over.
/// `f` returns whether it took the request; if not (or there's no main window), `otherwise`
/// runs.
pub fn with_main(cx: &mut App, f: impl FnOnce(&mut Clipper, &mut Window, &mut gpui_kit::Context<Clipper>) -> bool + 'static, otherwise: impl FnOnce(&mut App) + 'static) {
    let main = cx.try_global::<Main>().and_then(|m| Some((m.0.upgrade()?, m.1)));
    cx.defer(move |cx| {
        let took = main.is_some_and(|(clipper, window)| window.update(cx, |_, window, cx| clipper.update(cx, |c, cx| f(c, window, cx))).unwrap_or(false));
        if !took {
            otherwise(cx);
        }
    });
}

/// Opens `page` in the main window and brings it forward.
pub fn go(page: Page, cx: &mut App) {
    with_main(
        cx,
        move |c, _, cx| {
            c.go_to(page, cx);
            c.show_main(cx);
            true
        },
        |_| {},
    );
}

/// Shows the folder finished files are saved to, or the recordings while there are none.
fn show_files(cx: &mut App) {
    with_main(
        cx,
        |c, _, cx| {
            let dir = if c.out_dir.is_dir() { c.out_dir.clone() } else { crate::recorder::working_root() };
            let _ = std::fs::create_dir_all(&dir);
            cx.open_with_system(&dir);
            true
        },
        |_| {},
    );
}

/// Opens the Settings card in the main window (or closes it).
fn settings(cx: &mut App) {
    with_main(
        cx,
        |c, window, cx| {
            c.toggle_settings(window, cx);
            c.show_main(cx);
            true
        },
        |_| {},
    );
}

/// The gear that opens Settings, with a dot while an update waits.
fn settings_button() -> Div {
    let ready = menubar::badge();
    div()
        .relative()
        .flex_none()
        .child(ui::icon_button("nav-settings", icons::settings(), if ready { "Settings. Update ready" } else { "Settings" }).size(px(tk::CONTROL_H)).on_click(|_: &ClickEvent, _, cx| settings(cx)))
        .when(ready, |d| d.child(div().absolute().top(px(3.)).right(px(3.)).size(px(8.)).rounded_full().bg(rgb(tk::accent()))))
}

/// The sidebar's width in this window.
pub fn width(window: &Window) -> f32 {
    if f32::from(window.viewport_size().width) < tk::RAIL_BELOW { tk::RAIL_W } else { tk::NAV_W }
}

/// The sidebar. `current` is highlighted; `enabled` is off while a recording or export runs
/// (its window has to stay on it).
pub fn sidebar(current: Option<Page>, enabled: bool, window: &Window, _: &App) -> Div {
    let rail = width(window) == tk::RAIL_W;
    // The card at the bottom needs room under the five places.
    let tall = f32::from(window.viewport_size().height) >= 660.0;
    let items = Page::ALL.into_iter().map(|p| {
        let on = current == Some(p);
        let item = div()
            .id(SharedString::from(p.label()))
            .h(px(42.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(tk::S3))
            .rounded(px(tk::R_TILE))
            .text_size(px(tk::T14))
            .when(rail, |d| d.justify_center().tooltip(crate::tip(p.label())))
            .when(!rail, |d| d.px(px(tk::S3 + 2.0)))
            .when(on, |d| d.bg(rgb(tk::raised())).text_color(rgb(tk::text())).font_weight(FontWeight::MEDIUM))
            .when(!on, |d| d.text_color(rgb(tk::text_soft())))
            .when(!on && enabled, |d| d.hover(|d| d.text_color(rgb(tk::text()))))
            .when(!enabled && !on, |d| d.opacity(0.5))
            .child(p.icon().size(px(tk::ICON)))
            .when(!rail, |d| d.child(p.label()));
        if enabled { ui::focusable(item.cursor_pointer()).on_click(move |_: &ClickEvent, _, cx| go(p, cx)).into_any_element() } else { item.into_any_element() }
    });
    div()
        .w(px(width(window)))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .pt(px(tk::TRAFFIC_H))
        .px(px(tk::S4 + 2.0))
        .pb(px(tk::S4 + 2.0))
        .gap(px(tk::S6))
        .border_r_1()
        .border_color(ui::hairline())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(tk::S2 + 2.0))
                .when(rail, |d| d.justify_center())
                .when(!rail, |d| d.pl(px(tk::S2 + 2.0)))
                .child(img(art::image(art::Drawing::Logo, false)).w(px(art::LOGO_W)).h(px(art::LOGO_H)))
                .when(!rail, |d| {
                    d.child(div().font_family(tk::display()).text_size(px(tk::T25)).line_height(px(30.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tk::accent())).child(crate::APP_NAME.to_lowercase()))
                        .child(settings_button().ml_auto())
                }),
        )
        .child(div().flex().flex_col().gap(px(tk::S1)).children(items))
        .child(
            div()
                .mt_auto()
                .flex()
                .flex_col()
                .gap(px(tk::S3))
                .when(rail, |d| d.items_center().child(settings_button()))
                .when(tall, |d| d.child(if rail { files_button() } else { files_card() })),
        )
}

/// The rail's version of the card: just the button.
fn files_button() -> Div {
    div().flex().justify_center().child(
        ui::focusable(
            div()
                .id("nav-files")
                .size(px(ui::ICON_BTN))
                .rounded_full()
                .bg(rgb(tk::accent()))
                .text_color(rgb(tk::on_accent()))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|d| d.bg(rgb(tk::accent_soft())))
                .tooltip(crate::tip("Everything stays on this Mac. Show in folder")),
        )
        .child(icons::folder().size(px(tk::ICON)))
        .on_click(|_: &ClickEvent, _, cx| show_files(cx)),
    )
}

fn files_card() -> Div {
    const MASCOT_H: f32 = 90.0;
    div()
        .relative()
        .overflow_hidden()
        .rounded(px(tk::R_PANEL))
        .bg(rgb(tk::accent()))
        .text_color(rgb(tk::on_accent()))
        .px(px(tk::S4 + 2.0))
        .pt(px(tk::S5))
        .pb(px(tk::S4 + 2.0))
        .flex()
        .flex_col()
        .gap(px(tk::S2 + 2.0))
        .child(img(mascot::image(MASCOT_H as u32 * 2)).absolute().top(px(tk::S2)).right(px(tk::S4)).h(px(MASCOT_H)).w(px(MASCOT_H * mascot::aspect())))
        .child(div().pt(px(80.)).font_family(tk::display()).text_size(px(tk::T20)).line_height(px(22.)).font_weight(FontWeight::BOLD).whitespace_nowrap().child(div().child("Everything stays")).child(div().child("on this Mac")))
        .child(div().text_size(px(tk::T13)).line_height(px(18.)).child("No account, no cloud. Captions and cutouts run offline."))
        .child(
            ui::focusable(
                div()
                    .id("nav-files")
                    .mt(px(tk::S1))
                    .h(px(tk::BUTTON_H))
                    .pl(px(tk::S4 + 2.0))
                    .pr(px(tk::S2 - 1.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded_full()
                    .bg(rgb(tk::INK))
                    .text_color(rgb(tk::PAPER))
                    .text_size(px(tk::T14))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(tk::DARK.pressed))),
            )
            .child("Show in folder")
            .child(div().size(px(30.)).rounded_full().bg(rgb(tk::DARK.raised)).flex().items_center().justify_center().child(icons::go().size(px(14.))))
            .on_click(|_: &ClickEvent, _, cx| show_files(cx)),
        )
}
