//! The island window. Each frame: read the feed from `Clipper`, advance the scroll by the
//! recording clock, choreograph the content, step the springs at 120 Hz and draw the
//! interpolated shape. Frames are requested only while something moves; idle, it's still.
//!
//! All decisions live in the pure modules (`machine`, `layout`, `spring`,
//! `teleprompter::scroll`); this file wires them to the window.

use super::layout::{self, Anchor, Rect};
use super::machine::{self, Event, Face, State};
use super::platform::platform;
use super::spring::{Drive, MOTION, Springs, squash};
use crate::Clipper;
use crate::hotkeys;
use crate::teleprompter::scroll::{Layout, Scroller};
use crate::teleprompter::{self, Align, Settings};
use crate::theme::{self as tk, island as is};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Entity, FontWeight, MouseButton, MouseDownEvent, ScrollEvent, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, px, rgb, size,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

// Spring channels.
const W: usize = 0;
const H: usize = 1;
const R: usize = 2;
const X: usize = 3;
const Y: usize = 4;
const OPACITY: usize = 5;
const SHADOW: usize = 6;
/// 0 floating, 1 hanging from the top edge of the screen (see `layout::docks`).
const DOCK: usize = 7;

/// Teleprompter content: side padding, the header row (time, script, line), the script under
/// it, and the controls at the bottom.
const TEXT_PAD: f64 = 28.0;
const HEADER: (f64, f64) = (12.0, 18.0);
const TEXT_TOP: f64 = 40.0;
const TEXT_H: f64 = 148.0;
const CONTROL: f32 = 44.0;
const CONTROLS_BOTTOM: f32 = 18.0;
const SPEED_W: f32 = 190.0;
/// The other lines' text size next to the line being read, and how far (in lines) it grows
/// into it.
const SIDE_SCALE: f64 = 0.82;
const GROW: f64 = 0.25;
/// A press that moves less than this is a click, not a drag.
const DRAG_SLOP: f64 = 4.0;
/// How long a control's ring shows after its hotkey.
const RING: Duration = Duration::from_millis(700);
/// Background checks (click-through, timer label, mic level) while idle.
const POLL: Duration = Duration::from_millis(33);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Shown while recording; the script follows the recording clock.
    Recording,
    /// The settings preview; the script follows wall time.
    Preview,
}

/// The teleprompter's control row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Play,
    Speed,
    Smaller,
    Larger,
    Collapse,
}

/// What the island reads from the app each frame.
pub struct Feed {
    /// Recorded time (stands still while paused).
    pub rec_secs: f64,
    /// Microphone being recorded (for the level indicator), and whether it's muted.
    pub mic: Option<String>,
    pub muted: bool,
    pub settings: Settings,
    /// The active script's name.
    pub name: String,
    /// Bumped whenever the active script's text changes.
    pub rev: u64,
    pub keys: hotkeys::Config,
}

/// What a press holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    Island,
    Speed,
}

/// A press on the island: the pointer's offset from the island position, and whether it has
/// moved far enough to be a drag.
#[derive(Clone, Copy, Debug)]
struct Press {
    held: Held,
    grab: (f64, f64),
    from: (f64, f64),
    moved: bool,
}

/// The display the island lives on.
#[derive(Clone, Copy, Debug)]
struct Screen {
    id: u32,
    /// Whole display, and the part below the menu bar.
    bounds: Rect,
    area: Rect,
}

pub struct Island {
    clipper: Entity<Clipper>,
    mode: Mode,
    state: State,
    /// The content drawn now (lags `state` while the shape morphs).
    shown: Face,
    springs: Springs<8>,
    born: Instant,
    last_frame: Option<Instant>,
    screen: Screen,
    anchor: Anchor,
    press: Option<Press>,
    /// Where the speed slider was last drawn (in the window).
    speed_at: Rc<Cell<gpui_kit::Bounds<gpui_kit::Pixels>>>,
    /// The window's frame and click-through as last set.
    frame: Option<Rect>,
    through: Option<bool>,
    /// The island's shape on screen, last frame (global).
    rect: Rect,
    scroller: Scroller,
    /// The laid-out script and the inputs it was made from.
    text: Option<(u64, Layout)>,
    meter: Option<crate::mic_settings::LevelMeter>,
    level: f32,
    /// A control lit by its hotkey, and when.
    ring: Option<(Control, Instant)>,
    /// What the timer label and countdown showed (redraw when they change).
    label_secs: u64,
    digit: Option<u8>,
    /// Script revision and settings at the last draw (redraw when they change).
    seen: Option<(u64, Settings)>,
    closing: bool,
}

