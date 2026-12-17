//! Exports drawn by the graphics chip and compressed by the video encoder next to it, with no
//! ffmpeg process: several times as fast, and the processor stays free. This file says what's in
//! each frame, from the same pieces as the preview; `helpers/export.m` draws, encodes and writes
//! it. The sound goes along on a thread of its own.
//!
//! When it can't (a Mac whose encoder can't keep a constant quality, a file it can't read),
//! `export::render` falls back to the ffmpeg graph in `composite`, which draws the same picture:
//! `tests::draws_what_ffmpeg_draws`.

use crate::captions::render as captions;
use crate::children;
use crate::composite;
use crate::editing::EditList;
use crate::editing::audio::Cutter;
use crate::export::{CANCELLED, Job};
use crate::layout::Rect;
use crate::recorder::FPS;
use crate::redact::{self, Effect, Placed};
use crate::video::{Frames, Movie, Picture, Samples};
use crate::{audio, style};
use anyhow::{Context as _, Result, anyhow};
use image::{DynamicImage, RgbaImage};
use objc2_core_foundation::CFRetained;
use objc2_core_video::CVPixelBuffer;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::thread::Scope;

const SHADERS: &CStr = match CStr::from_bytes_with_nul(concat!(include_str!("../helpers/export.metal"), "\0").as_bytes()) {
    Ok(s) => s,
    Err(_) => panic!(),
};

// ---------- helpers/export.m ----------

#[repr(C)]
struct Output {
    width: i32,
    height: i32,
    fps: i32,
    /// 0 without sound.
    sound_rate: i32,
    quality: f32,
}

/// Something drawn on the screen or the canvas, the later ones on top.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Layer {
    kind: i32,
    image: i32,
    at: [f32; 4],
    /// Rounded corners of a video.
    radius: f32,
    /// Of a blur.
    sigma: f32,
    /// Of a pixelated box.
    cells: [f32; 2],
    color: [f32; 3],
}

const PICTURE: i32 = 0;
const FILL: i32 = 1;
const BLUR: i32 = 2;
const PIXELATE: i32 = 3;
const SCREEN: i32 = 4;
const CAMERA: i32 = 5;

#[repr(C)]
struct Video {
    buffer: *const CVPixelBuffer,
    crop: [i32; 4],
    bt601: i32,
    mirror: i32,
}

#[repr(C)]
struct Frame {
    screen: Video,
    camera: Video,
    on_screen: *const Layer,
    on_canvas: *const Layer,
    on_screen_count: i32,
    on_canvas_count: i32,
    whole: i32,
}

unsafe extern "C" {
    fn clipper_export_open(shaders: *const c_char, path: *const c_char, out: *const Output) -> *mut c_void;
    fn clipper_export_problem(e: *mut c_void, text: *mut c_char, size: c_int) -> c_int;
    fn clipper_export_image(e: *mut c_void, w: c_int, h: c_int, rgba: *const u8) -> c_int;
    fn clipper_export_forget(e: *mut c_void, image: c_int);
    fn clipper_export_frame(e: *mut c_void, f: *const Frame) -> c_int;
    fn clipper_export_sound(e: *mut c_void, samples: *const f32, n: c_int, at: i64) -> c_int;
    fn clipper_export_drain(e: *mut c_void) -> c_int;
    fn clipper_export_finish(e: *mut c_void) -> c_int;
    fn clipper_export_stop(e: *mut c_void);
    fn clipper_export_close(e: *mut c_void);
}

/// An MP4 being made.
struct Exporter(*mut c_void);

// Frames come from one thread and sound from another; the helper is made for that.
unsafe impl Sync for Exporter {}

impl Exporter {
    fn open(path: &Path, out: &Output) -> Result<Self> {
        let path = CString::new(path.as_os_str().as_bytes())?;
        let e = Self(unsafe { clipper_export_open(SHADERS.as_ptr(), path.as_ptr(), out) });
        match e.problem() {
            Some(p) => Err(p),
            None => Ok(e),
        }
    }

    fn problem(&self) -> Option<anyhow::Error> {
        let mut text = [0 as c_char; 512];
        (unsafe { clipper_export_problem(self.0, text.as_mut_ptr(), text.len() as c_int) } != 0)
            .then(|| anyhow!("{}", unsafe { CStr::from_ptr(text.as_ptr()) }.to_string_lossy()))
    }

    fn check(&self, ok: c_int) -> Result<()> {
        if ok != 0 { Ok(()) } else { Err(self.problem().unwrap_or_else(|| anyhow!(CANCELLED))) }
    }

