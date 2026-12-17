//! The editor page of a recording. Review: the header (name, undo, redo, Export), the stage with
//! the preview and its playback buttons, the column at the right (a tab per group of settings;
//! Captions opens on the transcript), and the timeline across the page (`timeline.rs`). The
//! stage fits a vertical or a landscape clip. While a take runs, is being prepared or failed,
//! a hero says so instead.

use crate::editor::icons;
use crate::theme as tk;
use crate::timeline::{clock, clock_s};
use crate::ui::Switch;
use crate::{Clipper, HeaderMenu, Panel, Stage, canvas_preview, motion, nav, tip, ui};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::Input;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClickEvent, Div, FontWeight, ScrollHandle, Stateful, Window, div, px, rgb};
use std::sync::atomic::Ordering;

/// The height range of the hero that stands in for the editor while there's nothing to edit.
const HERO: (f32, f32) = (300.0, 760.0);
/// The stage keeps this height; a taller timeline scrolls.
pub(crate) const STAGE_MIN: f32 = 260.0;
/// Space around the preview on the stage, and a short stage's.
const STAGE_PAD: (f32, f32) = (tk::S6, tk::S4);

/// The column's tabs, in order. Captions opens on the transcript; its settings are behind it.
const TABS: [(Panel, &str); 6] =
    [(Panel::Scene, "Scene"), (Panel::Layout, "Layout"), (Panel::Zoom, "Zoom"), (Panel::Overview, "Captions"), (Panel::Blur, "Blur"), (Panel::Output, "Output")];

/// The transcript's scroll position, and the caption it last moved to: it follows the clip
/// from caption to caption, and stays where you scroll it in between.
#[derive(Default)]
pub(crate) struct TranscriptScroll {
    handle: ScrollHandle,
    at: Option<usize>,
}

impl TranscriptScroll {
    /// Brings caption `i` to the top, once.
    fn follow(&mut self, i: usize) {
        if self.at != Some(i) {
            self.at = Some(i);
            self.handle.scroll_to_top_of_item(i);
        }
    }

    /// Caption `i` was picked in the list: it's already where you're looking.
    pub(crate) fn picked(&mut self, i: usize) {
        self.at = Some(i);
    }
}

/// The largest picture of `aspect` (width over height) that fits `w` × `h`.
fn fit(w: f32, h: f32, aspect: f32) -> (f32, f32) {
    let cw = w.min(h * aspect).max(1.0);
    (cw.floor(), (cw / aspect).floor().max(1.0))
}

