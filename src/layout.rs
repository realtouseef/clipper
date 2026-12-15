//! Output layout: canvas ratio and size, where the webcam goes, and the resulting rects.
//!
//! Every layer (preview, export, camera follow) asks [`Layout::frame`] for the rects, so the
//! screen content rect the camera crop is sized for is exactly the rect it is drawn into.

use crate::style::{Color, Style};

/// Output aspect ratio.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ratio {
    /// 9:16, for Shorts / Reels / TikTok.
    Portrait,
    /// 16:9, for YouTube and other landscape players.
    Landscape,
}

impl Ratio {
    pub const ALL: [Ratio; 2] = [Ratio::Portrait, Ratio::Landscape];

    pub fn label(self) -> &'static str {
        match self {
            Ratio::Portrait => "9:16",
            Ratio::Landscape => "16:9",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Ratio::Portrait => "Vertical",
            Ratio::Landscape => "Horizontal",
        }
    }

    /// Where a video of this shape fits.
    pub fn platforms(self) -> &'static str {
        match self {
            Ratio::Portrait => "TikTok, YouTube Shorts, Instagram Reels and Facebook Reels",
            Ratio::Landscape => "YouTube, Facebook, LinkedIn and X",
        }
    }
}

/// Output resolution along the short side.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Res {
    P1080,
    P720,
}

impl Res {
    pub const ALL: [Res; 2] = [Res::P1080, Res::P720];

    pub fn label(self) -> &'static str {
        match self {
            Res::P1080 => "1080p",
            Res::P720 => "720p",
        }
    }
}

