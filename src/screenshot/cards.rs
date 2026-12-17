//! Thumbnail cards after a capture: a small always-on-top window at the bottom-left of the
//! screen. Each card is the picture with four round buttons on it: Save as (dark, top left),
//! Edit (white, top right), Delete (dark with a red icon, bottom left) and Copy (orange, bottom
//! right; a check once copied). Newest at the bottom, at most 4 shown (older ones collapse into "+N"). Each card auto-dismisses
//! after 8 s (paused while hovered); the file stays saved. Delete moves the file aside with
//! a 5 s Undo toast, then to the Trash. The window is hidden from screen capture, so it
//! never shows up in the next screenshot.

use crate::theme as tk;
use super::library::{self, Pending};
use crate::editor::{self, icons};
use crate::region::Display;
use crate::motion;
use crate::ui::{self, OnImage};

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, ClickEvent, Entity, FontWeight, Global, RenderImage, Window, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, div, point, px, rgb, size,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const W: f32 = 324.0;
const CARD_W: f32 = 300.0;
/// The picture fills the whole card (cover); the buttons sit on it.
const CARD_H: f32 = 210.0;
const GAP: f32 = 10.0;
const BADGE_H: f32 = 28.0;
const TOAST_H: f32 = 56.0;
const MAX_SHOWN: usize = 4;
const LIFETIME: Duration = Duration::from_secs(8);
const UNDO: Duration = Duration::from_secs(5);
/// How long the "Copied" confirmation stays.
const COPIED: Duration = Duration::from_secs(2);
/// Clear of the Dock.
const BOTTOM: f64 = 96.0;

struct Card {
    path: PathBuf,
    /// Decoded off the main thread; a flat placeholder until then.
    thumb: Option<Arc<RenderImage>>,
    /// Time left while not hovered.
    left: Duration,
    hovered: bool,
    /// Since when it's fading out: its time is up, and the next tick after that takes it away.
    leaving: Option<Instant>,
}

impl Card {
    fn new(path: PathBuf) -> Self {
        Self { path, thumb: None, left: LIFETIME, hovered: false, leaving: None }
    }

    /// Counts `dt` down, unless the pointer is on it; false once it has left.
    fn tick(&mut self, dt: Duration, now: Instant) -> bool {
        if !self.hovered {
            self.left = self.left.saturating_sub(dt);
        }
        if self.left.is_zero() && self.leaving.is_none() {
            self.leaving = Some(now);
        }
        self.leaving.is_none_or(|since| now - since < motion::exit())
    }
}

/// A short message under the cards (one at a time; the undo toast takes precedence).
enum Notice {
    Error(String),
}

impl Notice {
    fn lasts(&self) -> Duration {
        match self {
            Notice::Error(_) => UNDO,
        }
    }
}

pub struct Cards {
    cards: Vec<Card>,
    toast: Option<(Pending, Instant)>,
    display: Display,
    last_tick: Instant,
    notice: Option<(Notice, Instant)>,
    /// The screenshot being put on the clipboard (its Copy button spins meanwhile).
    copying: Option<PathBuf>,
    /// The screenshot just copied: its copy button shows a tick (no toast, so the window
    /// keeps its size and the cards don't move).
    copied: Option<(PathBuf, Instant)>,
}

struct Open(Option<(AnyWindowHandle, Entity<Cards>)>);
impl Global for Open {}

/// The picture at twice the card's size, big enough to cover it. Blocking.
fn thumbnail(path: &Path) -> Option<Arc<RenderImage>> {
    let img = image::open(path).ok()?;
    let (w, h) = (img.width().max(1) as f32, img.height().max(1) as f32);
    let s = (CARD_W * 2.0 / w).max(CARD_H * 2.0 / h).min(1.0);
    let t = img.thumbnail(((w * s).round() as u32).max(1), ((h * s).round() as u32).max(1)).to_rgba8();
    Some(crate::canvas_preview::to_render_image(t))
}

/// Decodes a card's thumbnail in the background and hands it to the card, so the card shows
/// the moment the capture is saved instead of after a full-size decode on the main thread.
fn load_thumb(path: PathBuf, cx: &mut App) {
    let job = cx.background_executor().spawn({
        let p = path.clone();
        async move { thumbnail(&p) }
    });
    cx.spawn(async move |cx| {
        let Some(thumb) = job.await else { return };
        cx.update(|cx| {
            let Some((_, cards)) = cx.try_global::<Open>().and_then(|o| o.0.clone()) else { return };
            cards.update(cx, |c, cx| {
                if let Some(card) = c.cards.iter_mut().find(|k| k.path == path) {
                    card.thumb = Some(thumb);
                    cx.notify();
                }
            });
        });
    })
    .detach();
}

