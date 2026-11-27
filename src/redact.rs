//! Redactions: boxes that hide part of the screen recording (blurred, pixelated or filled
//! with a solid color) for a span of the clip, to cover sensitive information. Added and
//! edited in the editor only: moved and resized on the preview, lengthened and shortened on
//! the timeline.
//!
//! A box lives on the recorded screen (fractions of its width and height), so it stays on
//! the content it covers while the camera zooms and pans. Its span is in raw recording time,
//! like zooms, and is mapped through the edit for display and export. Boxes may overlap in
//! time; the timeline stacks overlapping ones in lanes. Saved as `redactions.json` next to
//! the recording.

use crate::editing::{EditList, remap};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::Path;

/// Length of a box added at the playhead.
pub const DEFAULT_LEN: f64 = 3.0;
/// Shortest span the editor allows.
pub const MIN_LEN: f64 = 0.2;
/// Smallest box side, as a fraction of the screen.
pub const MIN_SIZE: f64 = 0.02;
const FILE: &str = "redactions.json";

/// How the box hides what's under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    #[default]
    Blur,
    Pixelate,
    Solid,
}

impl Effect {
    pub const ALL: [Effect; 3] = [Effect::Blur, Effect::Pixelate, Effect::Solid];

    pub fn label(self) -> &'static str {
        match self {
            Effect::Blur => "Blur",
            Effect::Pixelate => "Pixelate",
            Effect::Solid => "Solid",
        }
    }
}

/// How strongly a blur or pixelation hides the content.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Strength {
    Light,
    #[default]
    Medium,
    Strong,
}

impl Strength {
    pub const ALL: [Strength; 3] = [Strength::Light, Strength::Medium, Strength::Strong];

    pub fn label(self) -> &'static str {
        match self {
            Strength::Light => "Light",
            Strength::Medium => "Medium",
            Strength::Strong => "Strong",
        }
    }

    /// Blur radius (Gaussian sigma) in display points; video px = pt × px_per_pt.
    fn blur_pt(self) -> f64 {
        match self {
            Strength::Light => 5.0,
            Strength::Medium => 10.0,
            Strength::Strong => 18.0,
        }
    }

    /// Pixel block size in display points.
    fn block_pt(self) -> f64 {
        match self {
            Strength::Light => 8.0,
            Strength::Medium => 14.0,
            Strength::Strong => 24.0,
        }
    }

    /// Blur sigma or block size in video pixels for `effect`.
    pub fn video_px(self, effect: Effect, px_per_pt: f64) -> f64 {
        let pt = if effect == Effect::Pixelate { self.block_pt() } else { self.blur_pt() };
        (pt * px_per_pt.max(0.5)).max(1.0)
    }
}

/// Solid fills offered in the editor.
pub const COLORS: [[u8; 3]; 3] = [[0, 0, 0], [255, 255, 255], [0x6b, 0x6b, 0x78]];

