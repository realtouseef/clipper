//! The Library: the start screen. Lists the recordings, screenshots and exports already on
//! disk (the recordings folder, the save folder and the screenshots folder; no new storage)
//! as a masonry grid of cards that keep each item's true shape.
//!
//! Performance: the scan, thumbnails and video probes run in the background and are cached
//! on disk (`~/Library/Caches/Clipper/thumbs`); only the cards in view are laid out as
//! elements, and decoded thumbnails far from the view are released.

use crate::art::Drawing;
use crate::editor::icons;
use crate::screenshot::library as shots;
use crate::theme as tk;
use crate::{motion, ui};
use gpui_kit::Focusable;
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClickEvent, Context, Div, Entity, ExternalPaths, FocusHandle, FontWeight, KeyDownEvent, ObjectFit, RenderImage, ScrollHandle, SharedString,
    Subscription, Task, WeakEntity, Window, div, img, point, px, rgb,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

// ---------- items ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    /// A recording session folder (raw.mp4 and its tracks); opens in the video editor.
    Video,
    /// An original screenshot or imported image; opens in the image editor.
    Screenshot,
    /// A finished file (MP4, GIF, WebP, edited PNG/JPEG); opens in the default app.
    Export,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// The session folder for videos, else the file.
    pub path: PathBuf,
    pub kind: Kind,
    pub name: String,
    pub modified: SystemTime,
    pub bytes: u64,
    /// Width / height, once known (cheap for images; from the thumbnail for videos).
    pub aspect: Option<f32>,
}

impl Item {
    /// The file a thumbnail is made from.
    fn source(&self) -> PathBuf {
        match self.kind {
            Kind::Video => self.path.join("raw.mp4"),
            _ => self.path.clone(),
        }
    }

    fn is_movie(&self) -> bool {
        self.kind == Kind::Video || matches!(ext(&self.path).as_str(), "mp4" | "mov" | "m4v")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Filter {
    All,
    Videos,
    Screenshots,
    Exports,
}

impl Filter {
    pub const ALL: [Filter; 4] = [Filter::All, Filter::Videos, Filter::Screenshots, Filter::Exports];
    fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Videos => "Videos",
            Filter::Screenshots => "Screenshots",
            Filter::Exports => "GIFs and exports",
        }
    }
    fn admits(self, k: Kind) -> bool {
        match self {
            Filter::All => true,
            Filter::Videos => k == Kind::Video,
            Filter::Screenshots => k == Kind::Screenshot,
            Filter::Exports => k == Kind::Export,
        }
    }
}

fn ext(p: &Path) -> String {
    p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

fn hidden(p: &Path) -> bool {
    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'))
}

/// `20261114-020712` → "Nov 14, 02:07".
fn friendly_stamp(stamp: &str) -> Option<String> {
    let (date, time) = stamp.split_once('-')?;
    if date.len() != 8 || time.len() < 4 || !date.chars().all(|c| c.is_ascii_digit()) || !time[..4].chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let m: usize = date[4..6].parse().ok()?;
    let d: u32 = date[6..8].parse().ok()?;
    Some(format!("{} {d}, {}:{}", MONTHS.get(m.checked_sub(1)?)?, &time[..2], &time[2..4]))
}

/// The name shown on a card: a readable date for the app's own timestamped names, else the
/// file or folder name.
pub fn display_name(path: &Path, kind: Kind) -> String {
    let stem = match kind {
        Kind::Video => path.file_name(),
        _ => path.file_stem(),
    }
    .and_then(|s| s.to_str())
    .unwrap_or("Untitled")
    .to_string();
    let pretty = |prefix: &str, rest: &str| friendly_stamp(rest).map(|d| format!("{prefix} {d}"));
    match kind {
        Kind::Video => friendly_stamp(&stem).map(|d| format!("Recording {d}")).unwrap_or(stem),
        _ => {
            for (p, label) in [("Screenshot_", "Screenshot"), ("Image_", "Image"), ("Merge_", "Merge")] {
                if let Some(rest) = stem.strip_prefix(p)
                    && let Some(n) = pretty(label, rest)
                {
                    return n;
                }
            }
            stem
        }
    }
}

/// Everything in the three folders, newest first. Runs off the UI thread.
pub fn scan(sessions: &Path, exports: &Path, screenshots: &Path) -> Vec<Item> {
    let mut out = Vec::new();
    let meta = |p: &Path| std::fs::metadata(p).ok();
    for e in std::fs::read_dir(sessions).into_iter().flatten().flatten() {
        let dir = e.path();
        let raw = dir.join("raw.mp4");
        if hidden(&dir) || !raw.exists() {
            continue;
        }
        let m = meta(&raw);
        out.push(Item {
            name: display_name(&dir, Kind::Video),
            modified: m.as_ref().and_then(|m| m.modified().ok()).unwrap_or(SystemTime::UNIX_EPOCH),
            bytes: m.map_or(0, |m| m.len()),
            path: dir,
            kind: Kind::Video,
            aspect: None,
        });
    }
    let mut seen = HashSet::new();
    for folder in [exports, screenshots] {
        for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let p = e.path();
            if hidden(&p) || !p.is_file() || !seen.insert(p.clone()) {
                continue;
            }
            let x = ext(&p);
            let image = matches!(x.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif");
            let movie = matches!(x.as_str(), "mp4" | "mov" | "m4v");
            if !image && !movie {
                continue;
            }
            let kind = if image && shots::is_original(&p) { Kind::Screenshot } else { Kind::Export };
            let m = meta(&p);
            // Image headers are cheap; videos get their shape from the thumbnail.
            let aspect = if image { image::image_dimensions(&p).ok().filter(|d| d.1 > 0).map(|(w, h)| w as f32 / h as f32) } else { None };
            out.push(Item {
                name: display_name(&p, kind),
                modified: m.as_ref().and_then(|m| m.modified().ok()).unwrap_or(SystemTime::UNIX_EPOCH),
                bytes: m.map_or(0, |m| m.len()),
                path: p,
                kind,
                aspect,
            });
        }
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.path.cmp(&b.path)));
    out
}

// ---------- masonry ----------

/// Room under each card for its name and kind.
const LABEL_H: f32 = 44.0;
/// Space between cards.
const CARD_GAP: f32 = 18.0;
/// The hero band, and where the grid starts in the page (all of it scrolls): the hero with
/// its margins, the divider, then the section's title row.
const HERO_H: f32 = 276.0;
const GRID_TOP: f32 = tk::S7 + HERO_H + tk::S7 + 1.0 + tk::S6 + ui::ICON_BTN + tk::S5;
/// The Tools column.
const ASIDE_W: f32 = 320.0;
/// Room left under the grid, so the pick bar never covers the last row.
const GRID_END: f32 = 96.0;

/// Card placement for a grid `width` wide: 2 to 6 columns, `gap` between, each card in the
/// shortest column at its own aspect (clamped so a sliver or a banner stays usable), with
/// `label` px under each card for its name (as on Pinterest).
/// Returns (columns, media rects as (x, y, w, h), total height).
pub fn masonry(aspects: &[f32], width: f32, gap: f32, label: f32) -> (usize, Vec<(f32, f32, f32, f32)>, f32) {
    const MIN_CARD: f32 = 186.0;
    let cols = (((width + gap) / (MIN_CARD + gap)).floor() as usize).clamp(2, 6);
    let cw = ((width - gap * (cols as f32 - 1.0)) / cols as f32).max(1.0);
    let mut heights = vec![0.0f32; cols];
    let rects = aspects
        .iter()
        .map(|&a| {
            let a = if a.is_finite() && a > 0.0 { a.clamp(0.4, 3.0) } else { 16.0 / 10.0 };
            let (c, &y) = heights.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1)).unwrap();
            let h = (cw / a).round();
            heights[c] = y + h + label + gap;
            (c as f32 * (cw + gap), y, cw, h)
        })
        .collect();
    let total = heights.iter().fold(0.0f32, |m, &h| m.max(h)) - gap;
    (cols, rects, total.max(0.0))
}