/// Adds a card for a new screenshot (opening the window if needed).
pub fn show(path: PathBuf, display: Display, cx: &mut App) {
    open_with(vec![Card::new(path.clone())], None, display, cx);
    load_thumb(path, cx);
}

/// Shows why a screenshot failed, where its card would have been.
pub fn show_error(msg: String, display: Display, cx: &mut App) {
    open_with(Vec::new(), Some(Notice::Error(msg)), display, cx);
}

fn open_with(new_cards: Vec<Card>, notice: Option<Notice>, display: Display, cx: &mut App) {
    let notice = notice.map(|m| (m, Instant::now()));
    if let Some((_, cards)) = cx.try_global::<Open>().and_then(|o| o.0.clone()) {
        cards.update(cx, |c, cx| {
            c.cards.extend(new_cards);
            if notice.is_some() {
                c.notice = notice;
            }
            c.display = display;
            cx.notify();
        });
        relayout(cx);
        return;
    }
    let n = new_cards.len();
    let has_notice = notice.is_some();
    let entity_cards = new_cards;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds::new(point(px(0.), px(0.)), size(px(W), px(CARD_H + 2.0 * GAP))))),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        let entity = cx.new(|_| Cards { cards: entity_cards, toast: None, display, last_tick: Instant::now(), notice, copying: None, copied: None });
        crate::selector::overlay_window(window, 25, false, frame(&display, height_of(n, has_notice)));
        entity
    });
    if let Ok((handle, entity)) = opened {
        crate::selector::clear_root(handle, cx);
        start_ticker(entity.clone(), cx);
        cx.set_global(Open(Some((handle, entity))));
    }
}

fn height_of(cards: usize, toast: bool) -> f64 {
    let shown = cards.min(MAX_SHOWN);
    let mut h = GAP + shown as f32 * (CARD_H + GAP);
    if cards > MAX_SHOWN {
        h += BADGE_H + GAP;
    }
    if toast {
        h += TOAST_H + GAP;
    }
    h.max(GAP * 2.0) as f64
}

fn frame(d: &Display, h: f64) -> (f64, f64, f64, f64) {
    (d.origin.0 + 12.0, d.origin.1 + d.size.1 - BOTTOM - h, W as f64, h)
}

/// Resizes the window to its cards, or closes it when nothing is left.
fn relayout(cx: &mut App) {
    let Some((handle, cards)) = cx.try_global::<Open>().and_then(|o| o.0.clone()) else { return };
    let (n, toast, display, err) = {
        let c = cards.read(cx);
        (c.cards.len(), c.toast.is_some(), c.display, c.notice.is_some())
    };
    if n == 0 && !toast && !err {
        cx.set_global(Open(None));
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        return;
    }
    let h = height_of(n, toast || err);
    let _ = handle.update(cx, |_, window, cx| {
        crate::selector::overlay_window(window, 25, false, frame(&display, h));
        // Busy with this very update, the window misses its own resize event.
        window.bounds_changed(cx);
    });
}

/// Runs on the app, not inside the cards window: `relayout` has to update (and close) that
/// window, which it can't do from within the window's own update. Run from there, the
/// window outlived its last card as an invisible pane that swallowed clicks.
fn start_ticker(entity: Entity<Cards>, cx: &mut App) {
    let weak = entity.downgrade();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let Some(entity) = weak.upgrade() else { break };
            let changed = cx.update(|cx| entity.update(cx, |c, cx| c.tick(cx)));
            drop(entity);
            if changed {
                cx.update(relayout);
            }
        }
    })
    .detach();
}

