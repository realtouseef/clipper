//! The teleprompter in the app: its page (scripts, the editor, speed and look, preview) and
//! the glue between `Clipper` and the recording island (`crate::island`).

use crate::art::Drawing;
use crate::editor::icons;
use crate::island::machine::Event;
use crate::island::view::{self as island_view, Feed, Mode};
use crate::knob::Knob;
use crate::teleprompter::{self, Align, scroll};
use crate::theme as tk;
use crate::{Clipper, Stage, hotkeys, island, nav, ui};
use gpui::PathPromptOptions;
use gpui_kit::component::input::{Input, Textarea};
use crate::ui::Switch;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClickEvent, Div, EntityId, FontWeight, SharedString, Window, div, px, rgb};

impl Clipper {
    /// The script the island shows: the active one, while the teleprompter is switched on.
    pub(crate) fn prompter_script(&self) -> Option<&str> {
        if self.prompter_on { self.prompter.active_text() } else { None }
    }

    /// What the island reads each frame.
    pub(crate) fn island_feed(&self, cx: &App) -> Feed {
        let rec = self.recorder.as_ref();
        Feed {
            rec_secs: rec.map_or(0.0, |r| r.elapsed().as_secs_f64()),
            mic: rec.filter(|r| r.has_audio()).and_then(|_| self.mic.read(cx).mic_arg()),
            muted: self.muted,
            settings: self.prompter.settings.clone(),
            name: self.prompter.active().map(|s| s.name.clone()).unwrap_or_default(),
            rev: self.prompter_rev,
            keys: self.hotkey_config.clone(),
        }
    }

    /// Passes a recording event to the island.
    pub(crate) fn island_send(&mut self, event: Event, cx: &mut Context<Self>) {
        let script = self.prompter_script().is_some();
        if let Some((_, e)) = &self.island {
            e.update(cx, |i, cx| i.send(event, script, cx));
        }
    }

    /// The recording ended (`saved`) or failed: the island says "Saved" and leaves, or just
    /// leaves.
    pub(crate) fn island_end(&mut self, saved: bool, cx: &mut Context<Self>) {
        if let Some((_, e)) = &self.island {
            if e.read(cx).mode() == Mode::Recording {
                e.update(cx, |i, cx| i.end(saved, cx));
            }
        }
    }

    /// A global hotkey for the teleprompter (while recording or previewing).
    pub(crate) fn island_hotkey(&mut self, action: hotkeys::Action, cx: &mut Context<Self>) {
        use hotkeys::Action as A;
        if !matches!(action, A::IslandToggle | A::ScrollToggle | A::Faster | A::Slower | A::Rewind | A::Restart | A::ClosePreview) {
            return;
        }
        let Some((_, e)) = self.island.clone() else { return };
        if action == A::ClosePreview {
            self.close_preview(cx);
            return;
        }
        match action {
            A::Faster => self.prompter_wpm_step(1, cx),
            A::Slower => self.prompter_wpm_step(-1, cx),
            _ => {}
        }
        let (script, wpm) = (self.prompter_script().is_some(), self.prompter.settings.wpm);
        e.update(cx, |i, cx| i.hotkey(action, script, wpm, cx));
    }

    /// The island finished leaving and closed its window.
    pub(crate) fn island_closed(&mut self, id: EntityId) {
        if self.island.as_ref().is_some_and(|(_, e)| e.entity_id() == id) {
            self.island = None;
            self.preview_keys = None;
        }
    }

