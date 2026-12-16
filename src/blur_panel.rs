//! Blur boxes in the editor: adding, selecting and deleting them, their row on the timeline,
//! their handles and look on the preview, and the Blur settings tab. The model (geometry,
//! lanes, the ffmpeg pass) is `redact`.

use crate::canvas_preview::{RedactFill, RedactLayer};
use crate::redact::{self, Area, BoxDrag, Effect, Grip, Redaction, Side, SpanDrag, Strength};
use crate::recorder::Recording;
use crate::theme as tk;
use crate::timeline::Gesture;
use crate::{Clipper, Panel, Stage, field, note, section};
use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{ClickEvent, CursorStyle, Div, FontWeight, MouseButton, MouseDownEvent, RenderImage, Stateful, div, px, rgb};
use std::sync::Arc;

/// Height of one lane of the Blur row (overlapping boxes stack in lanes).
pub const LANE_H: f32 = 22.0;
const LANE_GAP: f32 = 2.0;
/// Largest side of a preview patch (the GPU scales it to the box).
const PATCH_MAX: u32 = 480;
/// Corner handles on the preview.
const HANDLE: f32 = 12.0;
/// Thickness of the grab strip along each edge of the selected box.
const EDGE: f32 = 10.0;
/// Length and thickness of the grip drawn at the middle of each edge.
const GRIP: (f32, f32) = (22.0, 6.0);

/// What a preview patch was made from: the frame (by address), the box in frame pixels and
/// the look. A new frame or any change makes a new patch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurKey {
    frame: usize,
    region: (u32, u32, u32, u32),
    effect: Effect,
    cell: u32,
}

/// Height of the Blur row for `lanes` lanes.
pub fn row_height(lanes: usize) -> f32 {
    let n = lanes.max(1) as f32;
    n * LANE_H + (n - 1.0) * LANE_GAP
}

fn clock(t: f64) -> String {
    let t = t.max(0.0);
    format!("{}:{:04.1}", (t / 60.0) as u32, t % 60.0)
}

fn rgba(c: [u8; 3]) -> gpui_kit::Rgba {
    gpui_kit::Rgba { r: c[0] as f32 / 255.0, g: c[1] as f32 / 255.0, b: c[2] as f32 / 255.0, a: 1.0 }
}

/// The preview layers for the boxes showing at raw time `t` over `frame` (a full-screen
/// frame of `rec`, any resolution, BGRA). Blur and pixelate patches are reused from `cache`
/// while nothing changed; patches no longer needed go to `stale` to be freed.
pub fn preview_layers(
    blurs: &[Redaction],
    cache: &mut Vec<(BlurKey, Arc<RenderImage>)>,
    stale: &mut Vec<Arc<RenderImage>>,
    frame: &Arc<RenderImage>,
    rec: &Recording,
    t: f64,
) -> Vec<RedactLayer> {
    let size = frame.size(0);
    let (fw, fh) = (i32::from(size.width).max(1) as u32, i32::from(size.height).max(1) as u32);
    let fk = fw as f64 / rec.width.max(1) as f64;
    let mut old = std::mem::take(cache);
    let mut layers = Vec::new();
    for r in blurs.iter().filter(|r| r.active_at(t)) {
        let (x, y, w, h) = r.area.pixels(rec.width, rec.height);
        let rect = (x as f32, y as f32, w as f32, h as f32);
        if r.effect == Effect::Solid {
            layers.push(RedactLayer { rect, fill: RedactFill::Color(rgba(r.color)) });
            continue;
        }
        let px_ = |v: u32, max: u32| ((v as f64 * fk).round() as u32).min(max);
        let rx = px_(x, fw.saturating_sub(1));
        let ry = px_(y, fh.saturating_sub(1));
        let region = (rx, ry, px_(w, fw - rx).max(1), px_(h, fh - ry).max(1));
        let cell = r.strength.video_px(r.effect, rec.px_per_pt) * fk;
        let key = BlurKey { frame: Arc::as_ptr(frame) as *const u8 as usize, region, effect: r.effect, cell: (cell * 16.0).round() as u32 };
        let img = match old.iter().position(|(k, _)| *k == key) {
            Some(i) => Some(old.swap_remove(i).1),
            None => frame
                .as_bytes(0)
                .and_then(|bytes| redact::patch(bytes, fw, fh, region, r.effect, cell, PATCH_MAX))
                // The patch keeps the frame's BGRA order, which is what GPUI wants.
                .map(|p| Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(p)]))),
        };
        if let Some(img) = img {
            cache.push((key, img.clone()));
            layers.push(RedactLayer { rect, fill: RedactFill::Image(img) });
        }
    }
    stale.extend(old.into_iter().map(|(_, img)| img));
    layers
}

