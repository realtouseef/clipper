//! Island geometry: the shape of each state, the corner radius rule, where the island sits on
//! a display (snap points or free), and the window around it. Pure; points throughout.

use serde::{Deserialize, Serialize};

/// Compact pill (recording dot, time, mic level).
pub const COMPACT: (f64, f64) = (226.0, 40.0);
/// Countdown circle.
pub const COUNTDOWN: (f64, f64) = (64.0, 64.0);
/// "Saved" pill.
pub const SAVED: (f64, f64) = (108.0, 40.0);
/// Teleprompter height, and its width range and default.
pub const PROMPTER_H: f64 = 258.0;
pub const WIDTH_MIN: f64 = 420.0;
pub const WIDTH_MAX: f64 = 800.0;
pub const WIDTH_DEFAULT: f64 = 520.0;
/// Largest corner radius (the expanded rectangle); smaller shapes are full capsules.
pub const RADIUS_MAX: f64 = 28.0;
/// Gap between the island and the screen edges / menu bar.
pub const MARGIN: f64 = 8.0;
/// How far from a snap point a drop still snaps to it.
pub const SNAP_RANGE: f64 = 140.0;
/// Momentum: a release projects the island this many seconds ahead before choosing a snap.
pub const THROW: f64 = 0.12;
/// Room around the island inside its window for the shadow, squash and tooltips.
pub const PAD: f64 = 20.0;
pub const TIP_ROOM: f64 = 44.0;

/// Concave fillet where a docked island meets the top edge of the screen (its "ears").
pub const EAR: f64 = 18.0;
/// Extra room in the window above a docked island's body (the menu bar it covers).
pub const DOCK_ROOM: f64 = 64.0;

/// Whether an island resting at `anchor` hangs from the top edge of the screen like a notch
/// (under the camera). The side snaps float, so they never cover menu-bar items.
pub fn docks(anchor: Anchor) -> bool {
    anchor == Anchor::TopCenter
}

/// One step of an outline (points relative to the body's top-left).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Move(f64, f64),
    Line(f64, f64),
    Cubic { c1: (f64, f64), c2: (f64, f64), to: (f64, f64) },
}

/// Top corner radius and ear size `dock` of the way (0..=1) from floating to docked, for a
/// body whose rounded corners are `r`: the top corners straighten first, then the ears grow,
/// so the two never overlap.
pub fn dock_corners(r: f64, dock: f64) -> (f64, f64) {
    let d = dock.clamp(0.0, 1.0);
    if d < 0.5 { (r * (1.0 - 2.0 * d), 0.0) } else { (0.0, EAR * (2.0 * d - 1.0)) }
}

/// The island's outline: a `w` × `h` body with bottom corners of radius `rb` and top corners
/// `rt`, or, when `ear` > 0, a square top that flares into concave fillets along the top
/// edge (a notch hanging from the top of the screen). Clockwise from the top left; closed.
pub fn outline(w: f64, h: f64, rt: f64, rb: f64, ear: f64) -> Vec<Seg> {
    const K: f64 = 0.552_284_75; // cubic handle for a quarter circle
    let max_r = (w / 2.0).min(h / 2.0).max(0.0);
    let rb = rb.clamp(0.0, max_r);
    let ear = ear.clamp(0.0, (h - rb).max(0.0));
    let rt = if ear > 0.0 { 0.0 } else { rt.clamp(0.0, max_r) };
    let mut v = Vec::with_capacity(10);
    if ear > 0.0 {
        v.push(Seg::Move(-ear, 0.0));
        v.push(Seg::Cubic { c1: (-ear + ear * K, 0.0), c2: (0.0, ear - ear * K), to: (0.0, ear) });
    } else {
        v.push(Seg::Move(0.0, rt));
    }
    v.push(Seg::Line(0.0, h - rb));
    v.push(Seg::Cubic { c1: (0.0, h - rb + rb * K), c2: (rb - rb * K, h), to: (rb, h) });
    v.push(Seg::Line(w - rb, h));
    v.push(Seg::Cubic { c1: (w - rb + rb * K, h), c2: (w, h - rb + rb * K), to: (w, h - rb) });
    if ear > 0.0 {
        v.push(Seg::Line(w, ear));
        v.push(Seg::Cubic { c1: (w, ear - ear * K), c2: (w + ear - ear * K, 0.0), to: (w + ear, 0.0) });
        v.push(Seg::Line(-ear, 0.0));
    } else {
        v.push(Seg::Line(w, rt));
        v.push(Seg::Cubic { c1: (w, rt - rt * K), c2: (w - rt + rt * K, 0.0), to: (w - rt, 0.0) });
        v.push(Seg::Line(rt, 0.0));
        v.push(Seg::Cubic { c1: (rt - rt * K, 0.0), c2: (0.0, rt - rt * K), to: (0.0, rt) });
    }
    v
}

/// Corner radius for a shape `h` tall: a full capsule up to 56 px, then 28 px.
pub fn corner_radius(h: f64) -> f64 {
    (h / 2.0).clamp(0.0, RADIUS_MAX)
}