/// A box on the recorded screen: fractions (0..1) of its width and height.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Area {
    /// At least `MIN_SIZE` on each side and fully on the screen.
    pub fn clamped(self) -> Self {
        let w = self.w.clamp(MIN_SIZE, 1.0);
        let h = self.h.clamp(MIN_SIZE, 1.0);
        Self { x: self.x.clamp(0.0, 1.0 - w), y: self.y.clamp(0.0, 1.0 - h), w, h }
    }

    /// The box at a new top-left corner, kept on the screen.
    pub fn moved_to(self, x: f64, y: f64) -> Self {
        Self { x, y, ..self }.clamped()
    }

    /// The box with a corner or edge dragged to `p` (screen fractions): the opposite side
    /// stays, and an edge changes only its own axis (top and bottom the height, left and right
    /// the width). Dragging past the opposite side stops at the minimum size.
    pub fn resized(self, grip: Grip, p: (f64, f64)) -> Self {
        let (px, py) = (p.0.clamp(0.0, 1.0), p.1.clamp(0.0, 1.0));
        let (mut x0, mut y0, mut x1, mut y1) = (self.x, self.y, self.x + self.w, self.y + self.h);
        match grip.x {
            Side::Start => x0 = px.min(x1 - MIN_SIZE),
            Side::End => x1 = px.max(x0 + MIN_SIZE),
            Side::Fixed => {}
        }
        match grip.y {
            Side::Start => y0 = py.min(y1 - MIN_SIZE),
            Side::End => y1 = py.max(y0 + MIN_SIZE),
            Side::Fixed => {}
        }
        Self { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }.clamped()
    }

    /// In video pixels of a `w`×`h` screen: (x, y, w, h), even (chroma-aligned), at least
    /// 2 px and inside the frame.
    pub fn pixels(self, w: u32, h: u32) -> (u32, u32, u32, u32) {
        let even = |v: f64| ((v / 2.0).round() as i64 * 2).max(0) as u32;
        let (fw, fh) = (w as f64, h as f64);
        let x = even(self.x * fw).min(w.saturating_sub(2));
        let y = even(self.y * fh).min(h.saturating_sub(2));
        let bw = even(self.w * fw).clamp(2, (w - x).max(2) & !1);
        let bh = even(self.h * fh).clamp(2, (h - y).max(2) & !1);
        (x, y, bw, bh)
    }
}

/// Which side of the box a resize handle moves along one axis: the start (left or top), the
/// end (right or bottom), or neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Start,
    End,
    Fixed,
}

/// A resize handle on the box on the preview: a corner moves both axes, an edge one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grip {
    pub x: Side,
    pub y: Side,
}

impl Grip {
    pub const TOP: Grip = Grip { x: Side::Fixed, y: Side::Start };
    pub const BOTTOM: Grip = Grip { x: Side::Fixed, y: Side::End };
    pub const LEFT: Grip = Grip { x: Side::Start, y: Side::Fixed };
    pub const RIGHT: Grip = Grip { x: Side::End, y: Side::Fixed };
    pub const TOP_LEFT: Grip = Grip { x: Side::Start, y: Side::Start };
    pub const TOP_RIGHT: Grip = Grip { x: Side::End, y: Side::Start };
    pub const BOTTOM_LEFT: Grip = Grip { x: Side::Start, y: Side::End };
    pub const BOTTOM_RIGHT: Grip = Grip { x: Side::End, y: Side::End };
    /// Edges first, so the corners sit on top of them.
    pub const ALL: [Grip; 8] = [Grip::TOP, Grip::BOTTOM, Grip::LEFT, Grip::RIGHT, Grip::TOP_LEFT, Grip::TOP_RIGHT, Grip::BOTTOM_LEFT, Grip::BOTTOM_RIGHT];

    pub fn is_corner(self) -> bool {
        self.x != Side::Fixed && self.y != Side::Fixed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Redaction {
    /// Seconds of raw recording time.
    pub start: f64,
    pub end: f64,
    pub area: Area,
    #[serde(default)]
    pub effect: Effect,
    #[serde(default)]
    pub strength: Strength,
    /// Fill for `Effect::Solid`.
    #[serde(default)]
    pub color: [u8; 3],
}

impl Redaction {
    pub fn new(start: f64, end: f64, area: Area) -> Self {
        Self { start, end, area: area.clamped(), effect: Effect::Blur, strength: Strength::Medium, color: COLORS[0] }
    }

    pub fn len(&self) -> f64 {
        self.end - self.start
    }

    /// Covers raw time `t`.
    pub fn active_at(&self, t: f64) -> bool {
        self.start <= t && t < self.end
    }
}

/// How a span on the timeline is being dragged (zooms and redactions alike).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpanDrag {
    /// Moving it; `grab` is the pointer's offset from the span start (raw time).
    Move { grab: f64 },
    Start,
    End,
}

/// A span dragged to raw time `t`: moved whole, or one edge moved; kept inside `lo..hi` and
/// at least `min` long.
pub fn drag_span((start, end): (f64, f64), how: SpanDrag, t: f64, (lo, hi): (f64, f64), min: f64) -> (f64, f64) {
    match how {
        SpanDrag::Move { grab } => {
            let len = end - start;
            let s = (t - grab).clamp(lo, (hi - len).max(lo));
            (s, s + len)
        }
        SpanDrag::Start => (t.clamp(lo, (end - min).max(lo)), end),
        SpanDrag::End => (start, t.clamp((start + min).min(hi), hi)),
    }
}

/// A box on the preview: drag it whole, or by a corner or edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BoxDrag {
    /// Pointer offset from the box's top-left corner (screen fractions).
    Move { grab: (f64, f64) },
    Resize(Grip),
}