impl Clipper {
    /// Height of the timeline's Blur row (one lane per overlapping box).
    pub(crate) fn blur_row_h(&self) -> f32 {
        row_height(redact::lanes(&self.blurs).into_iter().max().map_or(1, |m| m + 1))
    }

    pub(crate) fn save_blurs(&self) {
        if let Some(rec) = &self.recording {
            if let Err(e) = redact::save(&self.blurs, &rec.dir) {
                eprintln!("Clipper: could not save blurs: {e}");
            }
        }
    }

    /// A newly opened recording: its saved boxes.
    pub(crate) fn load_blurs(&mut self) {
        self.blurs = self.recording.as_ref().map(|r| redact::load(&r.dir, r.duration)).unwrap_or_default();
        self.blur_sel = None;
    }

    /// Selects box `i` (or none), showing its settings; zoom and segment selections clear.
    pub(crate) fn select_blur(&mut self, i: Option<usize>) {
        self.blur_sel = i.filter(|&i| i < self.blurs.len());
        if self.blur_sel.is_some() {
            self.selected = None;
            self.edit_sel = None;
            self.panel = Panel::Blur;
        }
    }

    /// Adds a box at raw time `t` in the middle of what the preview shows, with the selected
    /// box's look (so several boxes in a row are quick to add).
    pub(crate) fn add_blur_at(&mut self, t: f64) {
        let Some(rec) = self.recording.clone() else { return };
        let d = rec.duration;
        if d < redact::MIN_LEN {
            return;
        }
        let start = t.clamp(0.0, d - redact::MIN_LEN);
        let end = (start + redact::DEFAULT_LEN).min(d);
        let (cx, cy, cw, ch) = self.path.as_ref().map_or((0, 0, rec.width, rec.height), |p| p.at_time(start));
        let (sw, sh) = (rec.width.max(1) as f64, rec.height.max(1) as f64);
        let (w, h) = (0.3 * cw as f64 / sw, 0.16 * ch as f64 / sh);
        let center = ((cx as f64 + cw as f64 / 2.0) / sw, (cy as f64 + ch as f64 / 2.0) / sh);
        let mut r = Redaction::new(start, end, Area { x: center.0 - w / 2.0, y: center.1 - h / 2.0, w, h });
        if let Some(like) = self.blur_sel.and_then(|i| self.blurs.get(i)) {
            (r.effect, r.strength, r.color) = (like.effect, like.strength, like.color);
        }
        self.blurs.push(r);
        self.select_blur(Some(self.blurs.len() - 1));
        self.playing = false;
        self.save_blurs();
    }

    pub(crate) fn delete_blur(&mut self) {
        if let Some(i) = self.blur_sel.take() {
            if i < self.blurs.len() {
                self.blurs.remove(i);
                self.save_blurs();
            }
        }
    }

    /// Changes the selected box.
    fn edit_blur(&mut self, i: usize, f: impl FnOnce(&mut Redaction)) {
        if let Some(r) = self.blurs.get_mut(i) {
            f(r);
            self.save_blurs();
        }
    }

    /// How screen fractions map onto the preview right now, with `k` logical px per output
    /// px (the preview's width over the canvas width).
    pub(crate) fn blur_view(&self, k: f32) -> Option<redact::View> {
        let rec = self.recording.as_ref()?;
        let crop = self.path.as_ref()?.at_time(self.playhead.clamp(0.0, rec.duration));
        let s = self.layout.frame(&self.style, self.has_webcam()).screen;
        let k = k as f64;
        Some(redact::View {
            crop: (crop.0 as f64, crop.1 as f64, crop.2 as f64, crop.3 as f64),
            inner: (s.x as f64 * k, s.y as f64 * k, s.w as f64 * k, s.h as f64 * k),
            screen: (rec.width as f64, rec.height as f64),
        })
    }