/// A rectangle in global points (top-left origin, y down).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> f64 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
    pub fn contains(&self, p: (f64, f64)) -> bool {
        p.0 >= self.x && p.0 <= self.right() && p.1 >= self.y && p.1 <= self.bottom()
    }
}

/// Where the island rests on a display.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Anchor {
    TopLeft,
    /// Under the camera (the default, for eye contact).
    TopCenter,
    TopRight,
    /// Dropped elsewhere: its center x and top, relative to the display's usable area.
    Free { cx: f64, top: f64 },
}

impl Default for Anchor {
    fn default() -> Self {
        Anchor::TopCenter
    }
}

/// The island's center x and top y (global) for `anchor` and a shape of `size`, kept fully
/// inside `area` (the display's usable area: below the menu bar).
pub fn place(anchor: Anchor, size: (f64, f64), area: Rect) -> (f64, f64) {
    let (w, h) = size;
    let top = area.y + MARGIN;
    let (cx, y) = match anchor {
        Anchor::TopLeft => (area.x + MARGIN + w / 2.0, top),
        Anchor::TopCenter => (area.x + area.w / 2.0, top),
        Anchor::TopRight => (area.right() - MARGIN - w / 2.0, top),
        Anchor::Free { cx, top } => (area.x + cx, area.y + top),
    };
    clamp_on_screen((cx, y), (w, h), area)
}

/// Moves a center-x / top position so a `size` shape stays inside `area` (with the margin).
pub fn clamp_on_screen(pos: (f64, f64), size: (f64, f64), area: Rect) -> (f64, f64) {
    let (w, h) = size;
    let fit = |v: f64, lo: f64, hi: f64| if hi < lo { (lo + hi) / 2.0 } else { v.clamp(lo, hi) };
    let cx = fit(pos.0, area.x + MARGIN + w / 2.0, area.right() - MARGIN - w / 2.0);
    let top = fit(pos.1, area.y + MARGIN, area.bottom() - MARGIN - h);
    (cx, top)
}

/// The anchor for an island released at `pos` (center x, top) moving at `vel` (pt/s): the
/// nearest snap point within reach of where it's heading, or free where it was dropped.
pub fn choose_anchor(pos: (f64, f64), vel: (f64, f64), size: (f64, f64), area: Rect) -> Anchor {
    let ahead = (pos.0 + vel.0 * THROW, pos.1 + vel.1 * THROW);
    let snaps = [Anchor::TopLeft, Anchor::TopCenter, Anchor::TopRight];
    let best = snaps
        .into_iter()
        .map(|a| {
            let p = place(a, size, area);
            (a, ((p.0 - ahead.0).powi(2) + (p.1 - ahead.1).powi(2)).sqrt())
        })
        .min_by(|a, b| a.1.total_cmp(&b.1));
    match best {
        Some((a, d)) if d <= SNAP_RANGE => a,
        _ => {
            let (cx, top) = clamp_on_screen(pos, size, area);
            Anchor::Free { cx: cx - area.x, top: top - area.y }
        }
    }
}

/// Size of the island's window: room for the widest shape, the squash and the tooltips.
pub fn window_size() -> (f64, f64) {
    let squash = 1.0 + super::spring::MOTION.squash_max;
    ((WIDTH_MAX * squash + 2.0 * PAD).ceil(), (PROMPTER_H * squash + 2.0 * PAD + TIP_ROOM + DOCK_ROOM).ceil())
}