/// Canvas size in output pixels.
pub fn canvas(ratio: Ratio, res: Res) -> (u32, u32) {
    let (short, long) = match res {
        Res::P1080 => (1080, 1920),
        Res::P720 => (720, 1280),
    };
    match ratio {
        Ratio::Portrait => (short, long),
        Ratio::Landscape => (long, short),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];

    pub fn label(self) -> &'static str {
        match self {
            Corner::TopLeft => "top left",
            Corner::TopRight => "top right",
            Corner::BottomLeft => "bottom left",
            Corner::BottomRight => "bottom right",
        }
    }

    pub fn is_right(self) -> bool {
        matches!(self, Corner::TopRight | Corner::BottomRight)
    }

    pub fn is_bottom(self) -> bool {
        matches!(self, Corner::BottomLeft | Corner::BottomRight)
    }

    pub fn opposite(self) -> Corner {
        match self {
            Corner::TopLeft => Corner::BottomRight,
            Corner::TopRight => Corner::BottomLeft,
            Corner::BottomLeft => Corner::TopRight,
            Corner::BottomRight => Corner::TopLeft,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Circle,
    /// Rounded rectangle, of `Layout::cam_aspect`.
    Card,
}

/// The side of the canvas the webcam takes in a split layout.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

impl Side {
    fn swapped(self) -> Self {
        match self {
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }

    /// Above or below the screen, rather than beside it.
    pub fn stacked(self) -> bool {
        matches!(self, Side::Top | Side::Bottom)
    }

    fn fits(self, ratio: Ratio) -> bool {
        matches!(
            (self, ratio),
            (Side::Top | Side::Bottom, Ratio::Portrait) | (Side::Left | Side::Right, Ratio::Landscape)
        )
    }

    /// The equivalent side for the other ratio: top ↔ left, bottom ↔ right.
    fn rotated(self) -> Self {
        match self {
            Side::Top => Side::Left,
            Side::Left => Side::Top,
            Side::Bottom => Side::Right,
            Side::Right => Side::Bottom,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Side::Top => "Webcam top",
            Side::Bottom => "Webcam bottom",
            Side::Left => "Webcam left",
            Side::Right => "Webcam right",
        }
    }
}

/// Where the webcam goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Placement {
    None,
    /// Floats above the screen content in a corner.
    Float(Shape, Corner),
    /// Takes one side of the canvas; the screen content gets the rest.
    Split(Side),
}

impl Placement {
    pub const FALLBACK: Placement = Placement::Float(Shape::Circle, Corner::BottomRight);

    /// The placements offered for `ratio`, in picker order.
    pub fn options(ratio: Ratio) -> Vec<Placement> {
        let mut v = vec![Placement::None];
        for shape in [Shape::Circle, Shape::Card] {
            v.extend(Corner::ALL.map(|c| Placement::Float(shape, c)));
        }
        v.extend(
            [Side::Top, Side::Bottom, Side::Left, Side::Right]
                .into_iter()
                .filter(|s| s.fits(ratio))
                .map(Placement::Split),
        );
        v
    }

    pub fn valid_for(self, ratio: Ratio) -> bool {
        match self {
            Placement::Split(s) => s.fits(ratio),
            _ => true,
        }
    }

    /// The closest placement that is valid for `ratio`.
    pub fn for_ratio(self, ratio: Ratio) -> Placement {
        match self {
            p if p.valid_for(ratio) => p,
            Placement::Split(s) if s.rotated().fits(ratio) => Placement::Split(s.rotated()),
            _ => Placement::FALLBACK,
        }
    }

    pub fn swapped(self) -> Placement {
        match self {
            Placement::Split(s) => Placement::Split(s.swapped()),
            p => p,
        }
    }

    pub fn label(self) -> String {
        match self {
            Placement::None => "No webcam".into(),
            Placement::Float(Shape::Circle, c) => format!("Circle, {}", c.label()),
            Placement::Float(Shape::Card, c) => format!("Card, {}", c.label()),
            Placement::Split(s) => s.label().into(),
        }
    }
}

/// Split webcam share limits.
pub const MIN_SPLIT: f32 = 0.25;
pub const MAX_SPLIT: f32 = 0.75;
pub const DEFAULT_SPLIT: f32 = 2.0 / 3.0;

/// Floating webcam size limits (its longer side, as a fraction of the shorter canvas side).
pub const MIN_CAM: f32 = 0.10;
pub const MAX_CAM: f32 = 0.90;
/// Card shape limits (height over width).
pub const MIN_ASPECT: f32 = 0.5;
pub const MAX_ASPECT: f32 = 2.0;
/// The card shapes offered in the panel: name and height over width.
pub const CARD_SHAPES: [(&str, f32); 3] = [("Square", 1.0), ("Portrait", 5.0 / 3.0), ("Wide", 9.0 / 16.0)];
/// Largest card corner radius, as a fraction of the shorter canvas side (big cards would
/// look like blobs if it kept growing with them).
const MAX_CARD_RADIUS: f32 = 0.045;

/// Layout settings (Output → Layout, Camera Overlay).
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub ratio: Ratio,
    pub res: Res,
    pub placement: Placement,
    /// Floating webcam size: its longer side (a circle's diameter) as a fraction of the
    /// shorter canvas side, `MIN_CAM..=MAX_CAM`.
    pub cam_size: f32,
    /// Height over width of a floating card, `MIN_ASPECT..=MAX_ASPECT` (1.0 is a square).
    pub cam_aspect: f32,
    /// The webcam fills its frame, so one axis of the picture is cropped: which part shows,
    /// from 0.0 (left or top) to 1.0 (right or bottom).
    pub cam_focus: f32,
    /// Floating webcam distance from the canvas edges, in output px.
    pub cam_margin: u32,
    pub cam_border: u32,
    pub cam_border_color: Color,
    pub cam_shadow: bool,
    /// Share of the canvas the webcam takes in a split layout, 0.25..=0.75. Low values keep
    /// the focus on the screen recording.
    pub split: f32,
    /// Extra screen zoom (1.0..=2.5). The camera crop shrinks by this factor, so follow has
    /// room to move even when the content rect matches the screen's shape.
    pub zoom: f32,
    /// A floating webcam dragged to a spot of its own: its center as a fraction of the
    /// canvas (0..=1 each way). `None` uses the placement's corner.
    pub cam_pos: Option<(f32, f32)>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            ratio: Ratio::Portrait,
            res: Res::P1080,
            placement: Placement::None,
            cam_size: 0.22,
            cam_aspect: 1.0,
            cam_focus: 0.5,
            cam_margin: 32,
            cam_border: 4,
            cam_border_color: [255, 255, 255],
            cam_shadow: true,
            split: DEFAULT_SPLIT,
            zoom: 1.0,
            cam_pos: None,
        }
    }
}

/// Integer rect in output pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn aspect(&self) -> f64 {
        self.w as f64 / self.h.max(1) as f64
    }
}

