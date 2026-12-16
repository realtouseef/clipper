//! Editor timeline (playback, ruler, edited clip with trim/split/ripple delete, waveform,
//! webcam and captions rows, zoom track) and the Zoom settings tab.
//!
//! The timeline shows the edited clip: kept segments end to end on the output timeline.
//! Zoom regions and the playhead live in raw recording time and are mapped for display.

use crate::theme as tk;
use crate::editing::{self, remap};
use crate::redact::{self, BoxDrag, SpanDrag};
use crate::zoom::{self, DEPTHS, ZoomRegion};
use crate::{Clipper, Stage, field, note, section};
use crate::ui::Switch;
use gpui_kit::component::{Disableable, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, ClickEvent, CursorStyle, Div, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, ScrollEvent, Window, canvas, div, img, point, px, rgb, size,
};

/// Row labels left of the track: the ring, the name and its line, and the gap.
const LABEL_W: f32 = 202.0;
/// The title line: time, tools and progress.
const HEAD_H: f32 = 52.0;
const RULER_H: f32 = 16.0;
/// Distance between rows; the tight one is for short windows.
const ROW: (f32, f32) = (44.0, 60.0);
/// The tight rows below this window height.
const TIGHT_BELOW: f32 = 900.0;
/// Heights of what's on each row.
const VIDEO_H: f32 = 34.0;
const ZOOM_H: f32 = 26.0;
const CAP_H: f32 = 18.0;
const WAVE_H: f32 = 26.0;
/// The webcam's spans, as a thin strip along the top of the video lane.
const CAM_H: f32 = 3.0;
const SCROLL_H: f32 = 4.0;
const PAD_Y: f32 = tk::S5;
const SEG_R: f32 = 8.0;
/// Most zoomed in: pixels per second.
const MAX_PPS: f64 = 600.0;

const DEPTH_LABELS: [&str; 5] = ["1.25×", "1.5×", "2×", "2.5×", "3×"];

/// The one pointer gesture in progress in the main window. Only one can run at a time, so
/// it's one value rather than a flag per kind; it ends on mouse up (or when the button is
/// found released on a move).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Gesture {
    #[default]
    None,
    /// Scrubbing the playhead on the timeline.
    Seek,
    /// Moving or resizing zoom `index`.
    Zoom { index: usize, how: SpanDrag },
    /// Moving or lengthening blur box `index` on the timeline.
    Blur { index: usize, how: SpanDrag },
    /// Moving or resizing blur box `index` on the preview.
    BlurBox { index: usize, how: BoxDrag },
    /// Dragging the clip's start or end edge: the pointer's x and the scale when it started
    /// (the timeline rescales as the clip gets shorter), and the edit before the drag, which
    /// becomes the one undo step for the whole drag.
    Trim { end: bool, x: f32, pps: f64, orig: editing::EditList },
    /// Dragging the floating webcam on the preview: pointer offset from its center (output px).
    Cam { grab: (f32, f32) },
    /// Resizing the floating webcam by its `grip` corner: the opposite corner, which stays
    /// put, and the pointer's offset from the dragged one (output px).
    CamSize { grip: crate::layout::Corner, fixed: (f32, f32), grab: (f32, f32) },
    /// Dragging the edge between a split webcam and the screen: pointer offset from it.
    Split { grab: f32 },
    /// Holding a settings slider.
    Knob(crate::knob::Knob),
}

impl Gesture {
    /// Timeline gestures hold playback (and preview audio) while they run.
    pub fn holds_playback(&self) -> bool {
        matches!(self, Gesture::Seek | Gesture::Zoom { .. } | Gesture::Trim { .. } | Gesture::Blur { .. } | Gesture::BlurBox { .. })
    }
}

fn clock(t: f64) -> String {
    let t = t.max(0.0);
    format!("{}:{:04.1}", (t / 60.0) as u32, t % 60.0)
}