/// Timeline lane of each redaction (in list order): each goes in the first lane where it
/// doesn't overlap one placed before it, so earlier boxes keep their lane while a later one
/// is dragged.
pub fn lanes(list: &[Redaction]) -> Vec<usize> {
    let mut placed: Vec<Vec<(f64, f64)>> = Vec::new();
    list.iter()
        .map(|r| {
            let free = placed.iter().position(|lane| lane.iter().all(|&(a, b)| r.end <= a || b <= r.start));
            let i = free.unwrap_or_else(|| {
                placed.push(Vec::new());
                placed.len() - 1
            });
            placed[i].push((r.start, r.end));
            i
        })
        .collect()
}

/// The recording's saved redactions, trimmed to its length.
pub fn load(dir: &Path, duration: f64) -> Vec<Redaction> {
    let Some(list) = std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice::<Vec<Redaction>>(&b).ok()) else {
        return Vec::new();
    };
    list.into_iter()
        .filter(|r| r.start.is_finite() && r.end.is_finite() && [r.area.x, r.area.y, r.area.w, r.area.h].iter().all(|v| v.is_finite()))
        .filter_map(|mut r| {
            r.start = r.start.clamp(0.0, duration);
            r.end = r.end.clamp(r.start, duration);
            r.area = r.area.clamped();
            (r.len() >= MIN_LEN / 2.0).then_some(r)
        })
        .collect()
}

/// Saves the list next to the recording (an empty list removes the file).
pub fn save(list: &[Redaction], dir: &Path) -> anyhow::Result<()> {
    let p = dir.join(FILE);
    if list.is_empty() {
        let _ = std::fs::remove_file(p);
        return Ok(());
    }
    std::fs::write(p, serde_json::to_vec_pretty(list)?)?;
    Ok(())
}

// ---------- preview ----------

/// Maps between screen fractions and the preview: the camera crop (video px) shown in the
/// screen rect (`inner`, logical px on the preview).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub crop: (f64, f64, f64, f64),
    pub inner: (f64, f64, f64, f64),
    /// Recorded screen size (video px).
    pub screen: (f64, f64),
}

impl View {
    fn k(&self) -> (f64, f64) {
        (self.inner.2 / self.crop.2.max(1.0), self.inner.3 / self.crop.3.max(1.0))
    }

    /// The box on the preview: (x, y, w, h), logical px.
    pub fn rect(&self, a: Area) -> (f64, f64, f64, f64) {
        let (kx, ky) = self.k();
        (
            self.inner.0 + (a.x * self.screen.0 - self.crop.0) * kx,
            self.inner.1 + (a.y * self.screen.1 - self.crop.1) * ky,
            a.w * self.screen.0 * kx,
            a.h * self.screen.1 * ky,
        )
    }

    /// The screen point (fractions) under preview point `p`.
    pub fn point(&self, p: (f64, f64)) -> (f64, f64) {
        let (kx, ky) = self.k();
        (
            (self.crop.0 + (p.0 - self.inner.0) / kx) / self.screen.0.max(1.0),
            (self.crop.1 + (p.1 - self.inner.1) / ky) / self.screen.1.max(1.0),
        )
    }
}