/// The webcam's rect and how it is drawn.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CamFrame {
    /// Outer rect, including the border.
    pub rect: Rect,
    /// Corner radius of the outer rect (half the size for a circle).
    pub radius: u32,
    /// Floating above the screen (with border and optional shadow) vs a split region.
    pub floating: bool,
    pub border: u32,
    /// Which part of the camera picture shows (`Layout::cam_focus`).
    pub focus: f32,
}

impl CamFrame {
    /// The part of a `src`-sized camera picture that fills the rect, never stretched and never
    /// leaving a gap: (w, h, x, y) in camera pixels, even. At most one axis is cropped.
    pub fn crop(&self, src: (u32, u32)) -> (u32, u32, u32, u32) {
        let a = self.inner().aspect();
        let (sw, sh) = (src.0 as f64, src.1 as f64);
        let (w, h) = if sw / sh.max(1.0) > a { (sh * a, sh) } else { (sw, sw / a) };
        let even = |v: f64| (v / 2.0).floor() as u32 * 2;
        let (w, h) = (even(w).clamp(2, src.0.max(2)), even(h).clamp(2, src.1.max(2)));
        let at = |free: u32| even(free as f64 * self.focus.clamp(0.0, 1.0) as f64);
        (w, h, at(src.0.saturating_sub(w)), at(src.1.saturating_sub(h)))
    }

    /// The video area inside the border.
    pub fn inner(&self) -> Rect {
        let b = self.border_px();
        Rect { x: self.rect.x + b, y: self.rect.y + b, w: self.rect.w - 2 * b, h: self.rect.h - 2 * b }
    }

    pub fn inner_radius(&self) -> u32 {
        self.radius.saturating_sub(self.border_px())
    }

    /// The border as drawn: never more than a quarter of the webcam.
    pub fn border_px(&self) -> u32 {
        self.border.min(self.rect.w.min(self.rect.h) / 4)
    }
}

/// Resolved rects for one canvas.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Frame {
    pub canvas: (u32, u32),
    /// The screen content rect (inside the padding). The camera crop has its aspect.
    pub screen: Rect,
    pub cam: Option<CamFrame>,
}

fn even(v: f64) -> u32 {
    ((v / 2.0).round().max(1.0) as u32) * 2
}

/// Padding clamped so a region of `w × h` keeps a usable inner rect.
fn pad_for(style: &Style, w: u32, h: u32) -> u32 {
    let max = (w.min(h) / 2).saturating_sub(48);
    (style.padding.min(max) / 2) * 2
}

impl Layout {
    pub fn canvas(&self) -> (u32, u32) {
        canvas(self.ratio, self.res)
    }

    /// Changes the ratio, keeping the closest equivalent webcam placement.
    pub fn set_ratio(&mut self, ratio: Ratio) {
        self.ratio = ratio;
        self.placement = self.placement.for_ratio(ratio);
    }

    /// Size of a floating webcam in output pixels.
    fn cam_dims(&self, shape: Shape) -> (u32, u32) {
        let (cw, ch) = self.canvas();
        let long = cw.min(ch) as f64 * self.cam_size.clamp(MIN_CAM, MAX_CAM) as f64;
        let a = match shape {
            Shape::Circle => 1.0,
            Shape::Card => self.cam_aspect.clamp(MIN_ASPECT, MAX_ASPECT) as f64,
        };
        if a >= 1.0 { (even(long / a), even(long)) } else { (even(long), even(long * a)) }
    }

