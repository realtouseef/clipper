//! Every animation in the app's windows, after Emil Kowalski's rules
//! (github.com/emilkowalski/skills). The recording island has springs of its own.
//!
//! Before adding one, in this order:
//! 1. How often is it seen? A hundred times a day (pages, tools, anything on a shortcut): no
//!    motion. Tens of times (hover): barely there. Now and then (menus, toasts): the ones here.
//! 2. What is it for? Feedback, where something came from, a change of state, or a change that
//!    would jar. "It looks nice" isn't one.
//! 3. Out comes fast and settles (`ease_out`); what moves across the screen eases both ways
//!    (`ease_in_out`); never a slow start. Under 300 ms, but for the welcome page.
//!
//! GPUI can't scale an element, so nothing grows from 0.95 as it would on the web: things come a
//! few points out of what opened them instead. Offsets don't move the layout around them.
//! With Reduce motion on, the fades stay and the movement goes.

use crate::theme as tk;
use gpui_kit::base::{Interpolate, Transition, transition};
use gpui_kit::prelude::*;
use gpui_kit::{App, Bounds, Div, ElementId, Pixels, Window, px};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Fast out, long settle: for what comes in or leaves.
pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(4)
}

/// Gathers pace, then brakes: for what moves from one place on screen to another.
pub fn ease_in_out(t: f32) -> f32 {
    gpui_kit::base::animation::cubic_bezier(0.77, 0.0, 0.175, 1.0)(t)
}

/// `ms` as a duration. CLIPPER_SLOW_MOTION=<times> stretches every one in debug builds, to look
/// at a movement frame by frame.
fn lasting(ms: u64) -> Duration {
    #[cfg(debug_assertions)]
    {
        static SLOW: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
        let by = *SLOW.get_or_init(|| std::env::var("CLIPPER_SLOW_MOTION").ok().and_then(|v| v.parse().ok()).filter(|v| *v >= 1.0).unwrap_or(1.0));
        Duration::from_millis(ms).mul_f32(by)
    }
    #[cfg(not(debug_assertions))]
    Duration::from_millis(ms)
}

/// How far along something is that started `elapsed` ago and takes `ms`, 0 to 1.
fn part(elapsed: Duration, ms: u64) -> f32 {
    (elapsed.as_secs_f32() / lasting(ms).as_secs_f32().max(1e-3)).min(1.0)
}

// ---------- coming in ----------

/// How something comes in: from `from` points away (x, y), fading.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Entrance {
    from: (f32, f32),
    ms: u64,
    delay: u64,
    /// Opened with the keyboard, it's just there: a shortcut should never wait for a show.
    by_hand: bool,
}

/// A menu or popover under the button that opened it.
pub const DROP: Entrance = Entrance { from: (0.0, -tk::SHIFT), ms: tk::PANEL_MS, delay: 0, by_hand: true };
/// A popover at the right of its button.
pub const ASIDE: Entrance = Entrance { from: (-tk::SHIFT, 0.0), ..DROP };
/// A dialog, or a bar at the bottom of the page: up, and into place.
pub const LIFT: Entrance = Entrance { from: (0.0, tk::RISE), ..DROP };
/// What dims the page under a dialog, together with it.
pub const DIM: Entrance = Entrance { from: (0.0, 0.0), ..DROP };
/// A card that arrives by itself: a screenshot just taken, an export that's done.
pub const ARRIVE: Entrance = Entrance { from: (0.0, tk::RISE), ms: tk::CARD_MS, delay: 0, by_hand: false };

/// The welcome page, seen once: its words rise one after the other, each a little less than
/// the one before. The gaps shrink, so it reads as one wave and not a queue.
pub fn welcome_words(i: usize) -> Entrance {
    let (delay, rise) = [(0, 12.0), (90, 8.0), (160, 6.0)][i.min(2)];
    Entrance { from: (0.0, rise), ms: tk::WELCOME_MS, delay, by_hand: false }
}