// ---------- thumbnails ----------

const THUMB_W: u32 = 480;
/// Decoded thumbnails kept in memory at most (the rest reload from the disk cache).
const KEEP: usize = 240;
const IN_FLIGHT: usize = 4;

pub(crate) fn cache_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join("Library/Caches/Clipper/thumbs")
}

/// Cache key: the file, its size and time, and its edits (a screenshot's project file).
fn cache_key(item: &Item) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let src = item.source();
    src.hash(&mut h);
    let stamp = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.len(), m.modified().ok()));
    stamp(&src).hash(&mut h);
    if item.kind == Kind::Screenshot {
        stamp(&crate::editor::doc::Document::sidecar_path(&src)).hash(&mut h);
    }
    format!("{:016x}", h.finish())
}

pub struct Thumb {
    pub image: Arc<RenderImage>,
    pub aspect: f32,
    /// Seconds, for videos.
    pub duration: Option<f64>,
}

/// Loads the cached thumbnail or makes one. Runs on a background thread.
fn make_thumb(item: &Item) -> Option<Thumb> {
    let dir = cache_dir();
    let key = cache_key(item);
    let (jpg, meta) = (dir.join(format!("{key}.jpg")), dir.join(format!("{key}.txt")));
    let duration_of = |s: &str| s.trim().parse::<f64>().ok().filter(|d| *d > 0.0);
    let rgba = match image::open(&jpg) {
        Ok(i) => i.to_rgba8(),
        Err(_) => {
            let src = item.source();
            let (pic, duration) = if let Some((pic, d)) = item.is_movie().then(|| crate::video::peek(&src, THUMB_W)).flatten() {
                (pic, Some(d))
            } else if item.is_movie() {
                // A GIF or WebP, or a file macOS can't read.
                let d = crate::recorder::probe(&src).ok().map(|(_, _, d)| d);
                let at = d.map_or(0.0, |d| (d * 0.1).min(1.0));
                let out = std::process::Command::new("ffmpeg")
                    .args(["-v", "error", "-ss", &format!("{at:.2}"), "-i"])
                    .arg(&src)
                    .args(["-frames:v", "1", "-vf", &format!("scale={THUMB_W}:-2"), "-f", "image2pipe", "-vcodec", "png", "-"])
                    .output()
                    .ok()?;
                (image::load_from_memory(&out.stdout).ok()?, d)
            } else if item.kind == Kind::Screenshot {
                (image::DynamicImage::ImageRgba8(crate::editor::baked(&src).ok()?), None)
            } else {
                (image::open(&src).ok()?, None)
            };
            let small = pic.thumbnail(THUMB_W, THUMB_W * 4).to_rgb8();
            let _ = std::fs::create_dir_all(&dir);
            let _ = small.save_with_format(&jpg, image::ImageFormat::Jpeg);
            let _ = std::fs::write(&meta, duration.map(|d| d.to_string()).unwrap_or_default());
            image::DynamicImage::ImageRgb8(small).to_rgba8()
        }
    };
    let duration = std::fs::read_to_string(&meta).ok().and_then(|s| duration_of(&s));
    let aspect = rgba.width() as f32 / rgba.height().max(1) as f32;
    Some(Thumb { image: crate::canvas_preview::to_render_image(rgba), aspect, duration })
}

enum Slot {
    Loading,
    /// The picture, and when it was ready (it fades in).
    Ready(Thumb, Instant),
    Failed,
}

// ---------- the view ----------

/// How long a note stays, and the toast that undoes a delete.
const NOTE_FOR: Duration = Duration::from_secs(3);
const UNDO_FOR: Duration = Duration::from_secs(5);

/// A delete waiting out its undo window.
struct Deleted {
    item: Item,
    undo: Undo,
    _timer: Task<()>,
}

enum Undo {
    /// A screenshot and its project file, moved aside.
    Shot(shots::Pending),
    /// A file or session folder moved into the folder's hidden pending area.
    Moved { from: PathBuf, to: PathBuf },
}

/// Moves `path` (file or folder) into `<parent>/.pending-delete` until undone or finished.
fn park(path: &Path) -> anyhow::Result<Undo> {
    let pending = path.parent().unwrap_or(Path::new(".")).join(".pending-delete");
    std::fs::create_dir_all(&pending)?;
    let to = pending.join(path.file_name().unwrap_or_default());
    std::fs::rename(path, &to)?;
    Ok(Undo::Moved { from: path.to_path_buf(), to })
}

fn restore(u: &Undo) -> anyhow::Result<()> {
    match u {
        Undo::Shot(p) => shots::undo(p),
        Undo::Moved { from, to } => Ok(std::fs::rename(to, from)?),
    }
}

fn finish(u: &Undo) {
    match u {
        Undo::Shot(p) => shots::finish(p),
        Undo::Moved { to, .. } => {
            if trash::delete(to).is_err() {
                let _ = if to.is_dir() { std::fs::remove_dir_all(to) } else { std::fs::remove_file(to) };
            }
        }
    }
}

/// Deletes left waiting when the app quit go to the Trash now.
pub fn flush_pending(folders: &[&Path]) {
    for f in folders {
        for e in std::fs::read_dir(f.join(".pending-delete")).into_iter().flatten().flatten() {
            let _ = trash::delete(e.path());
        }
    }
}

enum Toast {
    Deleted,
    Note(String),
}

/// What's open over the grid.
#[derive(Clone, PartialEq)]
enum Overlay {
    None,
    /// The "…" menu of a card.
    Menu(PathBuf),
    Rename(PathBuf),
}

