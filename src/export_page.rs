//! The Export page: pick MP4, GIF and/or WebP on the hero, set each one up in the rows below,
//! and watch the column at the right: an estimated size per format (from a quick sample
//! encode), the progress of the one background run that makes them all, and what was saved.

use crate::art::Drawing;
use crate::editor::icons;
use crate::export::Quality;
use crate::formats::{self, COLOR_CHOICES, Dither, Estimate, ExportJob, FPS_CHOICES, Options, Owned, WIDTH_CHOICES};
use crate::layout::{Ratio, Res};
use crate::theme as tk;
use crate::ui::{self, OnClick, Switch};
use crate::{Clipper, Stage, motion};
use gpui_kit::component::input::Input;
use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClickEvent, Div, FontWeight, SharedString, Window, div, px, rgb};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Sizes to warn at, in MB, and WebP qualities to pick from.
const LIMITS: [f32; 6] = [5.0, 8.0, 10.0, 15.0, 25.0, 50.0];
const WEBP_QUALITY: [f32; 5] = [50.0, 65.0, 75.0, 85.0, 95.0];

/// A size estimate running in the background.
pub struct Estimating {
    pub key: EstimateKey,
    cancel: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<anyhow::Result<Estimate>>>,
}

/// What an estimate was made for: the formats' options, and the file its sample render is
/// kept in (named after everything else that changes the render).
pub type EstimateKey = (Options, String);

impl Drop for Estimating {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Estimating {
    /// Tells it to stop and hands over its thread, for the export to wait on.
    fn stop(mut self) -> Option<formats::Stopping> {
        self.cancel.store(true, Ordering::Relaxed);
        self.handle.take()
    }
}

/// An export in progress: the job, the formats it's making, and when it started.
pub struct Running {
    pub job: ExportJob,
    pub opts: Options,
    started: Instant,
}

/// The Export page's state.
#[derive(Default)]
pub struct Export {
    /// The page is shown (over the editor).
    pub open: bool,
    pub estimate: Option<(EstimateKey, Estimate)>,
    pub estimating: Option<Estimating>,
    /// The export in progress (while `Stage::Exporting`).
    pub run: Option<Running>,
    /// The files the last export made, with their sizes.
    pub saved: Vec<(PathBuf, u64)>,
    pub error: Option<String>,
}

/// The hero's height.
const HERO_H: f32 = 260.0;

impl Clipper {
    /// The current recording and settings, owned, for an export or estimate.
    pub(crate) fn export_input(&self) -> Option<Owned> {
        let rec = self.recording.clone()?;
        let path = crate::camera::compute_zoomed(
            &rec.samples,
            rec.width,
            rec.height,
            rec.duration,
            self.layout.frame(&self.style, rec.webcam.is_some()).screen.aspect(),
            self.layout.zoom as f64,
            self.settings.follow(),
            &self.zooms,
            &self.motion,
        );
        let captions = self.captions.clone().filter(|c| self.cap.enabled && !c.lines.is_empty());
        let identity = self.edit.is_identity(rec.duration);
        let redactions = crate::redact::place(&self.blurs, (!identity).then_some(&self.edit), (rec.width, rec.height), rec.px_per_pt);
        // Edited: only the kept parts, re-timed onto the output timeline.
        let (rec, path, captions, cut) = if identity {
            (rec, path, captions, None)
        } else {
            let e = crate::editing::apply(&rec, &path, captions.as_ref(), self.caption_rules(), &self.edit);
            (std::sync::Arc::new(e.rec), e.path, e.captions, Some(e.cut))
        };
        Some(Owned {
            rec,
            path,
            style: self.style.clone(),
            layout: self.layout,
            mirror: self.webcam.mirror,
            fps: self.settings.fps,
            captions: captions.map(|c| (c, self.cap_style.clone())),
            srt: self.cap.srt,
            cut,
            redactions,
        })
    }