impl Clipper {
    pub(crate) fn edit_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let page = div().size_full().flex().flex_col().child(self.edit_header(cx));
        if !self.previewing() {
            return page.child(self.status_hero(window, cx));
        }
        let stage = self.edit_stage(window, cx);
        let aside = (!self.panel_hidden).then(|| self.edit_aside(cx));
        let timeline = self.timeline_pane(window, cx);
        page.child(div().flex_1().min_h_0().flex().child(stage).children(aside)).child(timeline)
    }

    // ---------- header ----------

    fn edit_header(&self, cx: &mut Context<Self>) -> Div {
        let reviewing = matches!(self.stage, Stage::Review) && self.recording.is_some();
        let can_back = matches!(self.stage, Stage::Review | Stage::Error(_));
        let back = ui::disc_button("back", icons::back_arrow(), "Back to the Library", cx)
            .disabled(!can_back)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.back_to_library(cx)));
        let title = if reviewing {
            // The name renames the recording: the field looks like the title until clicked.
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .w(px(360.))
                .child(div().text_size(px(tk::T12)).line_height(px(17.)).text_color(rgb(tk::text_soft())).child("Library"))
                .child(div().h(px(22.)).flex().items_center().ml(px(-tk::S2)).child(Input::new(&self.name_input).appearance(false).small().text_size(px(tk::T16)).font_weight(FontWeight::SEMIBOLD)))
        } else {
            ui::page_title("Library", self.project_name().unwrap_or_else(|| "New recording".into()))
        };
        ui::page_header(div().flex().min_w_0().items_center().gap(px(tk::S3)).child(back).child(title), self.edit_actions(cx))
    }

    /// The open recording's name, as the Library shows it.
    pub(crate) fn project_name(&self) -> Option<String> {
        Some(crate::home::display_name(&self.recording.as_ref()?.dir, crate::home::Kind::Video))
    }

    fn edit_actions(&self, cx: &mut Context<Self>) -> Div {
        let row = div().flex().items_center().gap(px(tk::S3));
        match &self.stage {
            Stage::Starting | Stage::Recording => row.child(
                ui::secondary_button("stop")
                    .icon(icons::stop())
                    .label("Stop")
                    .tooltip(format!("Stop  {}", self.hotkey_config.stop.label()))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop_recording(cx))),
            ),
            Stage::Review => {
                // After an export: where it went. The editor stays open for changes.
                let saved = self.saved.clone().map(|out| {
                    let name = out.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    div()
                        .id("saved-note")
                        .flex()
                        .items_center()
                        .gap(px(tk::S1 + 2.0))
                        .max_w(px(220.))
                        .text_size(px(tk::T13))
                        .text_color(rgb(tk::text_soft()))
                        .cursor_pointer()
                        .child(icons::circle_check().size(px(tk::ICON_SM)).text_color(rgb(tk::success())))
                        .child(div().truncate().child(format!("Exported {name}")))
                        .tooltip(tip("Show in folder"))
                        .on_click(move |_, _, cx| cx.reveal_path(&out))
                });
                row.children(saved)
                    .child(ui::disc_button("h-more", icons::more(), "More", cx).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.header_menu = if this.header_menu == HeaderMenu::None { HeaderMenu::More } else { HeaderMenu::None };
                        cx.notify();
                    })))
                    .child(ui::disc_button("h-undo", icons::undo(), "Undo  ⌘Z", cx).disabled(!self.edit_history.can_undo()).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.undo_edit();
                        cx.notify();
                    })))
                    .child(ui::disc_button("h-redo", icons::redo(), "Redo  ⇧⌘Z", cx).disabled(!self.edit_history.can_redo()).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.redo_edit();
                        cx.notify();
                    })))
                    .child(ui::primary_button("export").h(px(tk::BUTTON_M)).icon(icons::export()).label("Export").tooltip("Export  ⌘E").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_export(cx))))
            }
            Stage::Exporting => {
                let p = self.export.run.as_ref().map_or(0.0, |r| r.job.progress.render.load(Ordering::Relaxed) as f32 / 1000.0);
                row.child(div().text_size(px(tk::T13)).text_color(rgb(tk::text_soft())).child("Exporting"))
                    .child(div().w(px(120.)).child(ui::bar(p)))
                    .child(ui::secondary_button("export-open").label("Details").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.export.open = true;
                        cx.notify();
                    })))
            }
            _ => row,
        }
    }

    // ---------- stage ----------

    /// The brown stage: the preview as large as it fits, and playback under it.
    fn edit_stage(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let vp = window.viewport_size();
        let right = if self.panel_hidden { tk::PAGE_X } else { tk::ASIDE_W };
        let w = f32::from(vp.width) - nav::width(window) - tk::PAGE_X - right;
        let h = f32::from(vp.height) - tk::HEADER_H - tk::S6 - tk::S5 - self.timeline_height(window);
        let pad = if h < 480.0 { STAGE_PAD.1 } else { STAGE_PAD.0 };
        let (ow, oh) = self.layout.canvas();
        let (cw, ch) = fit(w - 2.0 * pad, h - 2.0 * pad - tk::S4 - tk::BUTTON_XL, ow as f32 / oh as f32);
        let preview = div()
            .relative()
            .flex_none()
            .rounded(px(canvas_preview::corner_radius((cw, ch))))
            .shadow(tk::picture_shadow())
            .child(self.canvas(cw, ch, window, cx))
            .children(self.preview_tag(cw));
        div()
            .flex_1()
            .min_w_0()
            .ml(px(tk::PAGE_X))
            .when(self.panel_hidden, |d| d.mr(px(tk::PAGE_X)))
            .mt(px(tk::S6))
            .mb(px(tk::S5))
            .rounded(px(tk::R_PANEL))
            .bg(rgb(tk::hero()))
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(tk::S4))
            .child(preview)
            .child(self.transport(cx))
    }

    /// What the preview shows, on its corner: the format, and the zoom at the playhead. Gone
    /// while the clip plays or something on it is dragged, so nothing covers it then.
    fn preview_tag(&self, w: f32) -> Option<Div> {
        use crate::layout::Ratio;
        if self.playing || self.gesture.on_preview() || w < 210.0 {
            return None;
        }
        let format = format!("{} · {}", self.layout.ratio.label(), self.layout.res.label());
        let zoom = self.zooms.iter().find(|z| self.playhead >= z.start && self.playhead < z.end).map(|z| (format!("Zoom {}×", z.depth), if z.manual { "fixed spot" } else { "follows cursor" }));
        let text = match (zoom, self.layout.ratio) {
            (None, _) => format,
            // Room for one of the two on a vertical clip.
            (Some((zoom, how)), Ratio::Portrait) => format!("{zoom} · {how}"),
            (Some((zoom, how)), Ratio::Landscape) => format!("{format} · {zoom} {how}"),
        };
        Some(
            div()
                .absolute()
                .left(px(tk::S3 + 2.0))
                .top(px(tk::S3 + 2.0))
                .h(px(26.))
                .px(px(tk::S2 + 2.0))
                .flex()
                .items_center()
                .rounded_full()
                .bg(tk::alpha(tk::INK, 0.85))
                .text_size(px(tk::T12))
                .text_color(rgb(tk::PAPER))
                .whitespace_nowrap()
                .child(text),
        )
    }

    /// A second back, play, a second forward, and the time.
    fn transport(&self, cx: &mut Context<Self>) -> Div {
        let editing = self.editing();
        let step = |by: f64| {
            move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.step(by);
                cx.notify();
            }
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(tk::S2 + 2.0))
            .child(ui::hero_disc_button("step-back", icons::step_back(), "A second back  ⇧←", cx).disabled(!editing).on_click(cx.listener(step(-1.0))))
            .child(ui::play_button("play", self.playing).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.toggle_play();
                cx.notify();
            })))
            .child(ui::hero_disc_button("step-forward", icons::step_forward(), "A second forward  ⇧→", cx).disabled(!editing).on_click(cx.listener(step(1.0))))
            .child(
                div()
                    .ml(px(tk::S1 + 2.0))
                    .flex()
                    .gap(px(tk::S1))
                    .text_size(px(tk::T15))
                    .font_features(ui::tnum())
                    .text_color(rgb(tk::WHITE))
                    .child(clock(self.out_time()))
                    .child(div().text_color(rgb(tk::hero_faint())).child(format!("/ {}", clock_s(self.out_duration())))),
            )
    }

    // ---------- before and between takes ----------

    /// The stage of a take that isn't ready to edit, in words beside the preview.
    fn status_hero(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let vp = window.viewport_size();
        let (pw, ph) = (f32::from(vp.width) - nav::width(window), f32::from(vp.height));
        let hero_h = (ph - tk::HEADER_H - 2.0 * tk::S7).clamp(HERO.0, HERO.1);
        let (ow, oh) = self.layout.canvas();
        let fit = ui::hero_fit(pw - 2.0 * tk::PAGE_X, hero_h, ow as f32 / oh as f32, 330.0);
        let (cw, ch) = fit.picture;
        let preview = div().relative().flex_none().rounded(px(canvas_preview::corner_radius((cw, ch)))).shadow(ui::float_shadow()).child(self.canvas(cw, ch, window, cx));
        let text = div().flex_1().min_w_0().flex().flex_col().items_start().gap(px(tk::S3)).children(self.hero_text(fit.headline.min(tk::T40), cx));
        ui::hero().h(px(hero_h)).px(px(ui::HERO_PAD)).gap(px(tk::S7)).child(preview).child(text)
    }

    /// The words beside the preview for each stage.
    fn hero_text(&self, size: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let busy = |over: &'static str, head: &'static str| {
            vec![
                ui::hero_eyebrow(over).into_any_element(),
                ui::headline(head, size).into_any_element(),
                div().pt(px(tk::S2)).child(Spinner::new().color(rgb(tk::accent()).into())).into_any_element(),
            ]
        };
        match &self.stage {
            Stage::Starting => busy("One moment", "Getting the\nscreen ready"),
            Stage::Processing => busy("Almost there", "Preparing\nthe preview"),
            Stage::Recording => {
                let paused = self.recorder.as_ref().is_some_and(|r| r.is_paused());
                let secs = self.recorder.as_ref().map_or(0, |r| r.elapsed().as_secs());
                vec![
                    ui::hero_eyebrow(if paused { "Paused" } else { "Recording" }).into_any_element(),
                    ui::headline(format!("{}:{:02}", secs / 60, secs % 60), size).font_features(ui::tnum()).into_any_element(),
                    div().text_size(px(tk::T13)).text_color(rgb(tk::hero_faint())).child(format!("Stop with {}.", self.hotkey_config.stop.label())).into_any_element(),
                ]
            }
            Stage::Error(msg) => vec![
                ui::hero_eyebrow("Something went wrong").into_any_element(),
                ui::headline("This recording\ncouldn't finish", size).into_any_element(),
                div().max_w(px(460.)).text_size(px(tk::T13)).line_height(px(19.)).text_color(rgb(tk::hero_text())).child(msg.clone()).into_any_element(),
                div()
                    .pt(px(tk::S2))
                    .flex()
                    .gap(px(tk::S2 + 2.0))
                    .child(ui::primary_button("err-again").label("New recording").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.go_to(nav::Page::Record, cx))))
                    .child(ui::hero_button("err-back", cx).label("Back to the Library").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.back_to_library(cx))))
                    .into_any_element(),
            ],
            Stage::Idle | Stage::Review | Stage::Exporting => Vec::new(),
        }
    }

    // ---------- settings ----------

    /// The column at the right: a tab per group of settings, then what the picked one holds.
    fn edit_aside(&mut self, cx: &mut Context<Self>) -> Div {
        use gpui_kit::component::scroll::ScrollableElement;
        let panel = self.panel;
        let tabs = ui::wrap_tabs(
            "edit-tabs",
            TABS.into_iter()
                .map(|(p, name)| {
                    let on = panel == p || (p == Panel::Overview && panel == Panel::Captions);
                    let pick: ui::OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| this.show_panel(p, cx)));
                    (name.into(), on, pick)
                })
                .collect(),
        );
        let body = match panel {
            Panel::Overview => self.transcript(cx),
            p => {
                // Caption settings lead back to the transcript they were opened from.
                let back = (p == Panel::Captions).then(|| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(tk::S2))
                        .ml(px(-tk::S2))
                        .pb(px(tk::S3))
                        .child(ui::icon_button("captions-back", icons::back_arrow(), "Back to the transcript").size(px(tk::CONTROL_H)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show_panel(Panel::Overview, cx))))
                        .child(ui::heading("Caption settings"))
                });
                let body = div().flex().flex_col().px(px(tk::S7)).pt(px(tk::S4 + 2.0)).pb(px(tk::S6)).children(back).child(self.panel_body(p, cx));
                // Its own id, so each tab keeps its own scroll position.
                div().flex_1().min_h_0().child(div().id(("edit-panel", p as usize)).size_full().overflow_y_scrollbar().id(("edit-panel-scroll", p as usize)).child(body))
            }
        };
        div().w(px(tk::ASIDE_W)).h_full().flex_none().flex().flex_col().pt(px(tk::S6)).child(div().flex_none().px(px(tk::S7)).child(tabs)).child(body)
    }

    // ---------- transcript ----------

    /// The transcript, in order, with the caption playing now marked and kept in view; under it
    /// the one caption setting that's changed most, and the way to the rest.
    fn transcript(&mut self, cx: &mut Context<Self>) -> Div {
        use gpui_kit::component::scroll::ScrollableElement;
        let lines = self.captions.as_ref().map_or(0, |c| c.lines.len());
        let ready = lines > 0 && self.stt.is_none();
        // The caption being typed in stays put while the clip plays on.
        let now = self.cap_edit.as_ref().map(|e| e.index).or_else(|| self.captions.as_ref()?.at(self.playhead));
        if let Some(i) = now.filter(|_| ready) {
            self.cap_scroll.follow(i);
        }
        let status = match ready {
            true if self.cap.enabled => "Made on this Mac",
            true => "Off in this clip",
            false => "",
        };
        let head = div()
            .flex_none()
            .px(px(tk::S7))
            .pt(px(tk::S4 + 2.0))
            .pb(px(tk::S3))
            .flex()
            .items_baseline()
            .justify_between()
            .child(ui::heading("Transcript"))
            .child(div().text_size(px(tk::T12)).text_color(rgb(tk::text_soft())).child(status));
        // As tall as its captions, up to the room there is: the settings sit right under a
        // short transcript, and stay put under a long one.
        let mut list = div().id("transcript").min_h_0().overflow_y_scroll().track_scroll(&self.cap_scroll.handle).flex().flex_col().gap(px(tk::S3)).px(px(tk::S7));
        list = if ready { list.children((0..lines).map(|i| self.caption_card(i, now == Some(i), cx).flex_none())) } else { list.child(self.transcript_state(cx)) };
        // A missing model has its own card above.
        let error = self.cap_error.clone().filter(|_| self.cap.model.installed() || self.download.is_some());
        let highlight = Switch::new("transcript-highlight").checked(self.cap_style.highlight).label("Highlight the spoken word").on_click(cx.listener(|this, v: &bool, _, cx| {
            this.cap_style.highlight = *v;
            cx.notify();
        }));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(head)
            .child(list.vertical_scrollbar(&self.cap_scroll.handle))
            .child(
                div()
                    .flex_none()
                    .px(px(tk::S7))
                    .pt(px(tk::S3))
                    .pb(px(tk::S4))
                    .flex()
                    .flex_col()
                    .gap(px(tk::S2))
                    .when_some(error, |d, e| d.child(div().text_size(px(tk::T13)).line_height(px(19.)).text_color(rgb(tk::error())).child(e)))
                    .child(div().min_h(px(tk::BUTTON_M)).flex().items_center().child(highlight))
                    .child(div().flex().ml(px(-tk::S1)).child(ui::link("caption-settings", "More caption settings").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show_panel(Panel::Captions, cx))))),
            )
    }

    /// No transcript yet: why, and the one thing to do about it.
    fn transcript_state(&self, cx: &mut Context<Self>) -> Div {
        let model = self.cap.model;
        let card = |title: String, detail: String| ui::info_card(title, None, detail, false);
        if let Some(job) = &self.stt {
            let f = job.fraction();
            return card(format!("Transcribing {:.0}%", f * 100.0), "On this Mac. You can keep editing.".into()).child(div().mt(px(tk::S1)).child(ui::step_bar("stt-bar", f))).child(
                div().pt(px(tk::S1)).flex().child(ui::card_button("stt-cancel", cx).label("Cancel").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(j) = &this.stt {
                        j.cancel();
                    }
                    cx.notify();
                }))),
            );
        }
        if let Some(d) = self.download.as_ref().filter(|d| d.model.id == model.id) {
            let f = d.fraction();
            return card(format!("Downloading {:.0}%", f * 100.0), format!("The {} model. Captions start when it's here.", model.name)).child(div().mt(px(tk::S1)).child(ui::step_bar("model-bar", f)));
        }
        let action = |b: Button| div().pt(px(tk::S1)).flex().child(b);
        if !model.installed() {
            return card("Captions need a model".into(), format!("{}, {}. It downloads once and runs on this Mac.", model.name, model.size_label())).child(action(
                ui::card_button("stt-download", cx).label("Download").disabled(self.download.is_some()).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    // Captions start as soon as it's here.
                    this.cap.enabled = true;
                    this.start_download(model, cx);
                })),
            ));
        }
        card("No captions yet".into(), "Transcribed on this Mac. Nothing is uploaded.".into()).child(action(
            ui::card_button("stt-run", cx).label("Transcribe").disabled(!matches!(self.stage, Stage::Review)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.cap.enabled = true;
                this.start_transcription(cx);
            })),
        ))
    }

    /// One caption: click it to go there and type; split, merge or delete it once it's open.
    fn caption_card(&self, i: usize, now: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let Some(c) = self.captions.as_ref().and_then(|c| c.lines.get(i)) else { return div().id(("caption", i)) };
        let editing = self.cap_edit.as_ref().filter(|e| e.is(i)).map(|e| e.input.clone());
        let text = c.text.replace('\n', " ");
        // Times as the timeline shows them, with the cuts out.
        let (a, b) = (self.edit.source_to_output(c.start), self.edit.source_to_output(c.end));
        let cut = b - a < crate::editing::FRAME;
        let range = match (clock_s(a), clock_s(b)) {
            _ if cut => "Cut out of the clip".into(),
            (a, b) if a == b => a,
            (a, b) => format!("{a} – {b}"),
        };
        let open = editing.is_some();
        let card = match editing {
            Some(state) => ui::card()
                .p(px(tk::S4 - 2.0))
                .border_2()
                .border_color(rgb(tk::accent()))
                .flex()
                .flex_col()
                .gap(px(tk::S2 + 2.0))
                .child(Input::new(&state).large())
                .child(div().text_size(px(tk::T13)).text_color(rgb(tk::text_soft())).child(format!("{range} · Enter saves")))
                .child(self.caption_actions(i, cx)),
            None if now => ui::info_card(text, Some(ui::tag(clock_s(a), Some(tk::accent()))), "Click a word to fix it. Enter saves.", true),
            None => ui::info_card(text, None, range, false).when(cut, |d| d.opacity(0.5)),
        };
        ui::focusable(div().id(("caption", i)).rounded(px(tk::R_TILE)).cursor_pointer().hover(|d| d.opacity(0.9)))
            // Open, it's a text field with buttons: a press in there isn't one on the card.
            .when(open, |d| d.active(|s| s))
            .child(card)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.open_caption(i, window, cx)))
    }

    // ---------- menus ----------

    /// The "…" menu, the shortcuts popover and the discard confirmation.
    pub(crate) fn header_overlays(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.confirm_discard {
            return Some(ui::dialog(
                "Discard changes?",
                "Cuts, zooms and blurs go back to the original recording. The recording itself is kept.",
                vec![
                    ui::ghost_button("discard-no").h(px(tk::BUTTON_H)).label("Cancel").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.confirm_discard = false;
                        cx.notify();
                    })),
                    ui::danger_solid_button("discard-yes", cx).label("Discard changes").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.confirm_discard = false;
                        this.reset_edits();
                        this.zooms.clear();
                        this.selected = None;
                        this.blurs.clear();
                        this.blur_sel = None;
                        this.save_blurs();
                        cx.notify();
                    })),
                ],
                Box::new(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.confirm_discard = false;
                    cx.notify();
                })),
            ));
        }
        let pop = match self.header_menu {
            HeaderMenu::None | HeaderMenu::Settings => return None,
            HeaderMenu::More => {
                let dir = self.recording.as_ref().map(|r| r.dir.clone());
                let (hidden, collapsed) = (self.panel_hidden, self.tl_collapsed);
                let cuts = matches!(self.stage, Stage::Review) && !self.edit.is_identity(self.duration());
                ui::menu(230.)
                    .child(ui::menu_item("m-folder", Some(icons::folder()), "Show in folder").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.header_menu = HeaderMenu::None;
                        if let Some(d) = &dir {
                            cx.reveal_path(&d.join("raw.mp4"));
                        }
                        cx.notify();
                    })))
                    .child(ui::menu_item("m-panel", Some(icons::panel_right()), if hidden { "Show the right column" } else { "Hide the right column" }).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.header_menu = HeaderMenu::None;
                        this.panel_hidden = !this.panel_hidden;
                        cx.notify();
                    })))
                    .child(ui::menu_item("m-timeline", Some(if collapsed { icons::expand() } else { icons::collapse() }), if collapsed { "Show the timeline" } else { "Hide the timeline" }).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.header_menu = HeaderMenu::None;
                        this.tl_collapsed = !this.tl_collapsed;
                        cx.notify();
                    })))
                    .child(ui::menu_item("m-keys", Some(icons::help()), "Keyboard shortcuts").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.header_menu = HeaderMenu::Shortcuts;
                        cx.notify();
                    })))
                    .child(div().my(px(tk::S1)).mx(px(tk::S3)).h(px(1.)).bg(ui::hairline_strong()))
                    // Undo brings the cuts back; discarding everything asks first.
                    .when(cuts, |d| {
                        d.child(ui::menu_item("m-uncut", Some(icons::scissors()), "Undo all cuts").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.header_menu = HeaderMenu::None;
                            this.reset_edits();
                            cx.notify();
                        })))
                    })
                    .child(ui::danger_menu_item("m-discard", icons::rotate_left(), "Discard changes").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.header_menu = HeaderMenu::None;
                        this.confirm_discard = true;
                        cx.notify();
                    })))
            }
            HeaderMenu::Shortcuts => {
                let k = &self.hotkey_config;
                ui::popover()
                    .w(px(320.))
                    .p(px(tk::S5))
                    .flex()
                    .flex_col()
                    .gap(px(tk::S2))
                    .child(ui::heading("Keyboard shortcuts").pb(px(tk::S1)))
                    .child(ui::shortcut("Play or pause", "Space"))
                    .child(ui::shortcut("Split at the playhead", "S"))
                    .child(ui::shortcut("Add a zoom", "Z"))
                    .child(ui::shortcut("Add a blur", "B"))
                    .child(ui::shortcut("Delete segment, zoom or blur", "⌫"))
                    .child(ui::shortcut("Step a frame", "← →"))
                    .child(ui::shortcut("Step a second", "⇧ ← →"))
                    .child(ui::shortcut("Undo", "⌘Z"))
                    .child(ui::shortcut("Redo", "⇧⌘Z"))
                    .child(ui::shortcut("Zoom the timeline", "− +"))
                    .child(ui::shortcut("Show or hide the timeline", "⌘J"))
                    .child(ui::shortcut("Show or hide the right column", "⌘."))
                    .child(ui::shortcut("Pause or resume recording", k.pause.label()))
                    .child(ui::shortcut("Stop recording", k.stop.label()))
                    .child(ui::shortcut("Screenshot", k.screenshot.label()))
            }
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .child(div().id("hm-dismiss").absolute().inset_0().on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.header_menu = HeaderMenu::None;
                    cx.notify();
                })))
                .child(div().absolute().top(px(tk::HEADER_H - tk::S3)).right(px(tk::PAGE_X)).occlude().child(motion::enter(("hm-pop", self.header_menu as usize), motion::DROP, pop))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_fills_its_stage_either_way_up() {
        // A vertical clip is held by the height, a landscape one by the width.
        assert_eq!(fit(787.0, 576.0, 9.0 / 16.0), (324.0, 576.0));
        assert_eq!(fit(787.0, 480.0, 16.0 / 9.0), (787.0, 442.0));
        // A short, wide stage holds both by its height.
        let (w, h) = fit(1200.0, 180.0, 16.0 / 9.0);
        assert!(h <= 180.0 && w <= 1200.0 && (w - 320.0).abs() <= 1.0);
        let (w, h) = fit(0.0, -20.0, 1.0);
        assert!(w >= 1.0 && h >= 1.0, "never empty");
    }
}
