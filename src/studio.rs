//! The recording screen (idle, before the first take): a hero composition. A top bar (app
//! name, the Full screen / Region choice, help), a big headline, the live preview at the
//! output's true aspect ratio, one white Record pill, and floating cards around the preview:
//! Format, Scene and Microphone on the left, Webcam, Captions, Teleprompter and More settings
//! on the right. Below 1200 px wide the cards dock into one scrollable column on the right.
//!
//! Every card reuses the section builders the editor's panel uses, so nothing is lost.

use crate::theme as tk;
use crate::{Clipper, HeaderMenu, Panel, editor, ui};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::Sizable;
use gpui_kit::prelude::*;
use gpui_kit::{ClickEvent, Div, FontWeight, ObjectFit, SharedString, Window, div, img, px, rgb};

/// Cards dock into one column below this window width.
pub const DOCK_BELOW: f32 = 1200.0;
/// Card column widths: around the preview, and docked.
const COL_W: f32 = 300.0;
const DOCK_W: f32 = 320.0;
const GAP: f32 = tk::S4;
/// The settings tabs under "More settings" (the rest have their own cards).
const MORE: [Panel; 4] = [Panel::Scene, Panel::Zoom, Panel::Captions, Panel::Output];
/// Shown on the Captions card if the sample can't be drawn.
const SAMPLE: &str = "Your captions will look like this";