/// The welcome page's tiles come from the side their row scrolls from.
pub fn welcome_tile(i: usize) -> Entrance {
    Entrance { from: (16.0, 0.0), ms: tk::WELCOME_MS, delay: [120, 190, 240][i.min(2)], by_hand: false }
}

/// Where something is on its way in.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Step {
    opacity: f32,
    x: f32,
    y: f32,
    done: bool,
}

impl Entrance {
    fn at(self, elapsed: Duration, reduce: bool) -> Step {
        let (from, ms, delay) = if reduce { ((0.0, 0.0), self.ms.min(tk::HOVER_MS), 0) } else { (self.from, self.ms, self.delay) };
        let p = part(elapsed.saturating_sub(lasting(delay)), ms);
        let t = ease_out(p);
        Step { opacity: t, x: from.0 * (1.0 - t), y: from.1 * (1.0 - t), done: p >= 1.0 }
    }
}

/// Draws `el` at `s`. An element's shadow shows through it while it's faint (GPUI fades each
/// shape, not the group), so the shadow comes in later than the rest.
fn place<E: Styled>(mut el: E, s: Step) -> E {
    let style = el.style();
    style.opacity = Some(style.opacity.unwrap_or(1.0) * s.opacity);
    for shadow in style.box_shadow.iter_mut().flatten() {
        shadow.color.a *= s.opacity * s.opacity;
    }
    el.relative().left(px(s.x)).top(px(s.y))
}

/// Plays an entrance on an element when it first shows (`enter`), or when what it shows changes
/// (`swap`).
#[derive(IntoElement)]
pub struct Enter<E: Styled + IntoElement + 'static> {
    id: ElementId,
    el: E,
    how: Entrance,
    key: Option<u64>,
}

/// `el` comes in when it's first drawn. It must not be `absolute` (it's moved with `top` and
/// `left`): place a box around it.
pub fn enter<E: Styled + IntoElement + 'static>(id: impl Into<ElementId>, how: Entrance, el: E) -> Enter<E> {
    Enter { id: id.into(), el, how, key: None }
}

/// `el` is there from the start and comes in again each time `key` changes: a card whose content
/// is replaced while it's on screen. Opening the page it's on plays nothing.
pub fn swap<E: Styled + IntoElement + 'static>(id: impl Into<ElementId>, key: u64, how: Entrance, el: E) -> Enter<E> {
    Enter { id: id.into(), el, how, key: Some(key) }
}

struct Played {
    key: u64,
    since: Option<Instant>,
}

impl<E: Styled + IntoElement + 'static> RenderOnce for Enter<E> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let now = Instant::now();
        let start = (!(self.how.by_hand && window.last_input_was_keyboard())).then_some(now);
        let key = self.key.unwrap_or(0);
        let first = if self.key.is_none() { start } else { None };
        let state = window.use_keyed_state(self.id, cx, |_, _| Played { key, since: first });
        let since = state.update(cx, |s, _| {
            if s.key != key {
                *s = Played { key, since: start };
            }
            s.since
        });
        let Some(since) = since else { return self.el };
        let step = self.how.at(now - since, tk::reduce_motion());
        if step.done {
            state.update(cx, |s, _| s.since = None);
            return self.el;
        }
        window.request_animation_frame();
        place(self.el, step)
    }
}

// ---------- toasts ----------

/// A toast: up from the bottom edge, and back down the same way just before it's taken away.
/// `lasts` is how long its owner keeps it; without one it stays until it's answered.
#[derive(IntoElement)]
pub struct Toast {
    id: ElementId,
    pill: Div,
    lasts: Option<Duration>,
}

pub fn toast(id: impl Into<ElementId>, pill: Div, lasts: Option<Duration>) -> Toast {
    Toast { id: id.into(), pill, lasts }
}

