//! The teleprompter in the app: the Settings group (scripts, speed, look, preview) and the
//! glue between `Clipper` and the recording island (`crate::island`).

use crate::island::machine::Event;
use crate::island::view::{self as island_view, Feed, Mode};
use crate::knob::Knob;
use crate::teleprompter::{self, Align, scroll};
use crate::theme as tk;
use crate::{Clipper, Stage, field, hotkeys, island, note, ui};
use gpui::PathPromptOptions;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClickEvent, Div, EntityId, SharedString, Window, div, px};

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

    /// The teleprompter on/off switch, then (when on) its settings. The same body for the
    /// recording screen's card and the editor's Output tab.
    pub(crate) fn teleprompter_body(&self, cx: &mut Context<Self>) -> Div {
        let on = self.prompter_on;
        let toggle = Switch::new("tp-on").cursor_pointer().large().checked(on).on_click(cx.listener(|this, v: &bool, _, cx| this.set_prompter_on(*v, cx)));
        div()
            .flex()
            .flex_col()
            .gap(px(tk::S3))
            // Label left, switch right, like the Webcam card.
            .child(div().flex().items_center().justify_between().gap(px(tk::S3)).child(div().text_size(px(tk::T13)).font_weight(gpui_kit::FontWeight::MEDIUM).child("Use while recording")).child(toggle))
            .when(!on, |d| d.child(note("Your script scrolls above every app while you record, never in the video. Off each time Clipper opens.")))
            .when(on, |d| d.child(self.teleprompter_section(cx)))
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

    /// The Teleprompter group in Settings.
    pub(crate) fn teleprompter_section(&self, cx: &mut Context<Self>) -> Div {
        let store = &self.prompter;
        let s = &store.settings;
        let active = store.active;
        let chips = store.scripts.iter().map(|sc| {
            let id = sc.id;
            ui::chip(("script", id as usize), sc.name.clone(), active == Some(id))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.select_script(Some(id), cx)))
        });
        let new_chip = ui::chip("script-new", "New", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            let id = this.prompter.add("", "");
            this.select_script(Some(id), cx);
        }));
        let words = store.active().map_or(0, |sc| scroll::count_words(&sc.text));
        let summary = if words == 0 {
            "No script yet.".to_string()
        } else {
            format!(
                "{words} {} · about {} at {:.0} wpm",
                if words == 1 { "word" } else { "words" },
                teleprompter::read_time_label(words, s.wpm),
                s.wpm
            )
        };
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
        let previewing = self.prompter_previewing(cx);
        let idle = matches!(self.stage, Stage::Idle | Stage::Review | Stage::Error(_));
        let preview = ui::secondary_button("tp-preview")
            .label(if previewing { "Close preview" } else { "Preview teleprompter" })
            .w_full()
            .disabled(!idle && !previewing)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_preview(cx)));
        let reset = ui::ghost_button("tp-reset").label("Reset position").w_full().on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            island::reset_anchors();
            if let Some((_, e)) = &this.island {
                e.update(cx, |i, cx| i.reset_position(cx));
            }
            cx.notify();
        }));
        let import = ui::secondary_button("tp-import").label("Import").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.import_script(cx)));
        let delete = active.map(|id| {
            ui::danger_icon_button("tp-delete", crate::editor::icons::trash(), "Delete script", cx).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.prompter.remove(id);
                    let next = this.prompter.active;
                    this.select_script(next, cx);
                }),
            )
        });
        let k = &self.hotkey_config;

        div()
            .flex()
            .flex_col()
            .gap(px(tk::S3))
            .child(field(
                "Script",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(tk::S2))
                    .child(div().flex().flex_wrap().gap(px(tk::S1 + 2.0)).children(chips).child(new_chip))
                    .when(active.is_some(), |d| {
                        d.child(div().flex().items_center().gap(px(tk::S2)).child(div().flex_1().child(Input::new(&self.script_name).large())).children(delete))
                    })
                    .child(Textarea::new(&self.script_input).large())
                    .child(div().flex().items_center().justify_between().gap(px(tk::S2)).child(note(&summary).flex_1().min_w_0()).child(import.flex_none())),
            ))
            .child(self.knob(Knob::PromptSpeed, "Speed", cx))
            .child(self.knob(Knob::PromptSize, "Text size", cx))
            .child(field("Alignment", align))
            .child(self.knob(Knob::PromptDim, "Dimmed lines", cx))
            .child(self.knob(Knob::PromptWidth, "Island width", cx))
            .child(field("Countdown", countdown))
            .child(
                Switch::new("tp-scroll").cursor_pointer().large()
                    .checked(s.start_with_recording)
                    .label("Start scrolling with recording")
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.prompter.settings.start_with_recording = *v;
                        cx.notify();
                    })),
            )
            // Stacked: side by side the two labels don't fit a 300 px card.
            .child(div().flex().flex_col().gap(px(tk::S2)).child(preview).child(reset))
            .child(note(&format!(
                "Shown above every app while you record, never in the recording. Drag it to a corner or anywhere. \
                 {} expand or collapse, {} play or pause, {} / {} faster or slower, {} back 5 s, {} start over.",
                k.island.label(),
                k.scroll.label(),
                k.faster.label(),
                k.slower.label(),
                k.rewind.label(),
                k.restart.label()
            )))
    }
}