/// Grid of `block`-sized cells over a `w`×`h` box (export and preview pixelate alike).
pub fn grid(w: f64, h: f64, block: f64) -> (u32, u32) {
    ((w / block).round().max(1.0) as u32, (h / block).round().max(1.0) as u32)
}

/// The preview's look of a blur or pixelate box: `region` (x, y, w, h in `frame` pixels) of a
/// 4-channel frame, averaged into cells of `cell` frame pixels, then scaled back up (smoothly
/// for a blur, in blocks for pixelate) to at most `max_side` px. Channel order is kept.
pub fn patch(frame: &[u8], fw: u32, fh: u32, region: (u32, u32, u32, u32), effect: Effect, cell: f64, max_side: u32) -> Option<RgbaImage> {
    let (rx, ry, rw, rh) = region;
    if rw == 0 || rh == 0 || rx + rw > fw || ry + rh > fh || frame.len() < (fw * fh * 4) as usize {
        return None;
    }
    let (gw, gh) = grid(rw as f64, rh as f64, cell.max(1.0));
    let (gw, gh) = (gw.min(rw), gh.min(rh));
    // Cell averages.
    let mut cells = vec![[0f32; 4]; (gw * gh) as usize];
    for gy in 0..gh {
        let (y0, y1) = (ry + gy * rh / gh, ry + ((gy + 1) * rh / gh).max(gy * rh / gh + 1));
        for gx in 0..gw {
            let (x0, x1) = (rx + gx * rw / gw, rx + ((gx + 1) * rw / gw).max(gx * rw / gw + 1));
            let mut sum = [0f32; 4];
            let step = ((x1 - x0) / 12).max(1);
            let mut n = 0.0f32;
            for y in (y0..y1).step_by(step as usize) {
                for x in (x0..x1).step_by(step as usize) {
                    let i = ((y * fw + x) * 4) as usize;
                    for c in 0..4 {
                        sum[c] += frame[i + c] as f32;
                    }
                    n += 1.0;
                }
            }
            cells[(gy * gw + gx) as usize] = sum.map(|v| v / n.max(1.0));
        }
    }
    if effect == Effect::Blur {
        // Two 3×3 box passes over the cells smooth out their edges.
        for _ in 0..2 {
            let src = cells.clone();
            for gy in 0..gh as i64 {
                for gx in 0..gw as i64 {
                    let mut sum = [0f32; 4];
                    let mut n = 0.0f32;
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            let (x, y) = ((gx + dx).clamp(0, gw as i64 - 1), (gy + dy).clamp(0, gh as i64 - 1));
                            let s = src[(y * gw as i64 + x) as usize];
                            for c in 0..4 {
                                sum[c] += s[c];
                            }
                            n += 1.0;
                        }
                    }
                    cells[(gy * gw as i64 + gx) as usize] = sum.map(|v| v / n);
                }
            }
        }
    }
    let scale = (max_side as f64 / rw.max(rh) as f64).min(1.0);
    let (ow, oh) = (((rw as f64 * scale).round() as u32).max(1), ((rh as f64 * scale).round() as u32).max(1));
    let cell_at = |x: i64, y: i64| cells[(y.clamp(0, gh as i64 - 1) * gw as i64 + x.clamp(0, gw as i64 - 1)) as usize];
    Some(RgbaImage::from_fn(ow, oh, |x, y| {
        // Output pixel center in cell units.
        let u = (x as f64 + 0.5) / ow as f64 * gw as f64;
        let v = (y as f64 + 0.5) / oh as f64 * gh as f64;
        let px = if effect == Effect::Blur {
            let (fx, fy) = (u - 0.5, v - 0.5);
            let (x0, y0) = (fx.floor() as i64, fy.floor() as i64);
            let (tx, ty) = ((fx - x0 as f64) as f32, (fy - y0 as f64) as f32);
            let (a, b, c, d) = (cell_at(x0, y0), cell_at(x0 + 1, y0), cell_at(x0, y0 + 1), cell_at(x0 + 1, y0 + 1));
            std::array::from_fn(|i| (a[i] * (1.0 - tx) + b[i] * tx) * (1.0 - ty) + (c[i] * (1.0 - tx) + d[i] * tx) * ty)
        } else {
            cell_at(u as i64, v as i64)
        };
        image::Rgba([px[0] as u8, px[1] as u8, px[2] as u8, 255])
    }))
}