/// Owners start counting a frame or two before the toast is drawn: it's gone a little early
/// rather than cut off.
const TOAST_SPARE: Duration = Duration::from_millis(60);

/// When a toast that `lasts` starts to leave.
fn leaves_at(lasts: Duration) -> Duration {
    lasts.saturating_sub(lasting(tk::EXIT_MS) + TOAST_SPARE)
}

fn toast_at(age: Duration, lasts: Option<Duration>, reduce: bool) -> Step {
    let ms = if reduce { tk::HOVER_MS } else { tk::TOAST_MS };
    let far = if reduce { 0.0 } else { tk::TOAST_H };
    let shown = part(age, ms);
    let left = match lasts.map(leaves_at) {
        Some(at) if age >= at => part(age - at, tk::EXIT_MS),
        _ => 0.0,
    };
    let t = ease_out(shown) * (1.0 - ease_out(left));
    Step { opacity: t, x: 0.0, y: far * (1.0 - t), done: shown >= 1.0 && (left <= 0.0 || left >= 1.0) }
}

impl RenderOnce for Toast {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let lasts = self.lasts;
        let since = window.use_keyed_state(self.id, cx, |_, cx| {
            // Nothing redraws while it just sits there: wake up when it's time to go.
            if let Some(lasts) = lasts {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(leaves_at(lasts) + Duration::from_millis(4)).await;
                    let _ = this.update(cx, |_: &mut Instant, cx| cx.notify());
                })
                .detach();
            }
            Instant::now()
        });
        let step = toast_at(since.read(cx).elapsed(), lasts, tk::reduce_motion());
        if !step.done {
            window.request_animation_frame();
        }
        place(self.pill, step)
    }
}

// ---------- the selected pill ----------

/// Where a row of choices was last drawn: the row, then each choice.
pub type Places = Rc<RefCell<Vec<Bounds<Pixels>>>>;

/// The pill of a row of choices, on its way from one to the next.
struct Glide {
    picked: Option<usize>,
    /// Where it set off from, in the row; none when it's at rest.
    from: Option<Bounds<Pixels>>,
    since: Instant,
    places: Places,
}

/// Choice `i`'s place in its row.
fn in_row(places: &[Bounds<Pixels>], i: usize) -> Option<Bounds<Pixels>> {
    let (row, b) = (places.first()?, places.get(i + 1)?);
    (f32::from(b.size.width) > 0.0).then(|| Bounds::new(b.origin - row.origin, b.size))
}

/// Where the pill is after `elapsed`, or none once it has arrived. It only slides along a line:
/// across two (tabs that wrap) it would pass over labels it has nothing to do with.
fn glide_at(from: Bounds<Pixels>, to: Bounds<Pixels>, elapsed: Duration) -> Option<Bounds<Pixels>> {
    let p = part(elapsed, tk::GLIDE_MS);
    let level = (f32::from(from.origin.y) - f32::from(to.origin.y)).abs() < 1.0;
    (p < 1.0 && level).then(|| from.interpolate(&to, ease_in_out(p)))
}

/// The pill marking `picked` in a row of `n` choices slides to a new one. Returns where to write
/// each part's bounds while drawing (the row at 0, choice `i` at `i + 1`), and where in the row
/// the pill is now; none at rest, when the picked choice draws its own. Picked again on the way,
/// it turns around from where it is.
pub fn glide(id: impl Into<ElementId>, picked: Option<usize>, n: usize, window: &mut Window, cx: &mut App) -> (Places, Option<Bounds<Pixels>>) {
    let now = Instant::now();
    let still = tk::reduce_motion() || window.last_input_was_keyboard();
    let state = window.use_keyed_state(id, cx, |_, _| Glide { picked, from: None, since: now, places: Places::default() });
    let (places, at) = state.update(cx, |g, _| {
        let mut places = g.places.borrow_mut();
        if places.len() != n + 1 {
            // Other choices than before: where they are isn't known yet.
            *places = vec![Bounds::default(); n + 1];
            (g.picked, g.from) = (picked, None);
        }
        let place = |i: Option<usize>| in_row(&places, i?);
        let on_the_way = |g: &Glide| glide_at(g.from?, place(g.picked)?, now - g.since);
        if g.picked != picked {
            let from = on_the_way(g).or_else(|| place(g.picked));
            (g.picked, g.from, g.since) = (picked, from.filter(|_| !still), now);
        }
        let at = on_the_way(g);
        if at.is_none() {
            g.from = None;
        }
        drop(places);
        (g.places.clone(), at)
    });
    if at.is_some() {
        window.request_animation_frame();
    }
    (places, at)
}