pub struct Library {
    clipper: WeakEntity<crate::Clipper>,
    items: Vec<Item>,
    scanned: bool,
    filter: Filter,
    query: Entity<InputState>,
    rename: Entity<InputState>,
    thumbs: HashMap<PathBuf, Slot>,
    /// The cards in view when last drawn.
    in_view: Vec<PathBuf>,
    in_flight: usize,
    /// GPU images to free on the next render.
    stale: Vec<Arc<RenderImage>>,
    scroll: ScrollHandle,
    overlay: Overlay,
    /// Keyboard selection (index into the filtered list).
    cursor: Option<usize>,
    /// Pictures picked with ⌘-click or ⇧-click (in the order picked: the PDF page order), for
    /// the image tools. Independent of the keyboard cursor.
    picked: Vec<PathBuf>,
    /// The last card ⌘/plain-picked, the anchor for ⇧-click ranges.
    pick_anchor: Option<PathBuf>,
    deleted: Option<Deleted>,
    toast: Option<(Toast, u64)>,
    toast_seq: u64,
    focus: FocusHandle,
    /// Recordings, exports and screenshots folders (set by the main window).
    folders: (PathBuf, PathBuf, PathBuf),
    /// The screenshot and stop shortcuts, shown in the header.
    keys: (String, String),
    _scan: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl Library {
    pub fn new(clipper: WeakEntity<crate::Clipper>, exports: PathBuf, screenshots: PathBuf, keys: (String, String), window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search by name"));
        let rename = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        let subs = vec![
            cx.subscribe(&query, |this: &mut Self, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.cursor = None;
                    this.scroll.set_offset(point(px(0.), px(0.)));
                    cx.notify();
                }
            }),
            cx.subscribe_in(&rename, window, |this: &mut Self, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.commit_rename(window, cx);
                }
            }),
        ];
        Self {
            clipper,
            items: Vec::new(),
            scanned: false,
            filter: Filter::All,
            query,
            rename,
            thumbs: HashMap::new(),
            in_view: Vec::new(),
            in_flight: 0,
            stale: Vec::new(),
            scroll: ScrollHandle::new(),
            overlay: Overlay::None,
            cursor: None,
            picked: Vec::new(),
            pick_anchor: None,
            deleted: None,
            toast: None,
            toast_seq: 0,
            focus: cx.focus_handle(),
            folders: (crate::recorder::working_root(), exports, screenshots),
            keys,
            _scan: None,
            _subs: subs,
        }
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Shows one kind of item (the sidebar's Library and Screenshots).
    pub fn set_filter(&mut self, f: Filter, cx: &mut Context<Self>) {
        if self.filter != f {
            self.filter = f;
            self.cursor = None;
            self.scroll.set_offset(point(px(0.), px(0.)));
            cx.notify();
        }
    }

    pub fn filter(&self) -> Filter {
        self.filter
    }

    /// The save folder or screenshots folder changed.
    pub fn set_folders(&mut self, exports: PathBuf, screenshots: PathBuf) {
        self.folders.1 = exports;
        self.folders.2 = screenshots;
    }

    /// Re-reads the folders in the background (on show, and after anything was saved).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let (s, e, p) = self.folders.clone();
        let job = cx.background_executor().spawn(async move { scan(&s, &e, &p) });
        self._scan = Some(cx.spawn(async move |this, cx| {
            let items = job.await;
            let _ = this.update(cx, |l, cx| {
                // Thumbnails whose file changed or went away are dropped.
                let keep: HashSet<&PathBuf> = items.iter().map(|i| &i.path).collect();
                let gone: Vec<PathBuf> = l.thumbs.keys().filter(|k| !keep.contains(k)).cloned().collect();
                for k in gone {
                    if let Some(Slot::Ready(t, _)) = l.thumbs.remove(&k) {
                        l.stale.push(t.image);
                    }
                }
                for it in &items {
                    if let Some(old) = l.items.iter().find(|o| o.path == it.path)
                        && (old.modified != it.modified || old.bytes != it.bytes)
                        && let Some(Slot::Ready(t, _)) = l.thumbs.remove(&it.path)
                    {
                        l.stale.push(t.image);
                    }
                }
                l.items = items;
                l.scanned = true;
                cx.notify();
            });
        }));
    }

    fn visible_items(&self, cx: &App) -> Vec<Item> {
        let q = self.query.read(cx).value().to_lowercase();
        let parked = self.deleted.as_ref().map(|d| &d.item.path);
        self.items
            .iter()
            .filter(|i| self.filter.admits(i.kind) && Some(&i.path) != parked)
            .filter(|i| q.is_empty() || i.name.to_lowercase().contains(q.trim()))
            .cloned()
            .collect()
    }

    fn aspect(&self, it: &Item) -> f32 {
        match self.thumbs.get(&it.path) {
            Some(Slot::Ready(t, _)) => t.aspect,
            _ => it.aspect.unwrap_or(16.0 / 10.0),
        }
    }

    fn request_thumb(&mut self, it: &Item, cx: &mut Context<Self>) {
        if self.in_flight >= IN_FLIGHT || self.thumbs.contains_key(&it.path) {
            return;
        }
        self.in_flight += 1;
        self.thumbs.insert(it.path.clone(), Slot::Loading);
        let item = it.clone();
        let job = cx.background_executor().spawn(async move { make_thumb(&item) });
        let path = it.path.clone();
        cx.spawn(async move |this, cx| {
            let t = job.await;
            let _ = this.update(cx, |l, cx| {
                l.in_flight -= 1;
                l.thumbs.insert(path, t.map_or(Slot::Failed, |t| Slot::Ready(t, Instant::now())));
                cx.notify();
            });
        })
        .detach();
    }

    /// Keeps at most `KEEP` decoded thumbnails, releasing those farthest from the view.
    fn evict(&mut self, order: &[PathBuf], first_visible: usize) {
        let ready: Vec<(usize, PathBuf)> = order.iter().enumerate().filter(|(_, p)| matches!(self.thumbs.get(*p), Some(Slot::Ready(..)))).map(|(i, p)| (i, p.clone())).collect();
        if ready.len() <= KEEP {
            return;
        }
        let mut by_far = ready;
        by_far.sort_by_key(|(i, _)| std::cmp::Reverse(i.abs_diff(first_visible)));
        let n = by_far.len() - KEEP;
        for (_, p) in by_far.into_iter().take(n) {
            if let Some(Slot::Ready(t, _)) = self.thumbs.remove(&p) {
                self.stale.push(t.image);
            }
        }
    }

    /// The window closed: keeps only the thumbnails that were in view, so it comes back looking
    /// the same. The others are read from the cache on disk again when they're scrolled to.
    pub fn release(&mut self, window: &mut Window) {
        let gone: Vec<PathBuf> = self.thumbs.iter().filter(|(p, s)| matches!(s, Slot::Ready(..)) && !self.in_view.contains(p)).map(|(p, _)| p.clone()).collect();
        for p in gone {
            if let Some(Slot::Ready(t, _)) = self.thumbs.remove(&p) {
                self.stale.push(t.image);
            }
        }
        for img in self.stale.drain(..) {
            let _ = window.drop_image(img);
        }
    }

    // ---------- actions ----------

    fn with_clipper(&self, cx: &mut App, f: impl FnOnce(&mut crate::Clipper, &mut Context<crate::Clipper>) + 'static) {
        if let Some(c) = self.clipper.upgrade() {
            cx.defer(move |cx| c.update(cx, |c, cx| f(c, cx)));
        }
    }

    fn open(&mut self, it: &Item, export: bool, cx: &mut Context<Self>) {
        self.overlay = Overlay::None;
        match it.kind {
            Kind::Video => {
                let dir = it.path.clone();
                self.with_clipper(cx, move |c, cx| c.open_session(dir, export, cx));
            }
            Kind::Screenshot => {
                let p = it.path.clone();
                cx.defer(move |cx| crate::editor::view::open_with(p, export, cx));
            }
            Kind::Export => {
                let _ = std::process::Command::new("open").arg(&it.path).spawn();
            }
        }
    }

    /// Whether the image tools can take this item (pictures, not recordings or videos).
    fn is_picture(it: &Item) -> bool {
        it.kind != Kind::Video && crate::imaging::decode::accepted(&it.path)
    }

    /// ⌘-click toggles a card in the pick; ⇧-click picks the range from the last one.
    fn toggle_pick(&mut self, it: &Item, range: bool, cx: &mut Context<Self>) {
        if !Self::is_picture(it) {
            self.note("Only pictures can be picked for the image tools.", cx);
            return;
        }
        if range && let Some(anchor) = self.pick_anchor.clone() {
            let list = self.visible_items(cx);
            if let (Some(a), Some(b)) = (list.iter().position(|i| i.path == anchor), list.iter().position(|i| i.path == it.path)) {
                let (lo, hi) = (a.min(b), a.max(b));
                for i in &list[lo..=hi] {
                    if Self::is_picture(i) && !self.picked.contains(&i.path) {
                        self.picked.push(i.path.clone());
                    }
                }
                cx.notify();
                return;
            }
        }
        if let Some(k) = self.picked.iter().position(|p| *p == it.path) {
            self.picked.remove(k);
        } else {
            self.picked.push(it.path.clone());
        }
        self.pick_anchor = Some(it.path.clone());
        cx.notify();
    }

    /// Opens the image tools on the picked pictures.
    fn send_picked(&mut self, mode: crate::tools::Mode, cx: &mut Context<Self>) {
        let paths = std::mem::take(&mut self.picked);
        self.overlay = Overlay::None;
        crate::tools::open(mode, paths, cx);
        cx.notify();
    }

    fn copy(&mut self, it: &Item, cx: &mut Context<Self>) {
        self.overlay = Overlay::None;
        if it.kind == Kind::Screenshot {
            let p = it.path.clone();
            let job = cx.background_executor().spawn(async move { crate::editor::clipboard_png(&p) });
            cx.spawn(async move |this, cx| {
                let res = job.await;
                let _ = this.update(cx, |l, cx| {
                    let ok = res.map(|bytes| crate::editor::put_png(bytes, cx)).is_ok();
                    l.note(if ok { "Copied" } else { "Couldn't copy the image. Open it and try Copy there." }, cx);
                });
            })
            .detach();
        } else {
            // A file reference, like Finder's Copy, so it pastes into chats and folders.
            let file = it.source();
            let job = cx.background_executor().spawn(async move {
                std::process::Command::new("osascript")
                    .arg("-e")
                    .arg(format!("set the clipboard to (POSIX file \"{}\")", file.display().to_string().replace('"', "\\\"")))
                    .status()
                    .is_ok_and(|s| s.success())
            });
            cx.spawn(async move |this, cx| {
                let ok = job.await;
                let _ = this.update(cx, |l, cx| l.note(if ok { "Copied" } else { "Couldn't copy the file. Use Show in folder and copy it there." }, cx));
            })
            .detach();
        }
    }

    fn note(&mut self, text: &str, cx: &mut Context<Self>) {
        self.toast_seq += 1;
        let seq = self.toast_seq;
        self.toast = Some((Toast::Note(text.to_string()), seq));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTE_FOR).await;
            let _ = this.update(cx, |l, cx| {
                if l.toast.as_ref().is_some_and(|t| t.1 == seq) {
                    l.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn delete(&mut self, it: &Item, cx: &mut Context<Self>) {
        self.overlay = Overlay::None;
        // A previous delete finishes now (its undo window is replaced by this one).
        if let Some(d) = self.deleted.take() {
            finish(&d.undo);
        }
        let undo = match it.kind {
            Kind::Screenshot => shots::delete(&it.path).map(Undo::Shot),
            _ => park(&it.path),
        };
        let undo = match undo {
            Ok(u) => u,
            Err(e) => {
                self.note(&format!("Couldn't delete {}: {e}. Check the folder's permissions.", it.name), cx);
                return;
            }
        };
        self.toast_seq += 1;
        let seq = self.toast_seq;
        self.toast = Some((Toast::Deleted, seq));
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            let _ = this.update(cx, |l, cx| {
                if let Some(d) = l.deleted.take() {
                    finish(&d.undo);
                }
                if l.toast.as_ref().is_some_and(|t| t.1 == seq) {
                    l.toast = None;
                }
                l.refresh(cx);
            });
        });
        self.deleted = Some(Deleted { item: it.clone(), undo, _timer: timer });
        cx.notify();
    }

    fn undo_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.deleted.take() {
            if let Err(e) = restore(&d.undo) {
                self.note(&format!("Couldn't restore {}: {e}. It's in the folder's .pending-delete.", d.item.name), cx);
                return;
            }
        }
        self.toast = None;
        self.refresh(cx);
    }

    fn start_rename(&mut self, it: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let stem = match it.kind {
            Kind::Video => it.path.file_name(),
            _ => it.path.file_stem(),
        }
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
        self.rename.update(cx, |s, cx| s.set_value(stem, window, cx));
        let fh = self.rename.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
        self.overlay = Overlay::Rename(it.path.clone());
        cx.notify();
    }

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Overlay::Rename(path) = self.overlay.clone() else { return };
        let name = self.rename.read(cx).value().trim().to_string();
        self.overlay = Overlay::None;
        window.focus(&self.focus, cx);
        if name.is_empty() {
            cx.notify();
            return;
        }
        match rename_item(&path, &name) {
            Ok(_) => self.refresh(cx),
            Err(e) => self.note(&e.to_string(), cx),
        }
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = ev.keystroke.key.as_str();
        let m = ev.keystroke.modifiers;
        if key == "escape" {
            if self.overlay != Overlay::None {
                self.overlay = Overlay::None;
                window.focus(&self.focus, cx);
                cx.notify();
            } else if !self.picked.is_empty() {
                self.picked.clear();
                cx.notify();
            }
            return;
        }
        // Keys typed in the search or rename field (Return, arrows, ⌘C) are the field's, not
        // the grid's.
        if self.overlay != Overlay::None || ui::typing(window) {
            return;
        }
        let list = self.visible_items(cx);
        if list.is_empty() {
            return;
        }
        let width = self.grid_width(window);
        let aspects: Vec<f32> = list.iter().map(|i| self.aspect(i)).collect();
        let (_, rects, _) = masonry(&aspects, width, CARD_GAP, LABEL_H);
        let cur = self.cursor.unwrap_or(0).min(list.len() - 1);
        // Arrow keys move to the nearest card in that direction.
        let pick = |dx: f32, dy: f32| -> Option<usize> {
            let (x, y, w, h) = rects[cur];
            let (cx0, cy0) = (x + w / 2.0, y + h / 2.0);
            rects
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != cur)
                .filter_map(|(i, &(x2, y2, w2, h2))| {
                    let (vx, vy) = (x2 + w2 / 2.0 - cx0, y2 + h2 / 2.0 - cy0);
                    let along = vx * dx + vy * dy;
                    (along > 1.0).then(|| (i, along + (vx * dy - vy * dx).abs() * 2.0))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        };
        let next = match key {
            "left" => pick(-1.0, 0.0),
            "right" => pick(1.0, 0.0),
            "up" => pick(0.0, -1.0),
            "down" => pick(0.0, 1.0),
            "enter" if self.cursor.is_some() => {
                self.open(&list[cur], false, cx);
                return;
            }
            "backspace" | "delete" if m.platform && self.cursor.is_some() => {
                self.delete(&list[cur], cx);
                return;
            }
            "c" if m.platform && self.cursor.is_some() => {
                self.copy(&list[cur], cx);
                return;
            }
            "e" if m.platform && self.cursor.is_some() => {
                self.open(&list[cur], true, cx);
                return;
            }
            _ => return,
        };
        let i = if self.cursor.is_none() { Some(0) } else { next };
        if let Some(i) = i {
            self.cursor = Some(i);
            // Keep it in view.
            let (_, y, _, h) = rects[i];
            let y = y + GRID_TOP;
            let h = h + LABEL_H;
            let view = f32::from(self.scroll.bounds().size.height);
            let off = -f32::from(self.scroll.offset().y);
            if y < off {
                self.scroll.set_offset(point(px(0.), px(-(y - tk::S4))));
            } else if y + h > off + view {
                self.scroll.set_offset(point(px(0.), px(-(y + h - view + tk::S4))));
            }
            cx.stop_propagation();
            cx.notify();
        }
    }

    // ---------- render pieces ----------

    /// Width of the grid: the page without the Tools column and the margins.
    fn grid_width(&self, window: &Window) -> f32 {
        let page = f32::from(window.viewport_size().width) - crate::nav::width(window);
        (page - ASIDE_W - tk::PAGE_X * 2.0).max(380.0)
    }

    /// Search on the left; on the right the two shortcuts that work from anywhere, and Import.
    fn top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let key = |icon: gpui_kit::component::Icon, fill: u32, label: String| {
            div()
                .h(px(36.))
                .pl(px(tk::S1 + 1.0))
                .pr(px(tk::S3 + 2.0))
                .flex()
                .items_center()
                .gap(px(tk::S2))
                .rounded_full()
                .text_size(px(tk::T13))
                .text_color(rgb(tk::text()))
                .child(div().size(px(26.)).flex_none().rounded_full().bg(rgb(fill)).flex().items_center().justify_center().child(icon.size(px(14.)).text_color(rgb(tk::INK))))
                .child(label)
        };
        let keys = div()
            .flex()
            .items_center()
            .p(px(tk::S1))
            .rounded_full()
            .bg(rgb(tk::card()))
            .child(
                ui::focusable(key(icons::corners(), tk::accent(), format!("{} screenshot", self.keys.0)).id("key-shot").cursor_pointer().hover(|d| d.bg(rgb(tk::pressed()))).tooltip(crate::tip("Take a screenshot")))
                    .on_click(cx.listener(|l, _: &ClickEvent, _, cx| l.with_clipper(cx, |c, cx| c.take_screenshot(true, cx)))),
            )
            .child(ui::vdivider(20.).mx(px(tk::S1)).bg(rgb(tk::line_strong())))
            .child(key(icons::stop(), tk::PAPER, format!("{} stop", self.keys.1)).id("key-stop").tooltip(crate::tip("Stops a recording from any app")));
        let search = div()
            .w_full()
            .max_w(px(480.))
            .flex()
            .items_center()
            .gap(px(tk::S2))
            .child(icons::search().size(px(tk::ICON)).text_color(rgb(tk::text_soft())))
            .child(div().flex_1().min_w_0().child(Input::new(&self.query).appearance(false).cleanable(true).text_size(px(tk::T14))));
        let import = ui::secondary_button("import")
            .icon(icons::import())
            .label("Import")
            .tooltip("Edit images from your Mac")
            .on_click(cx.listener(|l, _: &ClickEvent, _, cx| l.with_clipper(cx, |c, cx| c.choose_images(cx))));
        ui::page_header(search, div().flex().items_center().gap(px(tk::S4)).child(keys).child(import))
    }

    /// The band at the top: what the app is for, its two actions, and three ways to start.
    fn hero(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = f32::from(window.viewport_size().width) - crate::nav::width(window);
        let wide = page >= 980.0;
        let me = cx.weak_entity();
        let record = move |ratio: crate::layout::Ratio| {
            let me = me.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |l, cx| {
                    l.with_clipper(cx, move |c, cx| {
                        c.set_ratio(ratio, cx);
                        c.show_studio(cx);
                    })
                });
            }
        };
        let shot = || cx.listener(|l: &mut Self, _: &ClickEvent, _, cx| l.with_clipper(cx, |c, cx| c.take_screenshot(true, cx)));
        let shot_tile = ui::tile("t-shot", 3, "Screenshot\nto edit", Drawing::Screenshot, false).on_click(shot());
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(tk::S4 - 2.0))
            .child(ui::hero_eyebrow("Vertical demos with captions, webcam and zoom"))
            .child(ui::headline("Record once.\nPost everywhere.", if wide { tk::T46 } else { tk::T36 }))
            .child(
                div()
                    .pt(px(tk::S3))
                    .flex()
                    .gap(px(tk::S3))
                    .child(
                        ui::primary_button("hero-record")
                            .child(div().size(px(10.)).rounded_full().bg(rgb(tk::on_accent())))
                            .child("Record screen")
                            .on_click(cx.listener(|l, _: &ClickEvent, _, cx| l.with_clipper(cx, |c, cx| c.show_studio(cx)))),
                    )
                    .child(ui::hero_button("hero-shot", cx).icon(icons::corners()).label("Take screenshot").on_click(shot())),
            );
        let tiles = vec![
            ui::tile("t-vertical", 1, "Vertical\n9:16", Drawing::Vertical, false).on_click(record(crate::layout::Ratio::Portrait)),
            ui::tile("t-landscape", 2, "Landscape\n16:9", Drawing::Landscape, true).on_click(record(crate::layout::Ratio::Landscape)),
            shot_tile,
        ];
        ui::hero().h(px(HERO_H)).pl(px(36.)).child(text).child(ui::tiles("start-tiles", ui::tiles_w(3, ui::tiles_bleed(page)), tiles).restrict_scroll_to_axis())
    }

    fn filters(&self, cx: &mut Context<Self>) -> ui::Choices {
        let items = Filter::ALL
            .into_iter()
            .map(|f| {
                let on: ui::OnClick = Box::new(cx.listener(move |l, _: &ClickEvent, _, cx| {
                    l.filter = f;
                    l.cursor = None;
                    cx.notify();
                }));
                (SharedString::from(f.label()), self.filter == f, on)
            })
            .collect();
        ui::pill_tabs("lib-filter", items)
    }

    /// The column at the right: the image tools, and a place to drop pictures to edit.
    fn aside(&self, cx: &mut Context<Self>) -> Div {
        use crate::tools::Mode;
        let picked = self.picked.len();
        let tool = |id: &'static str, icon: gpui_kit::component::Icon, title: &'static str, detail: &'static str, mode: Mode, cx: &mut Context<Self>| {
            ui::focusable(ui::card().id(id).p(px(tk::S3 + 2.0)).flex().items_center().gap(px(tk::S3)).cursor_pointer().hover(|d| d.bg(rgb(tk::pressed()))))
                .child(ui::ring_icon(icon, true))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(tk::T14)).font_weight(FontWeight::MEDIUM).child(title))
                        .child(div().text_size(px(tk::T12)).line_height(px(17.)).text_color(rgb(tk::text_soft())).child(if picked > 0 { format!("{picked} picked") } else { detail.to_string() })),
                )
                .on_click(cx.listener(move |l, _: &ClickEvent, _, cx| l.send_picked(mode, cx)))
        };
        let drop = ui::focusable(
            div()
                .id("drop-edit")
                .min_h(px(78.))
                .px(px(tk::S4))
                .flex()
                .items_center()
                .justify_center()
                .text_center()
                .rounded(px(tk::R_TILE))
                .border_1()
                .border_dashed()
                .border_color(ui::hairline_strong())
                .cursor_pointer()
                .text_size(px(tk::T13))
                .line_height(px(18.))
                .text_color(rgb(tk::text_soft()))
                .hover(|d| d.border_color(rgb(tk::PAPER_SOFT)).text_color(rgb(tk::text())))
                .drag_over::<ExternalPaths>(|d, _, _, _| d.border_color(rgb(tk::accent())).text_color(rgb(tk::text()))),
        )
        .child(div().w(px(220.)).child("Drop PNG, JPG, HEIC and more here to open them in the editor"))
        .on_click(cx.listener(|l, _: &ClickEvent, _, cx| l.with_clipper(cx, |c, cx| c.choose_images(cx))));
        div()
            .w(px(ASIDE_W))
            .flex_none()
            .border_l_1()
            .border_color(ui::hairline())
            .px(px(tk::S7))
            .pt(px(tk::S6))
            .pb(px(tk::S7))
            .flex()
            .flex_col()
            .gap(px(tk::S2 + 2.0))
            .child(ui::heading("Tools").pb(px(tk::S1)))
            .child(tool("t-compress", icons::compress(), "Compress", "Smaller PNG, JPG and WebP files", Mode::Compress, cx))
            .child(tool("t-convert", icons::convert(), "Convert", "PNG, JPG, WebP, HEIC, AVIF and more", Mode::Convert, cx))
            .child(tool("t-cutout", icons::cutout(), "Remove background", "Cut out the subject of a picture", Mode::Cutout, cx))
            .child(tool("t-pdf", icons::document(), "Merge into one PDF", "Reorder pages, A4 or Letter", Mode::Pdf, cx))
            .child(ui::eyebrow("Edit images from your Mac").pt(px(tk::S4)))
            .child(drop)
    }

    /// Puts the picked pictures on a new board and opens it in the editor.
    fn merge_picked(&mut self, cx: &mut Context<Self>) {
        let most = crate::editor::merge::MAX_IMAGES;
        if self.picked.len() > most {
            self.note(&format!("A merge holds up to {most} pictures."), cx);
            return;
        }
        let paths = std::mem::take(&mut self.picked);
        let folder = self.folders.2.clone();
        let work = cx.background_executor().spawn(async move {
            let made = crate::editor::view::new_merge(&paths, &folder);
            (paths, made)
        });
        let saving = crate::updater::Saving::start();
        cx.spawn(async move |this, cx| {
            let (paths, made) = work.await;
            drop(saving);
            let _ = this.update(cx, |l, cx| {
                match made {
                    // After this update: the editor's window reads the Library.
                    Ok(path) => cx.defer(move |cx| crate::editor::view::open(path, cx)),
                    Err(e) => {
                        // Picked again, unless another pick started meanwhile.
                        if l.picked.is_empty() {
                            l.picked = paths;
                        }
                        l.note(&format!("Couldn't merge these pictures: {e}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The light bar over the grid while pictures are picked.
    fn pick_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::tools::Mode;
        let n = self.picked.len();
        // GPUI takes one hover style per element, so it comes in here.
        let item = |id: &'static str, label: &'static str, hover: u32| {
            ui::focusable(
                div()
                    .id(id)
                    .h(px(38.))
                    .px(px(tk::S3 + 2.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .rounded_full()
                    .cursor_pointer()
                    .text_size(px(tk::T13))
                    .hover(|d| d.bg(rgb(hover))),
            )
            .child(label)
        };
        let send = |id: &'static str, label: &'static str, mode: Mode, cx: &mut Context<Self>| item(id, label, tk::PAPER_PRESSED).on_click(cx.listener(move |l, _: &ClickEvent, _, cx| l.send_picked(mode, cx)));
        // Merging needs two pictures; with one, the first tool is the main action.
        let merge = (n >= 2).then(|| {
            item("p-merge", "Merge", tk::accent_soft())
                .bg(rgb(tk::accent()))
                .font_weight(FontWeight::SEMIBOLD)
                .tooltip(crate::tip("On one canvas, in the editor"))
                .on_click(cx.listener(|l, _: &ClickEvent, _, cx| l.merge_picked(cx)))
        });
        div().absolute().bottom(px(tk::S6)).left(px(tk::PAGE_X)).right(px(tk::PAGE_X)).flex().child(motion::enter(
            "pick-bar",
            motion::LIFT,
            div()
                .occlude()
                .flex()
                .items_center()
                .gap(px(tk::S1))
                .pl(px(tk::S4 + 2.0))
                .pr(px(6.))
                .h(px(50.))
                .rounded_full()
                .bg(rgb(tk::PAPER))
                .text_color(rgb(tk::INK))
                .shadow(ui::float_shadow())
                .child(div().flex_none().pr(px(tk::S2 + 2.0)).text_size(px(tk::T13)).font_weight(FontWeight::SEMIBOLD).font_features(ui::tnum()).child(format!("{n} picture{} picked", if n == 1 { "" } else { "s" })))
                .children(merge)
                .child(send("p-compress", "Compress", Mode::Compress, cx))
                .child(send("p-convert", "Convert", Mode::Convert, cx))
                .child(send("p-cutout", "Remove background", Mode::Cutout, cx))
                .child(send("p-pdf", "Merge into PDF", Mode::Pdf, cx))
                .child(
                    item("p-clear", "Clear", tk::PAPER_PRESSED)
                        .gap(px(tk::S1))
                        .bg(rgb(tk::PAPER_PRESSED))
                        .child(div().text_color(rgb(tk::PAPER_SOFT)).child("Esc"))
                        .on_click(cx.listener(|l, _: &ClickEvent, _, cx| {
                            l.picked.clear();
                            cx.notify();
                        })),
                )
        ))
    }

    fn empty(&self, searching: bool) -> impl IntoElement {
        let (title, hint) = if searching {
            ("No matches", "Try another name, or pick All above.")
        } else {
            ("Nothing here yet", "Record your screen or take a screenshot. Everything you make shows up here.")
        };
        div()
            .w_full()
            .min_h(px(220.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(tk::S2))
            .rounded(px(tk::R_TILE))
            .border_1()
            .border_dashed()
            .border_color(ui::hairline_strong())
            .child(ui::heading(title))
            .child(ui::hint(hint).text_size(px(tk::T13)).text_center())
    }

    fn card(&self, i: usize, it: &Item, (x, y, w, h): (f32, f32, f32, f32), window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let thumb = match self.thumbs.get(&it.path) {
            Some(Slot::Ready(t, at)) => Some((t, motion::loaded(*at, window))),
            _ => None,
        };
        let duration = thumb.and_then(|(t, _)| t.duration).map(|d| {
            let s = d.round() as u64;
            format!("{}:{:02}", s / 60, s % 60)
        });
        let meta = card_meta(it, self.aspect(it), SystemTime::now());
        let selected = self.cursor == Some(i);
        let picked = self.picked.contains(&it.path);
        let menu_open = self.overlay == Overlay::Menu(it.path.clone());
        let id = gpui_kit::ElementId::Name(format!("card:{}", it.path.display()).into());
        // How much of the hover look shows.
        let (over, on_hover) = motion::hover((id.clone(), "hover"), selected || menu_open, window, cx);
        let action = |key: &'static str, icon: gpui_kit::component::Icon, tip: &'static str| {
            ui::disc_button(gpui_kit::ElementId::Name(format!("{key}:{i}").into()), icon, tip, cx).size(px(tk::CONTROL_H)).bg(rgb(tk::DARK.void))
        };
        let (a, b, c, d) = (it.clone(), it.clone(), it.clone(), it.clone());
        let edit_label = match it.kind {
            Kind::Export => "Open",
            _ => "Edit",
        };
        // On hover the picture dims and its actions show: the main one at the top right, the
        // rest at the bottom right.
        let overlay = div()
            .absolute()
            .inset_0()
            .rounded(px(tk::R_TILE))
            .bg(tk::scrim(0.4))
            .opacity(over)
            .child(
                div().absolute().top(px(tk::S2 + 2.0)).right(px(tk::S2 + 2.0)).child(
                    ui::paper_button(gpui_kit::ElementId::Name(format!("edit:{i}").into()), cx)
                        .label(edit_label)
                        .tooltip(if it.kind == Kind::Export { "Open in its app" } else { "Edit  Return" })
                        .on_click(cx.listener(move |l, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            l.open(&a, false, cx);
                        })),
                ),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(tk::S2 + 2.0))
                    .right(px(tk::S2 + 2.0))
                    .flex()
                    .gap(px(tk::S1 + 2.0))
                    .child(action("copy", icons::copy(), "Copy  ⌘C").on_click(cx.listener(move |l, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        l.copy(&b, cx);
                    })))
                    .when(it.kind != Kind::Export, |row| {
                        row.child(action("export", icons::export(), "Export  ⌘E").on_click(cx.listener(move |l, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            l.open(&c, true, cx);
                        })))
                    })
                    .child(action("more", icons::more(), "More").on_click(cx.listener(move |l, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        l.overlay = if l.overlay == Overlay::Menu(d.path.clone()) { Overlay::None } else { Overlay::Menu(d.path.clone()) };
                        cx.notify();
                    }))),
            );
        let open_item = it.clone();
        let pick_item = it.clone();
        let picture = Self::is_picture(it);
        div()
            .id(id)
            .on_hover(on_hover)
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h + LABEL_H))
            .tab_index(0)
            .cursor_pointer()
            .child(
                div()
                    .relative()
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(tk::R_TILE))
                    .overflow_hidden()
                    .bg(rgb(tk::card()))
                    .when(selected, |d| d.shadow(ui::focus_ring()))
                    .children(thumb.map(|(t, shown)| img(t.image.clone()).absolute().inset_0().size_full().rounded(px(tk::R_TILE)).object_fit(ObjectFit::Cover).opacity(shown)))
                    .when(thumb.is_none() && matches!(self.thumbs.get(&it.path), Some(Slot::Failed)), |d| {
                        d.flex().items_center().justify_center().child(if it.is_movie() { icons::film() } else { icons::image() }.size(px(28.)).text_color(rgb(tk::text_soft())))
                    })
                    .children(duration.map(|d| {
                        div()
                            .absolute()
                            .right(px(tk::S2))
                            .bottom(px(tk::S2))
                            .h(px(20.))
                            .px(px(tk::S2))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .bg(tk::alpha(tk::DARK.void, 0.85))
                            .text_size(px(tk::T11))
                            .font_weight(FontWeight::MEDIUM)
                            .font_features(ui::tnum())
                            .text_color(rgb(tk::DARK.text))
                            .opacity(1.0 - over)
                            .child(d)
                    }))
                    .child(overlay)
                    .when(picked, |d| d.child(div().absolute().inset_0().rounded(px(tk::R_TILE)).border_2().border_color(rgb(tk::accent()))))
                    // Pick for the image tools: a round check at the top left.
                    .when(picture, |d| {
                        d.child(
                            div()
                                .id(gpui_kit::ElementId::Name(format!("pick:{i}").into()))
                                .absolute()
                                .top(px(tk::S2 + 2.0))
                                .left(px(tk::S2 + 2.0))
                                .size(px(24.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .when(picked, |d| d.bg(rgb(tk::selected())).child(icons::check().size(px(14.)).text_color(rgb(tk::on_selected()))))
                                .when(!picked, |d| d.border_1().border_color(tk::alpha(tk::WHITE, 0.75)).bg(tk::scrim(0.35)).hover(|d| d.bg(tk::scrim(0.6))))
                                .tooltip(crate::tip("Pick for the image tools"))
                                .on_click(cx.listener(move |l, ev: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    l.toggle_pick(&pick_item, ev.modifiers().shift, cx);
                                })),
                        )
                    }),
            )
            // Name and kind under the picture.
            .child(
                div()
                    .pt(px(tk::S2))
                    .px(px(tk::S1))
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(tk::T13)).line_height(px(18.)).font_weight(FontWeight::MEDIUM).text_color(rgb(tk::text())).truncate().child(it.name.clone()))
                    .child(div().text_size(px(tk::T12)).font_features(ui::tnum()).text_color(rgb(tk::text_soft())).truncate().child(meta)),
            )
            .focus_visible(|s| s.shadow(ui::focus_ring()))
            .on_click(cx.listener(move |l, ev: &ClickEvent, _, cx| {
                if l.overlay != Overlay::None {
                    l.overlay = Overlay::None;
                    cx.notify();
                    return;
                }
                // ⌘ or ⇧, or any click while picking: pick instead of opening.
                let m = ev.modifiers();
                if m.platform || m.shift || !l.picked.is_empty() {
                    l.toggle_pick(&open_item, m.shift, cx);
                    return;
                }
                l.open(&open_item, false, cx);
            }))
            .into_any_element()
    }

    fn card_menu(&self, it: &Item, (x, y, w, h): (f32, f32, f32, f32), cx: &mut Context<Self>) -> impl IntoElement {
        let (a, b, c) = (it.clone(), it.clone(), it.clone());
        let menu = ui::menu(220.)
            .child(ui::menu_item("m-rename", Some(icons::edit()), "Rename").on_click(cx.listener(move |l, _: &ClickEvent, window, cx| l.start_rename(&a, window, cx))))
            .child(ui::menu_item("m-reveal", Some(icons::folder()), "Show in folder").on_click(cx.listener(move |l, _: &ClickEvent, _, cx| {
                l.overlay = Overlay::None;
                cx.reveal_path(&b.source());
                cx.notify();
            })))
            .child(ui::danger_menu_item("m-delete", icons::trash(), "Delete").on_click(cx.listener(move |l, _: &ClickEvent, _, cx| l.delete(&c, cx))));
        div()
            .absolute()
            .left(px(x + w - 220.0 - tk::S3).max(px(x)))
            .top(px(y + h - tk::S1))
            .occlude()
            .child(motion::enter(gpui_kit::ElementId::Name(format!("menu:{}", it.path.display()).into()), motion::DROP, menu))
    }

    fn rename_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let close = |l: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
            l.overlay = Overlay::None;
            window.focus(&l.focus, cx);
            cx.notify();
        };
        let card = ui::popover()
            .w(px(400.))
            .p(px(tk::S6))
            .flex()
            .flex_col()
            .gap(px(tk::S3))
            .child(ui::heading("Rename"))
            .child(Input::new(&self.rename).large())
            .child(
                div()
                    .pt(px(tk::S2))
                    .flex()
                    .justify_end()
                    .gap(px(tk::S2))
                    .child(ui::ghost_button("rename-cancel").label("Cancel").on_click(cx.listener(close)))
                    .child(ui::primary_button("rename-ok").label("Rename").on_click(cx.listener(|l, _: &ClickEvent, window, cx| l.commit_rename(window, cx)))),
            );
        ui::modal("rename", 0.32, card, Box::new(cx.listener(close)))
    }
}