/// Opens the island on `display` and applies `first` (Start or Preview). `script`: a script
/// is loaded.
pub fn open(clipper: Entity<Clipper>, mode: Mode, display: u32, first: Event, script: bool, start_scrolling: bool, cx: &mut App) -> Option<(AnyWindowHandle, Entity<Island>)> {
    let d = cx
        .displays()
        .into_iter()
        .find(|d| u64::from(d.id()) == display as u64)
        .or_else(|| cx.primary_display())?;
    let rect = |b: gpui_kit::Bounds<gpui_kit::Pixels>| {
        Rect::new(f32::from(b.origin.x) as f64, f32::from(b.origin.y) as f64, f32::from(b.size.width) as f64, f32::from(b.size.height) as f64)
    };
    let screen = Screen { id: u64::from(d.id()) as u32, bounds: rect(d.bounds()), area: rect(d.visible_bounds()) };
    let anchor = super::load_anchor(screen.id);
    // It appears as the pill and morphs from there.
    let start = layout::place(anchor, layout::COMPACT, screen.area);
    let frame = layout::window_frame(start, screen.bounds);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds::new(
            point(px(frame.x as f32), px(frame.y as f32)),
            size(px(frame.w as f32), px(frame.h as f32)),
        ))),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: Some(d.id()),
        window_background: WindowBackgroundAppearance::Transparent,
        // The island is never the active window; without this GPUI holds it to 30 fps.
        inactive_frame_interval: None,
        ..Default::default()
    };
    let capturable = cfg!(debug_assertions) && std::env::var_os("CLIPPER_BAR_CAPTURABLE").is_some();
    let (handle, entity) = gpui_kit::open_window(options, cx, move |window, cx| {
        platform().configure(window, capturable);
        platform().set_frame(window, frame);
        platform().set_click_through(window, true);
        let entity = cx.new(|_| {
            let (w, h) = layout::COMPACT;
            let mut springs = Springs::new([w, h, layout::corner_radius(h), start.0, start.1, 0.0, 0.0, if layout::docks(anchor) { 1.0 } else { 0.0 }], Drive::Spring(MOTION.spring), &MOTION);
            springs.jump(SHADOW, 0.6);
            Island {
                clipper,
                mode,
                state: machine::next(State::Hidden, first, script, 0.0),
                shown: Face::None,
                springs,
                born: Instant::now(),
                last_frame: None,
                screen,
                anchor,
                press: None,
                speed_at: Rc::default(),
                frame: Some(frame),
                through: Some(true),
                rect: Rect::new(start.0 - w / 2.0, start.1, w, h),
                scroller: Scroller::new(start_scrolling),
                text: None,
                meter: None,
                level: 0.0,
                ring: None,
                label_secs: 0,
                digit: None,
                seen: None,
                closing: false,
            }
        });
        let weak = entity.downgrade();
        window
            .spawn(cx, async move |cx| {
                loop {
                    cx.background_executor().timer(POLL).await;
                    let Some(e) = weak.upgrade() else { break };
                    if cx.update(|window, cx| e.update(cx, |i, cx| i.poll(window, cx))).is_err() {
                        break;
                    }
                }
            })
            .detach();
        entity
    })
    .ok()?;
    crate::selector::clear_root(handle, cx);
    Some((handle, entity))
}

impl Island {
    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// Seconds on the island's own clock.
    fn now(&self) -> f64 {
        self.born.elapsed().as_secs_f64()
    }

    fn has_script(&self, cx: &App) -> bool {
        self.clipper.read(cx).prompter_script().is_some()
    }

    /// Applies an event. `script`: a script is loaded. (Callers inside `Clipper::update`
    /// pass it in: reading `Clipper` from there would re-enter it.)
    pub fn send(&mut self, event: Event, script: bool, cx: &mut Context<Self>) {
        let next = machine::next(self.state, event, script, self.now());
        if next == self.state {
            return;
        }
        if matches!(self.state, State::Countdown { .. }) && event == Event::Go {
            // "Go": the script starts at its first word with the recording.
            self.scroller.restart();
        }
        self.state = next;
        self.last_frame = None;
        cx.notify();
    }

    /// The recording ended: `saved` shows "Saved" first; otherwise (an error) it just leaves.
    pub fn end(&mut self, saved: bool, cx: &mut Context<Self>) {
        let ended = matches!(self.state, State::Ended { .. });
        self.send(if saved { Event::Stop } else if ended { return } else { Event::Hide }, false, cx);
    }