// ---------- hover, and things that load ----------

/// How much of an element's hover look shows, 0 to 1, and what to pass to its `on_hover`.
/// `held` keeps it on. For a large change (a picture dimming); small ones just switch.
pub fn hover(id: impl Into<ElementId>, held: bool, window: &mut Window, cx: &mut App) -> (f32, impl Fn(&bool, &mut Window, &mut App) + 'static) {
    let id = id.into();
    let over = window.use_keyed_state(id.clone(), cx, |_, _| false);
    let on = held || *over.read(cx);
    // Arrow keys move a selection from card to card: that one switches.
    let ms = if window.last_input_was_keyboard() { 0 } else { tk::HOVER_MS };
    let t = transition((id, "fade"), if on { 1.0 } else { 0.0 }, Transition::new(lasting(ms)).ease(ease_out), window, cx);
    (t, move |h: &bool, _: &mut Window, cx: &mut App| {
        over.update(cx, |o, cx| {
            *o = *h;
            cx.notify();
        })
    })
}

/// How long something takes to leave.
pub fn exit() -> Duration {
    lasting(tk::EXIT_MS)
}

/// `el` on its way out since `at`: it fades where it is.
pub fn leave<E: Styled>(at: Instant, el: E, window: &mut Window) -> E {
    let p = part(at.elapsed(), tk::EXIT_MS);
    if p < 1.0 {
        window.request_animation_frame();
    }
    place(el, Step { opacity: 1.0 - ease_out(p), x: 0.0, y: 0.0, done: p >= 1.0 })
}

/// The opacity of a picture that was ready at `at`: it fades in over its placeholder. One that
/// was ready before it came into view is just there.
pub fn loaded(at: Instant, window: &mut Window) -> f32 {
    let p = part(at.elapsed(), tk::PANEL_MS);
    if p < 1.0 {
        window.request_animation_frame();
    }
    ease_out(p)
}