impl Cards {
    /// Advances the timers; true if the layout changed.
    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let dt = now - self.last_tick;
        self.last_tick = now;
        let before = (self.cards.len(), self.toast.is_some(), self.notice.is_some());
        let countdown = self.toast_seconds();
        let leaving = |cards: &[Card]| cards.iter().filter(|c| c.leaving.is_some()).count();
        let left = leaving(&self.cards);
        self.cards.retain_mut(|c| c.tick(dt, now));
        if leaving(&self.cards) > left {
            cx.notify();
        }
        if self.toast.as_ref().is_some_and(|(_, at)| at.elapsed() >= UNDO) {
            let (p, _) = self.toast.take().unwrap();
            library::finish(&p);
        }
        if self.notice.as_ref().is_some_and(|(n, at)| at.elapsed() >= n.lasts()) {
            self.notice = None;
        }
        if self.copied.as_ref().is_some_and(|(_, at)| at.elapsed() >= COPIED) {
            self.copied = None;
            cx.notify();
        }
        let after = (self.cards.len(), self.toast.is_some(), self.notice.is_some());
        // The undo toast counts down: redraw when its seconds change.
        if before != after || countdown != self.toast_seconds() {
            cx.notify();
        }
        before != after
    }

    /// Whole seconds left to undo a delete (5, 4, … 1).
    fn toast_seconds(&self) -> Option<u64> {
        self.toast.as_ref().map(|(_, at)| UNDO.saturating_sub(at.elapsed()).as_secs_f32().ceil() as u64)
    }

    fn remove(&mut self, path: &PathBuf, cx: &mut Context<Self>) {
        self.cards.retain(|c| &c.path != path);
        cx.notify();
        cx.defer(relayout);
    }

    fn edit(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.remove(&path, cx);
        cx.defer(move |cx| editor::view::open(path, cx));
    }

    fn delete(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        // A second delete during the undo window commits the first.
        if let Some((p, _)) = self.toast.take() {
            library::finish(&p);
        }
        match library::delete(&path) {
            Ok(p) => self.toast = Some((p, Instant::now())),
            Err(e) => self.notice = Some((Notice::Error(format!("Could not delete: {e}")), Instant::now())),
        }
        self.remove(&path, cx);
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some((p, _)) = self.toast.take() {
            match library::undo(&p) {
                Ok(()) => {
                    let path = p.original.clone();
                    self.cards.push(Card::new(path.clone()));
                    load_thumb(path, cx);
                }
                Err(e) => self.notice = Some((Notice::Error(format!("Could not restore: {e}")), Instant::now())),
            }
        }
        cx.notify();
        cx.defer(relayout);
    }

    /// Puts the screenshot on the clipboard. The bytes are read (or rendered, when it was
    /// edited) off the main thread, so the card never stalls.
    fn copy(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.copying.is_some() {
            return;
        }
        self.copying = Some(path.clone());
        cx.notify();
        let job = cx.background_executor().spawn({
            let p = path.clone();
            async move { editor::clipboard_png(&p) }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |c, cx| {
                c.copying = None;
                match result {
                    Ok(bytes) => {
                        editor::put_png(bytes, cx);
                        c.copied = Some((path, Instant::now()));
                    }
                    Err(e) => {
                        c.notice = Some((Notice::Error(e.to_string()), Instant::now()));
                        cx.defer(relayout);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Saves the screenshot (with its edits) under another name or in another folder.
    fn save_as(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        // The panel belongs to the app: without this it can open behind the one in front.
        cx.activate(true);
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Screenshot");
        let picked = cx.prompt_for_new_path(&dir, Some(&format!("{stem} copy.png")));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dest))) = picked.await else { return };
            let dest = if dest.extension().is_some() { dest } else { dest.with_extension("png") };
            let saving = crate::updater::Saving::start();
            let job = cx.background_executor().spawn(async move {
                let _saving = saving;
                editor::clipboard_png(&path).and_then(|png| Ok(std::fs::write(&dest, png)?))
            });
            if let Err(e) = job.await {
                let _ = this.update(cx, |c, cx| {
                    c.notice = Some((Notice::Error(format!("Could not save: {e}")), Instant::now()));
                    cx.notify();
                    cx.defer(relayout);
                });
            }
        })
        .detach();
    }

    fn card(&self, i: usize, c: &Card, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let path = c.path.clone();
        let (p_save, p_open, p_edit, p_copy, p_delete, p_hover) = (path.clone(), path.clone(), path.clone(), path.clone(), path.clone(), path.clone());
        let copied = self.copied.as_ref().is_some_and(|(p, _)| *p == path);
        let copying = self.copying.as_ref() == Some(&path);
        // The picture fills the card; clicking it opens the editor too.
        let radius = tk::R_PANEL - 1.0;
        let picture = div()
            .id(("card-image", i))
            .absolute()
            .inset_0()
            .cursor_pointer()
            .child(match c.thumb.clone() {
                Some(t) => ui::image_cover(t, radius).into_any_element(),
                None => ui::skeleton().size_full().rounded(px(radius)).into_any_element(),
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.edit(p_open.clone(), cx)));
        let save = ui::image_button(
            ("card-save", i),
            icons::download(),
            "Save as",
            OnImage::Dark,
            false,
            cx.listener(move |this, _: &ClickEvent, _, cx| this.save_as(p_save.clone(), cx)),
            cx,
        );
        let edit = ui::image_button(
            ("card-edit", i),
            icons::pen(),
            "Edit",
            OnImage::Primary,
            false,
            cx.listener(move |this, _: &ClickEvent, _, cx| this.edit(p_edit.clone(), cx)),
            cx,
        );
        let delete = ui::image_button(
            ("card-delete", i),
            icons::trash(),
            "Delete (undo for 5 s)",
            OnImage::Danger,
            false,
            cx.listener(move |this, _: &ClickEvent, _, cx| this.delete(p_delete.clone(), cx)),
            cx,
        );
        let copy = ui::image_button(
            ("card-copy", i),
            if copied { icons::check() } else { icons::copy() },
            if copied { "Copied" } else { "Copy" },
            if copied { OnImage::Done } else { OnImage::Accent },
            copying,
            cx.listener(move |this, _: &ClickEvent, _, cx| this.copy(p_copy.clone(), cx)),
            cx,
        );
        let inset = px(ui::S3);
        let card = div()
            .id(("card", i))
            .relative()
            .flex_none()
            .w(px(CARD_W))
            .h(px(CARD_H))
            .rounded(px(tk::R_PANEL))
            .bg(rgb(tk::surface()))
            .border_1()
            .border_color(ui::hairline())
            // Not the soft shadow: it would spill past this small window and be cut off.
            .shadow(ui::contact_shadow())
            .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                if let Some(c) = this.cards.iter_mut().find(|c| c.path == p_hover) {
                    c.hovered = *h;
                    cx.notify();
                }
            }))
            .child(picture)
            .child(div().absolute().top(inset).left(inset).child(save))
            .child(div().absolute().top(inset).right(inset).child(edit))
            .child(div().absolute().bottom(inset).left(inset).child(delete))
            .child(div().absolute().bottom(inset).right(inset).child(copy));
        let card = match c.leaving {
            Some(since) => motion::leave(since, card, window),
            None => card,
        };
        motion::enter(gpui_kit::ElementId::Name(format!("card-in-{}", path.display()).into()), motion::ARRIVE, card)
    }
}