    fn image(&self, img: &RgbaImage) -> Result<i32> {
        let n = unsafe { clipper_export_image(self.0, img.width() as c_int, img.height() as c_int, img.as_ptr()) };
        self.check(n).map(|()| n)
    }
}

impl Drop for Exporter {
    fn drop(&mut self) {
        unsafe { clipper_export_close(self.0) }
    }
}

// ---------- layers ----------

impl Layer {
    fn picture(image: i32, x: f32, y: f32, w: u32, h: u32) -> Self {
        Self { kind: PICTURE, image, at: [x, y, w as f32, h as f32], ..Self::default() }
    }

    /// A video scaled to fill `r`.
    fn video(kind: i32, r: Rect, radius: u32) -> Self {
        let (w, h) = (r.w as f32, r.h as f32);
        Self { kind, at: [r.x as f32, r.y as f32, w, h], radius: (radius as f32).min(w.min(h) / 2.0), ..Self::default() }
    }

    /// Hides a part of the screen.
    fn hiding(p: &Placed) -> Self {
        let (x, y, w, h) = p.rect;
        let (kind, sigma, cells) = match p.effect {
            Effect::Solid => (FILL, 0.0, (0, 0)),
            Effect::Blur => (BLUR, p.amount.min(w.min(h) as f64), (0, 0)),
            Effect::Pixelate => (PIXELATE, 0.0, redact::grid(w as f64, h as f64, p.amount)),
        };
        Self {
            kind,
            at: [x, y, w, h].map(|v| v as f32),
            sigma: sigma as f32,
            cells: [cells.0 as f32, cells.1 as f32],
            color: p.color.map(|c| c as f32 / 255.0),
            ..Self::default()
        }
    }
}

/// A picture on the graphics chip that changes now and then: the caption, an animated background.
struct Changing<'a> {
    exporter: &'a Exporter,
    layer: Option<Layer>,
}

impl<'a> Changing<'a> {
    fn set(&mut self, next: Option<(&RgbaImage, [f32; 4])>) -> Result<()> {
        if let Some(old) = self.layer.take() {
            unsafe { clipper_export_forget(self.exporter.0, old.image) };
        }
        if let Some((img, at)) = next {
            self.layer = Some(Layer { kind: PICTURE, image: self.exporter.image(img)?, at, ..Layer::default() });
        }
        Ok(())
    }
}

// ---------- a video's frames ----------

/// The frame of a recorded video for each output frame, read in order.
struct Reel {
    frames: Frames,
    /// Frames per second of the numbers asked for.
    rate: f64,
    now: Option<(i64, Picture)>,
    next: Option<(i64, Picture)>,
}

/// Jumping ahead farther than this is faster than reading on (there's a keyframe every second).
const FAR: i64 = 45;

impl Reel {
    fn open(path: &Path, rate: u32) -> Result<(Self, Movie)> {
        let read = || {
            let movie = Movie::read(path)?;
            Some((Frames::open(path, movie.start)?, movie))
        };
        let (frames, movie) = read().with_context(|| format!("Could not read {}", path.display()))?;
        let mut reel = Self { frames, rate: rate as f64, now: None, next: None };
        reel.jump(0);
        Ok((reel, movie))
    }

    /// Reads the next frame. One shows from the output frame nearest to its time, as with ffmpeg's
    /// `fps` filter.
    fn read(&mut self) -> Option<(i64, Picture)> {
        self.frames.next_at().map(|(t, p)| ((t * self.rate).round() as i64, p))
    }

    fn jump(&mut self, k: i64) {
        self.frames.seek_time((k as f64 + 0.49) / self.rate);
        self.now = self.read().map(|(_, p)| (k, p));
        self.next = self.read();
    }

    /// The picture showing at number `k`; after the end, the last one.
    fn at(&mut self, k: i64) -> Option<&Picture> {
        if self.now.as_ref().is_none_or(|n| k < n.0) || k > self.next.as_ref().map_or(i64::MAX - FAR, |n| n.0) + FAR {
            self.jump(k);
        }
        while self.next.as_ref().is_some_and(|n| n.0 <= k) {
            self.now = self.next.take();
            self.next = self.read();
        }
        self.now.as_ref().map(|n| &n.1)
    }
}

/// Which frame of the recording each output frame shows.
struct Timeline {
    /// Kept stretches in recorded frames (first, end), and where each starts in the result.
    /// Empty when nothing was cut: numbers are output frames then.
    runs: Vec<(i64, i64, i64)>,
    fps: i64,
}