/// Renames a library item on disk: a session folder, or a file and its project file.
pub fn rename_item(path: &Path, name: &str) -> anyhow::Result<PathBuf> {
    if name.contains('/') || name.starts_with('.') {
        anyhow::bail!("Names can't start with a dot or contain a slash. Pick another name.");
    }
    let is_dir = path.is_dir();
    let new = match (is_dir, path.extension()) {
        (false, Some(e)) => path.with_file_name(format!("{name}.{}", e.to_string_lossy())),
        _ => path.with_file_name(name),
    };
    if new == path {
        return Ok(new);
    }
    if new.exists() {
        anyhow::bail!("Something called \"{name}\" is already there. Pick another name.");
    }
    std::fs::rename(path, &new)?;
    if !is_dir {
        let old_side = crate::editor::doc::Document::sidecar_path(path);
        if old_side.exists() {
            let _ = std::fs::rename(&old_side, crate::editor::doc::Document::sidecar_path(&new));
        }
    }
    Ok(new)
}

/// The line under a card's name: its shape or kind, its size for finished files, and when it
/// was made ("9:16 · Today", "GIF · 4.1 MB · Mon").
fn card_meta(it: &Item, aspect: f32, now: SystemTime) -> String {
    let shape = if aspect < 0.7 { "9:16" } else if aspect > 1.45 { "16:9" } else { "1:1" };
    let what = match it.kind {
        Kind::Video => "Recording".to_string(),
        Kind::Screenshot => "Screenshot".to_string(),
        Kind::Export if it.is_movie() => format!("{} · {shape}", ext(&it.path).to_uppercase()),
        Kind::Export => ext(&it.path).to_uppercase().replace("JPEG", "JPG").replace("WEBP", "WebP"),
    };
    let size = (it.kind != Kind::Screenshot).then(|| human_size(it.bytes));
    [Some(what), size, Some(day_label(it.modified, now))].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// "Today", "Yesterday", a weekday this week, else "Nov 14".
pub(crate) fn day_label(t: SystemTime, now: SystemTime) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (then, today) = (local_day(t), local_day(now));
    match today.number - then.number {
        i64::MIN..=0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => DAYS[then.weekday % 7].into(),
        _ => format!("{} {}", MONTHS[then.month % 12], then.day),
    }
}