    /// Resizes a floating webcam by dragging its `grip` corner to `to` while the opposite
    /// corner stays at `fixed` (output px). A circle stays round; a card takes any shape
    /// within the limits. It stays tied to its canvas corner when that's the one held still.
    pub fn resize_cam(&mut self, grip: Corner, fixed: (f32, f32), to: (f32, f32)) {
        let Placement::Float(shape, corner) = self.placement.for_ratio(self.ratio) else { return };
        let (cw, ch) = self.canvas();
        let (cw, ch) = (cw as f32, ch as f32);
        let short = cw.min(ch);
        // Along one axis: the length asked for, within the limits and the room on the canvas.
        let along = |far: bool, fixed: f32, to: f32, canvas: f32| {
            let (len, room) = if far { (to - fixed, canvas - fixed) } else { (fixed - to, fixed) };
            (len, room.min(MAX_CAM * short).max(MIN_CAM * short))
        };
        let (dx, max_w) = along(grip.is_right(), fixed.0, to.0, cw);
        let (dy, max_h) = along(grip.is_bottom(), fixed.1, to.1, ch);
        let min = MIN_CAM * short;
        let (w, h) = match shape {
            Shape::Circle => {
                let d = dx.max(dy).clamp(min, max_w.min(max_h));
                (d, d)
            }
            Shape::Card => {
                let (w, h) = (dx.clamp(min, max_w), dy.clamp(min, max_h));
                (w.min(h / MIN_ASPECT), h.min(w * MAX_ASPECT))
            }
        };
        self.cam_size = w.max(h) / short;
        if shape == Shape::Card {
            self.cam_aspect = h / w;
        }
        if self.cam_pos.is_some() || corner != grip.opposite() {
            let mid = |far: bool, fixed: f32, len: f32| if far { fixed + len / 2.0 } else { fixed - len / 2.0 };
            self.cam_pos = Some((mid(grip.is_right(), fixed.0, w) / cw, mid(grip.is_bottom(), fixed.1, h) / ch));
        }
    }

    /// Where a split layout's webcam meets the screen, in output px along the split axis.
    pub fn split_edge(&self) -> Option<(Side, f32)> {
        let Placement::Split(side) = self.placement.for_ratio(self.ratio) else { return None };
        let share = self.split.clamp(MIN_SPLIT, MAX_SPLIT);
        let at = if matches!(side, Side::Top | Side::Left) { share } else { 1.0 - share };
        Some((side, at * self.split_axis(side)))
    }

    /// Moves that edge to `at`.
    pub fn set_split_edge(&mut self, at: f32) {
        let Some((side, _)) = self.split_edge() else { return };
        let f = at / self.split_axis(side);
        self.split = if matches!(side, Side::Top | Side::Left) { f } else { 1.0 - f }.clamp(MIN_SPLIT, MAX_SPLIT);
    }

    /// Canvas length along the axis `side` splits.
    fn split_axis(&self, side: Side) -> f32 {
        let (cw, ch) = self.canvas();
        if side.stacked() { ch as f32 } else { cw as f32 }
    }