    pub(crate) fn open_export(&mut self, cx: &mut Context<Self>) {
        if self.recording.is_none() {
            return;
        }
        // Settings may have changed since the last estimate: start from a fresh sample.
        if let Some(rec) = &self.recording {
            remove_samples(&rec.dir);
        }
        self.export.open = true;
        self.export.estimate = None;
        self.export.estimating = None;
        self.export.error = None;
        self.playing = false;
        cx.notify();
    }

    /// Polls the estimate and the export (from the app ticker); re-estimates after changes.
    pub(crate) fn poll_export(&mut self, cx: &mut Context<Self>) {
        let key = (self.export_opts.clone(), self.sample_name());
        let d = &mut self.export;
        if let Some(e) = d.estimating.as_mut() {
            if e.handle.as_ref().is_some_and(|h| h.is_finished()) {
                let key = e.key.clone();
                let r = e.handle.take().unwrap().join().unwrap_or_else(|_| Err(anyhow::anyhow!("estimate crashed")));
                d.estimating = None;
                match r {
                    Ok(est) => d.estimate = Some((key, est)),
                    Err(e) if e.to_string() != crate::export::CANCELLED => d.error = Some(e.to_string()),
                    Err(_) => {}
                }
                cx.notify();
            }
        }
        // Re-estimate when the options changed (not while exporting).
        let stale = d.estimate.as_ref().is_none_or(|(k, _)| *k != key);
        if d.open && d.run.is_none() && d.estimating.is_none() && stale && d.error.is_none() {
            if let Some(input) = self.export_input() {
                let sample = input.rec.dir.join(&key.1);
                let cancel = Arc::new(AtomicBool::new(false));
                let c = cancel.clone();
                let o = key.0.clone();
                let handle = std::thread::spawn(move || formats::estimate(&input, &o, &sample, &c));
                self.export.estimating = Some(Estimating { key, cancel, handle: Some(handle) });
            }
        }
        let d = &mut self.export;
        if let Some(run) = d.run.as_mut() {
            match run.job.poll() {
                Some(Ok(saved)) => {
                    d.run = None;
                    self.saved = saved.first().cloned();
                    d.saved = saved.into_iter().map(|p| (p.clone(), std::fs::metadata(&p).map_or(0, |m| m.len()))).collect();
                    self.stage = Stage::Review;
                }
                Some(Err(e)) => {
                    d.run = None;
                    if e.to_string() != crate::export::CANCELLED {
                        d.error = Some(e.to_string());
                    }
                    self.stage = Stage::Review;
                }
                None => {}
            }
            cx.notify();
        }
    }

    pub(crate) fn start_export(&mut self, cx: &mut Context<Self>) {
        let mut opts = self.export_opts.clone();
        opts.name = self.export_name.read(cx).value().to_string();
        if !(opts.mp4 || opts.gif || opts.webp) {
            return;
        }
        let Some(input) = self.export_input() else { return };
        let after = self.export.estimating.take().and_then(Estimating::stop);
        self.export.error = None;
        self.export.saved.clear();
        self.export.run = Some(Running { job: ExportJob::start(input, opts.clone(), self.out_dir.clone(), after), opts, started: Instant::now() });
        self.stage = Stage::Exporting;
        cx.notify();
    }

    /// The sample render's file: a new one whenever the picture it samples changes.
    fn sample_name(&self) -> String {
        let (w, h) = self.layout.canvas();
        format!("sample-{w}x{h}-{}fps-{}.mp4", self.settings.fps, self.export_opts.mp4_quality.crf())
    }

    /// Back to the editor; an export in progress keeps going.
    pub(crate) fn close_export(&mut self, cx: &mut Context<Self>) {
        self.export.open = false;
        self.export.estimating = None;
        cx.notify();
    }

    // ---------- UI ----------