/// A calendar day where this Mac is.
struct LocalDay {
    /// Days since January 1, 1970.
    number: i64,
    month: usize,
    day: i32,
    weekday: usize,
}

fn local_day(t: SystemTime) -> LocalDay {
    /// The C library's `struct tm` (macOS).
    #[repr(C)]
    #[derive(Default)]
    struct Tm {
        sec: i32,
        min: i32,
        hour: i32,
        mday: i32,
        mon: i32,
        year: i32,
        wday: i32,
        yday: i32,
        isdst: i32,
        gmtoff: i64,
        zone: usize,
    }
    unsafe extern "C" {
        fn localtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let secs = t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let mut tm = Tm::default();
    // SAFETY: both pointers are valid for the call and `Tm` has the C struct's layout.
    unsafe { localtime_r(&secs, &mut tm) };
    LocalDay { number: (secs + tm.gmtoff).div_euclid(86_400), month: tm.mon.max(0) as usize, day: tm.mday, weekday: tm.wday.max(0) as usize }
}

fn human_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{:.0} KB", (b / 1e3).max(1.0))
    }
}

impl Render for Library {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for img in self.stale.drain(..) {
            let _ = window.drop_image(img);
        }
        if !self.scanned && self._scan.is_none() {
            self.refresh(cx);
        }
        let list = self.visible_items(cx);
        let width = self.grid_width(window);
        let view_h = {
            let h = f32::from(self.scroll.bounds().size.height);
            if h > 10.0 { h } else { f32::from(window.viewport_size().height) }
        };
        let aspects: Vec<f32> = list.iter().map(|i| self.aspect(i)).collect();
        let (_, rects, total) = masonry(&aspects, width, CARD_GAP, LABEL_H);
        let top = -f32::from(self.scroll.offset().y) - GRID_TOP;
        let (lo, hi) = (top - view_h * 0.5, top + view_h * 1.5);
        let shown: Vec<usize> = (0..list.len()).filter(|&i| rects[i].1 + rects[i].3 >= lo && rects[i].1 <= hi).collect();
        // Thumbnails: what's on screen first, then a little ahead.
        let on_screen: Vec<usize> = shown.iter().copied().filter(|&i| rects[i].1 + rects[i].3 >= top && rects[i].1 <= top + view_h).collect();
        for &i in on_screen.iter().chain(shown.iter()) {
            let it = list[i].clone();
            self.request_thumb(&it, cx);
        }
        self.in_view = on_screen.iter().map(|&i| list[i].path.clone()).collect();
        let order: Vec<PathBuf> = list.iter().map(|i| i.path.clone()).collect();
        self.evict(&order, shown.first().copied().unwrap_or(0));