impl Clipper {
    pub(crate) fn studio(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let wide = vw >= DOCK_BELOW;
        let head = if wide { tk::T44 } else { tk::T32 };

        // The preview takes what's left between the headline and the Record pill.
        let side = if wide { 2.0 * (COL_W + GAP) } else { DOCK_W + GAP };
        let center_w = (vw - side - 2.0 * GAP).max(240.0);
        let text_h = (head * tk::HEADLINE_LEADING).ceil() + tk::S2 + 22.0;
        let below = tk::BUTTON_H + tk::S6;
        let avail_h = vh - tk::HEADER_H - text_h - below - tk::S6 * 2.0;
        let (ow, oh) = self.layout.canvas();
        let aspect = ow as f32 / oh as f32;
        let ch = avail_h.min((center_w - tk::S6) / aspect).max(160.0).floor();
        let cw = (ch * aspect).floor();
        let preview = div()
            .w(px(cw))
            .h(px(ch))
            .flex_none()
            .rounded(px(tk::R_STAGE))
            .border_1()
            .border_color(ui::hairline())
            .overflow_hidden()
            .child(self.canvas(cw, ch, window, cx));

        // The screen's main action: the rec dot leads the label, and the pill is wider.
        let record = ui::primary_button("record")
            .px(px(tk::S6 + tk::S2))
            .child(div().size(px(10.)).rounded_full().bg(rgb(tk::rec())))
            .child("Record")
            .tooltip("Record the screen")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start_recording(cx)));

        let hero = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(tk::S6))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(tk::S2))
                    .child(ui::headline("Record once. Post everywhere.", head).text_center())
                    .child(div().text_size(px(tk::T15)).font_weight(FontWeight::MEDIUM).text_color(rgb(tk::text_soft())).child("Vertical demos with captions, webcam, and zoom.")),
            )
            .child(preview)
            .child(record);

        let body = if wide {
            let left = vec![self.format_card(cx), self.scene_card(cx), self.mic_card()];
            let right = vec![self.webcam_card(cx), self.captions_card(window, cx), self.teleprompter_card(cx), self.more_card(cx)];
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .gap(px(GAP))
                .px(px(GAP))
                .child(column("studio-left", COL_W, 0, left))
                .child(hero)
                .child(column("studio-right", COL_W, 3, right))
        } else {
            let cards = vec![
                self.format_card(cx),
                self.webcam_card(cx),
                self.scene_card(cx),
                self.mic_card(),
                self.captions_card(window, cx),
                self.teleprompter_card(cx),
                self.more_card(cx),
            ];
            div().flex_1().min_h_0().flex().gap(px(GAP)).px(px(GAP)).child(hero).child(column("studio-dock", DOCK_W, 0, cards))
        };
        div().size_full().flex().flex_col().child(self.studio_top_bar(cx)).child(body.pb(px(GAP)))
    }

    /// App name (back to the Library), the Full screen / Region choice in the middle, help.
    fn studio_top_bar(&self, cx: &mut Context<Self>) -> Div {
        let name = div()
            .id("app-name")
            .cursor_pointer()
            .text_size(px(tk::T18))
            .font_weight(FontWeight::EXTRA_BOLD)
            .text_color(rgb(tk::text()))
            .child(crate::APP_NAME)
            .tooltip(crate::tip("Library"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.back_to_library(cx)));
        let help = ui::icon_button("shortcuts", editor::icons::help(), "Keyboard shortcuts").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.header_menu = if this.header_menu == HeaderMenu::Shortcuts { HeaderMenu::None } else { HeaderMenu::Shortcuts };
            cx.notify();
        }));
        // Back to the Library, the same as the editors' headers.
        let back = ui::icon_button("studio-back", editor::icons::back_arrow(), "Back to the Library").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.back_to_library(cx)));
        div()
            .h(px(tk::HEADER_H))
            .flex_none()
            .relative()
            .flex()
            .items_center()
            .pl(px(tk::TRAFFIC_INSET))
            .pr(px(tk::S4))
            .child(div().flex_1().flex().items_center().gap(px(tk::S2)).child(back).child(name))
            .child(div().absolute().left_0().right_0().top_0().bottom_0().flex().items_center().justify_center().child(self.source_picker(cx)))
            .child(div().relative().child(help))
    }

    fn format_card(&self, cx: &mut Context<Self>) -> Div {
        card("Format").child(self.format_section(cx))
    }

    fn webcam_card(&self, cx: &mut Context<Self>) -> Div {
        let mut c = card("Webcam").child(self.webcam_section(cx));
        if self.webcam.enabled {
            c = c.child(ui::eyebrow("Layout")).child(self.placement_section(cx));
            if let Some(extra) = self.placement_settings(cx) {
                c = c.child(extra);
            }
        }
        c
    }

    fn mic_card(&self) -> Div {
        card("Microphone").child(self.mic.clone())
    }

    /// The teleprompter in plain sight: a switch, then the script and its settings when on.
    fn teleprompter_card(&self, cx: &mut Context<Self>) -> Div {
        card("Teleprompter").child(self.teleprompter_body(cx))
    }

    fn scene_card(&self, cx: &mut Context<Self>) -> Div {
        card("Scene").child(self.background_section(cx))
    }

    /// A violet card with the sample caption in the chosen style, the on/off switch and the
    /// model's status. The full caption settings are under More settings.
    fn captions_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let on = self.cap.enabled;
        // The kit's "on" track is violet, which vanishes on this violet card: use the void.
        let toggle = Switch::new("studio-captions").cursor_pointer().large().checked(on).color(rgb(tk::void())).on_click(cx.listener(|this, v: &bool, _, cx| {
            this.cap.enabled = *v;
            this.cap_art = None;
            cx.notify();
        }));
        let model = self.cap.model;
        let status = if let Some(d) = self.download.as_ref().filter(|d| d.model.id == model.id) {
            format!("{} model: downloading, {:.0}%", model.name, d.fraction() * 100.0)
        } else if model.installed() {
            format!("{} model: ready, runs on this Mac", model.name)
        } else {
            format!("{} model: not downloaded yet", model.name)
        };
        let sample = self.caption_sample(window);
        div()
            .rounded(px(tk::R_PANEL))
            .bg(rgb(tk::violet()))
            .p(px(tk::S4))
            .flex()
            .flex_col()
            .gap(px(tk::S3))
            .text_color(rgb(tk::WHITE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(tk::T18)).font_weight(FontWeight::BOLD).child("Captions"))
                    .child(toggle),
            )
            .child(
                div()
                    .h(px(76.))
                    .rounded(px(tk::R_CONTROL))
                    .bg(tk::scrim(0.35))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .map(|d| match sample {
                        Some((img_, w, h)) => d.child(img(img_).w(px(w)).h(px(h)).object_fit(ObjectFit::Contain)),
                        None => d.child(div().text_size(px(tk::T15)).font_weight(FontWeight::BOLD).child(SAMPLE)),
                    }),
            )
            .child(div().text_size(px(tk::T11)).font_weight(FontWeight::MEDIUM).child(status))
            .child(
                div()
                    .id("captions-more")
                    .cursor_pointer()
                    .text_size(px(tk::T13))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Caption settings")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.studio_more = true;
                        this.panel = Panel::Captions;
                        cx.notify();
                    })),
            )
    }

    /// The sample caption rendered with the real caption renderer (cached by style).
    fn caption_sample(&mut self, window: &mut Window) -> Option<(std::sync::Arc<gpui_kit::RenderImage>, f32, f32)> {
        let sf = window.scale_factor();
        let key = format!("{}|{sf}", self.cap_style.key());
        if let Some((k, img, w, h)) = &self.cap_sample {
            if *k == key {
                return Some((img.clone(), *w, *h));
            }
        }
        let frame = self.layout.frame(&self.style, false);
        let caption = crate::captions_panel::sample_caption(self.caption_rules().max_chars);
        // About 250 pt wide for the whole caption box at the canvas' scale.
        let scale = 250.0 / frame.canvas.0 as f32 * sf;
        let placed = crate::captions::render::render(&caption, Some(1), &self.cap_style, &frame, scale)?;
        let (w, h) = placed.image.dimensions();
        let img = crate::canvas_preview::to_render_image(placed.image);
        if let Some((_, old, _, _)) = self.cap_sample.replace((key, img.clone(), w as f32 / sf, h as f32 / sf)) {
            self.stale_images.push(old);
        }
        Some((img, w as f32 / sf, h as f32 / sf))
    }

    /// Zoom, the full caption settings and Output, behind one collapsible card.
    fn more_card(&self, cx: &mut Context<Self>) -> Div {
        let open = self.studio_more;
        let chevron = if open { editor::icons::collapse() } else { editor::icons::expand() };
        let header = div()
            .id("more-settings")
            .flex()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .child(ui::heading("More settings"))
            .child(chevron.size(px(tk::ICON)).text_color(rgb(tk::text_soft())))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.studio_more = !this.studio_more;
                cx.notify();
            }));
        let mut head = ui::card().p(px(tk::S4)).flex().flex_col().gap(px(tk::S4)).child(header);
        let mut body = None;
        if open {
            let current = if MORE.contains(&self.panel) { self.panel } else { Panel::Scene };
            // One row of equal tabs (the card is too narrow for four free-width pills).
            let tabs = ui::pill_tabs_fill(
                "more-tabs",
                MORE.into_iter()
                    .map(|p| {
                        let on: ui::OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.panel = p;
                            cx.notify();
                        }));
                        // Scene's background has its own card; here it's the frame.
                        let label = if p == Panel::Scene { "Frame" } else { p.label() };
                        (SharedString::from(label), p == current, on)
                    })
                    .collect(),
            );
            head = head.child(tabs);
            body = Some(self.panel_body(current, true, cx));
        }
        // The tab's sections are cards of their own, under this one.
        div().flex().flex_col().gap(px(GAP)).child(head).children(body)
    }
}

/// A floating card with its title.
fn card(title: &'static str) -> Div {
    ui::card().p(px(tk::S4)).flex().flex_col().gap(px(tk::S3)).child(ui::heading(title))
}

/// A scrollable column of cards that spring in one after another (from `first`).
fn column(id: &'static str, w: f32, first: usize, cards: Vec<Div>) -> impl IntoElement {
    let mut inner = div().flex().flex_col().gap(px(GAP)).pb(px(tk::S2)).pr(px(tk::S2 + 2.0));
    for (i, c) in cards.into_iter().enumerate() {
        inner = inner.child(ui::spring_in((id, i), first + i, c));
    }
    div()
        .w(px(w))
        .flex_none()
        .h_full()
        .flex()
        .flex_col()
        .child(div().id(id).flex_1().min_h_0().overflow_y_scrollbar().id(id).child(inner))
}