    pub(crate) fn export_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let name = self.project_name().unwrap_or_default();
        let left = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(tk::S3))
            .child(ui::disc_button("export-back", icons::back_arrow(), "Back to editing  esc", cx).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_export(cx))))
            .child(ui::page_title(name, "Export"));
        let right = ui::secondary_button("export-close").label("Back to editing").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_export(cx)));
        let hero = self.export_hero(window, cx);
        let rows = self.export_rows(cx);
        let status = self.export_status(cx);
        div()
            .track_focus(&self.export_focus)
            .size_full()
            .flex()
            .flex_col()
            .child(ui::page_header(left, right))
            .child(hero)
            .child(ui::split_page(rows, status))
    }

    /// What's going out, the Export button, and the three formats. Any number can be on.
    fn export_hero(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let o = &self.export_opts;
        let busy = self.export.run.is_some();
        let picked: Vec<&str> = [("MP4", o.mp4), ("GIF", o.gif), ("WebP", o.webp)].into_iter().filter(|f| f.1).map(|f| f.0).collect();
        let page = f32::from(window.viewport_size().width) - crate::nav::width(window);
        let wide = page >= 980.0;
        let mut parts = Vec::new();
        if self.cap.enabled && self.captions.as_ref().is_some_and(|c| !c.lines.is_empty()) {
            parts.push("captions");
        }
        if self.has_webcam() && self.layout.placement != crate::layout::Placement::None {
            parts.push("webcam");
        }
        if !self.zooms.is_empty() {
            parts.push("zooms");
        }
        let included = match parts.as_slice() {
            [] => String::new(),
            [one] => format!(" · {one} included"),
            [init @ .., last] => format!(" · {} and {last} included", init.join(", ")),
        };
        let eyebrow = format!("{} · {}{included}", crate::timeline::clock_s(self.out_duration()), self.layout.ratio.label());
        let go = ui::primary_button("export-go")
            .disabled(picked.is_empty() || busy)
            .label(match picked.as_slice() {
                [] => "Pick a format".to_string(),
                [one] => format!("Export {one}"),
                many => format!("Export {} formats", many.len()),
            })
            .child(icons::go().size(px(tk::ICON_SM)))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start_export(cx)));
        let cancel = ui::hero_button("export-cancel", cx).label("Cancel").on_click(cx.listener(|this, _: &ClickEvent, _, cx| match &this.export.run {
            Some(r) => r.job.cancel(),
            None => this.close_export(cx),
        }));
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(tk::S3))
            .child(ui::hero_eyebrow(eyebrow))
            .child(ui::headline(if busy { "Exporting\nyour clip" } else { "Pick a format\nand export" }, if wide { tk::T46 } else { tk::T36 }))
            .child(div().pt(px(tk::S3)).flex().gap(px(tk::S3)).child(go).child(cancel));
        let format = |id: &'static str, n: usize, title: &'static str, art: Drawing, on: bool, f: fn(&mut Options), cx: &mut Context<Self>| {
            ui::tile(id, n, title, art, on).when(!busy, |t| {
                t.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    f(&mut this.export_opts);
                    cx.notify();
                }))
            })
        };
        let loops = |on: bool, yes: &'static str, no: &'static str| if on { yes } else { no };
        let tiles = vec![
            format("fmt-mp4", 1, "MP4\nwith audio", Drawing::Mp4, o.mp4, |o| o.mp4 = !o.mp4, cx),
            format("fmt-gif", 2, loops(o.gif_opts.looped, "GIF\nloops", "GIF\nplays once"), Drawing::Gif, o.gif, |o| o.gif = !o.gif, cx),
            format("fmt-webp", 3, "WebP\nanimated", Drawing::Webp, o.webp, |o| o.webp = !o.webp, cx),
        ];
        ui::hero().h(px(HERO_H)).pl(px(ui::HERO_PAD)).child(text).child(ui::tiles("format-tiles", ui::tiles_w(3, ui::tiles_bleed(page)), tiles))
    }

    /// The picked formats' settings, then what they share. Locked during an export.
    fn export_rows(&self, cx: &mut Context<Self>) -> Div {
        let o = self.export_opts.clone();
        let busy = self.export.run.is_some();
        let (w, h) = self.layout.canvas();
        // A picker whose choice changes the options.
        let mut groups: Vec<(&'static str, Vec<Div>)> = Vec::new();
        if o.mp4 {
            let res = self.layout.res;
            let sizes = Res::ALL
                .map(|r| {
                    let on: OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_layout(|l| l.res = r, cx)));
                    (SharedString::from(format!("{} px", crate::layout::canvas(self.layout.ratio, r).0)), r == res, on)
                })
                .into_iter()
                .collect();
            let fps = crate::FPS_CHOICES
                .map(|f| {
                    let on: OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.settings.fps = f;
                        cx.notify();
                    }));
                    (SharedString::from(format!("{f} fps")), f == self.settings.fps, on)
                })
                .into_iter()
                .collect();
            let for_ = if self.layout.ratio == Ratio::Portrait { "for Shorts and Reels" } else { "for YouTube and LinkedIn" };
            let recorded = self.settings.fps == crate::recorder::FPS;
            groups.push((
                "MP4",
                vec![
                    ui::setting_row(icons::width(), true, "Width", format!("{w} × {h} {for_}"), ui::picker("mp4-width", format!("{w} px"), sizes, cx)),
                    ui::setting_row(icons::clock(), true, "Frame rate", if recorded { "Matches the recording" } else { "Smoother zooms and captions" }, ui::picker("mp4-fps", format!("{} fps", self.settings.fps), fps, cx)),
                    ui::setting_row(
                        icons::star(),
                        true,
                        "Quality",
                        o.mp4_quality.detail(),
                        self.option_picker("mp4-quality", &Quality::ALL, o.mp4_quality, |q| q.label().into(), |o, q| o.mp4_quality = q, cx),
                    ),
                ],
            ));
        }
        if o.gif {
            let g = o.gif_opts;
            groups.push((
                "GIF",
                vec![
                    ui::setting_row(icons::width(), true, "Width", "The height follows the video", self.option_picker("gif-width", &WIDTH_CHOICES, g.width, |w| format!("{w} px"), |o, w| o.gif_opts.width = w, cx)),
                    ui::setting_row(icons::clock(), true, "Frame rate", "Fewer frames make a smaller file", self.option_picker("gif-fps", &FPS_CHOICES, g.fps, |f| format!("{f} fps"), |o, f| o.gif_opts.fps = f, cx)),
                    ui::setting_row(icons::background(), true, "Colors", "Up to 256 in a GIF", self.option_picker("gif-colors", &COLOR_CHOICES, g.colors, |c| c.to_string(), |o, c| o.gif_opts.colors = c, cx)),
                    ui::setting_row(icons::star(), true, "Dither", "Smooths gradients with a fine pattern", self.option_picker("gif-dither", &Dither::ALL, g.dither, |d| d.label().into(), |o, d| o.gif_opts.dither = d, cx)),
                    ui::setting_row(icons::rotate_right(), g.looped, "Loop", "Plays again when it ends", self.option_switch("gif-loop", "Loop the GIF", g.looped, |o, v| o.gif_opts.looped = v, cx)),
                ],
            ));
        }
        if o.webp {
            let q = o.webp_opts;
            groups.push((
                "WebP",
                vec![
                    ui::setting_row(icons::width(), true, "Width", "The height follows the video", self.option_picker("webp-width", &WIDTH_CHOICES, q.width, |w| format!("{w} px"), |o, w| o.webp_opts.width = w, cx)),
                    ui::setting_row(icons::clock(), true, "Frame rate", "Fewer frames make a smaller file", self.option_picker("webp-fps", &FPS_CHOICES, q.fps, |f| format!("{f} fps"), |o, f| o.webp_opts.fps = f, cx)),
                    ui::setting_row(icons::star(), true, "Quality", "Higher keeps more detail", self.option_picker("webp-quality", &WEBP_QUALITY, q.quality, |v| format!("{v:.0}%"), |o, v| o.webp_opts.quality = v, cx)),
                    ui::setting_row(icons::rotate_right(), q.looped, "Loop", "Plays again when it ends", self.option_switch("webp-loop", "Loop the WebP", q.looped, |o, v| o.webp_opts.looped = v, cx)),
                ],
            ));
        }
        let has_captions = self.cap.enabled && self.captions.as_ref().is_some_and(|c| !c.lines.is_empty());
        let srt = self.cap.srt && has_captions && o.mp4;
        let srt_note = match (has_captions, o.mp4) {
            (true, true) => "Subtitle file next to the video",
            (false, _) => "Switch captions on to save one",
            (true, false) => "Comes with an MP4",
        };
        let shared = vec![
            ui::setting_row(
                icons::file(),
                true,
                "File name",
                "Optional",
                div().w(px(220.)).child(Input::new(&self.export_name).disabled(busy).rounded(px(tk::R_CONTROL)).h(px(tk::CONTROL_H + 4.0)).text_size(px(tk::T13))),
            ),
            ui::setting_row(
                icons::captions(),
                srt,
                "Also save .srt",
                srt_note,
                Switch::new("export-srt").checked(srt).disabled(!has_captions || !o.mp4).name("Also save .srt").on_click(cx.listener(|this, v: &bool, _, cx| {
                    this.cap.srt = *v;
                    cx.notify();
                })),
            ),
            ui::setting_row(
                icons::alert(),
                o.gif || o.webp,
                "Size warning",
                "Warn when a GIF or WebP is over",
                self.option_picker("size-limit", &LIMITS, o.limit_mb, |v| format!("{v:.0} MB"), |o, v| o.limit_mb = v, cx),
            ),
            ui::setting_row(
                icons::folder(),
                false,
                "Save folder",
                crumbs(&self.out_dir),
                ui::small_button("export-folder", cx).label("Change").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.choose_folder(cx))),
            ),
        ];
        // One format reads as one list; several get a small title each.
        let several = groups.len() > 1;
        let over = groups.iter().map(|g| g.0).collect::<Vec<_>>().join(", ");
        let label = |t: &'static str| ui::eyebrow(t).pt(px(tk::S4)).pb(px(tk::S1));
        let mut list = div().flex().flex_col();
        for (name, rows) in groups {
            list = list.when(several, |d| d.child(label(name))).children(rows);
        }
        list = list.when(several, |d| d.child(label("Every format"))).children(shared);
        div().flex_1().min_w_0().h_full().relative().child(
            div()
                .id("export-rows")
                .size_full()
                .overflow_y_scroll()
                .px(px(tk::PAGE_X))
                .pt(px(tk::S6))
                .pb(px(tk::S6))
                .child(ui::eyebrow(if over.is_empty() { "No format picked".into() } else { over }))
                .child(ui::heading("Settings").pb(px(tk::S3)))
                .child(list.when(busy, |d| d.opacity(0.5))),
        )
        .when(busy, |d| d.child(div().absolute().inset_0().occlude()))
    }

    /// A picker over `choices` that writes the picked one into the export options.
    fn option_picker<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        choices: &[T],
        now: T,
        label: fn(T) -> String,
        set: fn(&mut Options, T),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items = choices
            .iter()
            .map(|&c| {
                let on: OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    set(&mut this.export_opts, c);
                    cx.notify();
                }));
                (label(c).into(), c == now, on)
            })
            .collect();
        ui::picker(id, label(now), items, cx).into_any_element()
    }

    fn option_switch(&self, id: &'static str, name: &'static str, on: bool, set: fn(&mut Options, bool), cx: &mut Context<Self>) -> Switch {
        Switch::new(id).checked(on).name(name).on_click(cx.listener(move |this, v: &bool, _, cx| {
            set(&mut this.export_opts, *v);
            cx.notify();
        }))
    }

    /// The column at the right: the estimated sizes, the run in progress, and what it saved.
    fn export_status(&self, cx: &mut Context<Self>) -> Div {
        let o = &self.export_opts;
        let d = &self.export;
        let mut body = div().flex().flex_col().gap(px(tk::S3));
        let label = |t: &'static str| ui::eyebrow(t).pt(px(tk::S2));

        // What replaces what: the run, then how it ended, each comes in where the last one was.
        let state = match (&d.run, &d.error, d.saved.is_empty()) {
            (Some(_), ..) => 1,
            (None, Some(_), _) => 2,
            (None, None, false) => 3,
            _ => 0,
        };
        let status = |over: &'static str, card: Div| motion::swap("export-state", state, motion::ARRIVE, div().flex().flex_col().gap(px(tk::S3)).child(ui::eyebrow(over)).child(card));
        let mut last = None;
        if let Some(run) = &d.run {
            let (f, what) = run.done();
            let left = time_left(run.started.elapsed(), f).unwrap_or_else(|| "Working out how long this takes".into());
            let card = ui::info_card(format!("Exporting {:.0}%", f * 100.0), Some(ui::tag("Working", Some(tk::accent()))), format!("{what} · {left}"), false)
                .child(div().pt(px(tk::S1)).child(ui::bar(f)))
                .child(div().pt(px(tk::S2)).flex().child(ui::card_button("export-stop", cx).label("Cancel export").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(r) = &this.export.run {
                        r.job.cancel();
                    }
                    cx.notify();
                }))));
            last = Some(status("While it renders", card));
        } else if let Some(e) = &d.error {
            last = Some(status("The last export", ui::info_card("It didn't finish", Some(ui::tag("Failed", Some(tk::error()))), e.clone(), false)));
        } else if !d.saved.is_empty() {
            let first = d.saved[0].0.clone();
            let files = d.saved.iter().map(|(p, size)| {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                div().text_size(px(tk::T13)).line_height(px(19.)).text_color(rgb(tk::text_soft())).child(format!("{name} · {}", formats::size_label(*size)))
            });
            let card = ui::card()
                .p(px(tk::S4))
                .flex()
                .flex_col()
                .gap(px(tk::S1 + 2.0))
                .child(div().flex().items_center().justify_between().child(div().text_size(px(tk::T14)).font_weight(FontWeight::MEDIUM).child("Saved")).child(ui::tag("Done", Some(tk::text_soft()))))
                .children(files)
                .child(div().pt(px(tk::S2)).flex().child(ui::paper_button("export-reveal", cx).label("Show in Finder").on_click(move |_, _, cx| cx.reveal_path(&first))));
            last = Some(status("When it's done", card));
        }
        // Before the first export there's nothing here, and it takes no room; it has to be on the
        // page for the first one to come in.
        body = body.child(last.unwrap_or_else(|| motion::swap("export-state", state, motion::ARRIVE, div().mb(px(-tk::S3)))));

        let est = d.estimate.as_ref().map(|(_, e)| *e).unwrap_or_default();
        let limit = (o.limit_mb * 1e6) as u64;
        // MP4 has no limit; a GIF or WebP over it says what helps.
        let size_card = |what: &'static str, size: Option<u64>, limited: bool| {
            let title = match size {
                Some(b) => format!("≈ {}", formats::size_label(b)),
                None if d.error.is_some() => "No estimate".into(),
                None => "Estimating…".into(),
            };
            let over = limited && size.is_some_and(|b| b > limit);
            let tag = match size {
                Some(_) if over => ui::tag("Over limit", Some(tk::error())),
                Some(_) if limited => ui::tag("Under limit", Some(tk::accent())),
                _ => ui::tag(what, Some(tk::text_soft())),
            };
            let detail = if over { format!("{what} over {:.0} MB. Lower the frame rate or the width.", o.limit_mb) } else { format!("Estimated size of the {what}") };
            ui::info_card(title, Some(tag), detail, false)
        };
        let sizes: Vec<Div> = [(o.mp4, "MP4", est.mp4, false), (o.gif, "GIF", est.gif, true), (o.webp, "WebP", est.webp, true)]
            .into_iter()
            .filter(|f| f.0)
            .map(|(_, what, size, limited)| size_card(what, size, limited))
            .collect();
        if d.run.is_none() {
            body = body.child(label("Before you export"));
            body = if sizes.is_empty() { body.child(ui::hint("Pick a format to see how big it gets.")) } else { body.children(sizes) };
        }
        body = body.when(o.gif || o.webp, |b| b.child(ui::hint("GIF and WebP have no sound. Captions, webcam and clicks are in every format.")));
        ui::aside("export-status", ui::heading("Status"), None::<Div>, body)
    }
}

