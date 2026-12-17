//! Clipper's own reader for its recordings: frames decoded by the Mac's video hardware and the
//! mic track, without an ffmpeg process. `helpers/video.m` does the work; this is its safe face.
//!
//! Times are the file's. A decoded `Picture` stays where the decoder put it (shared with the
//! GPU), so it costs little until it's converted to what's drawn.

use crate::recorder::FPS;
use objc2_core_foundation::CFRetained;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRow, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use std::ffi::{CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What a recording's file holds.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Movie {
    width: i32,
    height: i32,
    audio: i32,
    /// File time of the first video frame, which is where the clip starts.
    pub start: f64,
    /// Length of the video.
    pub duration: f64,
    /// Length of the file.
    pub length: f64,
}

impl Movie {
    pub fn read(path: &Path) -> Option<Self> {
        let mut m = Self::default();
        let read = unsafe { clipper_movie_probe(c_path(path)?.as_ptr(), &mut m) } != 0;
        // To the microsecond, as ffprobe prints it: edits saved by earlier versions end there.
        m.length = (m.length * 1e6).round() / 1e6;
        read.then_some(m)
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width as u32, self.height as u32)
    }

    pub fn has_audio(&self) -> bool {
        self.audio != 0
    }
}

unsafe extern "C" {
    fn clipper_movie_probe(path: *const c_char, out: *mut Movie) -> c_int;
    fn clipper_video_open(path: *const c_char) -> *mut c_void;
    fn clipper_video_bt601(v: *mut c_void) -> c_int;
    fn clipper_video_seek(v: *mut c_void, t: f64) -> c_int;
    fn clipper_video_next(v: *mut c_void, pts: *mut f64) -> *mut CVPixelBuffer;
    fn clipper_video_convert(v: *mut c_void, src: *const CVPixelBuffer, w: c_int, h: c_int, bgra: c_int) -> *mut CVPixelBuffer;
    fn clipper_video_rest(v: *mut c_void);
    fn clipper_video_close(v: *mut c_void);
    fn clipper_sound_open(path: *const c_char, rate: c_int) -> *mut c_void;
    fn clipper_sound_seek(s: *mut c_void, t: f64) -> c_int;
    fn clipper_sound_next(s: *mut c_void, pts: *mut f64) -> c_int;
    fn clipper_sound_copy(s: *mut c_void, out: *mut f32, n: c_int);
    fn clipper_sound_close(s: *mut c_void);
}

fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

/// A frame in memory the GPU reads too. Cloning shares it.
#[derive(Clone)]
pub struct Picture {
    buffer: CFRetained<CVPixelBuffer>,
    id: usize,
}

// A pixel buffer may be used from any thread, and nobody writes to one after it's made.
unsafe impl Send for Picture {}
unsafe impl Sync for Picture {}

impl Picture {
    fn take(p: *mut CVPixelBuffer) -> Option<Self> {
        // The helper hands over one reference.
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        NonNull::new(p).map(|p| Self { buffer: unsafe { CFRetained::from_raw(p) }, id: NEXT.fetch_add(1, Ordering::Relaxed) })
    }

    /// What `gpui::surface` draws.
    pub fn buffer(&self) -> CFRetained<CVPixelBuffer> {
        self.buffer.clone()
    }

    pub fn size(&self) -> (u32, u32) {
        (CVPixelBufferGetWidth(&self.buffer) as u32, CVPixelBufferGetHeight(&self.buffer) as u32)
    }

    /// Tells two frames apart. (Their buffers are used again, so an address wouldn't.)
    pub fn id(&self) -> usize {
        self.id
    }

    fn locked<T>(&self, read: impl FnOnce() -> T) -> T {
        unsafe { CVPixelBufferLockBaseAddress(&self.buffer, CVPixelBufferLockFlags::ReadOnly) };
        let out = read();
        unsafe { CVPixelBufferUnlockBaseAddress(&self.buffer, CVPixelBufferLockFlags::ReadOnly) };
        out
    }

    /// The pixels of a BGRA picture, row after row.
    pub fn bgra(&self, mirror: bool) -> Vec<u8> {
        let (w, h) = self.size();
        self.locked(|| {
            let (base, row) = (CVPixelBufferGetBaseAddress(&self.buffer).cast::<u8>(), CVPixelBufferGetBytesPerRow(&self.buffer));
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h as usize {
                let line = unsafe { std::slice::from_raw_parts(base.add(y * row), w as usize * 4) };
                if mirror {
                    line.chunks_exact(4).rev().for_each(|p| out.extend_from_slice(p));
                } else {
                    out.extend_from_slice(line);
                }
            }
            out
        })
    }