/// A value that comes in steps (three of eight files) drawn moving from one to the next.
pub fn stepped(id: impl Into<ElementId>, f: f32, window: &mut Window, cx: &mut App) -> f32 {
    transition((id.into(), "step"), f, Transition::new(lasting(tk::CARD_MS)).ease(ease_out), window, cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, size};

    const MS: fn(u64) -> Duration = Duration::from_millis;

    fn b(x: f32, y: f32, w: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(28.0)))
    }

    #[test]
    fn easings_run_from_0_to_1_without_turning_back() {
        for ease in [ease_out, ease_in_out] {
            assert_eq!((ease(0.0), ease(1.0)), (0.0, 1.0));
            let mut last = 0.0;
            for i in 1..=50 {
                let v = ease(i as f32 / 50.0);
                assert!(v >= last, "{i}: {v} < {last}");
                last = v;
            }
        }
        // Out: most of the way there at once. In and out: half way at half time, or so.
        assert!(ease_out(0.5) > 0.9);
        assert!(ease_in_out(0.1) < 0.1 && ease_in_out(0.9) > 0.95);
    }

    #[test]
    fn what_comes_in_starts_out_of_sight_and_ends_in_place() {
        for how in [DROP, ASIDE, LIFT, DIM, ARRIVE, welcome_words(0), welcome_words(2), welcome_tile(1)] {
            let start = how.at(Duration::ZERO, false);
            assert_eq!((start.opacity, start.x, start.y, start.done), (0.0, how.from.0, how.from.1, false));
            let end = how.at(MS(how.delay + how.ms), false);
            assert_eq!(end, Step { opacity: 1.0, x: 0.0, y: 0.0, done: true });
            // Never from far away, and quick, but for the page that's seen once.
            assert!(how.from.0.abs() <= 16.0 && how.from.1.abs() <= 12.0);
            assert!(how.ms < 300 || how.ms == tk::WELCOME_MS);
        }
        // All of the welcome page is there well within a second.
        assert!((0..3).all(|i| [welcome_words(i), welcome_tile(i)].iter().all(|e| e.delay + e.ms <= 800)));
    }

    #[test]
    fn reduce_motion_keeps_the_fade_and_drops_the_movement() {
        for how in [DROP, LIFT, welcome_words(1), welcome_tile(2)] {
            for ms in [0, 20, 60, 100] {
                let s = how.at(MS(ms), true);
                assert_eq!((s.x, s.y), (0.0, 0.0));
            }
            assert!(how.at(MS(40), true).opacity > 0.0, "no waiting for its turn");
            assert!(how.at(MS(tk::HOVER_MS), true).done);
        }
        let s = toast_at(MS(30), None, true);
        assert!(s.y == 0.0 && s.opacity > 0.0 && s.opacity < 1.0);
    }

    #[test]
    fn a_toast_leaves_the_way_it_came_before_its_owner_drops_it() {
        let lasts = Some(MS(3000));
        let start = toast_at(Duration::ZERO, lasts, false);
        assert_eq!((start.opacity, start.y), (0.0, tk::TOAST_H));
        // At rest in between: nothing to redraw.
        for ms in [tk::TOAST_MS, 1500, 2700] {
            assert_eq!(toast_at(MS(ms), lasts, false), Step { opacity: 1.0, x: 0.0, y: 0.0, done: true }, "{ms}");
        }
        let leaving = toast_at(leaves_at(MS(3000)) + MS(20), lasts, false);
        assert!(leaving.opacity < 1.0 && leaving.y > 0.0 && !leaving.done);
        let gone = toast_at(MS(2990), lasts, false);
        assert_eq!((gone.opacity, gone.y, gone.done), (0.0, tk::TOAST_H, true));
        // One that waits for an answer stays.
        assert_eq!(toast_at(MS(60_000), None, false).opacity, 1.0);
        // Leaving is quicker than coming.
        assert!(tk::EXIT_MS < tk::TOAST_MS);
    }

    #[test]
    fn the_pill_slides_along_its_line_and_not_across_two() {
        let (a, z) = (b(0.0, 3.0, 60.0), b(100.0, 3.0, 90.0));
        assert_eq!(glide_at(a, z, Duration::ZERO), Some(a));
        let mid = glide_at(a, z, MS(tk::GLIDE_MS / 2)).unwrap();
        assert!(mid.origin.x > a.origin.x && mid.origin.x < z.origin.x);
        assert!(mid.size.width > a.size.width && mid.size.width < z.size.width);
        assert_eq!(glide_at(a, z, MS(tk::GLIDE_MS)), None, "arrived: the choice draws its own");
        assert_eq!(glide_at(a, b(100.0, 33.0, 90.0), MS(10)), None);
    }

    #[test]
    fn places_count_from_the_row_and_only_once_drawn() {
        let places = vec![b(200.0, 50.0, 300.0), b(203.0, 53.0, 60.0), Bounds::default()];
        assert_eq!(in_row(&places, 0), Some(b(3.0, 3.0, 60.0)));
        assert_eq!(in_row(&places, 1), None);
        assert_eq!(in_row(&places, 5), None);
    }
}