    /// Drags box `i` on the preview to window point `pos`.
    pub(crate) fn drag_blur_box(&mut self, i: usize, how: BoxDrag, pos: gpui_kit::Point<gpui_kit::Pixels>) {
        let b = self.preview_bounds.get();
        let k = f32::from(b.size.width) / self.layout.canvas().0.max(1) as f32;
        let Some(view) = self.blur_view(k).filter(|_| k > 0.0) else { return };
        let p = view.point(((f32::from(pos.x) - f32::from(b.origin.x)) as f64, (f32::from(pos.y) - f32::from(b.origin.y)) as f64));
        let Some(r) = self.blurs.get_mut(i) else { return };
        r.area = match how {
            BoxDrag::Move { grab } => r.area.moved_to(p.0 - grab.0, p.1 - grab.1),
            BoxDrag::Resize(g) => r.area.resized(g, p),
        };
    }

    fn on_blur_box_down(&mut self, i: usize, grip: Option<Grip>, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if !matches!(self.stage, Stage::Review) || i >= self.blurs.len() {
            return;
        }
        let b = self.preview_bounds.get();
        let k = f32::from(b.size.width) / self.layout.canvas().0.max(1) as f32;
        let Some(view) = self.blur_view(k) else { return };
        let how = match grip {
            Some(g) => BoxDrag::Resize(g),
            None => {
                let p = view.point(((f32::from(ev.position.x) - f32::from(b.origin.x)) as f64, (f32::from(ev.position.y) - f32::from(b.origin.y)) as f64));
                let a = self.blurs[i].area;
                BoxDrag::Move { grab: (p.0 - a.x, p.1 - a.y) }
            }
        };
        self.select_blur(Some(i));
        self.playing = false;
        self.gesture = Gesture::BlurBox { index: i, how };
        cx.notify();
    }

    /// Pressing a box on the timeline: select it, show it on the preview, start the drag.
    pub(crate) fn on_blur_down(&mut self, i: usize, how: SpanDrag, t: f64, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if !matches!(self.stage, Stage::Review) || i >= self.blurs.len() {
            return;
        }
        let r = self.blurs[i];
        let how = match how {
            SpanDrag::Move { .. } => SpanDrag::Move { grab: t - r.start },
            k => k,
        };
        self.select_blur(Some(i));
        self.playing = false;
        if !r.active_at(self.playhead) {
            self.playhead = r.start;
            self.keep_playhead_in_edit();
            self.audio_restart = true;
        }
        self.gesture = Gesture::Blur { index: i, how };
        cx.notify();
    }