impl Running {
    /// How far along the whole run is (0 to 1), and the pass it's on.
    fn done(&self) -> (f32, &'static str) {
        let p = |a: &AtomicU32| a.load(Ordering::Relaxed) as f32 / 1000.0;
        let (r, g, w) = (p(&self.job.progress.render), p(&self.job.progress.gif), p(&self.job.progress.webp));
        let mut passes = vec![(r, "Rendering")];
        if self.opts.gif {
            passes.push((g, "Making the GIF"));
        }
        if self.opts.webp {
            passes.push((w, "Making the WebP"));
        }
        let now = passes.iter().rev().find(|x| x.0 > 0.0).map_or("Rendering", |x| x.1);
        (passes.iter().map(|x| x.0).sum::<f32>() / passes.len() as f32, now)
    }
}

/// "About 20 seconds left", once enough is done to tell.
fn time_left(elapsed: Duration, f: f32) -> Option<String> {
    if elapsed < Duration::from_secs(2) || f < 0.03 {
        return None;
    }
    let left = elapsed.as_secs_f32() * (1.0 - f) / f;
    Some(match left {
        s if s < 5.0 => "almost done".into(),
        s if s < 55.0 => format!("about {} seconds left", ((s / 5.0).ceil() * 5.0) as u32),
        s if s < 90.0 => "about a minute left".into(),
        s => format!("about {} minutes left", (s / 60.0).round() as u32),
    })
}