    /// A teleprompter hotkey, from `Clipper` (which already applied speed changes): run it
    /// and light its control. `script` and `wpm` come from the caller.
    pub fn hotkey(&mut self, action: hotkeys::Action, script: bool, wpm: f64, cx: &mut Context<Self>) {
        use hotkeys::Action as A;
        match action {
            A::IslandToggle => self.send(Event::Toggle, script, cx),
            A::ScrollToggle => {
                self.scroller.toggle();
                self.ring = Some((Control::Play, Instant::now()));
            }
            A::Faster | A::Slower => self.ring = Some((Control::Speed, Instant::now())),
            A::Rewind => self.scroller.rewind(teleprompter::scroll::REWIND_SECS, wpm),
            A::Restart => self.scroller.restart(),
            _ => {}
        }
        self.last_frame = None;
        cx.notify();
    }

    /// A control clicked on the island.
    fn control(&mut self, c: Control, cx: &mut Context<Self>) {
        match c {
            Control::Play => self.scroller.toggle(),
            // Dragged, not clicked (see `Held::Speed`).
            Control::Speed => {}
            Control::Smaller => self.clipper.update(cx, |p, cx| p.prompter_text_step(-1, cx)),
            Control::Larger => self.clipper.update(cx, |p, cx| p.prompter_text_step(1, cx)),
            Control::Collapse => {
                let script = self.has_script(cx);
                self.send(Event::Collapse, script, cx)
            }
        }
        self.last_frame = None;
        cx.notify();
    }

    /// The display's position was reset in settings.
    pub fn reset_position(&mut self, cx: &mut Context<Self>) {
        self.anchor = Anchor::default();
        cx.notify();
    }

    /// Runs every `POLL` without drawing: click-through, drag release, and a redraw when the
    /// timer, countdown, mic level or a ring changes.
    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_through(window);
        let feed = self.clipper.read(cx).island_feed(cx);
        let mut dirty = self.press.is_some() && !platform().left_button_down();
        if self.seen.as_ref().is_none_or(|(rev, s)| *rev != feed.rev || *s != feed.settings) {
            dirty = true;
        }
        let secs = self.clock_secs(&feed) as u64;
        if secs != self.label_secs {
            dirty = true;
        }
        let digit = machine::countdown_digit(self.state, self.now());
        if digit != self.digit {
            dirty = true;
        }
        if machine::due(self.state, self.now()).is_some() {
            dirty = true;
        }
        if self.ring.is_some_and(|(_, at)| at.elapsed() > RING) {
            self.ring = None;
            dirty = true;
        }
        // Mic level, while recording with an unmuted mic.
        let mic = feed.mic.as_ref().filter(|_| self.mode == Mode::Recording && !feed.muted && !matches!(self.state, State::Ended { .. } | State::Hidden));
        match (mic, &self.meter) {
            (Some(m), None) => self.meter = Some(crate::mic_settings::LevelMeter::start(m)),
            (None, Some(_)) => {
                self.meter = None;
                self.level = 0.0;
                dirty = true;
            }
            _ => {}
        }
        if let Some(m) = &self.meter {
            let next = m.peak().max(self.level * 0.8);
            if (next - self.level).abs() > 0.03 && self.shown == Face::Compact {
                dirty = true;
            }
            self.level = next;
        }
        if dirty {
            cx.notify();
        }
    }

    fn clock_secs(&self, feed: &Feed) -> f64 {
        match self.mode {
            Mode::Recording => feed.rec_secs,
            Mode::Preview => self.now(),
        }
    }

    /// Clicks reach the island only over its shape (or during a drag).
    fn update_through(&mut self, window: &Window) {
        let hit = self.press.is_some() || {
            let r = self.rect;
            Rect::new(r.x - 2.0, r.y - 2.0, r.w + 4.0, r.h + 4.0).contains(platform().cursor())
        };
        let through = !hit || self.closing;
        if self.through != Some(through) {
            platform().set_click_through(window, through);
            self.through = Some(through);
        }
    }

    /// Lays the script out with the island's font, size and width (only when one changes).
    fn ensure_layout(&mut self, feed: &Feed, window: &Window, cx: &App) {
        let s = &feed.settings;
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (feed.rev, s.text_size.to_bits(), s.width.to_bits()).hash(&mut h);
            h.finish()
        };
        if self.text.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        let Some(text) = self.clipper.read(cx).prompter_script().map(str::to_string) else {
            self.text = None;
            return;
        };
        let size = s.text_size as f64;
        let line_h = (size * teleprompter::LINE_HEIGHT as f64).round();
        let wrap_w = s.width.clamp(layout::WIDTH_MIN, layout::WIDTH_MAX) - 2.0 * TEXT_PAD;
        let mut font = gpui::font(tk::font());
        // The line being read is the widest: semibold, at full size.
        font.weight = FontWeight::SEMIBOLD;
        let mut wrapper = window.text_system().line_wrapper(font, px(size as f32));
        let laid = Layout::wrap(&text, line_h, |para| {
            wrapper
                .wrap_line(&[gpui::LineFragment::text(para)], px(wrap_w as f32), gpui::IndentAdjustment::NoIndent)
                .map(|b| b.ix)
                .collect()
        });
        self.text = Some((key, laid));
    }

    /// Ends a press: a drag settles to its snap point (or stays free), a click on the pill
    /// expands it.
    fn release(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.press.take() else { return };
        if p.moved {
            let pos = (self.springs.s[X].pos, self.springs.s[Y].pos);
            let vel = (self.springs.s[X].vel, self.springs.s[Y].vel);
            let size = (self.springs.s[W].target, self.springs.s[H].target);
            self.anchor = layout::choose_anchor(pos, vel, size, self.screen.area);
            super::save_anchor(self.screen.id, self.anchor);
        } else if self.shown == Face::Compact {
            let script = self.has_script(cx);
            self.send(Event::Expand, script, cx);
        }
        self.last_frame = None;
        cx.notify();
    }

    fn set_drives(&mut self, reduced: bool) {
        let dragging = self.press.is_some_and(|p| p.moved);
        for i in [W, H, R, X, Y, OPACITY, SHADOW, DOCK] {
            self.springs.drive[i] = match (reduced, i) {
                (true, OPACITY) => Drive::Linear(2.0 / MOTION.fade),
                (true, _) => Drive::Snap,
                (false, X | Y) if dragging => Drive::Spring(MOTION.drag),
                _ => Drive::Spring(MOTION.spring),
            };
        }
    }
}

