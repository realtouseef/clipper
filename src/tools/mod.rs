//! The Image tools page: Compress, Convert (to another format), Remove background and Merge
//! into PDF, on pictures dropped, pasted, picked, or sent from the Library and the editor. It's
//! a page of the main window; while a recording is open there it gets a window of its own.
//!
//! State (see docs/state-machines.md): one `Mode`; per picture a `Job` for its compression, a
//! `Job` for its conversion and a `Cut` for its background removal (each Idle → Running →
//! Done/Failed; the jobs are keyed by the settings revision they were made for, so stale
//! results are dropped); one `Preview` render at a time for the cutout stage; at most one batch
//! (`Batch`) and one PDF write (`PdfJob`), each with Cancel.
//!
//! Nothing is overwritten: results go to new files (`name_compressed`, `name.webp`, `name_nobg`)
//! next to the original or into a chosen folder. Edited screenshots are read as rendered
//! (redactions baked).

mod view;
#[cfg(test)]
mod perf;
#[cfg(test)]
mod redaction_tests;

use crate::bgremove::{self, CutFormat, Engine, refine};
use crate::imaging::{self, compress, convert, pdf};
use crate::models;
use crate::theme as tk;
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, Entity, FocusHandle, Global, Pixels, RenderImage, Subscription, TitlebarOptions, WeakEntity, Window, WindowBounds, WindowOptions,
    point, px, size,
};
use image::{GrayImage, RgbaImage};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mode {
    #[default]
    Compress,
    Convert,
    Cutout,
    Pdf,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Compress, Mode::Cutout, Mode::Convert, Mode::Pdf];
    pub fn label(self) -> &'static str {
        match self {
            Mode::Compress => "Compress",
            Mode::Convert => "Convert",
            Mode::Cutout => "Remove background",
            Mode::Pdf => "Merge into one PDF",
        }
    }
}

/// What a cutout is shown (and saved) on.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub enum Backdrop {
    /// Transparent (a checkerboard on screen).
    #[default]
    Transparent,
    Color([u8; 3]),
    /// Any background from the background system.
    Background(crate::backgrounds::Background),
}

/// Remembered between runs (`image-tools.json`).
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Prefs {
    pub compress: compress::Settings,
    pub convert: convert::Settings,
    pub edge: refine::Edge,
    pub engine: Engine,
    pub cut_format: CutFormat,
    /// Also write the mask (`_mask.png`) next to each saved cutout. Off: just the cutout.
    pub save_mask: bool,
    pub backdrop: Backdrop,
    pub brush_size: f32,
    pub brush_hardness: f32,
    pub pdf: pdf::Setup,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            compress: compress::Settings::default(),
            convert: convert::Settings::default(),
            edge: refine::Edge::default(),
            engine: Engine::Standard,
            cut_format: CutFormat::Png,
            save_mask: false,
            backdrop: Backdrop::Transparent,
            brush_size: 40.0,
            brush_hardness: 0.6,
            pdf: pdf::Setup::default(),
        }
    }
}

pub(crate) fn prefs_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Library/Application Support/Clipper/image-tools.json")
}

impl Prefs {
    fn load() -> Self {
        std::fs::read_to_string(prefs_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    fn save(&self) {
        let p = prefs_path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(p, serde_json::to_string_pretty(self).unwrap_or_default());
    }
}

/// A background job's state, keyed by the settings revision it was started for.
#[derive(Clone)]
pub enum Job<T> {
    Idle,
    Running(u64),
    Done(u64, T),
    Failed(u64, String),
}

impl<T> Job<T> {
    fn rev(&self) -> Option<u64> {
        match self {
            Job::Idle => None,
            Job::Running(r) | Job::Done(r, _) | Job::Failed(r, _) => Some(*r),
        }
    }
}

/// One picture's background removal.
pub struct CutData {
    /// The refined mask at full resolution (before edge controls and brushes).
    pub mask: Arc<GrayImage>,
    /// The same at the proxy's size (live preview).
    pub proxy_mask: Arc<GrayImage>,
    /// The cutout on the checkerboard, small, for its card.
    pub thumb: Arc<RenderImage>,
    pub low_confidence: bool,
    pub strokes: Vec<refine::Stroke>,
    pub undone: Vec<refine::Stroke>,
}

pub enum Cut {
    Idle,
    Running,
    Ready(Box<CutData>),
    Failed(String),
}

pub struct Item {
    pub id: u64,
    pub path: PathBuf,
    pub name: String,
    pub bytes: u64,
    /// Upright size in pixels (0 until loaded).
    pub dims: (u32, u32),
    pub thumb: Option<Arc<RenderImage>>,
    /// ≤1600 px, redactions baked, for previews.
    pub proxy: Option<Arc<RgbaImage>>,
    pub load_error: Option<String>,
    pub compressed: Job<Arc<compress::Outcome>>,
    pub converted: Job<Arc<convert::Outcome>>,
    pub cut: Cut,
}

/// The cutout preview render: one at a time; a change during a render asks for one more.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PreviewState {
    Idle,
    Running { again: bool },
}

/// A batch running in the background (compress all, cut out all, save all).
pub struct Batch {
    pub label: &'static str,
    pub cancel: Arc<AtomicBool>,
    pub done: Arc<AtomicUsize>,
    pub total: usize,
}

/// The PDF being written.
pub struct PdfJob {
    pub cancel: Arc<AtomicBool>,
    pub done: Arc<AtomicUsize>,
    pub total: usize,
}

/// A finished PDF: where, pages, bytes.
pub struct PdfDone {
    pub path: PathBuf,
    pub pages: usize,
    pub bytes: u64,
}

/// The before/after pair for the compare slider, at 100% (Compress and Convert).
pub struct Compare {
    pub mode: Mode,
    pub id: u64,
    pub rev: u64,
    pub before: Arc<RgbaImage>,
    pub after: Arc<RgbaImage>,
}

/// A slider in this window.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Knob {
    Quality,
    Feather,
    Shift,
    BrushSize,
    Hardness,
    Margin,
    PdfQuality,
    ConvertQuality,
}

impl Knob {
    fn range(self) -> (f32, f32, f32) {
        match self {
            Knob::Quality | Knob::PdfQuality | Knob::ConvertQuality => (1.0, 100.0, 1.0),
            Knob::Feather => (0.0, 20.0, 1.0),
            Knob::Shift => (-10.0, 10.0, 1.0),
            Knob::BrushSize => (4.0, 300.0, 1.0),
            Knob::Hardness => (0.0, 100.0, 1.0),
            Knob::Margin => (0.0, 24.0, 1.0),
        }
    }
}

/// How long a toast stays.
const TOAST_FOR: Duration = Duration::from_secs(4);