impl Timeline {
    fn new(edit: Option<&EditList>, fps: u32) -> Self {
        let mut at = 0;
        let frame = |t: f64| (t * FPS as f64).round() as i64;
        let runs = edit.map(|e| e.runs()).unwrap_or_default().into_iter().map(|(a, b)| {
            let r = (frame(a), frame(b), at);
            at += r.1 - r.0;
            r
        });
        Self { runs: runs.collect(), fps: fps as i64 }
    }

    /// Rate of the numbers `source` gives.
    fn rate(&self) -> u32 {
        if self.runs.is_empty() { self.fps as u32 } else { FPS }
    }

    /// Output frames in all, when something was cut.
    fn len(&self) -> Option<i64> {
        self.runs.last().map(|r| (r.2 + r.1 - r.0) * self.fps / FPS as i64)
    }

    fn source(&self, i: i64) -> i64 {
        let j = i * FPS as i64 / self.fps;
        match self.runs.iter().rfind(|r| r.2 <= j) {
            Some(r) => (r.0 + j - r.2).min(r.1 - 1),
            None => i,
        }
    }
}

// ---------- pictures made ahead ----------

/// Makes `n` things on a few threads, a few ahead of whoever takes them, in order.
struct Ahead<T> {
    from: Vec<Receiver<T>>,
    at: usize,
}

impl<T: Send> Ahead<T> {
    fn new<'s, 'e>(scope: &'s Scope<'s, 'e>, n: usize, make: impl Fn(usize) -> T + Send + Sync + 's) -> Self
    where
        T: 's,
    {
        let make = Arc::new(make);
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 4).min(n.max(1));
        let from = (0..threads).map(|k| {
            let (send, take) = sync_channel(2);
            let make = make.clone();
            scope.spawn(move || {
                // (Nobody takes them any more: the export is over.)
                (k..n).step_by(threads).try_for_each(|i| send.send(make(i)))
            });
            take
        });
        Self { from: from.collect(), at: 0 }
    }

    fn next(&mut self) -> Option<T> {
        let made = self.from[self.at % self.from.len()].recv().ok();
        self.at += 1;
        made
    }
}

// ---------- sound ----------

/// The mic track of the result, cut like the pictures, a piece at a time.
fn sound(job: &Job, limit: f64, exporter: &Exporter, mut samples: Samples) -> Result<()> {
    let rate = audio::RATE;
    let whole = EditList::full(job.rec.duration);
    let cutter = Cutter::new(job.cut.map_or(&whole, |c| &c.edit), rate);
    let len = cutter.len().min((limit * rate as f64).round() as usize);
    let mut piece = vec![0.0f32; rate as usize / 4];
    for at in (0..len).step_by(piece.len()) {
        let piece = &mut piece[..(len - at).min(rate as usize / 4)];
        cutter.render(at, piece, |from, out| samples.read(from, out));
        exporter.check(unsafe { clipper_export_sound(exporter.0, piece.as_ptr(), piece.len() as c_int, at as i64) })?;
    }
    exporter.check(unsafe { clipper_export_sound(exporter.0, std::ptr::null(), 0, 0) })
}

// ---------- the export ----------