// ---------- export ----------

/// A redaction ready for the render: its spans on the output timeline and its box in video
/// pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub spans: Vec<(f64, f64)>,
    pub rect: (u32, u32, u32, u32),
    pub effect: Effect,
    /// Blur sigma or block size, video px.
    pub amount: f64,
    pub color: [u8; 3],
}

/// The redactions on the output timeline of `edit` (raw time when `None`), for a `w`×`h`
/// screen. Ones the edit cut away entirely are dropped.
pub fn place(list: &[Redaction], edit: Option<&EditList>, (w, h): (u32, u32), px_per_pt: f64) -> Vec<Placed> {
    list.iter()
        .filter_map(|r| {
            let spans = match edit {
                Some(e) => remap::spans(&[(r.start, r.end)], e),
                None => vec![(r.start, r.end)],
            };
            (!spans.is_empty()).then(|| Placed {
                spans,
                rect: r.area.pixels(w, h),
                effect: r.effect,
                amount: r.strength.video_px(r.effect, px_per_pt),
                color: r.color,
            })
        })
        .collect()
}

/// ffmpeg filters that hide each box on the screen video during its spans, appended to a
/// running filter chain (starts with a comma; the chain continues after it).
pub fn filter_chain(placed: &[Placed]) -> String {
    let mut g = String::new();
    for (i, p) in placed.iter().enumerate() {
        let (x, y, w, h) = p.rect;
        let enable = p.spans.iter().map(|(a, b)| format!("between(t\\,{a:.3}\\,{b:.3})")).collect::<Vec<_>>().join("+");
        match p.effect {
            Effect::Solid => {
                let [r, gg, b] = p.color;
                let _ = write!(g, ",drawbox=x={x}:y={y}:w={w}:h={h}:color=0x{r:02x}{gg:02x}{b:02x}@1:t=fill:enable='{enable}'");
            }
            Effect::Blur | Effect::Pixelate => {
                let look = if p.effect == Effect::Blur {
                    // Gaussian sigma past half the box would only wash it to one color slowly.
                    format!("gblur=sigma={:.2}:steps=2", p.amount.min(w.min(h) as f64))
                } else {
                    let (gw, gh) = grid(w as f64, h as f64, p.amount);
                    format!("scale={gw}:{gh}:flags=area,scale={w}:{h}:flags=neighbor")
                };
                let _ = write!(g, ",split=2[rd{i}a][rd{i}b];[rd{i}b]crop={w}:{h}:{x}:{y},{look}[rd{i}c];[rd{i}a][rd{i}c]overlay=x={x}:y={y}:enable='{enable}'");
            }
        }
    }
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: f64, y: f64, w: f64, h: f64) -> Area {
        Area { x, y, w, h }
    }

    #[test]
    fn area_stays_on_screen() {
        let a = area(0.9, -0.2, 0.3, 0.001).clamped();
        assert!((a.x - 0.7).abs() < 1e-9 && a.y == 0.0 && a.h == MIN_SIZE);
        let m = area(0.1, 0.1, 0.2, 0.2).moved_to(0.95, 0.5);
        assert!((m.x - 0.8).abs() < 1e-9 && m.y == 0.5);
    }

    #[test]
    fn edges_resize_one_axis() {
        let a = area(0.2, 0.2, 0.4, 0.4);
        // Bottom edge: taller, same width and top, wherever the pointer is sideways.
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        let r = a.resized(Grip::BOTTOM, (0.95, 0.9));
        assert!(near(r.x, 0.2) && near(r.y, 0.2) && near(r.w, 0.4) && near(r.h, 0.7), "{r:?}");
        // Top edge up: taller, the bottom stays.
        let r = a.resized(Grip::TOP, (0.0, 0.05));
        assert!(near(r.y, 0.05) && near(r.y + r.h, 0.6) && near(r.w, 0.4), "{r:?}");
        // Right edge: wider only.
        let r = a.resized(Grip::RIGHT, (0.9, 0.0));
        assert!(near(r.w, 0.7) && near(r.h, 0.4) && near(r.y, 0.2), "{r:?}");
    }

    #[test]
    fn corner_resize_keeps_the_opposite_corner() {
        let a = area(0.2, 0.2, 0.4, 0.4);
        let r = a.resized(Grip::BOTTOM_RIGHT, (0.8, 0.9));
        assert_eq!((r.x, r.y), (0.2, 0.2));
        assert!((r.w - 0.6).abs() < 1e-9 && (r.h - 0.7).abs() < 1e-9);
        let r = a.resized(Grip::TOP_LEFT, (0.1, 0.0));
        assert!((r.x - 0.1).abs() < 1e-9 && r.y == 0.0);
        assert!((r.x + r.w - 0.6).abs() < 1e-9 && (r.y + r.h - 0.6).abs() < 1e-9);
        // Past the opposite corner: stops at the minimum size.
        let r = a.resized(Grip::TOP_RIGHT, (0.0, 0.95));
        assert!((r.w - MIN_SIZE).abs() < 1e-9 && (r.h - MIN_SIZE).abs() < 1e-9);
        assert!((r.x - 0.2).abs() < 1e-9 && (r.y + r.h - 0.6).abs() < 1e-9);
    }

    #[test]
    fn pixels_are_even_and_inside() {
        let (x, y, w, h) = area(0.5, 0.5, 0.5, 0.5).pixels(1001, 999);
        assert!(x % 2 == 0 && y % 2 == 0 && w % 2 == 0 && h % 2 == 0);
        assert!(x + w <= 1001 && y + h <= 999);
        assert_eq!(area(0.0, 0.0, 1.0, 1.0).pixels(1600, 1000), (0, 0, 1600, 1000));
    }

    #[test]
    fn spans_drag_inside_limits() {
        let s = (2.0, 4.0);
        assert_eq!(drag_span(s, SpanDrag::Move { grab: 0.5 }, 9.8, (0.0, 10.0), MIN_LEN), (8.0, 10.0));
        assert_eq!(drag_span(s, SpanDrag::Move { grab: 0.5 }, 0.1, (0.0, 10.0), MIN_LEN), (0.0, 2.0));
        assert_eq!(drag_span(s, SpanDrag::Start, 3.95, (0.0, 10.0), 0.2), (3.8, 4.0));
        assert_eq!(drag_span(s, SpanDrag::End, 12.0, (0.0, 10.0), 0.2), (2.0, 10.0));
    }

    #[test]
    fn overlapping_boxes_get_their_own_lanes() {
        let a = area(0.1, 0.1, 0.2, 0.2);
        let list = [Redaction::new(0.0, 3.0, a), Redaction::new(1.0, 2.0, a), Redaction::new(3.0, 5.0, a), Redaction::new(1.5, 4.0, a)];
        assert_eq!(lanes(&list), vec![0, 1, 0, 2]);
    }

    #[test]
    fn view_round_trips() {
        // 2× zoom on the right half of a 2000×1000 screen, drawn 500 px wide at (20, 10).
        let v = View { crop: (1000.0, 250.0, 1000.0, 500.0), inner: (20.0, 10.0, 500.0, 250.0), screen: (2000.0, 1000.0) };
        let r = v.rect(area(0.5, 0.25, 0.25, 0.25));
        assert_eq!(r, (20.0, 10.0, 250.0, 125.0));
        let p = v.point((270.0, 135.0));
        assert!((p.0 - 0.75).abs() < 1e-9 && (p.1 - 0.5).abs() < 1e-9);
    }

    #[test]
    fn placed_through_an_edit() {
        let r = Redaction::new(1.0, 5.0, area(0.0, 0.0, 0.5, 0.5));
        // Keep 0..2 and 4..6: the box shows at 1..2 and 2..3 of the output (one span).
        let edit = EditList { segments: vec![(0.0, 2.0), (4.0, 6.0)] };
        let p = place(&[r], Some(&edit), (1600, 1000), 2.0);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].spans.len(), 1);
        assert!((p[0].spans[0].0 - 1.0).abs() < 1e-9 && (p[0].spans[0].1 - 3.0).abs() < 1e-9);
        assert_eq!(p[0].rect, (0, 0, 800, 500));
        // Cut away entirely: nothing to render.
        let gone = Redaction::new(2.5, 3.5, r.area);
        assert!(place(&[gone], Some(&edit), (1600, 1000), 2.0).is_empty());
    }

    #[test]
    fn filter_chain_shapes() {
        let mk = |effect| Placed { spans: vec![(1.0, 2.0), (3.0, 4.0)], rect: (10, 20, 300, 200), effect, amount: 20.0, color: [255, 0, 0] };
        let s = filter_chain(&[mk(Effect::Solid)]);
        assert_eq!(s, ",drawbox=x=10:y=20:w=300:h=200:color=0xff0000@1:t=fill:enable='between(t\\,1.000\\,2.000)+between(t\\,3.000\\,4.000)'");
        let b = filter_chain(&[mk(Effect::Blur), mk(Effect::Pixelate)]);
        assert!(b.starts_with(",split=2[rd0a][rd0b];[rd0b]crop=300:200:10:20,gblur=sigma=20.00"));
        assert!(b.contains("[rd1b]crop=300:200:10:20,scale=15:10:flags=area,scale=300:200:flags=neighbor[rd1c]"));
        assert!(b.ends_with("[rd1a][rd1c]overlay=x=10:y=20:enable='between(t\\,1.000\\,2.000)+between(t\\,3.000\\,4.000)'"));
    }

    #[test]
    fn patch_hides_detail() {
        // Black/white 1 px stripes: a blur turns them gray, pixelate makes flat blocks.
        let (w, h) = (64u32, 32u32);
        let frame: Vec<u8> = (0..w * h).flat_map(|i| if (i % w) % 2 == 0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let blur = patch(&frame, w, h, (0, 0, 64, 32), Effect::Blur, 8.0, 64).unwrap();
        assert!(blur.pixels().all(|p| (100..=155).contains(&p[0])), "blur not gray");
        let pix = patch(&frame, w, h, (16, 0, 32, 32), Effect::Pixelate, 16.0, 64).unwrap();
        assert_eq!(pix.dimensions(), (32, 32));
        assert_eq!(pix.get_pixel(0, 0), pix.get_pixel(15, 15));
        assert!((100..=155).contains(&pix.get_pixel(0, 0)[0]), "pixelate block not averaged");
        assert!(patch(&frame, w, h, (60, 0, 10, 10), Effect::Blur, 4.0, 64).is_none());
    }

    #[test]
    fn save_and_load() {
        let dir = std::env::temp_dir().join(format!("clipper-redact-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut r = Redaction::new(1.0, 9.0, area(0.1, 0.2, 0.3, 0.4));
        r.effect = Effect::Solid;
        r.color = [255, 255, 255];
        save(&[r], &dir).unwrap();
        // Trimmed to a shorter recording on load.
        let back = load(&dir, 5.0);
        assert_eq!(back.len(), 1);
        assert_eq!((back[0].end, back[0].effect, back[0].color), (5.0, Effect::Solid, [255, 255, 255]));
        save(&[], &dir).unwrap();
        assert!(load(&dir, 5.0).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