pub struct Tools {
    /// A page of the main window (which draws the sidebar), not a window of its own.
    embedded: bool,
    pub mode: Mode,
    pub items: Vec<Item>,
    pub sel: Option<u64>,
    next_id: u64,
    pub prefs: Prefs,
    /// Bumped when compress settings change; results for older revisions are redone.
    compress_rev: u64,
    compress_due: Option<Instant>,
    /// The same for the conversion settings.
    convert_rev: u64,
    convert_due: Option<Instant>,
    pub reveal: f32,
    pub pan: (f32, f32),
    /// The larger preview: full size for comparing, room to paint with the brushes. The page is
    /// then the preview beside the settings, with the batch as a strip under it.
    pub big: bool,
    /// Keeps the selected picture in view in that strip.
    pub strip: gpui_kit::ScrollHandle,
    /// Keeps the current tool's tile in view.
    pub tiles: gpui_kit::ScrollHandle,
    pub compare: Option<Compare>,
    compare_loading: Option<(Mode, u64, u64)>,
    pub brush: Option<refine::Brush>,
    pub stroke: Option<refine::Stroke>,
    pub preview: Option<(u64, Arc<RenderImage>, (u32, u32))>,
    preview_state: PreviewState,
    /// The compare pair cropped for the stage, keyed by (mode, item, revision, crop rectangle).
    pub compare_view: Option<((Mode, u64, u64, u32, u32, u32, u32), Arc<RenderImage>, Arc<RenderImage>)>,
    /// The selected page's picture for the PDF preview.
    pub page_view: Option<(u64, Arc<RenderImage>)>,
    /// GPU images to free on the next render.
    pub stale: Vec<Arc<RenderImage>>,
    pub bg_picker: Entity<crate::bg_picker::BgPicker>,
    pub download: Option<models::Download>,
    pub download_error: Option<String>,
    pub drag_page: Option<(u64, f32)>,
    pub pdf_job: Option<PdfJob>,
    pub pdf_done: Option<PdfDone>,
    pub batch: Option<Batch>,
    pub toast: Option<(String, bool, Instant)>,
    pub title: Entity<InputState>,
    /// "Custom" max dimension, in pixels.
    pub custom_dim: Entity<InputState>,
    /// The editor this window was opened from ("Add to editor" puts the cutout there).
    pub return_to: Option<PathBuf>,
    pub focus: FocusHandle,
    pub stage: Rc<Cell<Bounds<Pixels>>>,
    pub slider_bounds: Rc<RefCell<HashMap<Knob, Bounds<Pixels>>>>,
    pub slider_drag: Option<Knob>,
    pub list_rows: Rc<RefCell<Vec<(u64, Bounds<Pixels>)>>>,
    _subs: Vec<Subscription>,
}

struct Open(AnyWindowHandle, WeakEntity<Tools>);
impl Global for Open {}

/// What the Image tools are busy with in their own window, if it's open.
pub fn window_busy(cx: &App) -> Option<crate::updater::Busy> {
    cx.try_global::<Open>()?.1.upgrade()?.read(cx).busy()
}

/// Opens the Image tools on `mode`, adding `paths`.
pub fn open(mode: Mode, paths: Vec<PathBuf>, cx: &mut App) {
    open_from(mode, paths, None, cx)
}

/// As `open`, from an editor: "Add to editor" returns the cutout to the picture at `editor`.
pub fn open_from(mode: Mode, paths: Vec<PathBuf>, editor: Option<PathBuf>, cx: &mut App) {
    let (p, e) = (paths.clone(), editor.clone());
    crate::nav::with_main(cx, move |c, _, cx| c.show_tools(mode, p, e, cx), move |cx| open_window(mode, paths, editor, cx));
}

/// The window of its own, for while the main one is busy with a recording.
fn open_window(mode: Mode, paths: Vec<PathBuf>, editor: Option<PathBuf>, cx: &mut App) {
    if let Some(Open(h, v)) = cx.try_global::<Open>()
        && let Some(v) = v.upgrade()
    {
        let h = *h;
        v.update(cx, |t, cx| t.take(mode, paths.clone(), editor.clone(), cx));
        if h.update(cx, |_, window, _| window.activate_window()).is_ok() {
            cx.activate(true);
            return;
        }
    }
    let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
    let opened = gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Image tools".into()), appears_transparent: true, traffic_light_position: Some(point(px(18.), px(19.))) }),
            is_resizable: true,
            window_min_size: Some(size(px(tk::MIN_W), px(tk::MIN_H))),
            ..Default::default()
        },
        cx,
        move |window, cx| {
            cx.new(|cx| {
                let mut t = Tools::new(mode, false, window, cx);
                t.take(mode, paths, editor, cx);
                t
            })
        },
    );
    if let Ok((handle, view)) = opened {
        cx.set_global(Open(handle, view.downgrade()));
        let _ = handle.update(cx, |_, window, cx| {
            window.on_window_should_close(cx, |_, cx| {
                if cx.has_global::<Open>() {
                    cx.remove_global::<Open>();
                }
                true
            });
        });
        cx.activate(true);
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    }
}

/// Longest side of a card's picture, in pixels.
const THUMB: u32 = 640;

/// Where an item's outputs go by default: next to it, unless that folder can't be written
/// (then the screenshots folder).
fn default_dir(path: &Path) -> PathBuf {
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let probe = dir.join(format!(".clippy-write-test-{}", std::process::id()));
    if std::fs::write(&probe, b"").is_ok() {
        let _ = std::fs::remove_file(probe);
        return dir;
    }
    crate::screenshot::Settings::load().folder
}

/// The picture as the tools see it: an edited screenshot as rendered (redactions baked), any
/// other file decoded upright in sRGB.
pub fn load_pixels(path: &Path) -> anyhow::Result<RgbaImage> {
    if crate::editor::load_doc(path).is_some() { crate::editor::baked(path) } else { Ok(imaging::decode::load(path)?.rgba) }
}

/// The backdrop at `w`×`h` (`None` = transparent).
pub fn backdrop_image(b: &Backdrop, w: u32, h: u32, full: bool) -> Option<image::RgbImage> {
    match b {
        Backdrop::Transparent => None,
        Backdrop::Color(c) => Some(image::RgbImage::from_pixel(w, h, image::Rgb(*c))),
        Backdrop::Background(bg) => Some(crate::backgrounds::render::render(bg, w, h, 0.0, full)),
    }
}

/// The finished cutout at full resolution.
pub fn render_cutout(path: &Path, data_mask: &GrayImage, strokes: &[refine::Stroke], edge: &refine::Edge, backdrop: &Backdrop) -> anyhow::Result<(RgbaImage, GrayImage)> {
    let img = load_pixels(path)?;
    if img.dimensions() != data_mask.dimensions() {
        return Err(anyhow::anyhow!("The picture changed since its background was removed"));
    }
    let mask = refine::finish(data_mask, edge, strokes, 1.0);
    let bd = backdrop_image(backdrop, img.width(), img.height(), true);
    Ok((refine::compose(&img, &mask, edge.spill, bd.as_ref()), mask))
}

impl Tools {
    /// Frees the pictures that aren't shown any more.
    pub fn free_stale(&mut self, window: &mut Window) {
        for img in self.stale.drain(..) {
            let _ = window.drop_image(img);
        }
    }

    /// What an update has to wait for here.
    pub fn busy(&self) -> Option<crate::updater::Busy> {
        use crate::updater::Busy;
        if self.batch.is_some() || self.pdf_job.is_some() {
            Some(Busy::Images)
        } else {
            self.download.is_some().then_some(Busy::Downloading)
        }
    }