/// Whole seconds, as the time readout shows them: "0:12".
pub(crate) fn clock_s(t: f64) -> String {
    let s = t.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

impl Clipper {
    /// Length of the raw recording.
    pub(crate) fn duration(&self) -> f64 {
        self.recording.as_ref().map_or(0.0, |r| r.duration)
    }

    /// Track origin and width in window coordinates: right of the sidebar and the labels, up
    /// to the column on the right.
    fn track_geom(&self, window: &Window) -> (f32, f32) {
        let x0 = crate::nav::width(window) + tk::PAGE_X + LABEL_W;
        let right = tk::PAGE_X + if self.aside_shown() { tk::ASIDE_W } else { 0.0 };
        (x0, (f32::from(window.viewport_size().width) - x0 - right).max(1.0))
    }

    /// Pixels per second of output time for a visible track `w` wide.
    fn pps(&self, w: f32) -> f64 {
        let d = self.out_duration();
        if d > 0.0 { w as f64 * self.tl_zoom as f64 / d } else { 1.0 }
    }

    fn clamp_scroll(&mut self, w: f32) {
        let content = w * self.tl_zoom;
        self.tl_scroll = self.tl_scroll.clamp(0.0, (content - w).max(0.0));
    }

    /// Output time under window x (clamped to the clip).
    fn out_at(&self, x: Pixels, window: &Window) -> f64 {
        let (x0, w) = self.track_geom(window);
        (((f32::from(x) - x0 + self.tl_scroll) as f64) / self.pps(w)).clamp(0.0, self.out_duration())
    }

    /// Raw time under window x.
    pub(crate) fn time_at(&self, x: Pixels, window: &Window) -> f64 {
        self.edit.output_to_source(self.out_at(x, window))
    }

    fn editing(&self) -> bool {
        matches!(self.stage, Stage::Review) && self.recording.is_some()
    }

    /// The preview can play (also while an export runs).
    fn previewing(&self) -> bool {
        matches!(self.stage, Stage::Review | Stage::Exporting) && self.recording.is_some()
    }

    /// Height of one row in this window, and of the Blur row (taller with several lanes).
    fn row_heights(&self, window: &Window) -> (f32, f32) {
        let row = if f32::from(window.viewport_size().height) < TIGHT_BELOW { ROW.0 } else { ROW.1 };
        (row, row.max(self.blur_row_h() + tk::S3))
    }

    /// Height of the timeline under the hero.
    pub(crate) fn timeline_height(&self, window: &Window) -> f32 {
        if self.tl_collapsed {
            return HEAD_H + PAD_Y * 2.0;
        }
        let (row, blur) = self.row_heights(window);
        PAD_Y + HEAD_H + RULER_H + row * 4.0 + blur + SCROLL_H + tk::S3
    }

    // ---------- edits ----------

    pub(crate) fn toggle_play(&mut self) {
        self.playing = !self.playing;
        if self.playing && self.out_time() >= self.out_duration() - 0.05 {
            self.seek_output(0.0);
        }
        self.sync_audio();
    }

    /// Adds a zoom starting at raw time `t` in the free space around it, focused on the cursor.
    pub(crate) fn add_zoom_at(&mut self, t: f64) {
        let d = self.duration();
        let Some((lo, hi)) = zoom::free_slot(&self.zooms, t, d) else { return };
        let start = t.clamp(lo, (hi - zoom::DEFAULT_LEN).max(lo));
        let mut r = ZoomRegion::new(start, (start + zoom::DEFAULT_LEN).min(hi));
        if let Some(rec) = &self.recording {
            if let Some((x, y)) = crate::camera::cursor_at(&rec.samples, t) {
                r.focus = ((x / rec.width as f64).clamp(0.0, 1.0), (y / rec.height as f64).clamp(0.0, 1.0));
            }
        }
        self.zooms.push(r);
        zoom::normalize(&mut self.zooms, d);
        self.selected = self.zooms.iter().position(|z| z.start == r.start);
        self.recompute();
    }

    /// Adds zooms around the clicks, in the gaps between existing zooms.
    pub(crate) fn suggest_zooms(&mut self) {
        let Some(rec) = &self.recording else { return };
        let found = zoom::suggest(&rec.samples, rec.width, rec.height, rec.duration);
        let fresh: Vec<ZoomRegion> = found
            .into_iter()
            .filter(|s| !self.zooms.iter().any(|z| s.start < z.end && z.start < s.end))
            .collect();
        self.suggest_note = Some(match fresh.len() {
            0 if self.zooms.is_empty() => "No clicks to zoom on in this recording.".into(),
            0 => "No new moments found.".into(),
            1 => "Added 1 zoom.".into(),
            n => format!("Added {n} zooms."),
        });
        self.zooms.extend(fresh);
        let d = self.duration();
        zoom::normalize(&mut self.zooms, d);
        self.selected = None;
        self.recompute();
    }

    pub(crate) fn delete_selected(&mut self) {
        if let Some(i) = self.selected.take() {
            if i < self.zooms.len() {
                self.zooms.remove(i);
                self.recompute();
            }
        }
    }

    fn neighbors(&self, i: usize) -> (f64, f64) {
        let lo = i.checked_sub(1).map_or(0.0, |j| self.zooms[j].end);
        let hi = self.zooms.get(i + 1).map_or(self.duration(), |n| n.start);
        (lo, hi)
    }

    /// Zooms the timeline by `k` around window x `at` (or the playhead).
    fn zoom_timeline(&mut self, k: f32, at: Option<f32>, window: &Window) {
        let (x0, w) = self.track_geom(window);
        let d = self.out_duration();
        if d <= 0.0 {
            return;
        }
        let max = ((MAX_PPS * d) / w as f64).max(1.0) as f32;
        let anchor_x = at.map(|x| x - x0).unwrap_or_else(|| (self.out_time() * self.pps(w)) as f32 - self.tl_scroll).clamp(0.0, w);
        let t = (anchor_x + self.tl_scroll) as f64 / self.pps(w);
        self.tl_zoom = (self.tl_zoom * k).clamp(1.0, max);
        self.tl_scroll = (t * self.pps(w)) as f32 - anchor_x;
        self.clamp_scroll(w);
    }

    fn fit_timeline(&mut self) {
        self.tl_zoom = 1.0;
        self.tl_scroll = 0.0;
    }

    // ---------- input ----------

    pub(crate) fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = ev.keystroke.key.as_str();
        let m = ev.keystroke.modifiers;
        // On the Export page the editor takes no keys. Escape goes back to it; everything else
        // is left to the page's own field and buttons.
        if self.export.open {
            if key == "escape" {
                self.close_export(cx);
                cx.stop_propagation();
            }
            return;
        }
        // Same for "Discard changes?": Escape is Cancel, nothing reaches the editor.
        if self.confirm_discard {
            if key == "escape" {
                self.confirm_discard = false;
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        // Shell shortcuts: ⌘J hides the timeline, ⌘. hides the settings panel.
        if m.platform && !m.shift && (key == "j" || key == ".") {
            if key == "j" {
                self.tl_collapsed = !self.tl_collapsed;
            } else {
                self.panel_hidden = !self.panel_hidden;
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        // Letters and space typed into a field (captions, names) are text, not shortcuts.
        if crate::ui::typing(window) {
            return;
        }
        if !self.previewing() {
            return;
        }
        // While exporting only play/pause works.
        if !self.editing() && key != "space" {
            return;
        }
        let cmd = m.platform || m.control;
        let frame = editing::FRAME;
        let step = if m.shift { 1.0 } else { frame };
        match key {
            "z" if cmd && m.shift => self.redo_edit(),
            "z" if cmd => self.undo_edit(),
            "y" if cmd => self.redo_edit(),
            _ if cmd || m.alt => return,
            "space" => self.toggle_play(),
            "s" => self.split_at_playhead(),
            "z" => self.add_zoom_at(self.playhead),
            "b" => self.add_blur_at(self.playhead),
            "backspace" | "delete" => {
                if self.blur_sel.is_some() {
                    self.delete_blur();
                } else if self.selected.is_some() {
                    self.delete_selected();
                } else {
                    self.delete_segment();
                }
            }
            "escape" => {
                self.selected = None;
                self.blur_sel = None;
                self.edit_sel = None;
                self.confirm_reset = false;
            }
            "left" => self.seek_output(self.out_time() - step),
            "right" => self.seek_output((self.out_time() + step).min(self.out_duration() - frame)),
            "home" => self.seek_output(0.0),
            "end" => self.seek_output(self.out_duration() - frame),
            "-" => self.zoom_timeline(1.0 / 1.5, None, window),
            "=" | "+" => self.zoom_timeline(1.5, None, window),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_track_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing() {
            return;
        }
        self.selected = None;
        self.blur_sel = None;
        self.playing = false;
        self.seek_output(self.out_at(ev.position.x, window));
        self.gesture = Gesture::Seek;
        cx.notify();
    }

    fn on_zoom_down(&mut self, i: usize, how: SpanDrag, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if !self.editing() || i >= self.zooms.len() {
            return;
        }
        let how = match how {
            SpanDrag::Move { .. } => SpanDrag::Move { grab: self.time_at(ev.position.x, window) - self.zooms[i].start },
            k => k,
        };
        self.selected = Some(i);
        self.blur_sel = None;
        self.edit_sel = None;
        self.panel = crate::Panel::Zoom;
        self.gesture = Gesture::Zoom { index: i, how };
        cx.notify();
    }

    fn on_trim_down(&mut self, end: bool, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if !self.editing() {
            return;
        }
        let (_, w) = self.track_geom(window);
        let (x, pps) = (f32::from(ev.position.x), self.pps(w));
        self.playing = false;
        self.gesture = Gesture::Trim { end, x, pps, orig: self.edit.clone() };
        cx.notify();
    }

    fn on_timeline_scroll(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing() {
            return;
        }
        let d = ev.delta.pixel_delta(px(16.));
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        if ev.modifiers.control || ev.modifiers.platform {
            self.zoom_timeline((dy * 0.01).exp(), Some(f32::from(ev.position.x)), window);
        } else {
            let (_, w) = self.track_geom(window);
            self.tl_scroll -= if dx.abs() > dy.abs() { dx } else { dy };
            self.clamp_scroll(w);
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn on_drag_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.gesture == Gesture::None {
            return;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            self.finish_gesture();
            cx.notify();
            return;
        }
        match self.gesture.clone() {
            Gesture::None => {}
            Gesture::Knob(k) => self.knob_to(k, ev.position),
            Gesture::Cam { grab: (ox, oy) } => {
                // Keeps where on the webcam it was grabbed.
                if let Some((x, y)) = self.canvas_point(ev.position) {
                    let (cw, ch) = self.layout.canvas();
                    self.layout.cam_pos = Some(((x - ox) / cw as f32, (y - oy) / ch as f32));
                }
            }
            Gesture::CamSize { grip, fixed, grab } => {
                if let Some((x, y)) = self.canvas_point(ev.position) {
                    self.layout.resize_cam(grip, fixed, (x - grab.0, y - grab.1));
                }
            }
            Gesture::Split { grab } => {
                if let Some(at) = self.split_point(ev.position) {
                    self.layout.set_split_edge(at - grab);
                    self.recompute();
                }
            }
            Gesture::Seek => self.seek_output(self.out_at(ev.position.x, window)),
            Gesture::Trim { end, x, pps, orig } => {
                let dt = (f32::from(ev.position.x) - x) as f64 / pps;
                let mut e = orig.clone();
                if end {
                    let last = orig.segments.last().unwrap().1;
                    e.set_end(last + dt, self.duration());
                    self.playhead = (e.segments.last().unwrap().1 - editing::FRAME).max(e.segments.last().unwrap().0);
                } else {
                    e.set_start(orig.segments[0].0 + dt);
                    self.playhead = e.segments[0].0;
                }
                // Applied live; saved, undoable and re-derived when the drag ends.
                self.edit = e;
            }
            Gesture::Zoom { index: i, how } => {
                if i >= self.zooms.len() {
                    return;
                }
                let t = self.time_at(ev.position.x, window);
                let (lo, hi) = self.neighbors(i);
                let r = &mut self.zooms[i];
                (r.start, r.end) = redact::drag_span((r.start, r.end), how, t, (lo, hi), zoom::MIN_LEN);
                self.recompute();
            }
            Gesture::Blur { index: i, how } => {
                let t = self.time_at(ev.position.x, window);
                let d = self.duration();
                if let Some(r) = self.blurs.get_mut(i) {
                    (r.start, r.end) = redact::drag_span((r.start, r.end), how, t, (0.0, d), redact::MIN_LEN);
                    // Keep the box on the preview while its span moves.
                    if !r.active_at(self.playhead) {
                        self.playhead = if self.playhead < r.start { r.start } else { (r.end - editing::FRAME).max(r.start) };
                        self.keep_playhead_in_edit();
                    }
                }
            }
            Gesture::BlurBox { index: i, how } => self.drag_blur_box(i, how, ev.position),
        }
        cx.notify();
    }

    /// Ends the gesture; a trim becomes one undoable edit.
    pub(crate) fn finish_gesture(&mut self) {
        match std::mem::take(&mut self.gesture) {
            Gesture::Trim { orig, .. } if orig != self.edit => {
                self.edit_history.push(orig);
                self.after_edit();
            }
            Gesture::Blur { .. } | Gesture::BlurBox { .. } => self.save_blurs(),
            _ => {}
        }
    }

    pub(crate) fn on_drag_end(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.gesture != Gesture::None {
            self.finish_gesture();
            cx.notify();
        }
    }

    // ---------- timeline ----------

    pub(crate) fn timeline_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::Stateful<Div> {
        let (_, w) = self.track_geom(window);
        self.clamp_scroll(w);
        let editing = self.editing();
        let d = self.out_duration();
        // Keep the playhead in view while playing.
        if self.playing && editing {
            let x = (self.out_time() * self.pps(w)) as f32 - self.tl_scroll;
            if x < 0.0 || x > w {
                self.tl_scroll = (self.out_time() * self.pps(w)) as f32 - w * 0.1;
                self.clamp_scroll(w);
            }
        }
        let pps = self.pps(w);
        let scroll = self.tl_scroll;
        let x_of = |t: f64| (t * pps) as f32 - scroll;
        let visible = |x: f32, bw: f32| x + bw >= -2.0 && x <= w + 2.0;
        let has_cam = self.recording.as_ref().is_some_and(|r| r.webcam.is_some());
        let caps = self.edited_caps.clone().filter(|c| !c.lines.is_empty() && self.cap.enabled);

        let (row_h, blur_h) = self.row_heights(window);
        let labels = self.row_labels(row_h, blur_h, cx);

        // Ruler: a label every `step` seconds of output time, at least ~70 px apart.
        let step = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0]
            .into_iter()
            .find(|s| s * pps >= 70.0)
            .unwrap_or(600.0);
        let first = ((scroll as f64 / pps) / step).floor().max(0.0) as usize;
        let last = if d > 0.0 { (((scroll + w) as f64 / pps).min(d) / step).floor() as usize } else { 0 };
        let ruler = div()
            .id("ruler")
            .relative()
            .h(px(RULER_H))
            .overflow_hidden()
            .children((first..=last).filter(|_| d > 0.0).map(|k| {
                let t = k as f64 * step;
                div()
                    .absolute()
                    .left(px(x_of(t)))
                    .top_0()
                    .h_full()
                    .flex()
                    .items_end()
                    .gap_1()
                    .text_size(px(tk::T11))
                    .font_features(crate::ui::tnum())
                    .text_color(rgb(tk::text_faint()))
                    .child(div().w(px(1.)).h(px(6.)).bg(rgb(tk::line_strong())))
                    .child(if step < 1.0 { clock(t) } else { format!("{}:{:02}", (t / 60.0) as u32, (t % 60.0).round() as u32 % 60) })
            }));

        // Video: the kept segments end to end, with thumbnails; trim handles at the ends.
        let n_seg = self.edit.segments.len();
        let tw = VIDEO_H * 16.0 / 10.0;
        let mut video = div().relative().h(px(VIDEO_H)).w_full();
        if editing {
            for (i, &(a, b)) in self.edit.segments.iter().enumerate() {
                let x = x_of(self.edit.output_start(i));
                let bw = ((b - a) * pps) as f32;
                if !visible(x, bw) {
                    continue;
                }
                let sel = self.edit_sel == Some(i);
                let inner = (bw - if i + 1 < n_seg { 2.0 } else { 0.0 }).max(1.0);
                let mut block = div()
                    .id(("seg", i))
                    .absolute()
                    .left(px(x))
                    .top_0()
                    .w(px(inner))
                    .h_full()
                    .rounded(px(SEG_R))
                    .bg(rgb(tk::raised()))
                    .overflow_hidden()
                    .cursor_pointer();
                if let Some(p) = self.preview.as_ref().filter(|p| !p.frames.is_empty()) {
                    let j0 = ((-x).max(0.0) / tw).floor() as usize;
                    let j1 = ((inner.min(w - x)) / tw).ceil().max(0.0) as usize;
                    for j in j0..j1 {
                        let left = j as f32 * tw;
                        let wj = tw.min(inner - left);
                        if wj <= 0.0 {
                            break;
                        }
                        let t = (a + ((left + wj / 2.0) as f64 / pps)).min(b);
                        let idx = ((t * p.fps) as usize).min(p.frames.len() - 1);
                        let mut im = img(p.frames[idx].clone()).absolute().left(px(left)).top_0().w(px(wj)).h_full().object_fit(ObjectFit::Cover);
                        if j == 0 {
                            im = im.rounded_l(px(SEG_R));
                        }
                        if left + wj >= inner - 0.5 {
                            im = im.rounded_r(px(SEG_R));
                        }
                        block = block.child(im);
                    }
                }
                block = block
                    .when(sel, |d| d.child(div().absolute().inset_0().rounded(px(SEG_R)).border_2().border_color(rgb(tk::WHITE))))
                    .when(!sel, |d| d.child(div().absolute().inset_0().rounded(px(SEG_R)).border_1().border_color(rgb(tk::line_strong()))))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            this.edit_sel = Some(i);
                            this.selected = None;
                            this.blur_sel = None;
                            cx.notify();
                        }),
                    );
                // Trim handles on the clip's first and last edge.
                let handle = |end: bool, cx: &mut Context<Self>| {
                    div()
                        .id(if end { "trim-end" } else { "trim-start" })
                        .absolute()
                        .top_0()
                        .h_full()
                        .w(px(10.))
                        .when(end, |d| d.right_0().rounded_r(px(SEG_R)))
                        .when(!end, |d| d.left_0().rounded_l(px(SEG_R)))
                        .bg(tk::scrim(0.6))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor(CursorStyle::ResizeLeftRight)
                        .child(div().w(px(2.)).h(px(12.)).rounded_full().bg(rgb(tk::WHITE)))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, window, cx| this.on_trim_down(end, ev, window, cx)))
                };
                if i == 0 {
                    block = block.child(handle(false, cx));
                }
                if i + 1 == n_seg {
                    block = block.child(handle(true, cx));
                }
                video = video.child(block);
            }
        }

        // The waveform, read through the edit.
        let mut audio = div().relative().h(px(WAVE_H)).w_full();
        if editing {
            if let Some(wave) = self.waveform.clone() {
                let edit = self.edit.clone();
                let peak = wave.iter().fold(0.0f32, |m, v| m.max(*v)).max(1e-4);
                audio = audio.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds: Bounds<Pixels>, _, window, _| {
                            let (bx, by) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                            let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                            let col = 7.0f32;
                            let per_col = (col as f64 / pps * crate::cutting::WAVE_RATE).ceil().max(1.0) as usize;
                            let mut cx_ = 0.0;
                            while cx_ < bw {
                                let t = (cx_ + scroll) as f64 / pps;
                                if t >= d {
                                    break;
                                }
                                let src = edit.output_to_source(t);
                                let i0 = (src * crate::cutting::WAVE_RATE) as usize;
                                let v = wave.get(i0..(i0 + per_col).min(wave.len())).map_or(0.0, |s| s.iter().fold(0.0f32, |m, v| m.max(*v)));
                                let h = ((v / peak).sqrt() * bh).max(2.0);
                                window.paint_quad(
                                    gpui_kit::fill(Bounds::new(point(px(bx + cx_), px(by + (bh - h) / 2.0)), size(px(4.0), px(h))), rgb(tk::PAPER_SOFT)).corner_radii(px(2.0)),
                                );
                                cx_ += col;
                            }
                        },
                    )
                    .size_full(),
                );
            }
        }

        // Webcam: where the webcam has frames, on the edited timeline.
        let cam_row = has_cam.then(|| {
            let spans = self.recording.as_ref().and_then(|r| r.webcam.as_ref()).map(|t| remap::spans(&t.spans, &self.edit)).unwrap_or_default();
            div().absolute().left_0().right_0().top(px(RULER_H + (row_h - VIDEO_H) / 2.0 + 4.0)).h(px(CAM_H)).children(spans.into_iter().filter_map(|(a, b)| {
                let (x, bw) = (x_of(a), ((b - a) * pps) as f32);
                visible(x, bw).then(|| div().absolute().left(px(x + 6.0)).top_0().w(px((bw - 12.0).max(2.0))).h(px(CAM_H)).rounded_full().bg(tk::alpha(tk::WHITE, 0.85)))
            }))
        });

        // Captions (display only): the captions as they'll appear after the edit.
        let playing_at = self.out_time();
        let cap_row = div().relative().h(px(CAP_H)).w_full().overflow_hidden().children(caps.iter().flat_map(|caps| {
            caps.lines.iter().filter_map(|c| {
                let (x, bw) = (x_of(c.start), ((c.end - c.start) * pps) as f32);
                let now = playing_at >= c.start && playing_at < c.end;
                visible(x, bw).then(|| {
                    div()
                        .absolute()
                        .left(px(x))
                        .top_0()
                        .w(px((bw - 4.0).max(2.0)))
                        .h_full()
                        .rounded(px(6.))
                        .bg(rgb(if now { tk::accent() } else { tk::line_strong() }))
                        .overflow_hidden()
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .text_size(px(tk::T11))
                        .text_color(rgb(if now { tk::on_accent() } else { tk::text_soft() }))
                        // Words only where there's room for a few.
                        .when(bw > 64.0, |d| d.child(div().truncate().child(c.text.replace('\n', " "))))
                })
            })
        }));

        // Zoom track: each zoom where it falls on the edited timeline (one block per kept
        // part of it).
        let runs = remap::runs_with_offsets(&self.edit);
        let mut zoom_row = div()
            .id("zoom-row")
            .relative()
            .h(px(ZOOM_H))
            .w_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    if ev.click_count >= 2 && this.editing() {
                        cx.stop_propagation();
                        let t = this.time_at(ev.position.x, window);
                        this.add_zoom_at(t);
                        cx.notify();
                    }
                }),
            )
            .when(editing && self.zooms.is_empty(), |d| {
                d.flex().items_center().text_size(px(tk::T12)).text_color(rgb(tk::text_faint())).child("Double-click here to add a zoom")
            });
        if editing {
            for (i, r) in self.zooms.iter().enumerate() {
                for &(a, b, o) in &runs {
                    let (lo, hi) = (r.start.max(a), r.end.min(b));
                    if hi <= lo {
                        continue;
                    }
                    let (x, bw) = (x_of(o + lo - a), (((hi - lo) * pps) as f32).max(6.0));
                    if !visible(x, bw) {
                        continue;
                    }
                    let selected = self.selected == Some(i);
                    // What fits: the depth and how it moves, the depth alone, or nothing.
                    let depth = DEPTH_LABELS[depth_index(r.depth)];
                    let text = match bw {
                        bw if bw >= 84.0 => format!("{depth}{}", if r.manual { " Fixed" } else { " Follow" }),
                        bw if bw >= 44.0 => depth.to_string(),
                        _ => String::new(),
                    };
                    let zhandle = |side: SpanDrag, id: &'static str, cx: &mut Context<Self>| {
                        div()
                            .id((id, i * 1000 + (o * 10.0) as usize))
                            .absolute()
                            .top_0()
                            .h_full()
                            .w(px(8.))
                            .cursor(CursorStyle::ResizeLeftRight)
                            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, window, cx| this.on_zoom_down(i, side, ev, window, cx)))
                    };
                    zoom_row = zoom_row.child(
                        div()
                            .id(("zoom", i * 1000 + (o * 10.0) as usize))
                            .absolute()
                            .left(px(x))
                            .top_0()
                            .w(px(bw))
                            .h_full()
                            .rounded(px(SEG_R + 2.0))
                            .bg(rgb(if selected { tk::selected() } else { tk::zoom_bg() }))
                            .overflow_hidden()
                            .cursor(CursorStyle::OpenHand)
                            .flex()
                            .items_center()
                            .text_size(px(tk::T11))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if selected { tk::on_selected() } else { tk::text() }))
                            .child(div().truncate().px_2().child(text))
                            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, window, cx| this.on_zoom_down(i, SpanDrag::Move { grab: 0.0 }, ev, window, cx)))
                            .when(lo == r.start, |d| d.child(zhandle(SpanDrag::Start, "zs", cx).left_0()))
                            .when(hi == r.end, |d| d.child(zhandle(SpanDrag::End, "ze", cx).right_0())),
                    );
                }
            }
        }

        // Where time was removed: a dashed chip on the join. A plain split is the gap itself.
        let marks_top = RULER_H + (row_h - VIDEO_H) / 2.0;
        let blur_row = self.blur_row(x_of, pps, w, cx);
        let markers = editing.then(|| {
            self.edit.joins().into_iter().filter(|(_, real)| *real).filter_map(move |(o, _)| {
                let x = x_of(o);
                (x >= -2.0 && x <= w + 2.0).then(|| {
                    div()
                        .absolute()
                        .top(px(marks_top - 5.0))
                        .h(px(VIDEO_H + 10.0))
                        .left(px(x - 6.0))
                        .w(px(10.))
                        .rounded(px(5.))
                        .bg(rgb(tk::void()))
                        .border_1()
                        .border_dashed()
                        .border_color(rgb(tk::PAPER_SOFT))
                })
            })
        });

        let playhead = editing.then(|| {
            let x = x_of(self.out_time());
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(x - 1.0))
                .w(px(2.))
                .bg(rgb(tk::accent()))
        });

        // A thin bar showing what part of the clip is in view while zoomed in.
        let scrollbar = div().relative().h(px(SCROLL_H)).w_full().when(self.tl_zoom > 1.001, |dd| {
            let content = w * self.tl_zoom;
            dd.child(
                div()
                    .absolute()
                    .top_0()
                    .h_full()
                    .left(px(scroll / content * w))
                    .w(px((w / content * w).max(24.0)))
                    .rounded_full()
                    .bg(tk::ink(0.25)),
            )
        });

        let lane = |h: f32| div().h(px(h)).w_full().flex().items_center();
        let track = div()
            .id("track")
            .relative()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_track_down))
            .on_scroll(cx.listener(Self::on_timeline_scroll))
            .child(ruler)
            .child(lane(row_h).child(video))
            .child(lane(row_h).child(zoom_row))
            .child(lane(row_h).child(cap_row))
            .child(lane(blur_h).child(blur_row))
            .child(lane(row_h).child(audio))
            .child(scrollbar)
            .children(cam_row)
            .children(markers.into_iter().flatten())
            .children(playhead);

        div()
            .id("timeline")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px(px(tk::PAGE_X))
            .pt(px(PAD_Y))
            .flex()
            .flex_col()
            .child(self.timeline_head(cx))
            .when(!self.tl_collapsed, |d| d.child(div().flex().flex_none().child(labels).child(track)))
    }

    /// The label of each row: what's on it, and for zooms, captions and blurs, a way to add or
    /// set them up.
    fn row_labels(&self, row_h: f32, blur_h: f32, cx: &mut Context<Self>) -> Div {
        use crate::editor::icons;
        use crate::ui;
        let editing = self.editing();
        let parts = self.edit.segments.len();
        let cuts = self.edit.joins().iter().filter(|j| j.1).count();
        let s = |n: usize| if n == 1 { "" } else { "s" };
        let video = if parts > 1 || cuts > 0 { format!("{parts} part{} · {cuts} cut{}", s(parts), s(cuts)) } else { "Press S to split".into() };
        let captions = match &self.stt {
            Some(job) => format!("Transcribing {:.0}%", job.fraction() * 100.0),
            None if !self.cap.enabled => "Off".into(),
            None if self.captions.as_ref().is_some_and(|c| !c.lines.is_empty()) => "Made on this Mac".into(),
            None => "None yet".into(),
        };
        let has_caps = self.cap.enabled && self.captions.as_ref().is_some_and(|c| !c.lines.is_empty());
        let sound = self.waveform.is_some();
        let free = editing && zoom::free_slot(&self.zooms, self.playhead, self.duration()).is_some();
        let tight = row_h < ROW.1;
        let row = |id: &'static str, h: f32, icon: Icon, on: bool, name: &'static str, sub: String, tip: Option<&'static str>| {
            let d = div()
                .id(id)
                .h(px(if tight { 38.0 } else { 46.0 }))
                .w(px(LABEL_W - tk::S3))
                .flex()
                .items_center()
                .gap(px(tk::S4 - 2.0))
                .rounded_full()
                .child(ui::ring_icon(icon, on))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(tk::T14)).line_height(px(19.)).font_weight(FontWeight::MEDIUM).text_color(rgb(tk::text())).child(name))
                        .child(div().text_size(px(tk::T12)).line_height(px(16.)).text_color(rgb(tk::text_soft())).truncate().child(sub)),
                );
            let d = match tip {
                Some(t) => ui::focusable(d).cursor_pointer().hover(|d| d.bg(rgb(tk::surface()))).tooltip(crate::tip(t)),
                None => d,
            };
            (h, d)
        };
        let wrap = |(h, d): (f32, gpui_kit::Stateful<Div>)| div().h(px(h)).flex().items_center().child(d);
        let zooms = row("row-zooms", row_h, icons::zoom(), !self.zooms.is_empty(), "Zooms", "Press Z to add".into(), free.then_some("Add a zoom at the playhead  Z"));
        let blurs = row("row-blurs", blur_h, icons::redact(), !self.blurs.is_empty(), "Blur", "Press B to hide".into(), editing.then_some("Hide part of the screen, from the playhead  B"));
        div()
            .w(px(LABEL_W))
            .flex_none()
            .flex()
            .flex_col()
            .child(div().h(px(RULER_H)))
            .child(wrap(row("row-video", row_h, icons::video(), true, "Video", video, None)))
            .child(wrap((
                zooms.0,
                zooms.1.when(free, |d| {
                    d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.add_zoom_at(this.playhead);
                        cx.notify();
                    }))
                }),
            )))
            .child({
                let (h, d) = row("row-captions", row_h, icons::captions(), has_caps, "Captions", captions, Some("Caption settings"));
                wrap((h, d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show_panel(crate::Panel::Captions, cx)))))
            })
            .child(wrap((
                blurs.0,
                blurs.1.when(editing, |d| {
                    d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.add_blur_at(this.playhead);
                        cx.notify();
                    }))
                }),
            )))
            .child(wrap(row("row-audio", row_h, icons::wave(), sound, "Audio", if sound { "Microphone".into() } else { "No microphone audio".into() }, None)))
    }

    /// The timeline's title line: the time, its tools, and how far along the clip is.
    fn timeline_head(&self, cx: &mut Context<Self>) -> Div {
        use crate::editor::icons;
        use crate::ui;
        let editing = self.editing();
        let d = self.out_duration();
        let edited = editing && !self.edit.is_identity(self.duration());
        let small = |id: &'static str, ic: Icon, tip: &'static str| ui::icon_button(id, ic, tip).size(px(36.));
        let now = if editing || self.previewing() { self.out_time() } else { 0.0 };
        let time = div()
            .flex()
            .flex_col()
            .child(ui::eyebrow("Timeline"))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(6.))
                    .font_family(tk::display())
                    .text_size(px(tk::T20))
                    .line_height(px(26.))
                    .font_weight(FontWeight::MEDIUM)
                    .font_features(ui::tnum())
                    .child(clock(now))
                    .child(div().text_color(rgb(tk::text_soft())).child(format!("/ {}", clock_s(d)))),
            );
        // Deletes what's selected: a blur, a zoom, or (closing the gap) a segment.
        let (del_tip, can_del) = if self.blur_sel.is_some() {
            ("Delete the selected blur  ⌫", true)
        } else if self.selected.is_some() {
            ("Delete the selected zoom  ⌫", true)
        } else {
            ("Delete the selected part  ⌫", self.edit_sel.is_some() && self.edit.segments.len() > 1)
        };
        let delete = ui::danger_icon_button("delete", icons::trash(), del_tip, cx).size(px(36.)).disabled(!editing || !can_del).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            if this.blur_sel.is_some() {
                this.delete_blur();
            } else if this.selected.is_some() {
                this.delete_selected();
            } else {
                this.delete_segment();
            }
            cx.notify();
        }));
        // Reset asks first.
        let reset = edited.then(|| {
            if self.confirm_reset {
                div()
                    .flex()
                    .items_center()
                    .gap(px(tk::S2))
                    .text_size(px(tk::T13))
                    .text_color(rgb(tk::text_soft()))
                    .child("Undo all cuts?")
                    .child(ui::small_button("reset-no", cx).label("Keep").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.confirm_reset = false;
                        cx.notify();
                    })))
                    .child(ui::danger_button("reset-yes", cx).h(px(tk::CONTROL_H)).px(px(tk::S3 + 2.0)).text_size(px(tk::T13)).label("Undo cuts").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.reset_edits();
                        cx.notify();
                    })))
            } else {
                div().child(small("reset", icons::rotate_left(), "Undo all cuts").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.confirm_reset = true;
                    cx.notify();
                })))
            }
        });
        let zoom_out = small("tl-out", icons::zoom_out(), "Zoom out the timeline  −").disabled(!editing || self.tl_zoom <= 1.0).on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
            this.zoom_timeline(1.0 / 1.5, None, window);
            cx.notify();
        }));
        let zoom_in = small("tl-in", icons::zoom_in(), "Zoom in the timeline  +").disabled(!editing).on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
            this.zoom_timeline(1.5, None, window);
            cx.notify();
        }));
        let fit = (self.tl_zoom > 1.001).then(|| {
            ui::small_button("tl-fit", cx).label("Fit").tooltip("Fit the whole clip").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.fit_timeline();
                cx.notify();
            }))
        });
        let collapse = small("tl-collapse", if self.tl_collapsed { icons::expand() } else { icons::collapse() }, if self.tl_collapsed { "Show the timeline  ⌘J" } else { "Hide the timeline  ⌘J" })
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.tl_collapsed = !this.tl_collapsed;
                cx.notify();
            }));
        let f = if d > 0.0 { (now / d).clamp(0.0, 1.0) as f32 } else { 0.0 };
        div()
            .h(px(HEAD_H))
            .flex_none()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(tk::S4))
            .child(time)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .pt(px(tk::S2))
                    .children(reset)
                    .child(delete)
                    .child(zoom_out)
                    .child(zoom_in)
                    .children(fit)
                    .child(collapse)
                    .child(div().ml(px(tk::S3)).w(px(120.)).child(ui::bar(f)))
                    .child(div().w(px(42.)).flex().justify_end().text_size(px(tk::T13)).font_features(ui::tnum()).child(format!("{:.0}%", f * 100.0))),
            )
    }

    // ---------- Zoom tab ----------

    pub(crate) fn zoom_panel(&self, cx: &mut Context<Self>) -> Div {
        let selected = self.selected.and_then(|i| self.zooms.get(i).map(|r| (i, *r)));
        // The "Selected zoom" section only exists while one is selected; otherwise a one-line
        // hint sits under Zooms.
        let editor = selected.map(|(i, r)| self.zoom_editor(i, r, cx));
        let hint = selected.is_none().then(|| {
            note(if self.editing() { "Click a zoom on the timeline to adjust it. Double-click the track or press Z to add one." } else { "Zooms appear on the timeline after recording." })
        });

        let auto = Switch::new("auto-zoom")
            .checked(self.auto_zoom)
            .label("Auto-zoom new recordings")
            .on_click(cx.listener(|this, v: &bool, _, cx| {
                this.auto_zoom = *v;
                cx.notify();
            }));
        // Destructive: small, red, and only there when there is something to remove.
        let clear = (!self.zooms.is_empty()).then(|| crate::ui::danger_button("clear-zooms", cx)
            .label(match self.zooms.len() {
                1 => "Remove the zoom".to_string(),
                n => format!("Remove all {n} zooms"),
            })
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.zooms.clear();
                this.selected = None;
                this.suggest_note = None;
                this.recompute();
                cx.notify();
            })));
        let connect = Switch::new("connect-zooms")
            .checked(self.motion.connect)
            .label("Connect nearby zooms")
            .on_click(cx.listener(|this, v: &bool, _, cx| {
                this.motion.connect = *v;
                this.recompute();
                cx.notify();
            }));

        div()
            .flex()
            .flex_col()
            .gap_5()
            .children(editor.map(|e| section("Selected zoom", e)))
            .child(section(
                "Zooms",
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(hint)
                    .child(auto)
                    .when_some(self.suggest_note.clone(), |d, n| d.child(note(&n)))
                    .children(clear.map(|c| div().flex().justify_end().child(c))),
            ))
            .child(section(
                "Motion",
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .gap_4()
                    .child(self.knob(crate::knob::Knob::ZoomIn, "Zoom in", cx))
                    .child(self.knob(crate::knob::Knob::ZoomOut, "Zoom out", cx))
                    .child(connect)
                    .child(note("Zooms less than 1.5 s apart pan across instead of zooming out and back in.")),
            ))
    }

    fn zoom_editor(&self, i: usize, r: ZoomRegion, cx: &mut Context<Self>) -> Div {
        let depth = crate::ui::segmented(
            "zoom-depth",
            DEPTH_LABELS
                .iter()
                .enumerate()
                .map(|(k, l)| {
                    let on: crate::ui::OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(z) = this.zooms.get_mut(i) {
                            z.depth = DEPTHS[k];
                            this.recompute();
                            cx.notify();
                        }
                    }));
                    ((*l).into(), depth_index(r.depth) == k, on)
                })
                .collect(),
        );
        let focus = |manual: bool| -> crate::ui::OnClick {
            Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let Some(z) = this.zooms.get_mut(i) {
                    z.manual = manual;
                    this.recompute();
                    cx.notify();
                }
            }))
        };
        let mode = crate::ui::segmented(
            "zoom-focus",
            vec![("Follow cursor".into(), !r.manual, focus(false)), ("Fixed point".into(), r.manual, focus(true))],
        );
        let span = note(&format!("{} to {}, {:.1} s", clock(r.start), clock(r.end), r.len()));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(span)
            .child(field("Zoom level", depth))
            .child(field("Focus", mode))
            .when(r.manual, |d| d.child(field("Focus point", self.focus_picker(i, r, cx))))
            .child(
                crate::ui::danger_button("delete-selected", cx)
                    .label("Delete zoom")
                    .w_full()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.delete_selected();
                        cx.notify();
                    })),
            )
    }

    /// The full screen at the zoom's start; click to set the point the zoom holds.
    fn focus_picker(&self, i: usize, r: ZoomRegion, cx: &mut Context<Self>) -> AnyElement {
        let (Some(preview), Some(rec)) = (&self.preview, &self.recording) else { return div().into_any_element() };
        let n = preview.frames.len();
        let t = (r.start + r.len() / 2.0).min(rec.duration);
        let frame = preview.frames[((t * preview.fps) as usize).min(n.saturating_sub(1))].clone();
        let (pw, ph) = (288.0_f32, 288.0 * rec.height as f32 / rec.width.max(1) as f32);
        let bounds = self.picker_bounds.clone();
        let store = self.picker_bounds.clone();
        div()
            .id("focus-picker")
            .relative()
            .w(px(pw))
            .h(px(ph))
            .rounded(px(12.))
            .overflow_hidden()
            .cursor(CursorStyle::Crosshair)
            .child(img(frame).size_full().rounded(px(12.)).object_fit(ObjectFit::Fill))
            .child(canvas(move |b, _, _| store.set(b), |_, _, _, _| {}).absolute().size_full())
            .child(
                div()
                    .absolute()
                    .left(px(r.focus.0 as f32 * pw - 7.0))
                    .top(px(r.focus.1 as f32 * ph - 7.0))
                    .size(px(14.))
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(tk::WHITE))
                    .bg(rgb(tk::selected())),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    let b = bounds.get();
                    let (bw, bh) = (f32::from(b.size.width).max(1.0), f32::from(b.size.height).max(1.0));
                    let fx = ((f32::from(ev.position.x) - f32::from(b.origin.x)) / bw).clamp(0.0, 1.0) as f64;
                    let fy = ((f32::from(ev.position.y) - f32::from(b.origin.y)) / bh).clamp(0.0, 1.0) as f64;
                    if let Some(z) = this.zooms.get_mut(i) {
                        z.focus = (fx, fy);
                        this.recompute();
                        cx.notify();
                    }
                }),
            )
            .into_any_element()
    }
}

/// Closest offered zoom level.
fn depth_index(depth: f64) -> usize {
    DEPTHS
        .iter()
        .enumerate()
        .min_by(|a, b| (a.1 - depth).abs().total_cmp(&(b.1 - depth).abs()))
        .map_or(0, |(k, _)| k)
}