impl Render for Island {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let dt = self.last_frame.map_or(0.0, |l| now.duration_since(l).as_secs_f64());
        self.last_frame = Some(now);
        let t = self.now();
        let mut feed = self.clipper.read(cx).island_feed(cx);

        if let Some(e) = machine::due(self.state, t) {
            self.send(e, false, cx);
        }
        // Drag: follow the pointer; release when the button is up.
        if let Some(mut p) = self.press {
            if !platform().left_button_down() {
                self.release(cx);
            } else {
                let c = platform().cursor();
                if p.held == Held::Speed {
                    let x = px((c.0 - self.frame.map_or(0.0, |f| f.x)) as f32);
                    let f = crate::ui::slider_fraction(self.speed_at.get(), x);
                    self.clipper.update(cx, |p, cx| p.set_prompter_speed(f, cx));
                    feed = self.clipper.read(cx).island_feed(cx);
                } else if !p.moved && ((c.0 - p.from.0).powi(2) + (c.1 - p.from.1).powi(2)).sqrt() > DRAG_SLOP {
                    p.moved = true;
                }
                self.press = Some(p);
            }
        }

        let s = feed.settings.clone();
        self.ensure_layout(&feed, window, cx);
        // The script was cleared while expanded: back to the pill.
        if self.text.is_none() && machine::face(self.state) == Face::Prompter {
            self.send(Event::Collapse, false, cx);
        }
        self.seen = Some((feed.rev, s.clone()));

        // Scroll by the recording clock (wall time in the preview).
        let clock = self.clock_secs(&feed);
        let moving = match &self.text {
            Some((_, l)) => self.scroller.update(clock, s.wpm, l),
            None => false,
        };

        let reduced = tk::reduce_motion();
        self.set_drives(reduced);
        let beat = machine::choreograph(self.shown, machine::face(self.state), self.springs.s[OPACITY].pos, self.springs.s[W].pos, s.width, &MOTION);
        self.shown = beat.shown;
        let (tw, th) = machine::shape(beat.shape, s.width);
        let target = match self.press {
            Some(p) if p.moved => {
                let c = platform().cursor();
                layout::clamp_on_screen((c.0 - p.grab.0, c.1 - p.grab.1), (tw, th), self.screen.area)
            }
            _ => layout::place(self.anchor, (tw, th), self.screen.area),
        };
        let shadow = match beat.shape {
            Face::None => 0.0,
            Face::Prompter => 1.0,
            _ => 0.6,
        };
        let dragging = self.press.is_some_and(|p| p.moved);
        let dock = if layout::docks(self.anchor) && !dragging { 1.0 } else { 0.0 };
        for (i, v) in [(W, tw), (H, th), (R, layout::corner_radius(th)), (X, target.0), (Y, target.1), (OPACITY, beat.opacity), (SHADOW, shadow), (DOCK, dock)] {
            self.springs.set_target(i, v);
        }
        self.springs.advance(dt);