        let searching = !self.query.read(cx).value().is_empty() || self.filter != Filter::All;
        let mut grid = div().relative().w(px(width)).h(px(total + GRID_END));
        for &i in &shown {
            grid = grid.child(self.card(i, &list[i], rects[i], window, cx));
        }
        let menu = match &self.overlay {
            Overlay::Menu(p) => list.iter().position(|i| &i.path == p).map(|i| self.card_menu(&list[i], rects[i], cx).into_any_element()),
            _ => None,
        };
        let grid = if list.is_empty() && self.scanned { self.empty(searching).into_any_element() } else { grid.children(menu).into_any_element() };
        let section = div()
            .flex_1()
            .min_w_0()
            .px(px(tk::PAGE_X))
            .pt(px(tk::S6))
            .flex()
            .flex_col()
            .gap(px(tk::S5))
            .child(div().h(px(ui::ICON_BTN)).flex_none().flex().items_center().justify_between().gap(px(tk::S3)).child(ui::heading("Library")).child(self.filters(cx)))
            .child(grid);
        // The whole page scrolls; only the search bar stays.
        let body = div()
            .id("library-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            // A sideways swipe is for the tiles on the hero, never a scroll down the page.
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .flex()
            .flex_col()
            .child(self.hero(window, cx))
            .child(div().flex_1().flex_shrink_0().mt(px(tk::S7)).border_t_1().border_color(ui::hairline()).flex().child(section).child(self.aside(cx)));
        let toast = self.toast.as_ref().map(|(t, seq)| {
            let (pill, lasts) = match t {
                Toast::Deleted => (ui::toast_pill().child("Deleted").child(ui::paper_button("undo-delete", cx).label("Undo").on_click(cx.listener(|l, _: &ClickEvent, _, cx| l.undo_delete(cx)))), UNDO_FOR),
                Toast::Note(s) => (ui::toast_pill().pr(px(tk::S4)).child(s.clone()), NOTE_FOR),
            };
            ui::toast_layer(gpui_kit::ElementId::Name(format!("lib-toast-{seq}").into()), pill, Some(lasts))
        });
        div()
            .id("library")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(tk::void()))
            .text_color(rgb(tk::text()))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            // Pictures dropped anywhere on the page open in the editor.
            .on_drop(cx.listener(|l, paths: &ExternalPaths, _, cx| {
                let paths = paths.paths().to_vec();
                l.with_clipper(cx, move |c, cx| c.edit_images(paths, cx));
            }))
            .child(self.top_bar(cx))
            .child(body)
            .when(matches!(self.overlay, Overlay::Rename(_)), |d| d.child(self.rename_dialog(cx)))
            .when(!self.picked.is_empty() && self.toast.is_none(), |d| d.child(self.pick_bar(cx)))
            .children(toast)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masonry_columns_follow_width_and_keep_aspect() {
        let a = vec![16.0 / 9.0, 9.0 / 16.0, 1.0, 16.0 / 9.0];
        let (cols, rects, total) = masonry(&a, 822.0, 18.0, 0.0);
        assert_eq!(cols, 4);
        for (r, &asp) in rects.iter().zip(&a) {
            assert!((r.2 / r.3 - asp).abs() < 0.02, "{r:?} vs {asp}");
        }
        assert!(total > 0.0);
        assert_eq!(masonry(&a, 300.0, 16.0, 0.0).0, 2, "never fewer than 2");
        assert_eq!(masonry(&a, 5000.0, 16.0, 0.0).0, 6, "never more than 6");
        // Cards go to the shortest column, so columns stay even.
        let many = vec![1.0; 12];
        let (_, r, _) = masonry(&many, 822.0, 16.0, 0.0);
        assert_eq!(r[4].1, r[0].1 + r[0].3 + 16.0);
        // The name under each card pushes the next one down.
        let (_, r, _) = masonry(&many, 822.0, 16.0, 44.0);
        assert_eq!(r[4].1, r[0].1 + r[0].3 + 44.0 + 16.0);
    }

