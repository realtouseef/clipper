//! The Record page (idle, before a take): the hero with the live preview, the Record pill and
//! the sources as tiles; under it what gets recorded, one row each, and the layout column.
//!
//! A card or row that has more settings opens them in the column (`Panel`), so every setting
//! is one click from here.

use crate::art::Drawing;
use crate::editor::icons;
use crate::layout::Placement;
use crate::theme as tk;
use crate::ui::{self, Switch};
use crate::{Clipper, Panel, backgrounds, display_path, mic_settings, nav, region};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClickEvent, Div, FontWeight, Stateful, Window, div, px, rgb};

/// What the rows under the hero need; the hero gets the rest, between these.
const ROWS_H: f32 = 5.0 * ui::ROW_H + 110.0;
const HERO: (f32, f32) = (264.0, 640.0);

impl Clipper {
    pub(crate) fn studio(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let header = ui::page_header(ui::page_title("Record", "New recording"), self.format_tabs(cx));
        let hero = self.studio_hero(window, cx);
        let rows = self.input_rows(cx);
        let main = div()
            .id("studio-rows")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px(px(tk::PAGE_X))
            .pt(px(tk::S6))
            .pb(px(tk::S4))
            .child(ui::eyebrow("Inputs"))
            .child(ui::heading("What gets recorded").pb(px(tk::S4 - 2.0)))
            .children(rows);
        let aside = match self.panel {
            Panel::Overview => self.layout_aside(cx),
            p => self.panel_aside(p, "Layout", cx),
        };
        div().size_full().flex().flex_col().child(header).child(hero).child(ui::split_page(main, aside))
    }