    /// A part (x, y, w, h) of a picture made for drawing, as BGRA.
    pub fn part(&self, (x, y, w, h): (u32, u32, u32, u32)) -> Vec<u8> {
        self.locked(|| {
            let plane = |i| (CVPixelBufferGetBaseAddressOfPlane(&self.buffer, i).cast::<u8>(), CVPixelBufferGetBytesPerRowOfPlane(&self.buffer, i));
            let ((luma, lrow), (chroma, crow)) = (plane(0), plane(1));
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for py in y as usize..(y + h) as usize {
                for px in x as usize..(x + w) as usize {
                    let (l, c) = unsafe { (*luma.add(py * lrow + px) as f32, chroma.add(py / 2 * crow + px / 2 * 2)) };
                    let (cb, cr) = unsafe { (*c as f32 - 128.0, *c.add(1) as f32 - 128.0) };
                    // BT.601, full range: the same numbers GPUI draws with.
                    out.extend([l + 1.772 * cb, l - 0.3441 * cb - 0.7141 * cr, l + 1.402 * cr].map(|v| v.round().clamp(0.0, 255.0) as u8));
                    out.push(255);
                }
            }
            out
        })
    }
}

/// Reads a file's video track from any point on.
pub struct Frames {
    raw: *mut c_void,
    start: f64,
    /// The frame a seek asked for: the file gives its time as the time asked for.
    sought: Option<u64>,
}

// Used by one thread at a time.
unsafe impl Send for Frames {}

impl Frames {
    /// `start` is the time of the clip's first frame (`Movie::start`).
    pub fn open(path: &Path, start: f64) -> Option<Self> {
        let raw = unsafe { clipper_video_open(c_path(path)?.as_ptr()) };
        // (Not `then_some`: that makes one to drop even when there's none, and closes nothing.)
        (!raw.is_null()).then(|| Self { raw, start, sought: None })
    }

    /// The next frame read is the one showing at frame `i` of the clip, then those after it.
    pub fn seek(&mut self, i: u64) -> bool {
        self.sought = Some(i);
        // The frame showing at `i` is the last one that starts before the middle of its time.
        let t = self.start + (i as f64 + 0.49) / FPS as f64;
        unsafe { clipper_video_seek(self.raw, t) != 0 }
    }

    /// Whether the file says its colors are BT.601.
    pub fn bt601(&self) -> bool {
        unsafe { clipper_video_bt601(self.raw) != 0 }
    }

    /// The next frame read is the one showing at clip time `t`, then those after it.
    pub fn seek_time(&mut self, t: f64) -> bool {
        self.sought = None;
        unsafe { clipper_video_seek(self.raw, self.start + t) != 0 }
    }

    /// The next frame and the clip time it starts at. (The first after a seek: the time asked for.)
    pub fn next_at(&mut self) -> Option<(f64, Picture)> {
        let mut t = 0.0;
        let pic = Picture::take(unsafe { clipper_video_next(self.raw, &mut t) })?;
        Some((t - self.start, pic))
    }

    /// The next frame and its index. Frames the file skips are the one before, still showing.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<(u64, Picture)> {
        let mut t = 0.0;
        let pic = Picture::take(unsafe { clipper_video_next(self.raw, &mut t) })?;
        let i = self.sought.take().unwrap_or_else(|| ((t - self.start) * FPS as f64 + 0.5).max(0.0) as u64);
        Some((i, pic))
    }

    /// `pic` scaled to `w`×`h` (both even), for `gpui::surface`.
    pub fn for_drawing(&mut self, pic: &Picture, w: u32, h: u32) -> Option<Picture> {
        self.convert(pic, w, h, false)
    }

    /// `pic` scaled to `w`×`h`, as BGRA.
    pub fn for_reading(&mut self, pic: &Picture, w: u32, h: u32) -> Option<Picture> {
        self.convert(pic, w, h, true)
    }

    fn convert(&mut self, pic: &Picture, w: u32, h: u32, bgra: bool) -> Option<Picture> {
        Picture::take(unsafe { clipper_video_convert(self.raw, CFRetained::as_ptr(&pic.buffer).as_ptr(), w as c_int, h as c_int, bgra as c_int) })
    }

    /// Lets go of the decoder until the next seek.
    pub fn rest(&mut self) {
        unsafe { clipper_video_rest(self.raw) }
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        unsafe { clipper_video_close(self.raw) }
    }
}

/// A small picture of a video, from a tenth of the way in (a second at most), and the length of
/// the file.
pub fn peek(path: &Path, width: u32) -> Option<(image::DynamicImage, f64)> {
    let movie = Movie::read(path)?;
    let (w, h) = crate::frames::fit(movie.size().0, movie.size().1, width);
    let mut frames = Frames::open(path, movie.start)?;
    frames.seek(((movie.length * 0.1).min(1.0) * FPS as f64) as u64);
    let pic = frames.next()?.1;
    let mut px = frames.for_reading(&pic, w, h)?.bgra(false);
    px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    Some((image::RgbaImage::from_raw(w, h, px)?.into(), movie.length))
}

/// Reads a file's mic track, in samples of the clip's timeline.
pub struct Samples {
    raw: *mut c_void,
    start: f64,
    rate: u32,
    /// What was read last and where it starts; the next read carries on after it.
    run: Vec<f32>,
    at: i64,
    /// Everything from here to the end of `run` is known (silence before `at`).
    since: i64,
    ended: bool,
}