/// The window's frame for an island at `pos` (center x, top): centered on it, inside the
/// display `bounds` so it never spans two displays.
pub fn window_frame(pos: (f64, f64), bounds: Rect) -> Rect {
    let (w, h) = window_size();
    let fit = |v: f64, lo: f64, hi: f64| if hi < lo { lo } else { v.clamp(lo, hi) };
    let x = fit(pos.0 - w / 2.0, bounds.x, bounds.right() - w);
    let y = fit(pos.1 - PAD, bounds.y, bounds.bottom() - h);
    Rect::new(x.round(), y.round(), w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 0.0, y: 25.0, w: 1440.0, h: 875.0 };

    #[test]
    fn corner_radius_rule() {
        assert_eq!(corner_radius(COMPACT.1), COMPACT.1 / 2.0, "compact pill is a full capsule");
        assert_eq!(corner_radius(COUNTDOWN.1), 28.0, "the countdown is a circle");
        assert_eq!(corner_radius(PROMPTER_H), 28.0, "expanded is a rounded rectangle");
        assert_eq!(corner_radius(0.0), 0.0);
        assert_eq!(corner_radius(-4.0), 0.0);
        assert_eq!(corner_radius(50.0), 25.0);
    }

    fn end(s: &Seg) -> (f64, f64) {
        match *s {
            Seg::Move(x, y) | Seg::Line(x, y) => (x, y),
            Seg::Cubic { to, .. } => to,
        }
    }

    #[test]
    fn floating_outline_is_a_closed_rounded_rect() {
        let o = outline(148.0, 36.0, 18.0, 18.0, 0.0);
        assert_eq!(o.first(), Some(&Seg::Move(0.0, 18.0)));
        assert_eq!(end(o.last().unwrap()), (0.0, 18.0), "closes where it started");
        for s in &o {
            let (x, y) = end(s);
            assert!((0.0..=148.0).contains(&x) && (0.0..=36.0).contains(&y), "{s:?}");
        }
    }

    #[test]
    fn docked_outline_flares_into_ears_on_a_square_top() {
        let o = outline(148.0, 80.0, 18.0, 18.0, EAR);
        assert_eq!(o.first(), Some(&Seg::Move(-EAR, 0.0)), "starts at the left ear's tip");
        assert_eq!(end(&o[1]), (0.0, EAR), "the ear meets the side");
        assert!(o.iter().any(|s| end(s) == (148.0 + EAR, 0.0)), "the right ear's tip");
        assert_eq!(end(o.last().unwrap()), (-EAR, 0.0), "the top edge runs straight back");
        // Ears never longer than the side they meet.
        let tiny = outline(40.0, 20.0, 0.0, 18.0, 30.0);
        assert!(end(&tiny[1]).1 <= 20.0 - 10.0 + 1e-9);
    }

    #[test]
    fn docking_straightens_the_top_then_grows_ears() {
        assert_eq!(dock_corners(18.0, 0.0), (18.0, 0.0));
        assert_eq!(dock_corners(18.0, 0.25), (9.0, 0.0));
        assert_eq!(dock_corners(18.0, 0.5), (0.0, 0.0));
        assert_eq!(dock_corners(18.0, 1.0), (0.0, EAR));
        assert!(docks(Anchor::TopCenter) && !docks(Anchor::TopLeft) && !docks(Anchor::Free { cx: 0.0, top: 0.0 }));
    }

    #[test]
    fn default_is_top_center_under_the_camera() {
        let (cx, top) = place(Anchor::default(), COMPACT, AREA);
        assert_eq!(cx, 720.0);
        assert_eq!(top, 25.0 + MARGIN);
    }

    #[test]
    fn corners_grow_inward() {
        let (cx, _) = place(Anchor::TopLeft, (560.0, PROMPTER_H), AREA);
        assert_eq!(cx - 280.0, MARGIN, "left edge stays put while expanding");
        let (cx, _) = place(Anchor::TopRight, COMPACT, AREA);
        assert_eq!(cx + COMPACT.0 / 2.0, 1440.0 - MARGIN);
    }

    #[test]
    fn always_fully_on_screen() {
        for anchor in [Anchor::Free { cx: -500.0, top: 9000.0 }, Anchor::Free { cx: 1430.0, top: -40.0 }] {
            for size in [COMPACT, (800.0, PROMPTER_H)] {
                let (cx, top) = place(anchor, size, AREA);
                let r = Rect::new(cx - size.0 / 2.0, top, size.0, size.1);
                assert!(r.x >= AREA.x && r.right() <= AREA.right() && r.y >= AREA.y && r.bottom() <= AREA.bottom(), "{anchor:?} {size:?} -> {r:?}");
            }
        }
        // A second display to the left, with negative coordinates.
        let left = Rect::new(-1920.0, 0.0, 1920.0, 1080.0);
        let (cx, _) = place(Anchor::TopRight, (800.0, PROMPTER_H), left);
        assert!(cx + 400.0 <= 0.0);
    }

    #[test]
    fn snap_selection() {
        let size = COMPACT;
        // Dropped near the top left: snaps there.
        assert_eq!(choose_anchor((140.0, 60.0), (0.0, 0.0), size, AREA), Anchor::TopLeft);
        assert_eq!(choose_anchor((700.0, 50.0), (0.0, 0.0), size, AREA), Anchor::TopCenter);
        assert_eq!(choose_anchor((1300.0, 40.0), (0.0, 0.0), size, AREA), Anchor::TopRight);
        // Thrown toward the right from the middle: momentum carries it to the right snap.
        assert_eq!(choose_anchor((1100.0, 40.0), (2500.0, 0.0), size, AREA), Anchor::TopRight);
        // Dropped in the middle of the screen: stays free there.
        match choose_anchor((600.0, 500.0), (0.0, 0.0), size, AREA) {
            Anchor::Free { cx, top } => assert_eq!((cx, top), (600.0, 475.0)),
            a => panic!("{a:?}"),
        }
    }

    #[test]
    fn window_stays_on_its_display() {
        let bounds = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let (ww, wh) = window_size();
        let f = window_frame((80.0, 33.0), bounds);
        assert_eq!(f.x, 0.0);
        let f2 = window_frame((1400.0, 860.0), bounds);
        assert_eq!(f2.right(), 1440.0);
        assert_eq!(f2.bottom(), 900.0);
        assert_eq!((f.w, f.h), (ww, wh));
        // Room for the widest island with squash.
        assert!(ww >= WIDTH_MAX * 1.04 + 2.0 * PAD);
    }
}