    pub fn new(mode: Mode, embedded: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let prefs = Prefs::load();
        let start_bg = match &prefs.backdrop {
            Backdrop::Background(b) => b.clone(),
            _ => crate::backgrounds::Background::default(),
        };
        let bg_picker = crate::bg_picker::new_picker(start_bg, false, None, window, cx);
        let title = cx.new(|cx| InputState::new(window, cx).placeholder(pdf::default_title()));
        let custom_dim = cx.new(|cx| InputState::new(window, cx).placeholder("Custom px"));
        if prefs.compress.max_dim != 0 && !compress::MAX_DIMS.contains(&prefs.compress.max_dim) {
            let v = prefs.compress.max_dim.to_string();
            custom_dim.update(cx, |s, cx| s.set_value(v, window, cx));
        }
        if !prefs.pdf.title.is_empty() {
            let t = prefs.pdf.title.clone();
            title.update(cx, |s, cx| s.set_value(t, window, cx));
        }
        let subs = vec![
            cx.subscribe(&bg_picker, |this: &mut Self, _, ev: &crate::bg_picker::PickerEvent, cx| {
                if let crate::bg_picker::PickerEvent::Changed(bg) = ev {
                    this.prefs.backdrop = Backdrop::Background(bg.clone());
                    this.prefs_changed(cx);
                }
            }),
            cx.subscribe(&custom_dim, |this: &mut Self, s, ev: &gpui_kit::component::input::InputEvent, cx| {
                use gpui_kit::component::input::InputEvent;
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    let text = s.read(cx).value().to_string();
                    if let Ok(v) = text.trim().trim_end_matches("px").trim().parse::<u32>()
                        && (16..=20000).contains(&v)
                        && this.prefs.compress.max_dim != v
                    {
                        this.prefs.compress.max_dim = v;
                        this.compress_changed(cx);
                    }
                }
            }),
            cx.subscribe(&title, |this: &mut Self, s, ev: &gpui_kit::component::input::InputEvent, cx| {
                if matches!(ev, gpui_kit::component::input::InputEvent::Change) {
                    this.prefs.pdf.title = s.read(cx).value().to_string();
                    this.prefs.save();
                }
            }),
        ];
        let focus = cx.focus_handle();
        if !embedded {
            window.focus(&focus, cx);
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(60)).await;
                if this.update(cx, |t, cx| t.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            embedded,
            mode,
            items: Vec::new(),
            sel: None,
            next_id: 1,
            prefs,
            compress_rev: 1,
            compress_due: None,
            convert_rev: 1,
            convert_due: None,
            reveal: 0.5,
            pan: (0.0, 0.0),
            big: false,
            strip: gpui_kit::ScrollHandle::new(),
            tiles: gpui_kit::ScrollHandle::new(),
            compare: None,
            compare_loading: None,
            brush: None,
            stroke: None,
            preview: None,
            preview_state: PreviewState::Idle,
            compare_view: None,
            page_view: None,
            stale: Vec::new(),
            bg_picker,
            download: None,
            download_error: None,
            drag_page: None,
            pdf_job: None,
            pdf_done: None,
            batch: None,
            toast: None,
            title,
            custom_dim,
            return_to: None,
            focus,
            stage: Rc::new(Cell::new(Bounds::default())),
            slider_bounds: Rc::new(RefCell::new(HashMap::new())),
            slider_drag: None,
            list_rows: Rc::new(RefCell::new(Vec::new())),
            _subs: subs,
        }
    }

    /// Pictures sent here from somewhere else: switch to `mode` and add them. From an editor,
    /// "Add to editor" returns the cutout to the picture at `editor`.
    pub fn take(&mut self, mode: Mode, paths: Vec<PathBuf>, editor: Option<PathBuf>, cx: &mut Context<Self>) {
        self.set_mode(mode, cx);
        if editor.is_some() {
            self.return_to = editor;
        }
        self.add_paths(paths, cx);
    }

    pub fn selected(&self) -> Option<&Item> {
        self.sel.and_then(|id| self.items.iter().find(|i| i.id == id))
    }

    fn item_mut(&mut self, id: u64) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.id == id)
    }

    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            self.big = false;
            self.tiles.scroll_to_item(Mode::ALL.iter().position(|m| *m == mode).unwrap_or(0));
            self.brush = None;
            self.stroke = None;
            self.pdf_done = None;
            self.schedule(cx);
            self.request_preview(cx);
            cx.notify();
        }
    }

    pub fn show_toast(&mut self, text: impl Into<String>, ok: bool, cx: &mut Context<Self>) {
        self.toast = Some((text.into(), ok, Instant::now()));
        cx.notify();
    }

    /// A setting changed: remember it; compression settings redo the compressions.
    pub fn prefs_changed(&mut self, cx: &mut Context<Self>) {
        self.prefs.save();
        self.request_preview(cx);
        cx.notify();
    }

    pub fn compress_changed(&mut self, cx: &mut Context<Self>) {
        self.compress_rev += 1;
        self.compress_due = Some(Instant::now() + Duration::from_millis(300));
        self.prefs.save();
        cx.notify();
    }

    /// A conversion setting changed: every picture is converted again (debounced).
    pub fn convert_changed(&mut self, cx: &mut Context<Self>) {
        self.convert_rev += 1;
        self.convert_due = Some(Instant::now() + Duration::from_millis(300));
        self.prefs.save();
        cx.notify();
    }

    // ---------- adding pictures ----------

    pub fn add_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let mut added = 0;
        let mut skipped = 0;
        for p in paths {
            if p.is_dir() || !imaging::decode::accepted(&p) {
                skipped += 1;
                continue;
            }
            if self.items.iter().any(|i| i.path == p) {
                continue;
            }
            let id = self.next_id;
            self.next_id += 1;
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("picture").to_string();
            let bytes = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            self.items.push(Item { id, path: p.clone(), name, bytes, dims: (0, 0), thumb: None, proxy: None, load_error: None, compressed: Job::Idle, converted: Job::Idle, cut: Cut::Idle });
            if self.sel.is_none() {
                self.sel = Some(id);
            }
            added += 1;
            let task = cx.background_executor().spawn(async move {
                let img = load_pixels(&p)?;
                let dims = img.dimensions();
                let proxy = imaging::resize::proxy(&img, 1600);
                drop(img);
                let thumb = imaging::resize::proxy(&proxy, THUMB);
                anyhow::Ok((dims, proxy, thumb))
            });
            cx.spawn(async move |this, cx| {
                let r = task.await;
                let _ = this.update(cx, |t, cx| {
                    if let Some(it) = t.item_mut(id) {
                        match r {
                            Ok((dims, proxy, thumb)) => {
                                it.dims = dims;
                                it.proxy = Some(Arc::new(proxy));
                                it.thumb = Some(crate::canvas_preview::to_render_image(thumb));
                            }
                            Err(e) => it.load_error = Some(e.to_string()),
                        }
                    }
                    t.schedule(cx);
                    t.request_preview(cx);
                    cx.notify();
                });
            })
            .detach();
        }
        if skipped > 0 {
            self.show_toast(format!("Skipped {skipped} file{} that aren't PNG, JPG, WebP, HEIC, AVIF, GIF, TIFF or BMP pictures.", if skipped == 1 { "" } else { "s" }), false, cx);
        }
        if added > 0 {
            self.pdf_done = None;
            self.schedule(cx);
        }
        cx.notify();
    }

    pub fn choose_files(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui_kit::PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Add".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |t, cx| t.add_paths(paths, cx));
            }
        })
        .detach();
    }

    /// ⌘V: pictures or picture files from the clipboard (pasted pixels are kept in Caches).
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        let mut paths = Vec::new();
        for entry in item.entries() {
            match entry {
                gpui_kit::ClipboardEntry::ExternalPaths(p) => paths.extend(p.paths().iter().cloned()),
                gpui_kit::ClipboardEntry::Image(img) => {
                    let dir = PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/Caches/Clipper/pasted");
                    let _ = std::fs::create_dir_all(&dir);
                    let ext = match img.format {
                        gpui_kit::ImageFormat::Jpeg => "jpg",
                        gpui_kit::ImageFormat::Webp => "webp",
                        gpui_kit::ImageFormat::Tiff => "tiff",
                        _ => "png",
                    };
                    let p = imaging::codec::unique_path(&dir, &format!("Pasted_{}", crate::recorder::stamp()), ext);
                    if std::fs::write(&p, &img.bytes).is_ok() {
                        paths.push(p);
                    }
                }
                _ => {}
            }
        }
        if paths.is_empty() {
            self.show_toast("There's no picture on the clipboard.", false, cx);
        } else {
            self.add_paths(paths, cx);
        }
    }

    pub fn remove_item(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(it) = self.items.iter_mut().find(|i| i.id == id) {
            self.stale.extend(it.thumb.take());
            if let Cut::Ready(d) = &it.cut {
                self.stale.push(d.thumb.clone());
            }
        }
        self.items.retain(|i| i.id != id);
        if self.items.is_empty() {
            self.enlarge(false, cx);
        }
        if self.sel == Some(id) {
            self.sel = self.items.first().map(|i| i.id);
            self.compare = None;
            self.preview = None;
        }
        self.pdf_done = None;
        // The picture that's selected now needs its own before and after.
        self.schedule(cx);
        self.request_preview(cx);
        self.show_in_strip();
        cx.notify();
    }

    pub fn select(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.sel != Some(id) {
            self.sel = Some(id);
            self.pan = (0.0, 0.0);
            self.stroke = None;
            self.schedule(cx);
            self.request_preview(cx);
            self.show_in_strip();
        }
        cx.notify();
    }

    /// Opens or closes the larger preview. Closing it puts the brush down: there's no room to
    /// paint on the small one.
    pub fn enlarge(&mut self, on: bool, cx: &mut Context<Self>) {
        self.big = on;
        if on {
            self.show_in_strip();
        } else {
            self.brush = None;
        }
        cx.notify();
    }

    fn show_in_strip(&self) {
        if let Some(k) = self.items.iter().position(|i| Some(i.id) == self.sel) {
            self.strip.scroll_to_item(k);
        }
    }

    /// The header's back arrow: from the larger preview to all the pictures, else to where the
    /// pictures came from (the editor, while it's open) or the Library.
    pub fn back(&mut self, cx: &mut Context<Self>) {
        if self.big {
            return self.enlarge(false, cx);
        }
        if let Some(editor) = self.open_editor(cx) {
            return crate::editor::view::open(editor, cx);
        }
        let embedded = self.embedded;
        crate::nav::with_main(
            cx,
            move |c, _, cx| {
                // A window of its own means the main one has a recording open: leave that be.
                if embedded {
                    c.back_to_library(cx);
                }
                c.show_main(cx);
                true
            },
            |_| {},
        );
    }

    /// The editor these pictures came from, while its window is open.
    fn open_editor(&self, cx: &App) -> Option<PathBuf> {
        self.return_to.clone().filter(|p| crate::editor::view::is_open(p, cx))
    }

    /// Where `back` leads, for its tooltip.
    fn back_tip(&self, cx: &App) -> &'static str {
        match self.mode {
            Mode::Pdf if self.big => "Back to all pages  esc",
            _ if self.big => "Back to all pictures  esc",
            _ if self.open_editor(cx).is_some() => "Back to the editor",
            _ if self.embedded => "Back to the Library",
            _ => "Back to the main window",
        }
    }

    // ---------- background work ----------

    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.compress_due.is_some_and(|t| Instant::now() >= t) {
            self.compress_due = None;
            self.schedule(cx);
        }
        if self.convert_due.is_some_and(|t| Instant::now() >= t) {
            self.convert_due = None;
            self.schedule(cx);
        }
        if let Some(d) = &mut self.download {
            if let Some(r) = d.poll() {
                self.download = None;
                match r {
                    Ok(()) => {
                        self.download_error = None;
                        self.schedule(cx);
                    }
                    Err(e) if e.to_string() == models::CANCELLED => {}
                    Err(e) => self.download_error = Some(e.to_string()),
                }
            }
            cx.notify();
        }
        if self.batch.is_some() || self.pdf_job.is_some() {
            cx.notify();
        }
        if self.toast.as_ref().is_some_and(|t| t.2.elapsed() > TOAST_FOR) {
            self.toast = None;
            cx.notify();
        }
    }

    /// Starts what the current mode needs: compressions or conversions for stale items (the
    /// selected one first), background removal for new items, the compare pair for the
    /// selection.
    pub fn schedule(&mut self, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Compress => {
                if self.compress_due.is_none() {
                    self.start_compress(cx);
                }
                self.load_compare(cx);
            }
            Mode::Convert => {
                if self.convert_due.is_none() {
                    self.start_convert(cx);
                }
                self.load_compare(cx);
            }
            Mode::Cutout => self.start_cutouts(cx),
            Mode::Pdf => {}
        }
    }

    fn start_compress(&mut self, cx: &mut Context<Self>) {
        let rev = self.compress_rev;
        let settings = self.prefs.compress;
        let mut todo: Vec<(u64, PathBuf)> = self.items.iter().filter(|i| i.load_error.is_none() && i.compressed.rev() != Some(rev)).map(|i| (i.id, i.path.clone())).collect();
        if todo.is_empty() {
            return;
        }
        if let Some(sel) = self.sel
            && let Some(k) = todo.iter().position(|t| t.0 == sel)
        {
            let s = todo.remove(k);
            todo.insert(0, s);
        }
        for (id, _) in &todo {
            if let Some(it) = self.item_mut(*id) {
                it.compressed = Job::Running(rev);
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        // A newer revision cancels the older batch.
        if let Some(b) = &self.batch
            && b.label == "Compressing"
        {
            b.cancel.store(true, Ordering::Relaxed);
        }
        let done = Arc::new(AtomicUsize::new(0));
        self.batch = Some(Batch { label: "Compressing", cancel: cancel.clone(), done: done.clone(), total: todo.len() });
        let rx = run_parallel(todo, imaging::batch_threads(), cancel.clone(), done, move |path, cancel| compress::compress_file(path, &settings, cancel));
        self.drain(rx, cancel, cx, move |t, id, r, cx| {
            if let Some(it) = t.item_mut(id)
                && it.compressed.rev() == Some(rev)
            {
                it.compressed = match r {
                    Ok(o) => Job::Done(rev, Arc::new(o)),
                    Err(e) => Job::Failed(rev, e.to_string()),
                };
            }
            if t.sel == Some(id) {
                t.load_compare(cx);
            }
        });
    }

    fn start_convert(&mut self, cx: &mut Context<Self>) {
        let rev = self.convert_rev;
        let settings = self.prefs.convert;
        let mut todo: Vec<(u64, PathBuf)> = self.items.iter().filter(|i| i.load_error.is_none() && i.converted.rev() != Some(rev)).map(|i| (i.id, i.path.clone())).collect();
        if todo.is_empty() {
            return;
        }
        if let Some(sel) = self.sel
            && let Some(k) = todo.iter().position(|t| t.0 == sel)
        {
            let s = todo.remove(k);
            todo.insert(0, s);
        }
        for (id, _) in &todo {
            if let Some(it) = self.item_mut(*id) {
                it.converted = Job::Running(rev);
            }
        }
        // A newer revision cancels the older batch.
        if let Some(b) = &self.batch
            && b.label == "Converting"
        {
            b.cancel.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        self.batch = Some(Batch { label: "Converting", cancel: cancel.clone(), done: done.clone(), total: todo.len() });
        let rx = run_parallel(todo, imaging::batch_threads(), cancel.clone(), done, move |path, cancel| convert::convert_file(path, &settings, cancel));
        self.drain(rx, cancel, cx, move |t, id, r, cx| {
            if let Some(it) = t.item_mut(id)
                && it.converted.rev() == Some(rev)
            {
                it.converted = match r {
                    Ok(o) => Job::Done(rev, Arc::new(o)),
                    Err(e) => Job::Failed(rev, e.to_string()),
                };
            }
            if t.sel == Some(id) {
                t.load_compare(cx);
            }
        });
    }

    /// Applies results from a worker as they come; clears the batch when it's done.
    fn drain<T: Send + 'static>(&mut self, rx: Receiver<(u64, anyhow::Result<T>)>, cancel: Arc<AtomicBool>, cx: &mut Context<Self>, apply: impl Fn(&mut Self, u64, anyhow::Result<T>, &mut Context<Self>) + 'static) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(40)).await;
                let mut finished = false;
                let alive = this.update(cx, |t, cx| {
                    loop {
                        match rx.try_recv() {
                            Ok((id, r)) => apply(t, id, r, cx),
                            Err(std::sync::mpsc::TryRecvError::Empty) => break,
                            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                finished = true;
                                break;
                            }
                        }
                    }
                    if finished && t.batch.as_ref().is_some_and(|b| Arc::ptr_eq(&b.cancel, &cancel)) {
                        t.batch = None;
                    }
                    cx.notify();
                });
                if alive.is_err() || finished {
                    break;
                }
            }
        })
        .detach();
    }

    fn start_cutouts(&mut self, cx: &mut Context<Self>) {
        let engine = self.prefs.engine;
        if !engine.ready() || self.batch.as_ref().is_some_and(|b| b.label == "Removing backgrounds") {
            return;
        }
        let mut todo: Vec<(u64, PathBuf)> = self.items.iter().filter(|i| i.load_error.is_none() && matches!(i.cut, Cut::Idle)).map(|i| (i.id, i.path.clone())).collect();
        if todo.is_empty() {
            return;
        }
        if let Some(sel) = self.sel
            && let Some(k) = todo.iter().position(|t| t.0 == sel)
        {
            let s = todo.remove(k);
            todo.insert(0, s);
        }
        for (id, _) in &todo {
            if let Some(it) = self.item_mut(*id) {
                it.cut = Cut::Running;
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        self.batch = Some(Batch { label: "Removing backgrounds", cancel: cancel.clone(), done: done.clone(), total: todo.len() });
        // One picture at a time: the model already uses every core but one.
        let rx = run_parallel(todo, 1, cancel.clone(), done, move |path, _| {
            let img = load_pixels(path)?;
            let cut = bgremove::remove(&img, engine)?;
            let (pw, ph) = imaging::resize::fit_long_side(img.width(), img.height(), 1600);
            let proxy_mask = imaging::resize::gray(&cut.mask, pw, ph);
            let small = imaging::resize::proxy(&img, THUMB);
            let (tw, th) = small.dimensions();
            let thumb = refine::compose(&small, &imaging::resize::gray(&cut.mask, tw, th), true, Some(&refine::checker(tw, th, 12)));
            Ok(CutData { mask: Arc::new(cut.mask), proxy_mask: Arc::new(proxy_mask), thumb: crate::canvas_preview::to_render_image(thumb), low_confidence: cut.low_confidence, strokes: Vec::new(), undone: Vec::new() })
        });
        self.drain(rx, cancel, cx, move |t, id, r, cx| {
            if let Some(it) = t.item_mut(id) {
                it.cut = match r {
                    Ok(d) => Cut::Ready(Box::new(d)),
                    Err(e) if e.to_string() == imaging::CANCELLED => Cut::Idle,
                    Err(e) => Cut::Failed(e.to_string()),
                };
            }
            if t.sel == Some(id) {
                t.request_preview(cx);
            }
        });
    }

    /// Cuts out again with the current engine (after switching models).
    pub fn redo_cutouts(&mut self, cx: &mut Context<Self>) {
        if let Some(b) = &self.batch
            && b.label == "Removing backgrounds"
        {
            b.cancel.store(true, Ordering::Relaxed);
            self.batch = None;
        }
        for it in &mut self.items {
            if let Cut::Ready(d) = std::mem::replace(&mut it.cut, Cut::Idle) {
                self.stale.push(d.thumb);
            }
        }
        self.preview = None;
        self.schedule(cx);
        cx.notify();
    }

    pub fn cancel_batch(&mut self, cx: &mut Context<Self>) {
        if let Some(b) = self.batch.take() {
            b.cancel.store(true, Ordering::Relaxed);
            for it in &mut self.items {
                if matches!(it.compressed, Job::Running(_)) {
                    it.compressed = Job::Idle;
                }
                if matches!(it.converted, Job::Running(_)) {
                    it.converted = Job::Idle;
                }
                if matches!(it.cut, Cut::Running) {
                    it.cut = Cut::Idle;
                }
            }
            // Cancelled work isn't restarted on its own: the next settings change or a mode
            // switch starts it again.
            self.compress_rev += 1;
            self.convert_rev += 1;
            for it in &mut self.items {
                if let Job::Done(_, o) = &it.compressed {
                    it.compressed = Job::Done(self.compress_rev, o.clone());
                }
                if let Job::Done(_, o) = &it.converted {
                    it.converted = Job::Done(self.convert_rev, o.clone());
                }
            }
        }
        cx.notify();
    }

    /// Decodes the selected item's original and result at full size for the compare slider.
    fn load_compare(&mut self, cx: &mut Context<Self>) {
        /// What the "after" side is decoded from.
        enum After {
            Bytes(Vec<u8>),
            /// The same pixels as before: a file left as it was, or a PDF page (lossless).
            Same,
        }
        let Some(it) = self.selected() else { return };
        let (rev, after) = match (self.mode, &it.compressed, &it.converted) {
            (Mode::Compress, Job::Done(rev, out), _) => (*rev, After::Bytes(out.bytes.clone())),
            (Mode::Convert, _, Job::Done(rev, out)) if out.already || out.target == convert::Target::Pdf => (*rev, After::Same),
            (Mode::Convert, _, Job::Done(rev, out)) => (*rev, After::Bytes(out.bytes.clone())),
            _ => return,
        };
        let key = (self.mode, it.id, rev);
        let path = it.path.clone();
        // An icon is the picture on a square canvas: compare it with the original placed the same way.
        let icon = self.mode == Mode::Convert && matches!(&it.converted, Job::Done(_, o) if o.target == convert::Target::Ico && !o.already);
        if self.compare.as_ref().is_some_and(|c| (c.mode, c.id, c.rev) == key) || self.compare_loading == Some(key) {
            return;
        }
        self.compare_loading = Some(key);
        let task = cx.background_executor().spawn(async move {
            let before = load_pixels(&path)?;
            let before = if icon { convert::icon_canvas(&before) } else { before };
            let after = match after {
                After::Bytes(b) => imaging::decode::load_bytes(&b)?.rgba,
                After::Same => before.clone(),
            };
            anyhow::Ok((before, after))
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |t, cx| {
                if t.compare_loading == Some(key) {
                    t.compare_loading = None;
                }
                if let Ok((before, after)) = r {
                    t.compare = Some(Compare { mode: key.0, id: key.1, rev: key.2, before: Arc::new(before), after: Arc::new(after) });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Re-renders the cutout preview for the selection (one render at a time).
    pub fn request_preview(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Cutout {
            return;
        }
        match self.preview_state {
            PreviewState::Running { .. } => {
                self.preview_state = PreviewState::Running { again: true };
                return;
            }
            PreviewState::Idle => {}
        }
        let Some(it) = self.selected() else { return };
        let (Some(proxy), Cut::Ready(d)) = (&it.proxy, &it.cut) else {
            return;
        };
        let id = it.id;
        let (proxy, mask) = (proxy.clone(), d.proxy_mask.clone());
        let mut strokes = d.strokes.clone();
        if let Some(s) = &self.stroke {
            strokes.push(s.clone());
        }
        let scale = proxy.width() as f32 / it.dims.0.max(1) as f32;
        let (edge, backdrop) = (self.prefs.edge, self.prefs.backdrop.clone());
        self.preview_state = PreviewState::Running { again: false };
        let task = cx.background_executor().spawn(async move {
            let (w, h) = proxy.dimensions();
            let m = refine::finish(&mask, &edge, &strokes, scale);
            let bd = backdrop_image(&backdrop, w, h, false).unwrap_or_else(|| refine::checker(w, h, 12));
            let out = refine::compose(&proxy, &m, edge.spill, Some(&bd));
            (crate::canvas_preview::to_render_image(out), (w, h))
        });
        cx.spawn(async move |this, cx| {
            let (img, dims) = task.await;
            let _ = this.update(cx, |t, cx| {
                if let Some((_, old, _)) = t.preview.replace((id, img, dims)) {
                    t.stale.push(old);
                }
                let again = matches!(t.preview_state, PreviewState::Running { again: true });
                t.preview_state = PreviewState::Idle;
                if again {
                    t.request_preview(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- brushes ----------

    pub fn cut_data_mut(&mut self) -> Option<&mut CutData> {
        let id = self.sel?;
        match &mut self.item_mut(id)?.cut {
            Cut::Ready(d) => Some(d),
            _ => None,
        }
    }

    pub fn finish_stroke(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.stroke.take()
            && let Some(d) = self.cut_data_mut()
        {
            d.strokes.push(s);
            d.undone.clear();
        }
        self.request_preview(cx);
    }

    pub fn undo_stroke(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.cut_data_mut()
            && let Some(s) = d.strokes.pop()
        {
            d.undone.push(s);
        }
        self.request_preview(cx);
        cx.notify();
    }

    pub fn redo_stroke(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.cut_data_mut()
            && let Some(s) = d.undone.pop()
        {
            d.strokes.push(s);
        }
        self.request_preview(cx);
        cx.notify();
    }

    // ---------- models ----------

    pub fn download_model(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.prefs.engine.model()
            && self.download.is_none()
        {
            self.download_error = None;
            self.download = Some(models::Download::start_one(m));
            cx.notify();
        }
    }

    pub fn delete_model(&mut self, model: &'static models::Model, cx: &mut Context<Self>) {
        bgremove::onnx::unload();
        model.delete();
        cx.notify();
    }

    // ---------- output ----------

    /// Saves one item's result (compressed or converted file, or cutout + mask) next to it or
    /// into `dir`.
    pub fn save_item(&mut self, id: u64, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(it) = self.items.iter().find(|i| i.id == id) else { return };
        let path = it.path.clone();
        let dir = dir.unwrap_or_else(|| default_dir(&path));
        let task = match (self.mode, &it.compressed, &it.cut) {
            (Mode::Compress, Job::Done(_, out), _) => {
                let out = out.clone();
                cx.background_executor().spawn(async move { compress::save(&path, &out, Some(&dir)) })
            }
            (Mode::Convert, _, _) => match &it.converted {
                Job::Done(_, out) if !out.already => {
                    let out = out.clone();
                    cx.background_executor().spawn(async move { convert::save(&path, &out, Some(&dir)) })
                }
                _ => return,
            },
            (Mode::Cutout, _, Cut::Ready(d)) => {
                let (mask, strokes, edge, backdrop, format, keep_mask) = (d.mask.clone(), d.strokes.clone(), self.prefs.edge, self.prefs.backdrop.clone(), self.prefs.cut_format, self.prefs.save_mask);
                cx.background_executor().spawn(async move {
                    let (cut, m) = render_cutout(&path, &mask, &strokes, &edge, &backdrop)?;
                    bgremove::save(&path, &dir, &cut, keep_mask.then_some(&m), format).map(|(p, _)| p)
                })
            }
            _ => return,
        };
        let saving = crate::updater::Saving::start();
        cx.spawn(async move |this, cx| {
            let r = task.await;
            drop(saving);
            let _ = this.update(cx, |t, cx| match r {
                Ok(p) => t.show_toast(format!("Saved {}", p.file_name().and_then(|n| n.to_str()).unwrap_or("")), true, cx),
                Err(e) => t.show_toast(format!("Couldn't save: {e}"), false, cx),
            });
        })
        .detach();
    }

    /// Saves every finished result into a folder the user picks.
    pub fn save_all(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui_kit::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Save here".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(mut dirs))) = rx.await
                && let Some(dir) = dirs.pop()
            {
                let _ = this.update(cx, |t, cx| t.save_all_into(dir, cx));
            }
        })
        .detach();
    }

    fn save_all_into(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        enum Work {
            Bytes(Arc<compress::Outcome>),
            Converted(Arc<convert::Outcome>),
            Cut(Arc<GrayImage>, Vec<refine::Stroke>),
        }
        let work: Vec<(u64, PathBuf, Work)> = self
            .items
            .iter()
            .filter_map(|it| match (self.mode, &it.compressed, &it.converted, &it.cut) {
                (Mode::Compress, Job::Done(_, o), _, _) => Some((it.id, it.path.clone(), Work::Bytes(o.clone()))),
                (Mode::Convert, _, Job::Done(_, o), _) if !o.already => Some((it.id, it.path.clone(), Work::Converted(o.clone()))),
                (Mode::Cutout, _, _, Cut::Ready(d)) => Some((it.id, it.path.clone(), Work::Cut(d.mask.clone(), d.strokes.clone()))),
                _ => None,
            })
            .collect();
        // Pictures already in the chosen format have nothing to save.
        let already = if self.mode == Mode::Convert { self.items.iter().filter(|it| matches!(&it.converted, Job::Done(_, o) if o.already)).count() } else { 0 };
        let already_note = match already {
            0 => String::new(),
            n => format!(" · {} already {}", plural_files(n), self.prefs.convert.target.label()),
        };
        if work.is_empty() {
            let msg = if already > 0 { format!("Nothing to convert: {} already {}.", if already == 1 { "it's" } else { "they're all" }, self.prefs.convert.target.label()) } else { "Nothing is ready to save yet.".to_string() };
            self.show_toast(msg, false, cx);
            return;
        }
        let total = work.len();
        let (edge, backdrop, format, keep_mask) = (self.prefs.edge, self.prefs.backdrop.clone(), self.prefs.cut_format, self.prefs.save_mask);
        let paths: Vec<(u64, PathBuf)> = work.iter().map(|w| (w.0, w.1.clone())).collect();
        let work: Arc<HashMap<u64, Work>> = Arc::new(work.into_iter().map(|(id, _, w)| (id, w)).collect());
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        self.batch = Some(Batch { label: "Saving", cancel: cancel.clone(), done: done.clone(), total });
        let ids: HashMap<PathBuf, u64> = paths.iter().map(|(id, p)| (p.clone(), *id)).collect();
        let threads = if self.mode == Mode::Cutout { 2 } else { imaging::batch_threads() };
        let rx = run_parallel(paths, threads, cancel.clone(), done, move |path, _| {
            let id = ids[path];
            match &work[&id] {
                Work::Bytes(o) => compress::save(path, o, Some(&dir)),
                Work::Converted(o) => convert::save(path, o, Some(&dir)),
                Work::Cut(mask, strokes) => {
                    let (cut, m) = render_cutout(path, mask, strokes, &edge, &backdrop)?;
                    bgremove::save(path, &dir, &cut, keep_mask.then_some(&m), format).map(|(p, _)| p)
                }
            }
        });
        let failures = Rc::new(Cell::new(0usize));
        let saved = Rc::new(Cell::new(0usize));
        let (f2, s2) = (failures.clone(), saved.clone());
        self.drain(rx, cancel, cx, move |t, _, r: anyhow::Result<PathBuf>, cx| {
            match r {
                Ok(_) => s2.set(s2.get() + 1),
                Err(_) => f2.set(f2.get() + 1),
            }
            if s2.get() + f2.get() == total {
                let msg = if f2.get() == 0 { format!("Saved {}{already_note}", plural_files(s2.get())) } else { format!("Saved {}, {} failed{already_note}", s2.get(), f2.get()) };
                t.show_toast(msg, f2.get() == 0, cx);
            }
        });
    }

    /// Copies one item's result to the clipboard.
    pub fn copy_item(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(it) = self.items.iter().find(|i| i.id == id) else { return };
        let path = it.path.clone();
        let task = match (self.mode, &it.compressed, &it.cut) {
            (Mode::Compress, Job::Done(_, out), _) => {
                let out = out.clone();
                cx.background_executor().spawn(async move {
                    let kind = match out.ext {
                        "jpg" => gpui_kit::ImageFormat::Jpeg,
                        "webp" => gpui_kit::ImageFormat::Webp,
                        "png" => gpui_kit::ImageFormat::Png,
                        "tiff" => gpui_kit::ImageFormat::Tiff,
                        _ => {
                            let img = imaging::decode::load_bytes(&out.bytes)?.rgba;
                            return Ok((gpui_kit::ImageFormat::Png, imaging::codec::png(&img, imaging::codec::PngLevel::Fast, false, &Default::default())?));
                        }
                    };
                    anyhow::Ok((kind, out.bytes.clone()))
                })
            }
            (Mode::Convert, _, _) => {
                let Job::Done(_, out) = &it.converted else { return };
                let out = out.clone();
                cx.background_executor().spawn(async move {
                    use convert::Target;
                    // The clipboard takes these as they are; anything else goes as a PNG of it.
                    let kind = match out.target {
                        _ if out.already => None,
                        Target::Png => Some(gpui_kit::ImageFormat::Png),
                        Target::Jpg => Some(gpui_kit::ImageFormat::Jpeg),
                        Target::Webp => Some(gpui_kit::ImageFormat::Webp),
                        Target::Tiff => Some(gpui_kit::ImageFormat::Tiff),
                        Target::Gif => Some(gpui_kit::ImageFormat::Gif),
                        Target::Bmp => Some(gpui_kit::ImageFormat::Bmp),
                        _ => None,
                    };
                    if let Some(kind) = kind {
                        return anyhow::Ok((kind, out.bytes.clone()));
                    }
                    let img = if out.already || out.target == Target::Pdf { load_pixels(&path)? } else { imaging::decode::load_bytes(&out.bytes)?.rgba };
                    Ok((gpui_kit::ImageFormat::Png, imaging::codec::png_quick(&img)?))
                })
            }
            (Mode::Cutout, _, Cut::Ready(d)) => {
                let (mask, strokes, edge, backdrop) = (d.mask.clone(), d.strokes.clone(), self.prefs.edge, self.prefs.backdrop.clone());
                cx.background_executor().spawn(async move {
                    let (cut, _) = render_cutout(&path, &mask, &strokes, &edge, &backdrop)?;
                    Ok((gpui_kit::ImageFormat::Png, imaging::codec::png(&cut, imaging::codec::PngLevel::Fast, false, &Default::default())?))
                })
            }
            _ => return,
        };
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |t, cx| match r {
                Ok((kind, bytes)) => {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(&gpui_kit::Image::from_bytes(kind, bytes)));
                    t.show_toast("Copied", true, cx);
                }
                Err(e) => t.show_toast(format!("Couldn't copy: {e}"), false, cx),
            });
        })
        .detach();
    }

    /// Cutout → a file in the screenshots folder, then: placed as a layer in the editor it
    /// came from (or opened in a new editor), or added to the background library.
    pub fn send_cutout(&mut self, id: u64, to_background: bool, cx: &mut Context<Self>) {
        let Some(it) = self.items.iter().find(|i| i.id == id) else { return };
        let Cut::Ready(d) = &it.cut else { return };
        let path = it.path.clone();
        let (mask, strokes, edge) = (d.mask.clone(), d.strokes.clone(), self.prefs.edge);
        let folder = crate::screenshot::Settings::load().folder;
        let task = cx.background_executor().spawn(async move {
            // Just the cutout: a mask here would show up in the Library as another screenshot.
            let (cut, _) = render_cutout(&path, &mask, &strokes, &edge, &Backdrop::Transparent)?;
            let _ = std::fs::create_dir_all(&folder);
            bgremove::save(&path, &folder, &cut, None, CutFormat::Png).map(|(p, _)| p)
        });
        let editor = self.return_to.clone();
        let saving = crate::updater::Saving::start();
        cx.spawn(async move |this, cx| {
            let r = task.await;
            drop(saving);
            let _ = this.update(cx, |t, cx| match r {
                Ok(p) if to_background => match crate::backgrounds::library::global().lock().map_err(|_| anyhow::anyhow!("busy")).and_then(|mut l| l.import(&p)) {
                    Ok(_) => t.show_toast("Added to your backgrounds", true, cx),
                    Err(e) => t.show_toast(format!("Couldn't add it: {e}"), false, cx),
                },
                Ok(p) => {
                    let placed = editor.as_ref().is_some_and(|e| crate::editor::view::add_layer(e, p.clone(), cx));
                    if !placed {
                        crate::editor::view::open(p, cx);
                    }
                    t.show_toast(if placed { "Placed in the editor" } else { "Opened in the editor" }, true, cx);
                }
                Err(e) => t.show_toast(format!("Couldn't save the cutout: {e}"), false, cx),
            });
        })
        .detach();
    }

    // ---------- PDF ----------

    pub fn move_page(&mut self, id: u64, to: usize, cx: &mut Context<Self>) {
        if let Some(from) = self.items.iter().position(|i| i.id == id) {
            let it = self.items.remove(from);
            let to = to.min(self.items.len());
            self.items.insert(to, it);
            self.pdf_done = None;
        }
        cx.notify();
    }

    pub fn save_pdf(&mut self, cx: &mut Context<Self>) {
        if self.items.is_empty() || self.pdf_job.is_some() {
            return;
        }
        let dir = crate::screenshot::Settings::load().folder;
        let _ = std::fs::create_dir_all(&dir);
        let title = if self.prefs.pdf.title.trim().is_empty() { pdf::default_title() } else { self.prefs.pdf.title.trim().to_string() };
        let rx = cx.prompt_for_new_path(&dir, Some(&format!("{title}.pdf")));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(dest))) = rx.await {
                let _ = this.update(cx, |t, cx| t.write_pdf(dest, cx));
            }
        })
        .detach();
    }

    fn write_pdf(&mut self, dest: PathBuf, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self.items.iter().filter(|i| i.load_error.is_none()).map(|i| i.path.clone()).collect();
        let setup = self.prefs.pdf.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        self.pdf_job = Some(PdfJob { cancel: cancel.clone(), done: done.clone(), total: paths.len() });
        self.pdf_done = None;
        let task = cx.background_executor().spawn(async move {
            let n = pdf::merge_files(&paths, &setup, &dest, &|k| {
                done.store(k, Ordering::Relaxed);
                !cancel.load(Ordering::Relaxed)
            })?;
            let bytes = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
            anyhow::Ok(PdfDone { path: dest, pages: n, bytes })
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |t, cx| {
                t.pdf_job = None;
                match r {
                    Ok(d) => {
                        t.show_toast(format!("Saved {} ({} pages)", d.path.file_name().and_then(|n| n.to_str()).unwrap_or(""), d.pages), true, cx);
                        t.pdf_done = Some(d);
                    }
                    Err(e) if e.to_string() == imaging::CANCELLED => t.show_toast("Cancelled", false, cx),
                    Err(e) => t.show_toast(format!("Couldn't make the PDF: {e}"), false, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- sliders ----------

    pub fn knob_get(&self, k: Knob) -> f32 {
        match k {
            Knob::Quality => self.prefs.compress.quality as f32,
            Knob::Feather => self.prefs.edge.feather,
            Knob::Shift => self.prefs.edge.shift,
            Knob::BrushSize => self.prefs.brush_size,
            Knob::Hardness => self.prefs.brush_hardness * 100.0,
            Knob::Margin => self.prefs.pdf.margin_mm,
            Knob::PdfQuality => self.prefs.pdf.quality as f32,
            Knob::ConvertQuality => self.prefs.convert.quality as f32,
        }
    }

    fn knob_set(&mut self, k: Knob, v: f32, cx: &mut Context<Self>) {
        if (self.knob_get(k) - v).abs() < 1e-3 {
            return;
        }
        match k {
            Knob::Quality => {
                self.prefs.compress.quality = v as u8;
                return self.compress_changed(cx);
            }
            Knob::ConvertQuality => {
                self.prefs.convert.quality = v as u8;
                return self.convert_changed(cx);
            }
            Knob::Feather => self.prefs.edge.feather = v,
            Knob::Shift => self.prefs.edge.shift = v,
            Knob::BrushSize => self.prefs.brush_size = v,
            Knob::Hardness => self.prefs.brush_hardness = v / 100.0,
            Knob::Margin => {
                self.prefs.pdf.margin_mm = v;
                self.pdf_done = None;
            }
            Knob::PdfQuality => {
                self.prefs.pdf.quality = v as u8;
                self.pdf_done = None;
            }
        }
        self.prefs_changed(cx);
    }

    pub fn slider_to(&mut self, k: Knob, x: Pixels, cx: &mut Context<Self>) {
        let Some(b) = self.slider_bounds.borrow().get(&k).copied() else { return };
        let (min, max, step) = k.range();
        let v = ((min + crate::ui::slider_fraction(b, x) * (max - min)) / step).round() * step;
        self.knob_set(k, v.clamp(min, max), cx);
    }
}

/// "1 file", "3 files".
fn plural_files(n: usize) -> String {
    format!("{n} file{}", if n == 1 { "" } else { "s" })
}

/// Runs `work` on each `(id, path)` with up to `threads` workers; results arrive on the
/// returned channel as they finish. Failures don't stop the batch; `cancel` does.
fn run_parallel<T: Send + 'static>(
    items: Vec<(u64, PathBuf)>,
    threads: usize,
    cancel: Arc<AtomicBool>,
    done: Arc<AtomicUsize>,
    work: impl Fn(&Path, &dyn Fn() -> bool) -> anyhow::Result<T> + Send + Sync + 'static,
) -> Receiver<(u64, anyhow::Result<T>)> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let Ok(pool) = rayon::ThreadPoolBuilder::new().num_threads(threads.max(1)).build() else { return };
        pool.install(|| {
            use rayon::prelude::*;
            items.into_par_iter().for_each_with(tx, |tx, (id, path)| {
                if cancel.load(Ordering::Relaxed) {
                    let _ = tx.send((id, Err(anyhow::anyhow!(imaging::CANCELLED))));
                    return;
                }
                let stop = || cancel.load(Ordering::Relaxed);
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&path, &stop))).unwrap_or_else(|_| Err(anyhow::anyhow!("This picture couldn't be processed")));
                done.fetch_add(1, Ordering::Relaxed);
                let _ = tx.send((id, r));
            });
        });
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batches_finish_despite_failures_and_cancel() {
        let items: Vec<(u64, PathBuf)> = (0..12).map(|i| (i, PathBuf::from(format!("/nonexistent/{i}.png")))).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        let rx = run_parallel(items, 3, cancel, done.clone(), |p, _| if p.to_string_lossy().contains("/3.") { Err(anyhow::anyhow!("bad")) } else { Ok(1) });
        let results: Vec<_> = rx.iter().collect();
        assert_eq!(results.len(), 12);
        assert_eq!(results.iter().filter(|r| r.1.is_err()).count(), 1);
        assert_eq!(done.load(Ordering::Relaxed), 12);
        // Cancelled before it starts: every item reports cancelled.
        let cancel = Arc::new(AtomicBool::new(true));
        let rx = run_parallel(vec![(1, PathBuf::new()), (2, PathBuf::new())], 2, cancel, Arc::new(AtomicUsize::new(0)), |_, _| Ok(()));
        assert!(rx.iter().all(|r| r.1.is_err()));
    }

    #[test]
    fn prefs_round_trip() {
        let mut p = Prefs::default();
        p.compress.quality = 33;
        p.backdrop = Backdrop::Color([1, 2, 3]);
        p.pdf.size = pdf::PageSize::A4;
        let back: Prefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
        // Old or partial files fall back to defaults field by field.
        let partial: Prefs = serde_json::from_str("{\"brush_size\": 12.0}").unwrap();
        assert_eq!(partial.brush_size, 12.0);
        assert_eq!(partial.compress.quality, 80);
    }

    #[test]
    fn backdrops() {
        assert!(backdrop_image(&Backdrop::Transparent, 4, 4, false).is_none());
        assert_eq!(backdrop_image(&Backdrop::Color([9, 8, 7]), 4, 4, false).unwrap().get_pixel(1, 1).0, [9, 8, 7]);
        let g = backdrop_image(&Backdrop::Background(crate::backgrounds::Background::default()), 16, 9, false).unwrap();
        assert_eq!(g.dimensions(), (16, 9));
    }

    #[allow(unused)]
    fn _theme_used() -> u32 {
        tk::void()
    }
}