/// Renders `job` into `out` (MP4) at `quality` (0..1, of the Mac's H.264 encoder). Otherwise like
/// `export::render`.
pub fn render(job: &Job, out: &Path, quality: f32, limit: Option<f64>, progress: &AtomicU32, cancel: &AtomicBool) -> Result<()> {
    let &Job { rec, path, style, layout, mirror, fps, captions, cut, redactions } = job;
    let frame = layout.frame(style, rec.webcam.is_some());
    let (cw, ch) = frame.canvas;
    let timeline = Timeline::new(cut.map(|c| &c.edit), fps);
    let (mut screen, movie) = Reel::open(&rec.raw, timeline.rate())?;
    if movie.size() != (rec.width, rec.height) {
        return Err(anyhow!("The recording isn't the size it says"));
    }
    let camera = rec.webcam.as_ref().zip(frame.cam);
    let mut camera = match camera {
        Some((track, place)) => Some((Reel::open(&track.path, timeline.rate())?.0, track, place)),
        None => None,
    };
    let limit = limit.unwrap_or(f64::INFINITY);
    let length = timeline.len().unwrap_or_else(|| (rec.duration.min(movie.duration) * fps as f64).round() as i64);
    let length = length.min((limit * fps as f64).ceil() as i64).max(1);

    let samples = Samples::open(&rec.raw, movie.start, audio::RATE);
    // Written next to where it goes and moved there when it's whole.
    let part = children::scratch(out.with_extension("mp4.part"))?;
    let sound_rate = if samples.is_some() { audio::RATE as i32 } else { 0 };
    let exporter = &Exporter::open(&part, &Output { width: cw as i32, height: ch as i32, fps: fps as i32, sound_rate, quality })?;

    // What stays the same: the background with its shadows, the webcam's frame, the cursor.
    let backdrop = style::render_backdrop(style, &frame, 1.0);
    let moving = match &style.bg {
        crate::backgrounds::Background::Animated(a) if !a.frozen => Some(a),
        _ => None,
    };
    let full = |img: &RgbaImage| exporter.image(img).map(|i| Layer::picture(i, 0.0, 0.0, cw, ch));
    let under: Vec<Layer> = match moving {
        Some(a) => vec![full(&crate::backgrounds::render::grain_layer(cw, ch, a.grain))?, full(&backdrop.overlay)?],
        None => vec![full(&backdrop.bg)?],
    };
    drop(backdrop);
    let camera_frame = match &camera {
        Some((_, _, place)) if place.floating => {
            let sprite = style::render_cam_frame(place, layout.cam_border_color, style::CAM_EMPTY, layout.cam_shadow, 1.0);
            let (x, y) = (place.rect.x as i32 + sprite.offset.0, place.rect.y as i32 + sprite.offset.1);
            Some(Layer::picture(exporter.image(&sprite.image)?, x as f32, y as f32, sprite.image.width(), sprite.image.height()))
        }
        _ => None,
    };
    let cursor = style::render_cursor(crate::canvas_preview::px_per_pt(rec) * style.cursor_scale);
    let cursor_track = composite::cursor_track(rec, cursor.hotspot as f64, fps);
    let cursor = (exporter.image(&cursor.image)?, cursor.image.dimensions());
    let ripples = match composite::ripples(rec, style, fps, cut) {
        Some(r) => Some((r.frames.iter().map(|f| exporter.image(f)).collect::<Result<Vec<_>>>()?, r.frames[0].dimensions(), r.shows)),
        None => None,
    };
    let looks = captions.map(|(caps, style)| captions::looks(caps, style, rec.duration)).unwrap_or_default();
    // The output frame something that starts (or ends) at `t` shows from.
    let first = |t: f64| (t * fps as f64).round() as i64;

    std::thread::scope(|scope| -> Result<()> {
        let sound = samples.map(|s| scope.spawn(move || sound(job, limit, exporter, s)));
        let mut draw = || -> Result<()> {
            let mut background = moving.map(|a| {
                let (w, h) = crate::backgrounds::render::low_size(cw, ch);
                let make = move |i| DynamicImage::ImageRgb8(crate::backgrounds::render::animated_frame(a, w, h, i as f64 / fps as f64)).into_rgba8();
                (Ahead::new(scope, length as usize, make), Changing { exporter, layer: None })
            });
            let looks = &looks;
            let mut drawn = captions.map(|(_, style)| Ahead::new(scope, looks.len(), move |i| captions::render(looks[i].caption, looks[i].word, style, &frame, 1.0)));
            let (mut look, mut caption) = (0, Changing { exporter, layer: None });
            let mut ripple = 0;
            for i in 0..length {
                if cancel.load(Ordering::Relaxed) {
                    return Err(anyhow!(CANCELLED));
                }
                let t = i as f64 / fps as f64;
                let k = timeline.source(i);

                // On the screen, in its own pixels.
                let hidden: Vec<&Placed> = redactions.iter().filter(|r| r.spans.iter().any(|&(a, b)| t >= a - 0.0005 && t <= b + 0.0005)).collect();
                let mut on_screen: Vec<Layer> = hidden.iter().map(|r| Layer::hiding(r)).collect();
                if let Some(Some((x, y))) = cursor_track.get(i as usize) {
                    on_screen.push(Layer::picture(cursor.0, *x as f32, *y as f32, cursor.1.0, cursor.1.1));
                }
                if let Some((images, (w, h), shows)) = &ripples {
                    while shows.get(ripple).is_some_and(|r| first(r.until) <= i) {
                        ripple += 1;
                    }
                    if let Some((r, age)) = shows.get(ripple).map(|r| (r, i - first(r.from))).filter(|r| r.1 >= 0) {
                        on_screen.push(Layer::picture(images[(age as usize).min(images.len() - 1)], r.at.0 as f32, r.at.1 as f32, *w, *h));
                    }
                }

                // On the canvas, from the bottom up.
                let mut on_canvas = Vec::with_capacity(8);
                if let Some((frames, shown)) = &mut background {
                    let img = frames.next().context("The background stopped")?;
                    shown.set(Some((&img, [0.0, 0.0, cw as f32, ch as f32])))?;
                    on_canvas.extend(shown.layer);
                }
                on_canvas.extend(&under);
                on_canvas.push(Layer::video(SCREEN, frame.screen, style.radius));
                let live = camera.as_mut().filter(|(_, track, _)| track.enable_expr(rec.duration).is_none() || track.active_at(t));
                let camera = live.and_then(|(reel, track, place)| {
                    let (w, h, x, y) = place.crop((track.width, track.height));
                    let bt601 = reel.frames.bt601();
                    let buffer = reel.at(k)?.buffer();
                    Some((buffer, [x, y, w, h].map(|v| v as i32), bt601, *place))
                });
                let camera_layer = camera.as_ref().map(|(.., place)| {
                    let radius = if place.floating { place.inner_radius() } else { place.radius };
                    (place.floating, Layer::video(CAMERA, place.inner(), radius))
                });
                on_canvas.extend(camera_layer.filter(|c| !c.0).map(|c| c.1));
                if let Some(drawn) = &mut drawn {
                    while look < looks.len() && first(looks[look].from) <= i {
                        let next = drawn.next().flatten();
                        caption.set(next.as_ref().map(|p| (&p.image, [p.x as f32, p.y as f32, p.image.width() as f32, p.image.height() as f32])))?;
                        look += 1;
                    }
                    if look > 0 && first(looks[look - 1].until) <= i {
                        caption.set(None)?;
                    }
                    on_canvas.extend(caption.layer);
                }
                if let Some((true, layer)) = camera_layer {
                    on_canvas.extend(camera_frame);
                    on_canvas.push(layer);
                }

                // The camera move runs at the recording's rate.
                let crop = ((t * FPS as f64 + 0.5 + 1e-6) as usize).min(path.frames.len().saturating_sub(1));
                let (x, y, w, h) = path.frames.get(crop).copied().unwrap_or((0, 0, path.crop_w, path.crop_h));
                let bt601 = screen.frames.bt601() as i32;
                let buffer = screen.at(k).context("The recording has no pictures")?.buffer();
                let none = Video { buffer: std::ptr::null(), crop: [0; 4], bt601: 0, mirror: 0 };
                let spec = Frame {
                    screen: Video { buffer: CFRetained::as_ptr(&buffer).as_ptr(), crop: [x, y, w, h].map(|v| v as i32), bt601, mirror: 0 },
                    camera: camera.as_ref().map_or(none, |(b, crop, bt601, _)| Video { buffer: CFRetained::as_ptr(b).as_ptr(), crop: *crop, bt601: *bt601 as i32, mirror: mirror as i32 }),
                    on_screen: on_screen.as_ptr(),
                    on_canvas: on_canvas.as_ptr(),
                    on_screen_count: on_screen.len() as i32,
                    on_canvas_count: on_canvas.len() as i32,
                    whole: !hidden.is_empty() as i32,
                };
                exporter.check(unsafe { clipper_export_frame(exporter.0, &spec) })?;
                progress.store((i * 990 / length) as u32, Ordering::Relaxed);
            }
            exporter.check(unsafe { clipper_export_drain(exporter.0) })
        };
        let drew = draw();
        if drew.is_err() {
            unsafe { clipper_export_stop(exporter.0) };
        }
        let heard = sound.map_or(Ok(()), |s| s.join().unwrap_or_else(|_| Err(anyhow!("The sound stopped"))));
        drew.and(heard)
    })?;
    exporter.check(unsafe { clipper_export_finish(exporter.0) })?;
    std::fs::rename(&*part, out).with_context(|| format!("Could not write {}", out.display()))?;
    progress.store(1000, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::CameraPath;
    use crate::export::{Encode, Quality, with_ffmpeg};
    use crate::layout::Layout;
    use crate::recorder::Recording;
    use crate::style::Style;
    use std::path::PathBuf;

    fn recording(dir: &Path) -> Recording {
        let raw = dir.join("raw.mp4");
        let movie = Movie::read(&raw).unwrap();
        let cursor = std::fs::read_to_string(dir.join("cursor.csv")).unwrap_or_default();
        let samples = cursor.lines().skip(1).filter_map(|l| {
            let v: Vec<&str> = l.split(',').collect();
            Some(crate::cursor::Sample { t: v.first()?.parse().ok()?, x: v.get(1)?.parse().ok()?, y: v.get(2)?.parse().ok()?, down: *v.get(3)? == "1" })
        });
        let samples = samples.collect();
        let cam = dir.join("webcam.mp4");
        let webcam = Movie::read(&cam).map(|m| crate::webcam::Track { path: cam, width: m.size().0, height: m.size().1, spans: vec![(0.0, movie.length)] });
        Recording { dir: dir.into(), raw, width: movie.size().0, height: movie.size().1, duration: movie.length, samples, webcam, px_per_pt: 2.0 }
    }

    fn camera(rec: &Recording, style: &Style, layout: &Layout) -> CameraPath {
        let zooms = vec![crate::zoom::ZoomRegion { start: 1.0, end: 3.0, depth: 2.0, manual: false, focus: (0.5, 0.5) }];
        let aspect = layout.frame(style, rec.webcam.is_some()).screen.aspect();
        crate::camera::compute_zoomed(&rec.samples, rec.width, rec.height, rec.duration, aspect, layout.zoom as f64, Default::default(), &zooms, &Default::default())
    }

    /// Frame `t` seconds in, as RGB.
    fn shown(video: &Path, t: f64) -> image::RgbImage {
        let png = video.with_extension("png");
        assert!(std::process::Command::new("ffmpeg").args(["-v", "error", "-y", "-ss", &format!("{t}"), "-i"]).arg(video).args(["-frames:v", "1"]).arg(&png).status().unwrap().success());
        image::open(&png).unwrap().to_rgb8()
    }

    /// Every layer, in every kind of layout, cut or not: the graphics chip draws the picture
    /// ffmpeg draws, for as long, with the sound at the same moments.
    #[test]
    fn draws_what_ffmpeg_draws() {
        use crate::backgrounds::Background;
        use crate::layout::{Placement, Ratio, Res};
        let dir = std::env::temp_dir().join(format!("clipper-gpu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let film = |args: &[&str], name: &str| assert!(std::process::Command::new("ffmpeg").args(["-v", "error", "-y"]).args(args).args(["-c:v", "libx264", "-crf", "12", "-g", "30", "-pix_fmt", "yuv420p"]).arg(dir.join(name)).status().unwrap().success());
        // A screen with large areas, edges and a slow change, labelled like a recording; and a camera.
        let screen = "gradients=s=1600x1000:r=30:d=4:c0=0x203040:c1=0xe0b080:c2=0x4080c0:nb_colors=3:seed=3:speed=0.02,drawgrid=w=200:h=200:t=10:c=white,drawbox=x=300:y=200:w=400:h=240:c=0xff6039:t=fill,drawbox=x='40*t':y=700:w=60:h=60:c=0x20c060:t=fill,scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,setparams=colorspace=bt709:color_primaries=bt709:color_trc=iec61966-2-1";
        film(&["-f", "lavfi", "-i", screen, "-f", "lavfi", "-i", "aevalsrc='0.5*sin(2*PI*500*t)*between(mod(t,1),0.5,0.6)':s=48000:d=4", "-c:a", "aac"], "raw.mp4");
        film(&["-f", "lavfi", "-i", "gradients=s=1280x720:r=30:d=4:c0=0x904030:c1=0x30a0a0:seed=5:speed=0.01,drawbox=x=500:y=200:w=200:h=200:c=0xf0e0d0:t=fill"], "webcam.mp4");
        let mut rec = recording(&dir);
        rec.samples = (0..480).map(|i| crate::cursor::Sample { t: i as f64 / 120.0, x: 300.0 + 2.0 * i as f64, y: 420.0, down: (150..160).contains(&i) }).collect();
        rec.webcam.as_mut().unwrap().spans = vec![(0.0, 3.0)];
        let words = |list: &[(&str, f64)]| crate::captions::Caption::from_words(list.iter().map(|&(text, start)| crate::captions::Word { start, end: start + 0.3, text: text.into() }).collect(), 32);
        let captions = crate::captions::Captions { lines: vec![words(&[("Every", 0.5), ("layer", 0.9), ("shows", 1.35)]), words(&[("And", 2.2), ("again", 2.6)])], ..Default::default() };
        let look = captions::CaptionStyle { highlight: true, ..Default::default() };
        let mut moving = crate::backgrounds::presets::animated()[0].anim.clone();
        moving.grain = 0.0;
        let hide = |x: f64, effect| crate::redact::Redaction { start: 0.5, end: 3.5, area: crate::redact::Area { x, y: 0.15, w: 0.2, h: 0.3 }, effect, strength: Default::default(), color: [0, 0, 0] };
        let boxes = [hide(0.1, Effect::Blur), hide(0.38, Effect::Pixelate), hide(0.7, Effect::Solid)];
        let edit = EditList { segments: vec![(0.0, 1.0), (1.5, 4.0)] };
        let animated = Background::Animated(moving);
        let mut wrong = Vec::new();
        for (name, placement, ratio, bg, cut, fps) in [
            ("bubble", Placement::FALLBACK, Ratio::Landscape, None, false, 30),
            ("split", Placement::options(Ratio::Portrait).into_iter().find(|p| matches!(p, Placement::Split(_))).unwrap(), Ratio::Portrait, None, true, 30),
            ("animated", Placement::None, Ratio::Landscape, Some(animated), false, 60),
        ] {
            let style = Style { bg: bg.unwrap_or_default(), ..Style::default() };
            let layout = Layout { ratio, placement, res: Res::P720, ..Layout::default() };
            let path = camera(&rec, &style, &layout);
            let rules = crate::captions::segment::Rules::for_ratio(ratio);
            let edited = cut.then(|| crate::editing::apply(&rec, &path, Some(&captions), rules, &edit));
            let placed = redact::place(&boxes, cut.then_some(&edit), (rec.width, rec.height), rec.px_per_pt);
            let job = match &edited {
                Some(e) => Job { rec: &e.rec, path: &e.path, style: &style, layout: &layout, mirror: true, fps, captions: e.captions.as_ref().map(|c| (c, &look)), cut: Some(&e.cut), redactions: &placed },
                None => Job { rec: &rec, path: &path, style: &style, layout: &layout, mirror: true, fps, captions: Some((&captions, &look)), cut: None, redactions: &placed },
            };
            let (ours, theirs) = (dir.join(format!("{name}-gpu.mp4")), dir.join(format!("{name}-ffmpeg.mp4")));
            let (progress, cancel) = (AtomicU32::new(0), AtomicBool::new(false));
            render(&job, &ours, Encode::Master.hardware(), None, &progress, &cancel).unwrap();
            assert_eq!(progress.load(Ordering::Relaxed), 1000);
            with_ffmpeg(job, &theirs, Encode::Master, None, &progress, &cancel).unwrap();
            let (a, b) = (Movie::read(&ours).unwrap(), Movie::read(&theirs).unwrap());
            assert!((a.duration - b.duration).abs() < 0.001 && (a.length - b.length).abs() < 0.03 && a.size() == b.size() && a.has_audio(), "{name}: {a:?}, ffmpeg {b:?}");
            // The click's ring only on its second step: ffmpeg skips some of the others.
            let ring = if fps == 30 { 1.3 } else { 1.2 };
            for t in [0.25, 1.1, ring, 2.0, 2.45, 3.2] {
                let (x, y) = (shown(&ours, t), shown(&theirs, t));
                // ffmpeg only puts things on even pixels, so an edge may be a little to the side: a pixel
                // has to be in the range of those around it. And it smears a hidden box's color twice as
                // far as its brightness, so a single pixel is held to its brightness and the colors to
                // their average.
                let light = |p: &image::Rgb<u8>| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
                let (mut color, mut bright, mut far) = (0.0, 0.0, 0.0);
                for ((px, py, p), q) in x.enumerate_pixels().zip(y.pixels()) {
                    color += p.0.iter().zip(q.0).map(|(a, b)| a.abs_diff(b) as f64).sum::<f64>() / 3.0;
                    bright += (light(p) - light(q)).abs();
                    let around = (0..9).filter_map(|k| y.get_pixel_checked((px + k % 3).wrapping_sub(1), (py + k / 3).wrapping_sub(1))).map(light);
                    let (low, high) = around.fold((255.0f64, 0.0f64), |(a, b), v| (a.min(v), b.max(v)));
                    far += !(low - 16.0..=high + 16.0).contains(&light(p)) as u32 as f64;
                }
                let n = (x.width() * x.height()) as f64;
                println!("{name} at {t}: colors off by {:.2}, brightness by {:.2} of 255, {:.3}% far", color / n, bright / n, far / n * 100.0);
                wrong.extend((color / n > 3.0 || bright / n > 1.2 || far / n > 0.0005).then(|| format!("{name} at {t} s")));
            }
            // The sound is the same, sample for sample but for the encoder.
            let listen = |m: &Movie, p: &Path| {
                let mut s = vec![0.0; (a.duration * 48_000.0) as usize];
                Samples::open(p, m.start, 48_000).unwrap().read(0, &mut s);
                s.iter().enumerate().scan(false, |on, (i, v)| { let was = *on; *on = v.abs() > 0.1 || (was && i % 480 != 0); Some((!was && *on).then_some(i as f64 / 48_000.0)) }).flatten().fold(Vec::<f64>::new(), |mut l, t| { if l.last().is_none_or(|p| t - p > 0.3) { l.push(t) } l })
            };
            let (x, y) = (listen(&a, &ours), listen(&b, &theirs));
            println!("{name}: beeps at {x:.3?}, ffmpeg {y:.3?}");
            assert!(x.len() == y.len() && x.len() >= 3 && x.iter().zip(&y).all(|(a, b)| (a - b).abs() < 0.005));
        }
        assert!(wrong.is_empty(), "not what ffmpeg draws: {wrong:?}");
        if std::env::var_os("CLIPPER_KEEP").is_none() {
            let _ = std::fs::remove_dir_all(&dir);
        } else {
            println!("{}", dir.display());
        }
    }

    /// Cancel stops an export within moments and leaves nothing behind, and the same goes for one
    /// that can't be written.
    #[test]
    fn cancelling_leaves_nothing() {
        let dir = std::env::temp_dir().join(format!("clipper-gpu-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(std::process::Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=1600x1000:r=30:d=20", "-f", "lavfi", "-i", "sine=d=20", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-preset", "ultrafast"]).arg(dir.join("raw.mp4")).status().unwrap().success());
        let mut rec = recording(&dir);
        rec.samples = vec![crate::cursor::Sample { t: 0.0, x: 300.0, y: 300.0, down: false }];
        let (style, layout) = (Style::default(), Layout::default());
        let path = camera(&rec, &style, &layout);
        let job = Job { rec: &rec, path: &path, style: &style, layout: &layout, mirror: true, fps: 30, captions: None, cut: None, redactions: &[] };
        let files = || std::fs::read_dir(&dir).unwrap().count();
        let before = files();
        let (progress, cancel) = (AtomicU32::new(0), AtomicBool::new(false));
        let out = dir.join("out.mp4");
        std::thread::scope(|s| {
            let run = s.spawn(|| crate::export::render(job, &out, Encode::Final(Quality::High), None, &progress, &cancel));
            while progress.load(Ordering::Relaxed) < 100 && !run.is_finished() {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let asked = std::time::Instant::now();
            cancel.store(true, Ordering::Relaxed);
            assert_eq!(run.join().unwrap().unwrap_err().to_string(), crate::export::CANCELLED);
            assert!(asked.elapsed().as_secs_f64() < 1.0, "took {:?}", asked.elapsed());
        });
        assert!(progress.load(Ordering::Relaxed) < 1000 && files() == before, "left something");
        let nowhere = dir.join("gone/out.mp4");
        assert!(render(&job, &nowhere, 0.7, Some(1.0), &progress, &AtomicBool::new(false)).is_err() && files() == before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Opt-in: how long an export of `CLIPPER_EXPORT_REC` (a session folder) takes either way.
    /// `CLIPPER_EXPORT_WAY=gpu|ffmpeg` for one of them; the files go to `CLIPPER_KEEP`.
    #[test]
    #[ignore]
    fn export_speed() {
        let Some(dir) = std::env::var_os("CLIPPER_EXPORT_REC").map(PathBuf::from) else { return };
        let keep = PathBuf::from(std::env::var_os("CLIPPER_KEEP").expect("CLIPPER_KEEP"));
        let only = std::env::var("CLIPPER_EXPORT_WAY").ok();
        // CLIPPER_EXPORT_QUALITY=0.7,0.65: the encoder's quality for "high" and "small".
        let tried: Vec<f32> = std::env::var("CLIPPER_EXPORT_QUALITY").unwrap_or_default().split(',').filter_map(|v| v.parse().ok()).collect();
        let rec = recording(&dir);
        let (style, layout) = (Style::default(), Layout { ratio: crate::layout::Ratio::Landscape, ..Default::default() });
        let path = camera(&rec, &style, &layout);
        for (k, (quality, name)) in [(Quality::High, "high"), (Quality::Small, "small")].into_iter().enumerate() {
            let job = Job { rec: &rec, path: &path, style: &style, layout: &layout, mirror: true, fps: 30, captions: None, cut: None, redactions: &[] };
            let no = (AtomicU32::new(0), AtomicBool::new(false));
            for way in ["gpu", "ffmpeg"] {
                if only.as_ref().is_some_and(|o| o != way) {
                    continue;
                }
                let out = keep.join(format!("{name}-{way}.mp4"));
                let begin = std::time::Instant::now();
                match way {
                    "gpu" => render(&job, &out, tried.get(k).copied().unwrap_or(Encode::Final(quality).hardware()), None, &no.0, &no.1).unwrap(),
                    _ => with_ffmpeg(job, &out, Encode::Final(quality), None, &no.0, &no.1).unwrap(),
                }
                println!("{name:5} {way:6} {:6.2} s for {:.0} s of video, {:.1} MB", begin.elapsed().as_secs_f64(), rec.duration, std::fs::metadata(&out).unwrap().len() as f64 / 1e6);
            }
        }
    }
}