        // Interpolated values to draw.
        let w = self.springs.value(W).max(0.0);
        let h = self.springs.value(H).max(0.0);
        let sq = if reduced { 1.0 } else { squash(self.springs.s[W].vel, &MOTION) };
        let hd = h * sq;
        let r = self.springs.value(R).clamp(0.0, (hd / 2.0).min(layout::RADIUS_MAX));
        let (cx_, top) = (self.springs.value(X), self.springs.value(Y));
        let op = self.springs.value(OPACITY).clamp(0.0, 1.0) as f32;
        let shadow = self.springs.value(SHADOW).clamp(0.0, 1.0) as f32;
        // Docked, the body grows up to the top of the screen (over the menu bar) and its top
        // corners turn into ears; the content stays where it was.
        let dock = self.springs.value(DOCK).clamp(0.0, 1.0);
        let lift = (top - self.screen.bounds.y).max(0.0) * dock;
        let (rt, ear) = layout::dock_corners(r, dock);
        let body_top = top - lift;
        let body_h = hd + lift;
        self.rect = Rect::new(cx_ - w / 2.0, body_top, w, body_h);

        // Keep the window around the island (inside its display).
        let frame = layout::window_frame((cx_, body_top), self.screen.bounds);
        if self.frame != Some(frame) {
            platform().set_frame(window, frame);
            self.frame = Some(frame);
        }
        self.update_through(window);

        // Settled only when the choreography has nothing left to do either (a swap or a
        // reveal waits on the frame after the shape arrives).
        let again = machine::choreograph(self.shown, machine::face(self.state), self.springs.s[OPACITY].pos, self.springs.s[W].pos, s.width, &MOTION);
        let settled = self.springs.settled(0.05) && again == beat;
        if self.state == State::Hidden && self.shown == Face::None && (settled || w < 1.0) && !self.closing {
            self.closing = true;
            let me = cx.entity().entity_id();
            self.clipper.update(cx, |c, _| c.island_closed(me));
            window.defer(cx, |window, _| close_window(window));
        }
        let scrolling = moving && self.shown == Face::Prompter;
        if !self.closing && (!settled || scrolling || self.press.is_some_and(|p| p.moved || p.held == Held::Speed)) {
            window.request_animation_frame();
        }