/// A folder as a trail from the home folder: "Movies › Clipper".
pub(crate) fn crumbs(p: &Path) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let rest = match p.strip_prefix(&home) {
        Ok(r) if !home.is_empty() && !r.as_os_str().is_empty() => r,
        _ => return crate::display_path(p),
    };
    rest.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join(" › ")
}

/// Deletes the sample renders of earlier estimates.
fn remove_samples(dir: &Path) {
    let Ok(list) = std::fs::read_dir(dir) else { return };
    for e in list.flatten() {
        let n = e.file_name();
        let n = n.to_string_lossy();
        if n == "sample.mp4" || (n.starts_with("sample-") && n.ends_with(".mp4")) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_left_reads_like_a_person_said_it() {
        let s = Duration::from_secs;
        assert_eq!(time_left(s(1), 0.5), None);
        assert_eq!(time_left(s(10), 0.01), None);
        assert_eq!(time_left(s(30), 0.62).as_deref(), Some("about 20 seconds left"));
        assert_eq!(time_left(s(60), 0.5).as_deref(), Some("about a minute left"));
        assert_eq!(time_left(s(60), 0.25).as_deref(), Some("about 3 minutes left"));
        assert_eq!(time_left(s(60), 0.99).as_deref(), Some("almost done"));
    }

    #[test]
    fn samples_go_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("clipper-samples-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["sample.mp4", "sample-1080x1920-30fps-18.mp4", "raw.mp4", "samples.txt"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        remove_samples(&dir);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        left.sort();
        assert_eq!(left, ["raw.mp4", "samples.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