    #[test]
    fn masonry_lays_out_a_thousand_items_fast() {
        let a: Vec<f32> = (0..1000).map(|i| if i % 3 == 0 { 9.0 / 16.0 } else { 16.0 / 9.0 }).collect();
        let t = std::time::Instant::now();
        for _ in 0..100 {
            masonry(&a, 1400.0, 16.0, 44.0);
        }
        assert!(t.elapsed().as_millis() < 200, "{:?}", t.elapsed());
    }

    #[test]
    fn friendly_names() {
        assert_eq!(display_name(Path::new("/x/20261114-020712"), Kind::Video), "Recording Nov 14, 02:07");
        assert_eq!(display_name(Path::new("/x/Screenshot_20261107-100000-2.png"), Kind::Screenshot), "Screenshot Nov 7, 10:00");
        assert_eq!(display_name(Path::new("/x/demo trip.mp4"), Kind::Export), "demo trip");
    }

    #[test]
    fn scans_three_folders_and_renames() {
        let root = std::env::temp_dir().join(format!("clipper-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (s, e, p) = (root.join("s"), root.join("e"), root.join("p"));
        std::fs::create_dir_all(s.join("20261114-020712")).unwrap();
        std::fs::write(s.join("20261114-020712/raw.mp4"), b"x").unwrap();
        std::fs::create_dir_all(s.join("empty")).unwrap();
        std::fs::create_dir_all(&e).unwrap();
        std::fs::write(e.join("clip.gif"), b"x").unwrap();
        std::fs::write(e.join("notes.txt"), b"x").unwrap();
        std::fs::create_dir_all(&p).unwrap();
        image::RgbaImage::new(40, 20).save(p.join("Screenshot_20261114-020000.png")).unwrap();
        image::RgbaImage::new(40, 20).save(p.join("Screenshot_20261114-020000_edited_20261114-020100.png")).unwrap();
        let items = scan(&s, &e, &p);
        let kinds: Vec<Kind> = items.iter().map(|i| i.kind).collect();
        assert_eq!(items.len(), 4, "{items:?}");
        assert_eq!(kinds.iter().filter(|k| **k == Kind::Video).count(), 1);
        assert_eq!(kinds.iter().filter(|k| **k == Kind::Screenshot).count(), 1);
        assert_eq!(kinds.iter().filter(|k| **k == Kind::Export).count(), 2);
        let shot = items.iter().find(|i| i.kind == Kind::Screenshot).unwrap();
        assert_eq!(shot.aspect, Some(2.0));
        // Rename keeps the extension and moves the project file along.
        std::fs::write(crate::editor::doc::Document::sidecar_path(&shot.path), b"{}").unwrap();
        let new = rename_item(&shot.path, "Bug report").unwrap();
        assert_eq!(new.file_name().unwrap(), "Bug report.png");
        assert!(crate::editor::doc::Document::sidecar_path(&new).exists());
        assert!(rename_item(&new, "a/b").is_err());
        // Undoable delete of a session folder.
        let u = park(&s.join("20261114-020712")).unwrap();
        assert!(scan(&s, &e, &p).iter().all(|i| i.kind != Kind::Video));
        restore(&u).unwrap();
        assert!(s.join("20261114-020712/raw.mp4").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