        // Dev: one line per frame, to check the motion without looking (CLIPPER_ISLAND_TRACE=1).
        #[cfg(debug_assertions)]
        if std::env::var_os("CLIPPER_ISLAND_TRACE").is_some() {
            eprintln!(
                "island t={t:.4} dt={dt:.4} state={:?} shown={:?} w={w:.1} h={hd:.1} r={r:.1} dock={dock:.2} x={cx_:.1} y={top:.1} op={op:.2} words={:.2} settled={settled}",
                self.state, self.shown, self.scroller.words
            );
        }
        self.label_secs = self.clock_secs(&feed) as u64;
        self.digit = machine::countdown_digit(self.state, t);
        let content = self.content(&feed, cx).opacity(op);
        // Content is laid out at its final size, centered, and clipped by the moving shape.
        let (cw, ch) = machine::shape(self.shown, s.width);
        let ox = (cx_ - w / 2.0 - frame.x) as f32;
        let oy = (body_top - frame.y) as f32;
        let (wf, hf) = (w as f32, body_h as f32);
        let line = tk::alpha(is::LINE, (wf / 40.0).clamp(0.0, 1.0));
        let segs = layout::outline(w, body_h, rt, r, ear);
        // The shape: a filled path (the ears are concave, beyond what a rounded div draws)
        // with a hairline, over a shadow cast by the body.
        let shape = gpui_kit::canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                if wf < 1.0 {
                    return;
                }
                let at = |(x, y): (f64, f64)| point(b.origin.x + px(ox + x as f32), b.origin.y + px(oy + y as f32));
                // Docked, the stroke leaves out the top edge (it's the edge of the screen).
                let build = |mut pb: gpui_kit::PathBuilder, open_top: bool| {
                    let n = if open_top { segs.len() - 1 } else { segs.len() };
                    for s in &segs[..n] {
                        match *s {
                            layout::Seg::Move(x, y) => pb.move_to(at((x, y))),
                            layout::Seg::Line(x, y) => pb.line_to(at((x, y))),
                            layout::Seg::Cubic { c1, c2, to } => pb.cubic_bezier_to(at(to), at(c1), at(c2)),
                        }
                    }
                    if !open_top {
                        pb.close();
                    }
                    pb.build().ok()
                };
                if let Some(p) = build(gpui_kit::PathBuilder::fill(), false) {
                    window.paint_path(p, rgb(island_bg()));
                }
                if let Some(p) = build(gpui_kit::PathBuilder::stroke(px(1.)), ear > 0.0) {
                    window.paint_path(p, line);
                }
            },
        )
        .absolute()
        .size_full();
        let rb = r as f32;
        let rtf = rt as f32;
        div()
            .size_full()
            .relative()
            .when(shadow > 0.01 && w > 1.0, |d| {
                d.child(
                    div().absolute().left(px(ox)).top(px(oy)).w(px(wf)).h(px(hf)).rounded_b(px(rb)).rounded_t(px(rtf)).shadow(vec![
                        gpui_kit::BoxShadow { color: tk::scrim(is::SHADOW * shadow), offset: point(px(0.), px(8.)), blur_radius: px(18.), spread_radius: px(-4.), inset: false },
                        gpui_kit::BoxShadow { color: tk::scrim(0.25 * shadow), offset: point(px(0.), px(1.)), blur_radius: px(3.), spread_radius: px(0.), inset: false },
                    ]),
                )
            })
            .child(shape)
            .child(
            div()
                .id("island")
                .absolute()
                .left(px(ox))
                .top(px(oy))
                .w(px(wf))
                .h(px(hf))
                .rounded_b(px(rb))
                .rounded_t(px(rtf))
                .overflow_hidden()
                .cursor(if self.press.is_some_and(|p| p.moved) { gpui_kit::CursorStyle::ClosedHand } else { gpui_kit::CursorStyle::Arrow })
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    let c = platform().cursor();
                    let pos = (this.springs.s[X].pos, this.springs.s[Y].pos);
                    this.press = Some(Press { held: Held::Island, grab: (c.0 - pos.0, c.1 - pos.1), from: c, moved: false });
                    this.last_frame = None;
                    cx.notify();
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.release(cx)))
                .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                    if this.shown != Face::Prompter {
                        return;
                    }
                    let Some((_, l)) = &this.text else { return };
                    let dy = f32::from(ev.delta.pixel_delta(px(l.line_h as f32)).y) as f64;
                    this.scroller.nudge(-dy, l);
                    cx.notify();
                }))
                .child(
                    div()
                        .absolute()
                        .left(px(((w - cw) / 2.0) as f32))
                        .top(px((lift + (hd - ch) / 2.0) as f32))
                        .w(px(cw as f32))
                        .h(px(ch as f32))
                        .child(content),
                ),
        )
    }
}

