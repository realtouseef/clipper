//! The editor page of a recording: the header (name, undo, redo, Export), the hero with the
//! preview and what's in the edit, the timeline (`timeline.rs`) and the column at the right
//! (the transcript, or the settings a tile opened). Also the page while a recording runs,
//! is being prepared, or failed.

use crate::art::Drawing;
use crate::captions::short_time;
use crate::editor::icons;
use crate::theme as tk;
use crate::timeline::clock_s;
use crate::{Clipper, HeaderMenu, Panel, Stage, nav, tip, ui};
use gpui_kit::AnimationExt;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::Input;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClickEvent, Div, FontWeight, Stateful, Window, div, px, rgb};
use std::sync::atomic::Ordering;
use std::time::SystemTime;

/// The hero's height range; the timeline takes what it needs and the hero gets the rest. On a
/// short window the preview keeps a usable size and the timeline's last rows scroll.
const HERO: (f32, f32) = (300.0, 760.0);

impl Clipper {
    pub(crate) fn edit_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let header = self.edit_header(cx);
        let hero = self.edit_hero(window, cx);
        let page = div().size_full().flex().flex_col().child(header).child(hero);
        if self.recording.is_none() {
            return page;
        }
        let timeline = self.timeline_pane(window, cx);
        let aside = self.aside_shown().then(|| match self.panel {
            Panel::Overview => self.transcript_aside(cx),
            p => self.panel_aside(p, "Transcript", cx),
        });
        page.child(div().flex_1().min_h_0().flex().mt(px(tk::S7)).border_t_1().border_color(ui::hairline()).child(timeline).children(aside))
    }

    /// The column at the right of the timeline is on screen.
    pub(crate) fn aside_shown(&self) -> bool {
        !self.panel_hidden && !self.tl_collapsed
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
                    .child(ui::secondary_button("new-recording").label("New recording").tooltip("Close this one (it stays in the Library) and set up the next").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.go_to(nav::Page::Record, cx))))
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

    // ---------- hero ----------

    fn edit_hero(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let vp = window.viewport_size();
        let (pw, ph) = (f32::from(vp.width) - nav::width(window), f32::from(vp.height));
        let below = if self.recording.is_some() { self.timeline_height(window) + tk::S7 } else { tk::S7 };
        let hero_h = (ph - tk::HEADER_H - tk::S7 - below).clamp(HERO.0, HERO.1);
        let (ow, oh) = self.layout.canvas();
        let editing = self.recording.is_some();
        let fit = ui::hero_fit(pw - 2.0 * tk::PAGE_X, hero_h, ow as f32 / oh as f32, 330.0);
        let (cw, ch) = fit.picture;
        let play = matches!(self.stage, Stage::Review | Stage::Exporting).then(|| self.play_button(cx));
        let preview = div().relative().flex_none().rounded(px(tk::R_PANEL)).shadow(ui::float_shadow()).child(self.canvas(cw, ch, window, cx)).children(play);
        let text = div().flex_1().min_w_0().flex().flex_col().items_start().gap(px(tk::S3)).children(self.hero_text(fit.headline.min(tk::T40), cx));
        let tiles: Vec<_> = if editing { self.edit_tiles(cx).into_iter().take(fit.tiles).collect() } else { Vec::new() };
        ui::hero().h(px(hero_h)).pl(px(ui::HERO_PAD)).gap(px(tk::S7)).child(preview).child(text).child(ui::tiles(fit.bleed && editing, tiles))
    }

    /// Play or pause, over the preview's corner.
    fn play_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (icon, what) = if self.playing { (icons::pause(), "Pause  Space") } else { (icons::play_solid(), "Play  Space") };
        ui::focusable(
            div()
                .id("play")
                .absolute()
                .left(px(tk::S2 + 2.0))
                .bottom(px(tk::S2 + 2.0))
                .size(px(36.))
                .rounded_full()
                .bg(rgb(tk::INK))
                .text_color(rgb(tk::PAPER))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|d| d.bg(rgb(tk::DARK.pressed)))
                .tooltip(tip(what)),
        )
        .occlude()
        .child(icon.size(px(tk::ICON_SM)))
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.toggle_play();
            cx.notify();
        }))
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
            _ => self.edit_text(size, cx),
        }
    }

    /// The edit in words: lengths, what's on it, and its two main actions.
    fn edit_text(&self, size: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let editing = matches!(self.stage, Stage::Review);
        let raw = self.duration();
        let when = self
            .recording
            .as_ref()
            .and_then(|r| std::fs::metadata(&r.raw).and_then(|m| m.modified()).ok())
            .map(|t| match crate::home::day_label(t, SystemTime::now()) {
                d if d == "Today" || d == "Yesterday" => format!(" · recorded {}", d.to_lowercase()),
                d => format!(" · recorded {d}"),
            })
            .unwrap_or_default();
        let over = format!("{} · {}{when}", self.layout.ratio.label(), self.layout.res.label());
        let head = if self.edit.is_identity(raw) { format!("{} recorded,\nnothing cut yet", clock_s(raw)) } else { format!("{} recorded,\n{} after cuts", clock_s(raw), clock_s(self.out_duration())) };
        let count = |n: usize, what: &str| (n > 0).then(|| format!("{n} {what}{}", if n == 1 { "" } else { "s" }));
        let caps = self.edited_caps.as_ref().filter(|_| self.cap.enabled).map_or(0, |c| c.lines.len());
        let tags = [(count(self.zooms.len(), "zoom"), true), (count(caps, "caption"), true), (count(self.blurs.len(), "blur"), false)];
        let tags: Vec<Div> = tags.into_iter().filter_map(|(t, dot)| Some(ui::hero_tag(t?, dot))).collect();
        let can_split = editing && {
            let mut e = self.edit.clone();
            e.split_at(self.playhead)
        };
        let split = ui::primary_button("hero-split")
            .label("Split at the playhead")
            .child(div().pl(px(tk::S1)).opacity(0.6).child("S"))
            .disabled(!can_split)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.split_at_playhead();
                cx.notify();
            }));
        let suggest = ui::hero_button("suggest-zooms", cx).label("Suggest zooms").tooltip("Add zooms around the clicks in the recording").disabled(!editing).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.suggest_zooms();
            cx.notify();
        }));
        let mut out = vec![ui::hero_eyebrow(over).into_any_element(), ui::headline(head, size).into_any_element()];
        if !tags.is_empty() {
            out.push(div().flex().flex_wrap().gap(px(6.)).children(tags).into_any_element());
        }
        out.push(div().pt(px(tk::S2)).flex().flex_wrap().gap(px(tk::S2 + 2.0)).child(split).child(suggest).into_any_element());
        if let Some(n) = self.suggest_note.clone().or_else(|| self.cam_notice.clone()) {
            out.push(div().text_size(px(tk::T12)).line_height(px(17.)).text_color(rgb(tk::hero_faint())).child(n).into_any_element());
        }
        out
    }

    /// The tiles open what they show in the column at the right.
    fn edit_tiles(&self, cx: &mut Context<Self>) -> [Stateful<Div>; 3] {
        use crate::layout::{Placement, Shape};
        let zoom = match self.selected.and_then(|i| self.zooms.get(i)) {
            Some(z) => format!("Zoom {}×\n{}", z.depth, if z.manual { "Fixed spot" } else { "Follows cursor" }),
            None => format!("Zoom\n{}", if self.zooms.is_empty() { "None yet" } else { "Follows cursor" }),
        };
        let cam = match self.layout.placement.for_ratio(self.layout.ratio) {
            _ if !self.has_webcam() => "None",
            Placement::None => "Hidden",
            Placement::Float(Shape::Circle, _) => "Circle",
            Placement::Float(Shape::Card, _) => "Card",
            Placement::Split(_) => "Split",
        };
        let bg = crate::studio::background_name(&self.style.bg);
        let bg = bg.split(',').next().unwrap_or_default();
        let tile = |id: &'static str, n: usize, text: String, d: Drawing, p: Panel, cx: &mut Context<Self>| {
            let on = self.panel == p && self.aside_shown();
            ui::tile(id, n, text, d, on).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.show_panel(if on { Panel::Overview } else { p }, cx)))
        };
        [
            tile("tile-bg", 1, format!("Background\n{bg}"), Drawing::Background, Panel::Scene, cx),
            tile("tile-zoom", 2, zoom, Drawing::Zoom, Panel::Zoom, cx),
            tile("tile-cam", 3, format!("Webcam\n{cam}"), Drawing::Webcam, Panel::Layout, cx),
        ]
    }

    // ---------- transcript ----------

    /// The transcript: the caption playing now, the ones after it, then the ones before.
    fn transcript_aside(&self, cx: &mut Context<Self>) -> Div {
        let style = ui::link("caption-style", "Style").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show_panel(Panel::Captions, cx)));
        let lines = self.captions.as_ref().map(|c| c.lines.as_slice()).unwrap_or_default();
        let mut body = div().flex().flex_col().gap(px(tk::S3));
        if lines.is_empty() || self.stt.is_some() {
            body = body.child(self.transcript_state(cx));
        }
        if !lines.is_empty() && self.stt.is_none() {
            // The caption being typed in stays put while the clip plays on.
            let now = self.cap_edit.as_ref().map(|e| e.index).or_else(|| self.captions.as_ref()?.at(self.playhead));
            let next = now.map_or_else(|| lines.iter().position(|c| c.start > self.playhead).unwrap_or(lines.len()), |i| i + 1);
            let before = now.unwrap_or(next);
            if let Some(i) = now {
                body = body.child(ui::eyebrow("Now playing")).child(self.caption_card(i, true, cx));
            }
            if next < lines.len() {
                body = body.child(ui::eyebrow("Next")).children((next..lines.len()).map(|i| self.caption_card(i, false, cx)));
            }
            if before > 0 {
                body = body.child(ui::eyebrow("Earlier")).children((0..before).map(|i| self.caption_card(i, false, cx)));
            }
        }
        // A missing model has its own card above.
        let error = self.cap_error.clone().filter(|_| self.cap.model.installed() || self.download.is_some());
        ui::aside("transcript", ui::heading("Transcript"), Some(style), body.when_some(error, |d, e| d.child(div().text_size(px(tk::T13)).line_height(px(19.)).text_color(rgb(tk::error())).child(e))))
    }

    /// No transcript yet: why, and the one thing to do about it.
    fn transcript_state(&self, cx: &mut Context<Self>) -> Div {
        let model = self.cap.model;
        let card = |title: String, detail: String| ui::info_card(title, None, detail, false);
        if let Some(job) = &self.stt {
            let f = job.fraction();
            return card(format!("Transcribing {:.0}%", f * 100.0), "On this Mac. You can keep editing.".into()).child(ui::bar(f).mt(px(tk::S1))).child(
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
            return card(format!("Downloading {:.0}%", f * 100.0), format!("The {} model. Captions start when it's here.", model.name)).child(ui::bar(f).mt(px(tk::S1)));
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
        let range = format!("{} – {}", short_time(c.start), short_time(c.end));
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
            None if now => ui::info_card(text, Some(ui::tag(short_time(c.start), Some(tk::accent()))), "Click to fix a word. Enter saves.", true),
            None => ui::info_card(text, None, range, false),
        };
        ui::focusable(div().id(("caption", i)).rounded(px(tk::R_TILE)).cursor_pointer().hover(|d| d.opacity(0.9)))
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
            HeaderMenu::None => return None,
            HeaderMenu::More => {
                let dir = self.recording.as_ref().map(|r| r.dir.clone());
                let hidden = self.panel_hidden;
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
                    .child(ui::menu_item("m-keys", Some(icons::help()), "Keyboard shortcuts").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.header_menu = HeaderMenu::Shortcuts;
                        cx.notify();
                    })))
                    .child(div().my(px(tk::S1)).mx(px(tk::S3)).h(px(1.)).bg(ui::hairline_strong()))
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
                .child(div().absolute().top(px(tk::HEADER_H - tk::S3)).right(px(tk::PAGE_X)).occlude().child(pop.with_animation("hm-pop", ui::enter(), |el, t| el.opacity(t)))),
        )
    }
}