    /// Removes the island at once (a new recording replaces the preview).
    pub(crate) fn close_island_now(&mut self, cx: &mut Context<Self>) {
        self.preview_keys = None;
        if let Some((handle, _)) = self.island.take() {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| island_view::close_window(window));
            });
        }
    }

    pub(crate) fn prompter_wpm_step(&mut self, dir: i32, cx: &mut Context<Self>) {
        let s = &mut self.prompter.settings;
        s.wpm = scroll::step_wpm(s.wpm, dir);
        cx.notify();
    }

    /// The speed slider on the island (0 slowest, 1 fastest), in the hotkeys' steps.
    pub(crate) fn set_prompter_speed(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let wpm = scroll::WPM_MIN + (scroll::WPM_MAX - scroll::WPM_MIN) * fraction.clamp(0.0, 1.0) as f64;
        let wpm = (wpm / scroll::WPM_STEP).round() * scroll::WPM_STEP;
        if wpm != self.prompter.settings.wpm {
            self.prompter.settings.wpm = wpm;
            cx.notify();
        }
    }

    pub(crate) fn prompter_text_step(&mut self, dir: i32, cx: &mut Context<Self>) {
        let s = &mut self.prompter.settings;
        s.text_size = (s.text_size + teleprompter::SIZE_STEP * dir as f32).clamp(teleprompter::SIZE_MIN, teleprompter::SIZE_MAX);
        cx.notify();
    }

    /// The editor's text changed: it's the active script's text (a first script is made
    /// when there's none yet).
    pub(crate) fn set_script_text(&mut self, text: String, cx: &mut Context<Self>) {
        match self.prompter.active_mut() {
            Some(s) if s.text == text => return,
            Some(s) => s.text = text,
            None if text.trim().is_empty() => return,
            None => {
                self.prompter.add("", &text);
                self.script_sync = true;
            }
        }
        self.prompter_rev += 1;
        cx.notify();
    }

    /// Loads the active script into the editor and name field.
    pub(crate) fn sync_script_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (name, text) = self.prompter.active().map_or((String::new(), String::new()), |s| (s.name.clone(), s.text.clone()));
        self.script_input.update(cx, |s, cx| s.set_value(text, window, cx));
        self.script_name.update(cx, |s, cx| s.set_value(name, window, cx));
    }

    /// Switches the teleprompter on or off for this session (the island re-reads the script).
    pub(crate) fn set_prompter_on(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.prompter_on == on {
            return;
        }
        self.prompter_on = on;
        self.prompter_rev += 1;
        if !on {
            self.close_preview(cx);
        }
        cx.notify();
    }

    fn select_script(&mut self, id: Option<u64>, cx: &mut Context<Self>) {
        self.prompter.active = id;
        self.prompter_rev += 1;
        self.script_sync = true;
        cx.notify();
    }

    fn import_script(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Import".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| {
                let ok = matches!(path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("txt" | "md" | "markdown"));
                if ok && this.prompter.import(&path).is_ok() {
                    this.prompter_rev += 1;
                    this.script_sync = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows the island with the active script on the recording display, without
    /// recording; again (or Escape) closes it.
    pub(crate) fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        if let Some((_, e)) = &self.island {
            let (mode, state) = { let i = e.read(cx); (i.mode(), i.state()) };
            if mode == Mode::Preview && state != island::machine::State::Hidden {
                self.close_preview(cx);
                return;
            }
            if mode == Mode::Recording {
                return;
            }
        }
        // Previewing is asking for the teleprompter.
        self.set_prompter_on(true, cx);
        let script = self.prompter_script().is_some();
        if let Some((_, e)) = &self.island {
            // Still leaving: come back.
            e.update(cx, |i, cx| i.send(Event::Preview, script, cx));
        } else {
            let (display, this) = (self.source().display_id(), cx.entity());
            cx.defer(move |cx| {
                let isl = island_view::open(this.clone(), Mode::Preview, display, Event::Preview, script, true, cx);
                this.update(cx, |c, _| c.island = isl);
            });
        }
        let (reg, failed) = hotkeys::register_preview(&self.hotkey_config);
        if !failed.is_empty() {
            eprintln!("Clipper: could not register teleprompter keys {failed:?} (in use by another app?)");
        }
        self.preview_keys = Some(reg);
        cx.notify();
    }

    fn close_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_keys = None;
        if let Some((_, e)) = &self.island {
            if e.read(cx).mode() == Mode::Preview {
                e.update(cx, |i, cx| i.send(Event::Hide, false, cx));
            }
        }
        cx.notify();
    }

    fn prompter_previewing(&self, cx: &App) -> bool {
        self.island.as_ref().is_some_and(|(_, e)| {
            let i = e.read(cx);
            i.mode() == Mode::Preview && i.state() != island::machine::State::Hidden
        })
    }

    // ---------- the page ----------

    /// The Teleprompter page: the scripts as tiles on the hero, the open script to write in,
    /// and how it reads in the column at the right.
    pub(crate) fn teleprompter_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let import = ui::secondary_button("tp-import").label("Import").tooltip("Open a .txt or .md file as a script").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.import_script(cx)));
        let new = ui::secondary_button("tp-new").icon(icons::plus()).label("New script").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.new_script(window, cx)));
        let title = self.prompter.active().map_or("No script yet".to_string(), |s| s.name.clone());
        let header = ui::page_header(ui::page_title("Teleprompter", title), div().flex().gap(px(tk::S3)).child(import).child(new));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(self.prompter_hero(window, cx))
            .child(ui::split_page(self.script_editor(cx), self.prompter_aside(cx)))
    }

    fn new_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.prompter.add("", "");
        self.select_script(Some(id), cx);
        self.script_input.update(cx, |s, cx| s.focus(window, cx));
    }

    /// How many words the active script has and how long it takes at the current speed.
    fn script_length(&self) -> Option<String> {
        let words = self.prompter.active().map_or(0, |sc| scroll::count_words(&sc.text));
        let wpm = self.prompter.settings.wpm;
        (words > 0).then(|| format!("{words} {} · about {} at {wpm:.0} wpm", if words == 1 { "word" } else { "words" }, teleprompter::read_time_label(words, wpm)))
    }

    fn prompter_hero(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let hero_w = f32::from(window.viewport_size().width) - nav::width(window) - 2.0 * tk::PAGE_X;
        let previewing = self.prompter_previewing(cx);
        let idle = matches!(self.stage, Stage::Idle | Stage::Review | Stage::Error(_));
        let preview = ui::primary_button("tp-preview")
            .label(if previewing { "Close preview" } else { "Preview on screen" })
            .tooltip("Show it above your apps without recording")
            .disabled(!idle && !previewing)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_preview(cx)));
        let record = ui::hero_button("tp-record", cx).label("Set up a recording").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.go_to(nav::Page::Record, cx)));
        let text = div()
            .flex_1()
            .min_w(px(330.))
            .flex()
            .flex_col()
            .gap(px(tk::S3))
            .child(ui::hero_eyebrow(self.script_length().unwrap_or_else(|| "Scrolls above every app while you record".into())))
            .child(ui::headline("On your screen.\nNot in the video.", tk::T36))
            .child(div().pt(px(tk::S2)).flex().gap(px(tk::S3)).child(preview).child(record));
        let active = self.prompter.active;
        let scripts = self.prompter.scripts.iter().enumerate().map(|(i, sc)| {
            let id = sc.id;
            let words = scroll::count_words(&sc.text);
            let name = if sc.name.trim().is_empty() { "Untitled" } else { sc.name.trim() };
            ui::tile(("script", id as usize), i + 1, format!("{name}\n{words} words"), Drawing::Teleprompter, active == Some(id)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.select_script(Some(id), cx)))
        });
        // The scripts scroll sideways past what fits; the mock goes first on a narrow window.
        let n = self.prompter.scripts.len().min(3) as f32;
        let tiles_w = (n * (ui::TILE_W + tk::S4) - tk::S4 + if self.prompter.scripts.len() > 3 { 60.0 } else { ui::HERO_PAD }).max(0.0);
        let mock_w = hero_w - ui::HERO_PAD - 2.0 * tk::S7 - 330.0 - tiles_w;
        let row = div().id("script-tiles").w(px(tiles_w)).flex_none().flex().gap(px(tk::S4)).overflow_x_scroll().children(scripts).child(div().w(px(tk::S4)).flex_none());
        ui::hero()
            .h(px(260.))
            .pl(px(ui::HERO_PAD))
            .gap(px(tk::S7))
            .when(mock_w >= 240.0, |d| d.child(self.island_mock(mock_w.min(340.0))))
            .child(text)
            .when(n > 0.0, |d| d.child(row))
    }

    /// The island as it looks while reading, with the script's own first lines.
    fn island_mock(&self, w: f32) -> Div {
        use tk::island as ik;
        let text = self.prompter.active_text().filter(|t| !t.trim().is_empty()).unwrap_or(teleprompter::SAMPLE);
        let per_line = (w / 12.5) as usize;
        let lines = first_lines(text, per_line, 4);
        let total = first_lines(text, per_line, usize::MAX).len().max(1);
        let name = self.prompter.active().map(|s| s.name.trim()).filter(|n| !n.is_empty()).unwrap_or("Sample");
        let center = self.prompter.settings.align == Align::Center;
        let line = |i: usize, l: &String| {
            let c = match i {
                0 => tk::alpha(ik::TEXT, 0.42),
                1 => rgb(ik::TEXT).into(),
                _ => rgb(ik::TEXT_DIM).into(),
            };
            div().truncate().text_size(px(tk::T17)).line_height(px(27.)).font_weight(if i == 1 { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM }).text_color(c).when(center, |d| d.text_center()).child(l.clone())
        };
        div()
            .w(px(w))
            .h(px(196.))
            .flex_none()
            .rounded(px(tk::R_STAGE))
            .bg(rgb(ik::BG))
            .px(px(tk::S5))
            .py(px(tk::S4))
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(tk::S2))
                    .text_size(px(tk::T12))
                    .font_features(ui::tnum())
                    .text_color(rgb(ik::TEXT_DIM))
                    .child(div().size(px(8.)).rounded_full().bg(rgb(tk::rec())))
                    .child(div().text_color(rgb(ik::TEXT)).font_weight(FontWeight::SEMIBOLD).child("00:00:12"))
                    .child(div().flex_1().min_w_0().truncate().child(format!("· {name}")))
                    .child(format!("Line {} of {total}", 2.min(total))),
            )
            .child(div().children(lines.iter().enumerate().map(|(i, l)| line(i, l))))
    }

    /// The script being written: its name and its text.
    fn script_editor(&self, cx: &mut Context<Self>) -> Div {
        let active = self.prompter.active;
        let delete = active.map(|id| {
            ui::danger_icon_button("tp-delete", icons::trash(), "Delete script", cx).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.prompter.remove(id);
                let next = this.prompter.active;
                this.select_script(next, cx);
            }))
        });
        let name = div()
            .flex_1()
            .min_w_0()
            .child(ui::eyebrow("Script"))
            .child(div().h(px(36.)).flex().items_center().ml(px(-tk::S4 + 2.0)).child(Input::new(&self.script_name).appearance(false).large().text_size(px(tk::T20)).line_height(px(28.)).font_family(tk::display()).font_weight(FontWeight::MEDIUM)));
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(tk::S3))
            .px(px(tk::PAGE_X))
            .pt(px(tk::S6))
            .pb(px(tk::S6))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(tk::S3))
                    .child(if active.is_some() { name } else { div().flex_1().child(ui::eyebrow("Script")).child(ui::heading("Write or paste it here")) })
                    .children(delete),
            )
            .child(div().flex_1().min_h_0().child(Textarea::new(&self.script_input).aria_label("Script text").h(gpui_kit::relative(1.0)).rounded(px(tk::R_TILE)).p(px(tk::S3)).text_size(px(tk::T16)).line_height(px(27.))))
    }

    fn prompter_aside(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.prompter.settings;
        let on = self.prompter_on;
        let toggle = Switch::new("tp-on").checked(on).name("Use while recording").on_click(cx.listener(|this, v: &bool, _, cx| this.set_prompter_on(*v, cx)));
        let used = ui::card()
            .p(px(tk::S4))
            .border_2()
            .border_color(if on { rgb(tk::accent()).into() } else { tk::ink(0.0) })
            .flex()
            .flex_col()
            .gap(px(tk::S2))
            .child(div().flex().items_center().justify_between().child(div().text_size(px(tk::T14)).font_weight(FontWeight::MEDIUM).child("Use while recording")).child(toggle))
            .child(ui::hint(if on { "Your next recording shows this script. It never appears in the video." } else { "Off each time Clipper opens, so a script never shows up by surprise." }));
        let align = ui::segmented(
            "tp-align",
            [(Align::Left, "Left"), (Align::Center, "Center")]
                .into_iter()
                .map(|(a, label)| {
                    let on: ui::OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.prompter.settings.align = a;
                        cx.notify();
                    }));
                    (SharedString::from(label), s.align == a, on)
                })
                .collect(),
        );
        let countdown = ui::segmented(
            "tp-countdown",
            teleprompter::COUNTDOWNS
                .into_iter()
                .map(|n| {
                    let on: ui::OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.prompter.settings.countdown = n;
                        cx.notify();
                    }));
                    (SharedString::from(if n == 0 { "Off".to_string() } else { format!("{n} s") }), s.countdown == n, on)
                })
                .collect(),
        );
        let look = ui::card()
            .p(px(tk::S3))
            .flex()
            .flex_col()
            .gap(px(tk::S2))
            .child(self.knob(Knob::PromptSpeed, "Speed", cx))
            .child(self.knob(Knob::PromptSize, "Text size", cx))
            .child(self.knob(Knob::PromptDim, "Lines already read", cx))
            .child(self.knob(Knob::PromptWidth, "Width", cx))
            .child(align);
        let start = div().flex().flex_col().gap(px(tk::S3)).child(ui::field("Countdown", None, countdown)).child(
            Switch::new("tp-scroll").checked(s.start_with_recording).label("Scroll as soon as it records").on_click(cx.listener(|this, v: &bool, _, cx| {
                this.prompter.settings.start_with_recording = *v;
                cx.notify();
            })),
        );
        let reset = ui::card_button("tp-reset", cx).label("Back to the top center").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            island::reset_anchors();
            if let Some((_, e)) = &this.island {
                e.update(cx, |i, cx| i.reset_position(cx));
            }
            cx.notify();
        }));
        let k = &self.hotkey_config;
        let keys = div()
            .flex()
            .flex_col()
            .gap(px(tk::S2 + 2.0))
            .child(ui::shortcut("Open or close", k.island.label()))
            .child(ui::shortcut("Play or pause", k.scroll.label()))
            .child(ui::shortcut("Faster", k.faster.label()))
            .child(ui::shortcut("Slower", k.slower.label()))
            .child(ui::shortcut("Back 5 seconds", k.rewind.label()))
            .child(ui::shortcut("Start over", k.restart.label()));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(tk::S4))
            .child(used)
            .child(div().flex().flex_col().gap(px(tk::S2 + 2.0)).child(ui::eyebrow("How it reads")).child(look))
            .child(ui::section("When recording starts", false, start))
            .child(ui::section("Where it sits", false, div().flex().flex_col().items_start().gap(px(tk::S3)).child(ui::hint("Drag it to a corner, or anywhere on the screen.")).child(reset)))
            .child(ui::section("Keys, from any app", false, keys));
        ui::aside("tp-settings", ui::heading("Settings"), None::<Div>, body)
    }
}

/// The first `n` lines of `text` wrapped at `per_line` characters.
fn first_lines(text: &str, per_line: usize, n: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > per_line {
            lines.push(std::mem::take(&mut line));
            if lines.len() == n {
                return lines;
            }
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::first_lines;

    #[test]
    fn the_mock_wraps_at_words() {
        assert_eq!(first_lines("one two three four five", 9, 2), ["one two", "three"]);
        assert_eq!(first_lines("  one\n\ntwo ", 20, 4), ["one two"]);
        assert!(first_lines("", 10, 4).is_empty());
    }
}