impl Island {
    fn content(&self, feed: &Feed, cx: &mut Context<Self>) -> gpui_kit::Div {
        let base = div().size_full().font_family(tk::font()).text_color(rgb(is::TEXT));
        match self.shown {
            Face::None => base,
            Face::Countdown => base.flex().items_center().justify_center().child(
                div()
                    .text_size(px(tk::T32))
                    .font_weight(FontWeight::BOLD)
                    .font_features(crate::ui::tnum())
                    .child(self.digit.unwrap_or(1).to_string()),
            ),
            Face::Saved => base
                .flex()
                .items_center()
                .justify_center()
                .gap(px(tk::S2 + 2.0))
                .child(
                    div()
                        .size(px(20.))
                        .flex_none()
                        .rounded_full()
                        .bg(rgb(is::ACCENT))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::editor::icons::check().size(px(12.)).text_color(rgb(is::ON_ACCENT))),
                )
                .child(div().text_size(px(tk::T13)).font_weight(FontWeight::SEMIBOLD).child("Saved")),
            Face::Compact => base.child(self.compact(feed)),
            Face::Prompter => base.child(self.prompter(feed, cx)),
        }
    }

    /// The recording dot (two bars while paused) and the time.
    fn clock(&self, size: f32) -> gpui_kit::Div {
        let paused = matches!(self.state, State::Paused { .. });
        let secs = self.label_secs;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(tk::S2 + 2.0))
            .child(if paused { pause_glyph(is::TEXT_DIM) } else { div().size(px(8.)).rounded_full().bg(rgb(tk::DARK.rec)) })
            .child(
                div()
                    .text_size(px(size))
                    .font_weight(FontWeight::SEMIBOLD)
                    .font_features(crate::ui::tnum())
                    .text_color(rgb(if paused { is::TEXT_DIM } else { is::TEXT }))
                    .child(format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)),
            )
    }

    /// Three bars that rise with the input level (nothing without a microphone).
    fn level_bars(&self, feed: &Feed) -> Option<gpui_kit::Div> {
        feed.mic.as_ref()?;
        let level = if feed.muted { 0.0 } else { self.level };
        let bars = [0.6f32, 1.0, 0.75].map(|k| {
            let h = 3.0 + 11.0 * (level * k).clamp(0.0, 1.0);
            div().w(px(3.)).h(px(h)).rounded_full().bg(rgb(if feed.muted { is::PRESSED } else { is::TEXT_DIM }))
        });
        Some(div().h(px(14.)).flex().flex_none().items_center().gap(px(2.)).children(bars))
    }

    fn compact(&self, feed: &Feed) -> gpui_kit::Div {
        div()
            .size_full()
            .px(px(tk::S4))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(tk::S2 + 2.0))
            .child(self.clock(tk::T13))
            .when(!feed.name.is_empty(), |d| d.child(div().min_w_0().truncate().text_size(px(tk::T12)).text_color(rgb(is::TEXT_DIM)).child(feed.name.clone())))
            .children(self.level_bars(feed))
    }

    fn prompter(&self, feed: &Feed, cx: &mut Context<Self>) -> gpui_kit::Div {
        let s = &feed.settings;
        let width = s.width.clamp(layout::WIDTH_MIN, layout::WIDTH_MAX);
        let paused = matches!(self.state, State::Paused { .. });
        let mut area = div().absolute().left_0().top(px(TEXT_TOP as f32)).w(px(width as f32)).h(px(TEXT_H as f32)).overflow_hidden();
        let mut place = String::new();
        if let Some((_, l)) = &self.text {
            let pos = l.px_at(self.scroller.words);
            let lh = l.line_h;
            // Whole lines over the one being read, which never sits below the middle.
            let reading_y = ((TEXT_H / 3.0 / lh).round() * lh).min((TEXT_H - lh) / 2.0).max(0.0);
            let current = l.reading_line(self.scroller.words);
            let first = (((pos - reading_y) / lh).floor() - 1.0).max(0.0) as usize;
            let last = (((pos - reading_y + TEXT_H) / lh).ceil() + 1.0).max(0.0) as usize;
            for i in first..last.min(l.lines.len()) {
                let y = reading_y + i as f64 * lh - pos;
                // 1 while it's the line being read, easing to 0 a quarter line either side.
                let past = (reading_y - y) / lh;
                let k = (1.0 - (-past).max(past - 1.0).max(0.0) / GROW).clamp(0.0, 1.0);
                let size = s.text_size as f64 * (SIDE_SCALE + (1.0 - SIDE_SCALE) * k);
                let (color, alpha) = match () {
                    _ if paused => (is::TEXT_DIM, 1.0),
                    _ if i == current => (is::TEXT, 1.0),
                    // Already read: fainter than what comes next.
                    _ if i < current => (is::TEXT, s.dim * 0.7),
                    _ => (is::TEXT, s.dim),
                };
                area = area.child(
                    div()
                        .absolute()
                        .top(px(y as f32))
                        .left(px(TEXT_PAD as f32))
                        .right(px(TEXT_PAD as f32))
                        .h(px(lh as f32))
                        .whitespace_nowrap()
                        // Half-pixel steps: every size is rasterized once.
                        .text_size(px(((size * 2.0).round() / 2.0) as f32))
                        .line_height(px(lh as f32))
                        .font_weight(if i == current { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                        .text_color(tk::alpha(color, alpha))
                        .when(s.align == Align::Center, |d| d.text_center())
                        .child(l.lines[i].text.clone()),
                );
            }
            if self.scroller.at_end(l) {
                area = area.child(
                    div()
                        .absolute()
                        .top(px((reading_y + l.height() - pos) as f32))
                        .left(px(TEXT_PAD as f32))
                        .right(px(TEXT_PAD as f32))
                        .text_size(px(tk::T14))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(is::TEXT_DIM))
                        .when(s.align == Align::Center, |d| d.text_center())
                        .child("End of script"),
                );
            }
            // Blank lines between paragraphs don't count.
            let spoken = |n: usize| l.lines[..n].iter().filter(|x| !x.text.trim().is_empty()).count();
            place = format!("Line {} of {}", spoken((current + 1).min(l.lines.len())).max(1), spoken(l.lines.len()).max(1));
        }
        let header = div()
            .absolute()
            .left(px(TEXT_PAD as f32))
            .right(px(TEXT_PAD as f32))
            .top(px(HEADER.0 as f32))
            .h(px(HEADER.1 as f32))
            .flex()
            .items_center()
            .gap(px(tk::S2 + 2.0))
            .text_size(px(tk::T12))
            .text_color(rgb(is::TEXT_DIM))
            .child(self.clock(tk::T12))
            .child(div().flex_1().min_w_0().truncate().child(if feed.name.is_empty() { String::new() } else { format!("· {}", feed.name) }))
            .children(self.level_bars(feed))
            .child(div().flex_none().font_features(crate::ui::tnum()).child(place));
        let k = &feed.keys;
        let tip = |what: &str, key: hotkeys::Hotkey| format!("{what}  {}", key.label());
        let playing = self.scroller.playing;
        let controls = div()
            .absolute()
            .left_0()
            .bottom(px(CONTROLS_BOTTOM))
            .w(px(width as f32))
            .h(px(CONTROL))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(tk::S1 + 2.0))
            .child(self.button(Control::Smaller, crate::editor::icons::text_smaller(), "Text smaller".to_string(), cx))
            .child(self.button(Control::Play, if playing { crate::editor::icons::pause() } else { crate::editor::icons::play_solid() }, tip(if playing { "Pause scrolling" } else { "Play scrolling" }, k.scroll), cx))
            .child(self.button(Control::Larger, crate::editor::icons::text_larger(), "Text larger".to_string(), cx))
            .child(div().w(px(1.)).h(px(24.)).mx(px(tk::S1 + 2.0)).bg(rgb(is::LINE)))
            .child(self.speed(feed, width as f32, cx))
            .child(self.button(Control::Collapse, crate::editor::icons::chevron_up(), tip("Collapse", k.island), cx));
        div().relative().size_full().child(area).child(header).child(controls)
    }

    /// The scroll speed: drag anywhere on it, or use its hotkeys.
    fn speed(&self, feed: &Feed, width: f32, cx: &mut Context<Self>) -> gpui_kit::Stateful<gpui_kit::Div> {
        use crate::teleprompter::scroll::{WPM_MAX, WPM_MIN};
        let wpm = feed.settings.wpm;
        // Narrower on a narrow island: four buttons, the divider and the gaps take the rest.
        let w = SPEED_W.min(width - 4.0 * CONTROL - 80.0);
        let held = self.press.is_some_and(|p| p.held == Held::Speed);
        let at = self.speed_at.clone();
        let tip = format!("Slower  {}   Faster  {}", feed.keys.slower.label(), feed.keys.faster.label());
        crate::ui::slider_sized((w, CONTROL), "island-speed", "Speed", format!("{wpm:.0} wpm"), ((wpm - WPM_MIN) / (WPM_MAX - WPM_MIN)) as f32, held, move |b| at.set(b))
            .flex_none()
            .bg(rgb(is::HOVER))
            .when(self.lit(Control::Speed), |d| d.border_2().border_color(rgb(is::ACCENT)))
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, cx| {
                // Not the island's drag.
                cx.stop_propagation();
                this.press = Some(Press { held: Held::Speed, grab: (0.0, 0.0), from: platform().cursor(), moved: false });
                this.last_frame = None;
                cx.notify();
            }))
    }

    /// Lit by its hotkey just now.
    fn lit(&self, c: Control) -> bool {
        self.ring.is_some_and(|(r, at)| r == c && at.elapsed() < RING)
    }

    fn button(&self, c: Control, icon: gpui_kit::component::Icon, tip: String, cx: &mut Context<Self>) -> gpui_kit::Stateful<gpui_kit::Div> {
        let main = c == Control::Play;
        let (fill, hover, ink) = if main { (is::ACCENT, tk::DARK.accent_soft, is::ON_ACCENT) } else { (is::HOVER, is::PRESSED, is::TEXT) };
        div()
            .id(("island-control", c as usize))
            .size(px(CONTROL))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(rgb(fill))
            .hover(|d| d.bg(rgb(hover)))
            .active(|d| d.bg(rgb(hover)))
            .border_2()
            .border_color(if self.lit(c) { rgb(is::TEXT).into() } else { gpui_kit::transparent_black() })
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.control(c, cx)))
            .child(icon.size(px(tk::ICON)).text_color(rgb(ink)))
    }
}

/// Closes an island window (after giving GPUI its own window class back).
pub fn close_window(window: &mut Window) {
    platform().release(window);
    window.remove_window();
}

/// The island's fill. Debug builds paint it pure green with `CLIPPER_ISLAND_PROBE=1`, so the
/// capture test can look for its pixels in a recording.
fn island_bg() -> u32 {
    if cfg!(debug_assertions) && std::env::var_os("CLIPPER_ISLAND_PROBE").is_some() { 0x00ff00 } else { is::BG }
}

/// Two short bars.
fn pause_glyph(color: u32) -> gpui_kit::Div {
    div().flex().gap(px(2.)).children([0, 1].map(|_| div().w(px(3.)).h(px(10.)).rounded_full().bg(rgb(color))))
}