    /// Outlines of the boxes showing at the playhead, over the preview (`k`: logical px per
    /// output px): press one to select and move it; the selected one has handles on its
    /// corners (both axes) and edges (top and bottom for the height, sides for the width).
    pub(crate) fn blur_handles(&self, k: f32, cx: &mut Context<Self>) -> Option<Div> {
        if !matches!(self.stage, Stage::Review) || self.blurs.is_empty() {
            return None;
        }
        let view = self.blur_view(k)?;
        let t = self.playhead;
        let dragging = matches!(self.gesture, Gesture::BlurBox { .. });
        // Clipped to the screen (plus room for the corner handles): a box partly outside the
        // camera's view only shows where it covers something.
        let m = HANDLE / 2.0 + 1.0;
        let (ix, iy, iw, ih) = view.inner;
        let (ox, oy) = (ix as f32 - m, iy as f32 - m);
        let mut layer = div().absolute().left(px(ox)).top(px(oy)).w(px(iw as f32 + 2.0 * m)).h(px(ih as f32 + 2.0 * m)).overflow_hidden();
        let mut shown = false;
        for (i, r) in self.blurs.iter().enumerate().filter(|(_, r)| r.active_at(t)) {
            shown = true;
            let sel = self.blur_sel == Some(i);
            let (x, y, w, h) = view.rect(r.area);
            let (x, y, w, h) = (x as f32 - ox, y as f32 - oy, w as f32, h as f32);
            let mut b = div()
                .id(("blur-box", i))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .cursor(if dragging && sel { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
                .when(sel, |d| d.border_2().border_color(rgb(tk::WHITE)))
                .when(!sel, |d| d.border_1().border_dashed().border_color(tk::alpha(tk::WHITE, 0.55)).hover(|s| s.border_color(tk::alpha(tk::WHITE, 0.9))))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.on_blur_box_down(i, None, ev, cx)));
            if sel {
                // Where a handle sits along one axis of the box (its center), `len` long.
                let at = |side: Side, len: f32| match side {
                    Side::Start => 0.0,
                    Side::End => len,
                    Side::Fixed => len / 2.0,
                };
                for (k, g) in Grip::ALL.into_iter().enumerate() {
                    let (cx_, cy_) = (at(g.x, w), at(g.y, h));
                    let down = cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.on_blur_box_down(i, Some(g), ev, cx));
                    let handle = if g.is_corner() {
                        div()
                            .left(px(cx_ - HANDLE / 2.0 - 1.0))
                            .top(px(cy_ - HANDLE / 2.0 - 1.0))
                            .size(px(HANDLE))
                            .rounded_full()
                            .bg(rgb(tk::WHITE))
                            .border_2()
                            .border_color(rgb(tk::SELECTION))
                            .cursor(if (g.x == Side::Start) == (g.y == Side::Start) { CursorStyle::ResizeUpLeftDownRight } else { CursorStyle::ResizeUpRightDownLeft })
                    } else {
                        // The whole edge is a grab strip; the grip in its middle shows it.
                        let across = g.y == Side::Fixed;
                        let (sw, sh) = if across { (EDGE, h) } else { (w, EDGE) };
                        let (gw, gh) = if across { (GRIP.1, GRIP.0) } else { GRIP };
                        let room = if across { h } else { w } > GRIP.0 + 2.0 * HANDLE;
                        div()
                            .left(px(if across { cx_ - EDGE / 2.0 } else { 0.0 }))
                            .top(px(if across { 0.0 } else { cy_ - EDGE / 2.0 }))
                            .w(px(sw))
                            .h(px(sh))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(if across { CursorStyle::ResizeLeftRight } else { CursorStyle::ResizeUpDown })
                            .when(room, |d| d.child(div().w(px(gw)).h(px(gh)).rounded_full().bg(rgb(tk::WHITE)).border_1().border_color(rgb(tk::SELECTION))))
                    };
                    b = b.child(handle.id(("blur-grip", i * 8 + k)).absolute().on_mouse_down(MouseButton::Left, down));
                }
            }
            layer = layer.child(b);
        }
        shown.then_some(layer)
    }

    /// The Blur row of the timeline: each box where it falls on the edited timeline (one block
    /// per kept part), in lanes so overlapping boxes don't cover each other.
    pub(crate) fn blur_row(&self, x_of: impl Fn(f64) -> f32, pps: f64, w: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let editing = matches!(self.stage, Stage::Review) && self.recording.is_some();
        let lanes = redact::lanes(&self.blurs);
        let n = lanes.iter().max().map_or(1, |m| m + 1);
        let runs = crate::editing::remap::runs_with_offsets(&self.edit);
        let mut row = div()
            .id("blur-row")
            .relative()
            .h(px(row_height(n)))
            .w_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    if ev.click_count >= 2 && matches!(this.stage, Stage::Review) {
                        cx.stop_propagation();
                        let t = this.time_at(ev.position.x, window);
                        this.add_blur_at(t);
                        cx.notify();
                    }
                }),
            )
            .when(editing && self.blurs.is_empty(), |d| {
                d.flex().items_center().text_size(px(tk::T12)).text_color(rgb(tk::text_faint())).child("Double-click here to hide something")
            });
        if !editing {
            return row;
        }
        for (i, r) in self.blurs.iter().enumerate() {
            let top = lanes[i] as f32 * (LANE_H + LANE_GAP);
            for &(a, b, o) in &runs {
                let (lo, hi) = (r.start.max(a), r.end.min(b));
                if hi <= lo {
                    continue;
                }
                let (x, bw) = (x_of(o + lo - a), (((hi - lo) * pps) as f32).max(6.0));
                if x + bw < -2.0 || x > w + 2.0 {
                    continue;
                }
                let sel = self.blur_sel == Some(i);
                let id = i * 1000 + (o * 10.0) as usize;
                let edge = |side: SpanDrag, name: &'static str, cx: &mut Context<Self>| {
                    div()
                        .id((name, id))
                        .absolute()
                        .top_0()
                        .h_full()
                        .w(px(8.))
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                let t = this.time_at(ev.position.x, window);
                                this.on_blur_down(i, side, t, cx)
                            }),
                        )
                };
                row = row.child(
                    div()
                        .id(("blur", id))
                        .absolute()
                        .left(px(x))
                        .top(px(top))
                        .w(px(bw))
                        .h(px(LANE_H))
                        .rounded(px(7.))
                        // A blur is a filled block, a pixelate only its outline.
                        .when(sel || r.effect != redact::Effect::Pixelate, |d| d.bg(rgb(if sel { tk::selected() } else { tk::raised() })))
                        .border_1()
                        .border_color(if sel { rgb(tk::selected()).into() } else { crate::ui::hairline_strong() })
                        .overflow_hidden()
                        .cursor(CursorStyle::OpenHand)
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .text_size(px(tk::T12))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(if sel { tk::on_selected() } else { tk::text() }))
                        .when(bw > 64.0, |d| d.child(crate::editor::icons::redact().size(px(tk::ICON_SM))))
                        .when(bw > 44.0, |d| d.child(div().truncate().child(r.effect.label())))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                let t = this.time_at(ev.position.x, window);
                                this.on_blur_down(i, SpanDrag::Move { grab: 0.0 }, t, cx)
                            }),
                        )
                        .when(lo == r.start, |d| d.child(edge(SpanDrag::Start, "bs", cx).left_0()))
                        .when(hi == r.end, |d| d.child(edge(SpanDrag::End, "be", cx).right_0())),
                );
            }
        }
        row
    }

    // ---------- Blur tab ----------

    pub(crate) fn blur_panel(&self, cx: &mut Context<Self>) -> Div {
        let editing = matches!(self.stage, Stage::Review);
        let selected = self.blur_sel.and_then(|i| self.blurs.get(i).map(|r| (i, *r)));
        let editor = selected.map(|(i, r)| self.blur_editor(i, r, cx));
        let hint = selected.is_none().then(|| {
            note(if self.blurs.is_empty() {
                "Hide passwords, emails or anything private. Add a box, drag it over the spot on the preview, then set how long it stays on the timeline."
            } else {
                "Click a box on the preview or the timeline to adjust it. Double-click the Blur row or press B to add one."
            })
        });
        let add = crate::ui::secondary_button("blur-add")
            .icon(crate::editor::icons::redact())
            .label("Add blur at the playhead")
            .w_full()
            .disabled(!editing)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.add_blur_at(this.playhead);
                cx.notify();
            }));
        let clear = (!self.blurs.is_empty()).then(|| {
            crate::ui::danger_button("blur-clear", cx)
                .label(match self.blurs.len() {
                    1 => "Remove the blur".to_string(),
                    n => format!("Remove all {n} blurs"),
                })
                .disabled(!editing)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.blurs.clear();
                    this.blur_sel = None;
                    this.save_blurs();
                    cx.notify();
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(tk::S4))
            .children(editor.map(|e| section("Selected blur", e)))
            .child(section(
                "Blurs",
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(hint)
                    .child(add)
                    .child(note("Boxes sit on the recorded screen and follow it when the camera zooms. The cursor and webcam stay on top."))
                    .children(clear.map(|c| div().flex().justify_end().child(c))),
            ))
    }

    fn blur_editor(&self, i: usize, r: Redaction, cx: &mut Context<Self>) -> Div {
        let effect = crate::ui::segmented(
            "blur-effect",
            Effect::ALL
                .into_iter()
                .map(|e| {
                    let on: crate::ui::OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.edit_blur(i, |r| r.effect = e);
                        cx.notify();
                    }));
                    (e.label().into(), r.effect == e, on)
                })
                .collect(),
        );
        let strength = crate::ui::segmented(
            "blur-strength",
            Strength::ALL
                .into_iter()
                .map(|s| {
                    let on: crate::ui::OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.edit_blur(i, |r| r.strength = s);
                        cx.notify();
                    }));
                    (s.label().into(), r.strength == s, on)
                })
                .collect(),
        );
        let colors = div().flex().gap_2().children(redact::COLORS.into_iter().enumerate().map(|(k, c)| {
            crate::ui::swatch(("blur-color", k), r.color == c, div().size_full().bg(rgba(c)))
                .size(px(40.))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.edit_blur(i, |r| r.color = c);
                    cx.notify();
                }))
        }));
        let span = note(&format!("{} to {}, {:.1} s", clock(r.start), clock(r.end), r.len()));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(span)
            .child(field("Effect", effect))
            .when(r.effect == Effect::Solid, |d| d.child(field("Color", colors)))
            .when(r.effect != Effect::Solid, |d| d.child(field(if r.effect == Effect::Blur { "Blur amount" } else { "Block size" }, strength)))
            .when(r.effect == Effect::Blur && r.strength == Strength::Light, |d| d.child(note("Light blur can leave large text readable. Use Strong, Pixelate or Solid for anything private.")))
            .child(
                crate::ui::danger_button("blur-delete", cx)
                    .label("Delete blur")
                    .w_full()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.delete_blur();
                        cx.notify();
                    })),
            )
    }
}