    /// Rects for this layout. `webcam` is whether there is a webcam to show; without one the
    /// screen gets the whole canvas.
    pub fn frame(&self, style: &Style, webcam: bool) -> Frame {
        let canvas = self.canvas();
        let (cw, ch) = canvas;
        let placement = if webcam { self.placement.for_ratio(self.ratio) } else { Placement::None };
        let full = |pad: u32| Rect { x: pad, y: pad, w: cw - 2 * pad, h: ch - 2 * pad };
        match placement {
            Placement::None => Frame { canvas, screen: full(pad_for(style, cw, ch)), cam: None },
            Placement::Float(shape, corner) => {
                let (w, h) = self.cam_dims(shape);
                // The same margin on both sides of the corner, less if the webcam needs the room.
                let m = self.cam_margin.min((cw - w) / 2).min((ch - h) / 2);
                let (x, y) = match self.cam_pos {
                    // Dragged: centered on the spot, kept fully on the canvas.
                    Some((fx, fy)) => {
                        let at = |f: f32, len: u32, d: u32| ((f.clamp(0.0, 1.0) * len as f32 - d as f32 / 2.0).round().max(0.0) as u32).min(len - d);
                        (at(fx, cw, w), at(fy, ch, h))
                    }
                    None => (if corner.is_right() { cw - m - w } else { m }, if corner.is_bottom() { ch - m - h } else { m }),
                };
                let radius = match shape {
                    Shape::Circle => w / 2,
                    Shape::Card => (w.min(h) as f32 * 0.2).min(cw.min(ch) as f32 * MAX_CARD_RADIUS).round() as u32,
                };
                Frame {
                    canvas,
                    screen: full(pad_for(style, cw, ch)),
                    cam: Some(CamFrame {
                        rect: Rect { x, y, w, h },
                        radius,
                        floating: true,
                        border: self.cam_border,
                        focus: self.cam_focus,
                    }),
                }
            }
            Placement::Split(side) => {
                let vertical = side.stacked();
                let along = if vertical { ch } else { cw };
                let cam_len = even(along as f64 * self.split.clamp(MIN_SPLIT, MAX_SPLIT) as f64);
                let screen_len = along - cam_len;
                // Regions along the split axis: (start, length) for the webcam and the screen.
                let (cam_at, screen_at) = match side {
                    Side::Top | Side::Left => (0, cam_len),
                    Side::Bottom | Side::Right => (screen_len, 0),
                };
                // Each region is inset by the padding, except the shared edge, which gets
                // half on each side so the gap between them equals the padding.
                let region = |at: u32, len: u32| -> Rect {
                    let (w, h) = if vertical { (cw, len) } else { (len, ch) };
                    let p = pad_for(style, w, h);
                    let half = (p / 4) * 2;
                    let lead = if at == 0 { p } else { half };
                    let trail = if at + len == along { p } else { half };
                    if vertical {
                        Rect { x: p, y: at + lead, w: cw - 2 * p, h: len - lead - trail }
                    } else {
                        Rect { x: at + lead, y: p, w: len - lead - trail, h: ch - 2 * p }
                    }
                };
                Frame {
                    canvas,
                    screen: region(screen_at, screen_len),
                    cam: Some(CamFrame {
                        rect: region(cam_at, cam_len),
                        radius: style.radius,
                        floating: false,
                        border: 0,
                        focus: self.cam_focus,
                    }),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layouts() -> Vec<Layout> {
        let mut v = Vec::new();
        for ratio in Ratio::ALL {
            for res in Res::ALL {
                for placement in Placement::options(ratio) {
                    for split in [MIN_SPLIT, 1.0 / 3.0, 0.5, 2.0 / 3.0, MAX_SPLIT] {
                        v.push(Layout { ratio, res, placement, split, ..Layout::default() });
                    }
                }
            }
        }
        v
    }

    #[test]
    fn options_depend_on_ratio() {
        let p = Placement::options(Ratio::Portrait);
        let l = Placement::options(Ratio::Landscape);
        // No webcam + 8 floating + 2 splits.
        assert_eq!(p.len(), 11);
        assert_eq!(l.len(), 11);
        assert!(p.contains(&Placement::Split(Side::Top)) && !p.contains(&Placement::Split(Side::Left)));
        assert!(l.contains(&Placement::Split(Side::Right)) && !l.contains(&Placement::Split(Side::Bottom)));
    }

    #[test]
    fn ratio_switch_keeps_closest_placement() {
        let mut l = Layout { placement: Placement::Split(Side::Top), ..Layout::default() };
        l.set_ratio(Ratio::Landscape);
        assert_eq!(l.placement, Placement::Split(Side::Left));
        l.placement = Placement::Split(Side::Right);
        l.set_ratio(Ratio::Portrait);
        assert_eq!(l.placement, Placement::Split(Side::Bottom));
        l.placement = Placement::Float(Shape::Card, Corner::TopLeft);
        l.set_ratio(Ratio::Landscape);
        assert_eq!(l.placement, Placement::Float(Shape::Card, Corner::TopLeft));
    }

    /// Every rect is even-sized, inside the canvas, and split regions don't overlap.
    #[test]
    fn rects_fit_and_split_regions_dont_overlap() {
        let style = Style::default();
        for l in layouts() {
            let f = l.frame(&style, true);
            let (cw, ch) = f.canvas;
            let inside = |r: Rect| r.x + r.w <= cw && r.y + r.h <= ch && r.w > 0 && r.h > 0;
            assert!(inside(f.screen), "{l:?}");
            assert!(f.screen.w % 2 == 0 && f.screen.h % 2 == 0 && f.screen.x % 2 == 0 && f.screen.y % 2 == 0, "{l:?} {:?}", f.screen);
            match (l.placement, f.cam) {
                (Placement::None, cam) => assert!(cam.is_none()),
                (Placement::Float(..), Some(cam)) => {
                    assert!(cam.floating && inside(cam.rect));
                    assert_eq!(cam.rect.w, cam.rect.h);
                }
                (Placement::Split(_), Some(cam)) => {
                    assert!(!cam.floating && inside(cam.rect));
                    let (a, b) = (f.screen, cam.rect);
                    let overlap = a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
                    assert!(!overlap, "{l:?}: {a:?} {b:?}");
                    // Along the split axis the webcam takes its share of the canvas.
                    let vertical = l.ratio == Ratio::Portrait;
                    let (cl, sl) = if vertical { (b.h, a.h) } else { (b.w, a.w) };
                    let share = cl as f32 / (cl + sl) as f32;
                    assert!((share - l.split).abs() < 0.05, "{l:?}: webcam share {share}");
                }
                _ => panic!("{l:?}: missing webcam rect"),
            }
            // Without a webcam the screen gets the full padded canvas.
            assert!(l.frame(&style, false).cam.is_none());
        }
    }

    #[test]
    fn split_two_thirds() {
        let style = Style { padding: 0, ..Style::default() };
        let l = Layout { placement: Placement::Split(Side::Top), ..Layout::default() };
        let f = l.frame(&style, true);
        assert_eq!(f.cam.unwrap().rect, Rect { x: 0, y: 0, w: 1080, h: 1280 });
        assert_eq!(f.screen, Rect { x: 0, y: 1280, w: 1080, h: 640 });
        let l = Layout { ratio: Ratio::Landscape, placement: Placement::Split(Side::Right), ..Layout::default() };
        let f = l.frame(&style, true);
        assert_eq!(f.cam.unwrap().rect, Rect { x: 640, y: 0, w: 1280, h: 1080 });
        assert_eq!(f.screen, Rect { x: 0, y: 0, w: 640, h: 1080 });
    }

    #[test]
    fn floating_size_and_corner() {
        let l = Layout { placement: Placement::Float(Shape::Circle, Corner::BottomRight), ..Layout::default() };
        let cam = l.frame(&Style::default(), true).cam.unwrap();
        // 22% of 1080 ≈ 238, 32 px from the right and bottom edges.
        assert_eq!(cam.rect.w, 238);
        assert_eq!((cam.rect.x + cam.rect.w, cam.rect.y + cam.rect.h), (1080 - 32, 1920 - 32));
        assert_eq!(cam.radius, 119);
    }

    /// The webcam can shrink to a quarter of the canvas so the screen gets the focus.
    #[test]
    fn split_quarter() {
        let style = Style { padding: 0, ..Style::default() };
        let l = Layout { placement: Placement::Split(Side::Bottom), split: MIN_SPLIT, ..Layout::default() };
        let f = l.frame(&style, true);
        assert_eq!(f.cam.unwrap().rect, Rect { x: 0, y: 1440, w: 1080, h: 480 });
        assert_eq!(f.screen, Rect { x: 0, y: 0, w: 1080, h: 1440 });
        let l = Layout { ratio: Ratio::Landscape, placement: Placement::Split(Side::Left), split: MIN_SPLIT, ..Layout::default() };
        let f = l.frame(&style, true);
        assert_eq!(f.cam.unwrap().rect, Rect { x: 0, y: 0, w: 480, h: 1080 });
        assert_eq!(f.screen, Rect { x: 480, y: 0, w: 1440, h: 1080 });
        // Below the minimum is clamped.
        let tiny = Layout { split: 0.1, ..l }.frame(&style, true);
        assert_eq!(tiny.cam.unwrap().rect.w, 480);
    }

    /// The webcam fills its frame in every layout at every size: the crop has the frame's
    /// shape (nothing stretched, no gap) and keeps the whole camera picture along one axis.
    #[test]
    fn webcam_always_fills_its_frame() {
        let style = Style::default();
        let mut all = layouts();
        for (_, cam_aspect) in CARD_SHAPES {
            for cam_size in [MIN_CAM, 0.5, MAX_CAM] {
                all.push(Layout { ratio: Ratio::Landscape, placement: Placement::Float(Shape::Card, Corner::BottomRight), cam_size, cam_aspect, ..Layout::default() });
            }
        }
        for src in [(1280, 720), (640, 480), (720, 1280)] {
            for l in &all {
                let Some(cam) = l.frame(&style, true).cam else { continue };
                let (w, h, x, y) = cam.crop(src);
                let (a, b) = (w as f64 / h as f64, cam.inner().aspect());
                assert!((a / b - 1.0).abs() < 0.02, "{l:?} {src:?}: stretched {a} vs {b}");
                assert!(src.0 - w < 4 || src.1 - h < 4, "{l:?} {src:?}: cropped both ways, {w}x{h}");
                assert!(x + w <= src.0 && y + h <= src.1 && [w, h, x, y].iter().all(|v| v % 2 == 0));
            }
        }
    }

    #[test]
    fn focus_picks_the_part_that_shows() {
        let style = Style::default();
        let at = |placement, ratio, cam_focus| {
            Layout { ratio, placement, split: MIN_SPLIT, cam_focus, ..Layout::default() }.frame(&style, true).cam.unwrap().crop((1280, 720))
        };
        // A tall strip crops the sides.
        let right = Placement::Split(Side::Right);
        let (w, h, x, y) = at(right, Ratio::Landscape, 0.0);
        assert_eq!((h, x, y), (720, 0, 0));
        assert!(w < 640);
        assert_eq!(at(right, Ratio::Landscape, 1.0), (w, 720, 1280 - w, 0));
        assert!((at(right, Ratio::Landscape, 0.5).2 as i32 - (1280 - w as i32) / 2).abs() <= 2);
        // A wide strip crops the top and bottom.
        let (w, h, x, y) = at(Placement::Split(Side::Top), Ratio::Portrait, 1.0);
        assert_eq!((w, x, y), (1280, 0, 720 - h));
        assert!(h < 720);
    }

    #[test]
    fn card_shapes_and_sizes() {
        let style = Style::default();
        let card = |cam_size, cam_aspect| {
            let l = Layout { ratio: Ratio::Landscape, placement: Placement::Float(Shape::Card, Corner::BottomRight), cam_size, cam_aspect, ..Layout::default() };
            l.frame(&style, true).cam.unwrap()
        };
        // Size is the longer side, whatever the shape.
        let r = card(0.8, 5.0 / 3.0).rect;
        assert_eq!((r.w, r.h), (518, 864));
        assert_eq!((r.x + r.w, r.y + r.h), (1920 - 32, 1080 - 32));
        let r = card(0.8, 9.0 / 16.0).rect;
        assert_eq!((r.w, r.h), (864, 486));
        // The corner radius stops growing.
        assert_eq!(card(0.22, 1.0).radius, 48);
        assert_eq!(card(0.9, 1.0).radius, 49);
        // A circle ignores the card's shape.
        let l = Layout { placement: Placement::FALLBACK, cam_aspect: 2.0, ..Layout::default() };
        let r = l.frame(&style, true).cam.unwrap().rect;
        assert_eq!(r.w, r.h);
    }

    /// Dragging each corner: the opposite one stays put, the size follows the pointer.
    #[test]
    fn resize_by_a_corner() {
        let style = Style::default();
        let corners = |r: Rect| (r.x as f32, r.y as f32, (r.x + r.w) as f32, (r.y + r.h) as f32);
        for shape in [Shape::Circle, Shape::Card] {
            for grip in Corner::ALL {
                let mut l = Layout { ratio: Ratio::Landscape, placement: Placement::Float(shape, Corner::BottomRight), cam_size: 0.4, ..Layout::default() };
                l.cam_pos = Some((0.5, 0.5));
                let (x0, y0, x1, y1) = corners(l.frame(&style, true).cam.unwrap().rect);
                let fixed = (if grip.is_right() { x0 } else { x1 }, if grip.is_bottom() { y0 } else { y1 });
                // 60 px wider and 160 px taller.
                let to = (if grip.is_right() { x1 + 60.0 } else { x0 - 60.0 }, if grip.is_bottom() { y1 + 160.0 } else { y0 - 160.0 });
                l.resize_cam(grip, fixed, to);
                let r = l.frame(&style, true).cam.unwrap().rect;
                let (a0, b0, a1, b1) = corners(r);
                let held = (if grip.is_right() { a0 } else { a1 }, if grip.is_bottom() { b0 } else { b1 });
                assert!((held.0 - fixed.0).abs() <= 2.0 && (held.1 - fixed.1).abs() <= 2.0, "{shape:?} {grip:?}: {fixed:?} moved to {held:?}");
                let want = if shape == Shape::Circle { (592, 592) } else { (492, 592) };
                assert!(r.w.abs_diff(want.0) <= 2 && r.h.abs_diff(want.1) <= 2, "{shape:?} {grip:?}: {r:?}");
            }
        }
    }

    #[test]
    fn resize_limits_and_corner_anchor() {
        let style = Style::default();
        let mut l = Layout { ratio: Ratio::Landscape, placement: Placement::Float(Shape::Card, Corner::BottomRight), ..Layout::default() };
        let held = ((1920 - 32) as f32, (1080 - 32) as f32);
        // The inner corner keeps it tied to its canvas corner (so Margin still works).
        l.resize_cam(Corner::TopLeft, held, (held.0 - 500.0, held.1 - 850.0));
        assert_eq!(l.cam_pos, None);
        let r = l.frame(&style, true).cam.unwrap().rect;
        assert!(r.w.abs_diff(500) <= 2 && r.h.abs_diff(850) <= 2 && r.x + r.w == 1888 && r.y + r.h == 1048, "{r:?}");
        // Past the pointer's start: the smallest size. Way out: the largest, on the canvas.
        l.resize_cam(Corner::TopLeft, held, (held.0 + 300.0, held.1 + 300.0));
        assert!((l.cam_size - MIN_CAM).abs() < 1e-4);
        l.resize_cam(Corner::TopLeft, held, (-9000.0, -9000.0));
        assert!((l.cam_size - MAX_CAM).abs() < 1e-4);
        // A sliver isn't possible.
        l.resize_cam(Corner::TopLeft, held, (held.0 - 120.0, held.1 - 900.0));
        assert!((l.cam_aspect - MAX_ASPECT).abs() < 1e-3, "{}", l.cam_aspect);
        // Another corner lets go of the canvas corner.
        l.resize_cam(Corner::TopRight, (900.0, held.1), (1500.0, 500.0));
        assert!(l.cam_pos.is_some());
        // Splits have no corners to drag.
        let mut s = Layout { placement: Placement::Split(Side::Top), ..Layout::default() };
        s.resize_cam(Corner::TopLeft, (500.0, 500.0), (0.0, 0.0));
        assert_eq!(s.cam_size, Layout::default().cam_size);
    }

    #[test]
    fn split_edge_follows_the_pointer() {
        for (ratio, side, at, share) in [
            (Ratio::Portrait, Side::Top, 960.0, 0.5),
            (Ratio::Portrait, Side::Bottom, 1344.0, 0.3),
            (Ratio::Landscape, Side::Left, 576.0, 0.3),
            (Ratio::Landscape, Side::Right, 1152.0, 0.4),
        ] {
            let mut l = Layout { ratio, placement: Placement::Split(side), ..Layout::default() };
            l.set_split_edge(at);
            assert!((l.split - share).abs() < 1e-4, "{side:?}: {}", l.split);
            let (s, edge) = l.split_edge().unwrap();
            assert!(s == side && (edge - at).abs() < 0.5, "{side:?}: {edge}");
            l.set_split_edge(-500.0);
            assert!((MIN_SPLIT..=MAX_SPLIT).contains(&l.split));
        }
        let mut l = Layout { placement: Placement::FALLBACK, ..Layout::default() };
        l.set_split_edge(10.0);
        assert_eq!((l.split, l.split_edge()), (DEFAULT_SPLIT, None));
    }

    #[test]
    fn dragged_webcam_goes_anywhere_on_the_canvas() {
        let style = Style::default();
        let mut l = Layout { placement: Placement::Float(Shape::Circle, Corner::BottomRight), ..Layout::default() };
        let corner = l.frame(&style, true).cam.unwrap().rect;
        l.cam_pos = Some((0.5, 0.3));
        let (cw, ch) = l.canvas();
        let r = l.frame(&style, true).cam.unwrap().rect;
        assert_eq!((r.w, r.h), (corner.w, corner.h), "same size");
        assert!(((r.x + r.w / 2) as i64 - cw as i64 / 2).abs() <= 1);
        assert!(((r.y + r.h / 2) as f32 - ch as f32 * 0.3).abs() <= 1.0);
        // Past the edge: kept fully on the canvas.
        l.cam_pos = Some((1.2, -0.5));
        let r = l.frame(&style, true).cam.unwrap().rect;
        assert_eq!((r.x + r.w, r.y), (cw, 0));
        // Only floating webcams move; a split ignores it.
        l.placement = Placement::Split(Side::Top);
        assert!(!l.frame(&style, true).cam.unwrap().floating);
    }
}