    fn studio_hero(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let vp = window.viewport_size();
        let hero_w = f32::from(vp.width) - nav::width(window) - 2.0 * tk::PAGE_X;
        let hero_h = (f32::from(vp.height) - tk::HEADER_H - 2.0 * tk::S7 - ROWS_H).clamp(HERO.0, HERO.1);
        let (ow, oh) = self.layout.canvas();
        let fit = ui::hero_fit(hero_w, hero_h, ow as f32 / oh as f32, 320.0);
        let (cw, ch) = fit.picture;
        let floating = self.webcam.enabled && matches!(self.layout.placement, Placement::Float(..));
        let preview = div()
            .relative()
            .flex_none()
            .rounded(px(tk::R_PANEL))
            .shadow(ui::float_shadow())
            .child(self.canvas(cw, ch, window, cx))
            .when(floating && cw > 180.0, |d| {
                d.child(
                    div().absolute().top(px(tk::S3 + 2.0)).left_0().right_0().flex().justify_center().child(
                        div().px(px(tk::S2 + 2.0)).h(px(24.)).flex().items_center().rounded_full().bg(tk::scrim(0.72)).text_size(px(tk::T11)).font_weight(FontWeight::MEDIUM).text_color(rgb(tk::ON_VIDEO)).child("Drag the webcam to move it"),
                    ),
                )
            });
        let record = ui::primary_button("record")
            .h(px(tk::BUTTON_XL))
            .px(px(tk::S5))
            .text_size(px(tk::T16))
            .child(div().size(px(14.)).rounded_full().bg(rgb(tk::on_accent())))
            .child(div().pl(px(tk::S1)).child("Record"))
            .tooltip("Record the screen")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start_recording(cx)));
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(tk::S3))
            .child(ui::hero_eyebrow("Pick a source, then record"))
            .child(ui::headline("Record once.\nPost everywhere.", fit.headline))
            .child(record.mt(px(tk::S2)))
            .child(div().text_size(px(tk::T12)).line_height(px(17.)).text_color(rgb(tk::hero_faint())).child(format!(
                "Stop with {}. Clipper's own windows never appear in the recording.",
                self.hotkey_config.stop.label()
            )));
        let tiles: Vec<Stateful<Div>> = self.source_tiles(cx).into_iter().take(fit.tiles).collect();
        ui::hero().h(px(hero_h)).pl(px(ui::HERO_PAD)).gap(px(tk::S7)).child(preview).child(text).child(ui::tiles(fit.bleed, tiles))
    }

    /// Full screen, a region, and the teleprompter on top of either.
    fn source_tiles(&self, cx: &mut Context<Self>) -> [Stateful<Div>; 3] {
        let script = self.prompter_script().is_some();
        [
            ui::tile("src-display", 1, "Full\nscreen", Drawing::FullScreen, !self.use_region).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.use_region = false;
                this.recompute();
                cx.notify();
            })),
            // Always lets you draw: a new region, or adjust the current one.
            ui::tile("src-region", 2, "Region\nyou select", Drawing::Region, self.use_region).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if this.use_region || this.region.is_none() {
                    this.open_selector(cx);
                } else {
                    this.use_region = true;
                    this.recompute();
                }
                cx.notify();
            })),
            // On for this recording; without a script yet, the page to write one.
            ui::tile("src-script", 3, "Teleprompter\nscript", Drawing::Teleprompter, script).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if this.prompter.active_text().is_some() {
                    this.set_prompter_on(!script, cx);
                } else {
                    this.go_to(nav::Page::Teleprompter, cx);
                }
            })),
        ]
    }

    /// Display, microphone, webcam, click highlights and auto-zoom.
    fn input_rows(&mut self, cx: &mut Context<Self>) -> Vec<Div> {
        let me = cx.weak_entity();
        let open = move |p: Panel, _: &mut Context<Self>| {
            let me = me.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |this, cx| this.show_panel(p, cx));
            }
        };

        let (w, h, _) = self.capture_size();
        let (source, change) = match self.source() {
            region::Source::Region(_) => (format!("Region · {w} × {h}"), ui::small_button("row-display", cx).label("Change").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_selector(cx)))),
            region::Source::Display(_) => {
                let list = crate::displays();
                let name = list.get(self.settings.display).or(list.first()).map_or("Main display", |d| d.0.as_str());
                (format!("{name} · {w} × {h}"), ui::small_button("row-display", cx).label("Change").on_click(open(Panel::Output, cx)))
            }
        };
        let display = ui::setting_link("row-display-open", icons::monitor(), true, "Display", source, change, open(Panel::Output, cx));

        let meter = self.mic.update(cx, |m, _| m.meter());
        let on = meter.on;
        let device = if on { meter.device.clone() } else { "Recording without audio".into() };
        let mic_switch = Switch::new("row-mic").checked(on).name("Microphone").on_click(cx.listener(|this, v: &bool, _, cx| {
            let v = *v;
            this.mic.update(cx, |m, cx| m.set_enabled(v, cx));
            cx.notify();
        }));
        let mic = ui::setting_link(
            "row-mic-open",
            if on { icons::mic() } else { icons::mic_off() },
            on,
            "Microphone",
            device,
            div().flex().items_center().gap(px(tk::S4)).when(on, |d| d.child(mic_settings::level_bars(meter.bars.into_iter(), true))).child(mic_switch),
            open(Panel::Output, cx),
        );

        let on = self.webcam.enabled;
        let camera = match (on, &self.cam_notice) {
            (true, Some(n)) => n.clone(),
            _ if self.cam_devices.is_empty() => "No camera found".into(),
            _ => match crate::webcam::resolve_device(&self.webcam, &self.cam_devices) {
                Some(d) => format!("{d} · its own track"),
                None => "Its own track, so you can move it later".into(),
            },
        };
        let webcam = ui::setting_link(
            "row-cam-open",
            if on { icons::video() } else { icons::video_off() },
            on,
            "Record webcam",
            camera,
            Switch::new("row-cam").checked(on).name("Record webcam").on_click(cx.listener(|this, v: &bool, _, cx| this.set_webcam(*v, cx))),
            open(Panel::Layout, cx),
        );

        let on = self.style.click.enabled;
        let clicks = ui::setting_link(
            "row-clicks-open",
            icons::click(),
            on,
            "Highlight clicks",
            "A ripple on every click",
            Switch::new("row-clicks").checked(on).name("Highlight clicks").on_click(cx.listener(|this, v: &bool, _, cx| {
                this.style.click.enabled = *v;
                cx.notify();
            })),
            open(Panel::Zoom, cx),
        );

        let on = self.auto_zoom;
        let zoom = ui::setting_link(
            "row-zoom-open",
            icons::zoom(),
            on,
            "Auto-zoom",
            "Zooms around your clicks",
            Switch::new("row-zoom").checked(on).name("Auto-zoom").on_click(cx.listener(|this, v: &bool, _, cx| {
                this.auto_zoom = *v;
                cx.notify();
            })),
            open(Panel::Zoom, cx),
        );
        vec![display, mic, webcam, clicks, zoom]
    }

    /// The layout at a glance: the webcam's style, then one card each for the webcam, the
    /// background, the captions and the output.
    fn layout_aside(&self, cx: &mut Context<Self>) -> Div {
        let dot = |on: bool| Some(if on { tk::accent() } else { tk::text_soft() });
        let st = &self.style;
        let cam_on = self.webcam.enabled;
        let cam_note = if cam_on { "Drag a corner on the preview to resize" } else { "Shows once Record webcam is on" };
        let captions = if self.cap.enabled {
            let case = if self.cap_style.uppercase { "Uppercase" } else { "As spoken" };
            format!("{case} · {}", self.cap_style.position.label().to_lowercase())
        } else {
            "No captions".into()
        };
        let cap_note = match (self.cap.enabled, self.cap.model.installed()) {
            (false, _) => "Switch them on to transcribe on this Mac".to_string(),
            (true, true) => "Captions are made after you stop".to_string(),
            (true, false) => format!("Download the {} model to use them", self.cap.model.name),
        };
        let cards = [
            (Panel::Layout, ui::info_card(self.cam_summary(), Some(ui::tag("Webcam", dot(cam_on))), cam_note, false)),
            (
                Panel::Scene,
                ui::info_card(
                    background_name(&st.bg),
                    Some(ui::tag("Background", dot(false))),
                    format!("Padding {} · corners {} · shadow {}", st.padding, st.radius, if st.shadow_opacity > 0.0 && st.shadow_blur > 0 { "on" } else { "off" }),
                    false,
                ),
            ),
            (Panel::Captions, ui::info_card(captions, Some(ui::tag("Captions", dot(self.cap.enabled))), cap_note, false)),
            (Panel::Output, ui::info_card(format!("{} fps", self.settings.fps), Some(ui::tag("Output", dot(false))), format!("Saves to {}", display_path(&self.out_dir)), false)),
        ];
        let body = div()
            .flex()
            .flex_col()
            .gap(px(tk::S3))
            .child(ui::eyebrow("Webcam style"))
            .child(ui::card().p(px(tk::S3)).child(self.cam_styles(cx)))
            .children(cards.into_iter().map(|(p, card)| self.card_link(p, card, cx)));
        let scene = ui::link("scene", "Scene").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show_panel(Panel::Scene, cx)));
        ui::aside("layout-aside", ui::heading("Layout"), Some(scene), body)
    }

    /// A card that opens its settings.
    fn card_link(&self, panel: Panel, card: Div, cx: &mut Context<Self>) -> Stateful<Div> {
        ui::focusable(div().id(("card-link", panel as usize)).rounded(px(tk::R_TILE)).cursor_pointer().hover(|d| d.opacity(0.85)))
            .child(card)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.show_panel(panel, cx)))
    }

    /// Opens `panel` in the column on the right (showing the column if it's hidden).
    pub(crate) fn show_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.panel = panel;
        self.panel_hidden = false;
        self.tl_collapsed = false;
        cx.notify();
    }

    /// One settings panel in the column, with the way back to the page's own cards (`home`).
    pub(crate) fn panel_aside(&self, panel: Panel, home: &'static str, cx: &mut Context<Self>) -> Div {
        let title = div()
            .flex()
            .items_center()
            .gap(px(tk::S2 + 2.0))
            .ml(px(-tk::S2))
            .child(ui::icon_button("aside-back", icons::back_arrow(), format!("Back to {home}")).size(px(tk::CONTROL_H)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show_panel(Panel::Overview, cx))))
            .child(ui::heading(panel.label()));
        ui::aside("panel-aside", title, None::<Div>, div().pt(px(tk::S2)).child(self.panel_body(panel, cx)))
    }
}

/// What kind of background is set, for its card.
pub(crate) fn background_name(bg: &backgrounds::Background) -> String {
    use backgrounds::Background as B;
    match bg {
        B::Solid { .. } => "Solid color".into(),
        B::Gradient(_) => "Gradient".into(),
        B::Animated(a) => format!("{}, animated", a.style.label()),
        B::Image(_) => "Picture".into(),
    }
}