impl Render for Cards {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hidden = self.cards.len().saturating_sub(MAX_SHOWN);
        let shown: Vec<usize> = (hidden..self.cards.len()).collect();
        let mut col = div().size_full().flex().flex_col().justify_end().items_center().gap(px(GAP)).pb(px(GAP));
        if hidden > 0 {
            col = col.child(
                div()
                    .h(px(BADGE_H))
                    .px(px(ui::S3))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .bg(rgb(tk::void()))
                    .border_1()
                    .border_color(ui::hairline_strong())
                    .text_size(px(tk::T12))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(tk::text()))
                    .child(format!("+{hidden} more")),
            );
        }
        for i in shown {
            let el = self.card(i, &self.cards[i], window, cx).into_any_element();
            col = col.child(el);
        }
        if let Some(left) = self.toast_seconds() {
            col = col.child(motion::enter(
                "undo-in",
                motion::ARRIVE,
                ui::toast_pill()
                    .shadow(ui::contact_shadow())
                    .pr(px(ui::S1 + 2.0))
                    .child(div().font_features(ui::tnum()).child(format!("Deleted · {left} s")))
                    .child(ui::paper_button("undo", cx).label("Undo").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.undo(cx)))),
            ));
        } else if let Some((Notice::Error(msg), _)) = &self.notice {
            col = col.child(motion::enter(
                "error-in",
                motion::ARRIVE,
                ui::toast_pill()
                    .shadow(ui::contact_shadow())
                    .id("card-error")
                    .w(px(CARD_W))
                    .h_auto()
                    .py(px(ui::S2))
                    .pr(px(ui::S4))
                    .items_start()
                    .child(div().mt(px(5.)).size(px(8.)).flex_none().rounded_full().bg(rgb(tk::error())))
                    .child(div().text_size(px(tk::T13)).line_height(px(18.)).child(msg.clone()))
                    .tooltip({
                        let m = msg.clone();
                        move |window, cx| Tooltip::new(m.clone()).build(window, cx)
                    }),
            ));
        }
        col
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_fades_before_it_goes_and_waits_under_the_pointer() {
        let (tick, now) = (Duration::from_millis(200), Instant::now());
        let mut c = Card::new(PathBuf::from("a.png"));
        c.left = tick;
        c.hovered = true;
        assert!(c.tick(tick, now) && c.leaving.is_none(), "not while the pointer is on it");
        c.hovered = false;
        assert!(c.tick(tick, now) && c.leaving == Some(now), "its time is up: still there, fading");
        assert!(!c.tick(tick, now + tick), "faded by the next tick");
    }
}