unsafe impl Send for Samples {}

/// A seek starts this much early: the first moments of a decoder's sound aren't right yet.
const SETTLE: i64 = 4096;

impl Samples {
    /// Mono, `rate` samples a second. `None` when the file has no audio.
    pub fn open(path: &Path, start: f64, rate: u32) -> Option<Self> {
        let raw = unsafe { clipper_sound_open(c_path(path)?.as_ptr(), rate as c_int) };
        // (Nothing is known yet, so the first read seeks.)
        (!raw.is_null()).then(|| Self { raw, start, rate, run: Vec::new(), at: i64::MIN / 2, since: i64::MAX, ended: false })
    }

    fn end(&self) -> i64 {
        self.at + self.run.len() as i64
    }

    fn seek(&mut self, to: i64) {
        let from = to - SETTLE;
        self.run.clear();
        (self.at, self.since) = (from, from);
        self.ended = unsafe { clipper_sound_seek(self.raw, self.start + from as f64 / self.rate as f64) } == 0;
    }

    fn advance(&mut self) {
        let mut t = 0.0;
        let n = unsafe { clipper_sound_next(self.raw, &mut t) };
        let end = self.end();
        self.run.clear();
        (self.at, self.since) = (end, end);
        if n <= 0 {
            self.ended = true;
            return;
        }
        self.at = ((t - self.start) * self.rate as f64).round() as i64;
        self.run.resize(n as usize, 0.0);
        unsafe { clipper_sound_copy(self.raw, self.run.as_mut_ptr(), n) };
    }

    /// Fills `out` with the samples from `from` on. Silence where the track has nothing.
    pub fn read(&mut self, from: i64, out: &mut [f32]) {
        out.fill(0.0);
        let to = from + out.len() as i64;
        // Backwards, or far enough ahead that jumping beats reading on.
        if from < self.since || from > self.end() + 2 * self.rate as i64 {
            self.seek(from);
        }
        loop {
            let (a, b) = (from.max(self.at), to.min(self.end()));
            if a < b {
                let src = &self.run[(a - self.at) as usize..(b - self.at) as usize];
                out[(a - from) as usize..(b - from) as usize].copy_from_slice(src);
            }
            if self.ended || self.end() >= to {
                return;
            }
            self.advance();
        }
    }
}

impl Drop for Samples {
    fn drop(&mut self) {
        unsafe { clipper_sound_close(self.raw) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// What's read here is what ffmpeg reads, which makes the exports: size, times and colors.
    #[test]
    fn agrees_with_ffmpeg() {
        let dir = std::env::temp_dir().join(format!("clipper-video-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bt709 = ["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"];
        for (name, late, sound, tags) in [("plain", 0.0, None, &[][..]), ("late", 0.1, Some(2.5), &[]), ("tagged", 0.0, Some(1.5), &bt709[..])] {
            let path = dir.join(format!("{name}.mp4"));
            let mut cmd = Command::new("ffmpeg");
            cmd.args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "smptebars=s=640x360:r=30:d=2"]);
            if let Some(secs) = sound {
                cmd.args(["-f", "lavfi", "-i", &format!("sine=440:d={secs}")]);
            }
            cmd.args(["-vf", &format!("setpts=PTS+{late}/TB"), "-c:v", "libx264", "-pix_fmt", "yuv420p"]).args(tags).arg(&path);
            assert!(cmd.status().unwrap().success());
            let movie = Movie::read(&path).unwrap();
            let (w, h, length) = crate::recorder::probe(&path).unwrap();
            let (start, has_audio) = crate::recorder::av_layout(&path);
            assert_eq!((movie.size(), movie.has_audio()), ((w, h), has_audio), "{name}");
            assert!((movie.length - length).abs() < 0.002 && (movie.start - start).abs() < 0.002, "{name}: {movie:?}, ffprobe says {length} s from {start}");
            let (pic, _) = peek(&path, 320).unwrap();
            let png = dir.join("ffmpeg.png");
            assert!(Command::new("ffmpeg").args(["-v", "error", "-y", "-ss", "0.2", "-i"]).arg(&path).args(["-frames:v", "1", "-vf", "scale=320:-2"]).arg(&png).status().unwrap().success());
            let (ours, theirs) = (pic.to_rgb8(), image::open(&png).unwrap().to_rgb8());
            assert_eq!(ours.dimensions(), theirs.dimensions());
            // The middle of each bar.
            for x in (0..7).map(|i| 23 + i * 320 / 7) {
                let (a, b) = (ours.get_pixel(x, 40).0, theirs.get_pixel(x, 40).0);
                assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4), "{name} at {x}: {a:?}, ffmpeg {b:?}");
            }
        }
        assert!(Movie::read(&dir.join("ffmpeg.png")).is_none() && Movie::read(&dir.join("gone.mp4")).is_none());
        // No sound, or no file at all.
        assert!(Samples::open(&dir.join("plain.mp4"), 0.0, 48_000).is_none() && Frames::open(&dir.join("gone.mp4"), 0.0).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
