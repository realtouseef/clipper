//! The frames on screen, decoded as they're needed on a background thread (`video`).
//!
//! The app lists the frames it wants, most urgent first, and gets them a moment later: about
//! 25 ms for any place in a recording, a few for the next frame. So nothing is decoded ahead of
//! time except what plays next, and a frame nobody wants any more is let go at once: an open
//! recording costs a few dozen MB, however long it is.
//!
//! Four of these run while a recording is open: the preview's picture, the webcam's, the
//! timeline's little pictures, and the zoom picker's.

use crate::video::{Frames, Picture};
use gpui::RenderImage;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// Width of playback frames (never more than the source).
pub const PLAY_WIDTH: u32 = 1280;
/// Paused, the picture has every pixel of the recording, up to this width (5K and up would cost
/// more than they show).
pub const STILL_MAX_WIDTH: u32 = 3840;
/// Frames kept ready while playing (0.4 s: enough for the jump at a cut).
pub const AHEAD: usize = 12;
/// Reading on to a frame this near beats jumping to it.
const NEAR: u64 = 12;
/// The decoder is let go when nobody has asked for anything this long.
const REST: Duration = Duration::from_millis(1500);

/// A frame, ready to draw.
#[derive(Clone)]
pub enum Shot {
    /// Straight from the decoder: no copy, but GPUI can't round its corners.
    Video(Picture),
    Image(Arc<RenderImage>),
}

impl Shot {
    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Video(p) => p.size(),
            Self::Image(i) => {
                let s = i.size(0);
                (i32::from(s.width).max(0) as u32, i32::from(s.height).max(0) as u32)
            }
        }
    }

    /// Tells two frames apart.
    pub fn id(&self) -> usize {
        match self {
            Self::Video(p) => p.id(),
            Self::Image(i) => Arc::as_ptr(i) as *const u8 as usize,
        }
    }

    /// A part (x, y, w, h) as BGRA.
    pub fn part(&self, (x, y, w, h): (u32, u32, u32, u32)) -> Vec<u8> {
        match self {
            Self::Video(p) => p.part((x, y, w, h)),
            Self::Image(i) => {
                let (fw, _) = self.size();
                let all = i.as_bytes(0).unwrap_or_default();
                (y..y + h).flat_map(|r| all.get(((r * fw + x) * 4) as usize..((r * fw + x + w) * 4) as usize).unwrap_or_default()).copied().collect()
            }
        }
    }
}

/// How a cache's frames are made.
#[derive(Clone, Copy)]
pub struct Make {
    pub size: (u32, u32),
    /// Size of the frames asked for with `sharp`.
    pub full: (u32, u32),
    /// As an image (corners can be rounded), mirrored or not; otherwise straight to the GPU.
    pub image: Option<bool>,
    /// Frames to keep that nobody wants right now.
    pub keep: usize,
}

struct Frame {
    shot: Shot,
    sharp: bool,
}

#[derive(Default)]
struct State {
    /// Wanted frames, most urgent first, and whether at full size.
    want: Vec<u64>,
    sharp: bool,
    frames: BTreeMap<u64, Frame>,
    /// Frames that couldn't be read (the file is damaged there).
    missing: Vec<u64>,
    /// How many of the wanted frames, from the first, are on screen; the rest are read ahead.
    shown: usize,
    /// A frame that's on screen came in since `take_news`.
    news: bool,
    /// Images let go, for the UI thread to free on the GPU.
    evicted: Vec<Arc<RenderImage>>,
    stop: bool,
}

impl State {
    fn next(&self) -> Option<u64> {
        self.want.iter().copied().find(|k| !self.missing.contains(k) && self.frames.get(k).is_none_or(|f| self.sharp && !f.sharp))
    }

    fn put(&mut self, k: u64, shot: Shot, sharp: bool, keep: usize) {
        let old = self.frames.insert(k, Frame { shot, sharp });
        self.drop_shot(old);
        // Let go of what nobody wants, the farthest first.
        let mut spare: Vec<u64> = self.frames.keys().copied().filter(|i| !self.want.contains(i) && *i != k).collect();
        if spare.len() > keep {
            let at = self.want.first().copied().unwrap_or(k);
            spare.sort_by_key(|i| std::cmp::Reverse(i.abs_diff(at)));
            for i in &spare[..spare.len() - keep] {
                let old = self.frames.remove(i);
                self.drop_shot(old);
            }
        }
    }

    fn drop_shot(&mut self, f: Option<Frame>) {
        if let Some(Shot::Image(i)) = f.map(|f| f.shot) {
            self.evicted.push(i);
        }
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// The worker waits on this for something to do.
    wake: Condvar,
    /// `ready` waits on this for a frame.
    came: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct FrameCache {
    shared: Arc<Shared>,
    last: u64,
}

impl FrameCache {
    /// Starts the worker for the video in `raw`, whose clip starts at file time `start` and has
    /// `count` frames.
    pub fn new(raw: PathBuf, start: f64, count: u64, make: Make) -> Self {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        std::thread::spawn(move || {
            if let Some(reader) = Frames::open(&raw, start) {
                worker(&s, reader, make);
            }
        });
        Self { shared, last: count.saturating_sub(1) }
    }

    /// Sets the frames to have ready, most urgent first (`sharp`: at full size). All of them are
    /// on screen.
    pub fn want(&self, frames: Vec<u64>, sharp: bool) {
        let shown = frames.len();
        self.set(frames, shown, sharp);
    }

    /// Sets the frame on screen, and the ones that come after it while playing.
    pub fn want_ahead(&self, frames: Vec<u64>) {
        self.set(frames, 1, false);
    }

    fn set(&self, mut frames: Vec<u64>, shown: usize, sharp: bool) {
        for k in &mut frames {
            *k = (*k).min(self.last);
        }
        let mut s = self.shared.lock();
        s.shown = shown;
        if s.want != frames || s.sharp != sharp {
            (s.want, s.sharp) = (frames, sharp);
            self.shared.wake.notify_one();
        }
    }

    /// Frame `k`, if it's there.
    pub fn get(&self, k: u64) -> Option<Shot> {
        self.shared.lock().frames.get(&k.min(self.last)).map(|f| f.shot.clone())
    }

    /// Frame `k`, or the closest one there is.
    pub fn near(&self, k: u64) -> Option<Shot> {
        let s = self.shared.lock();
        let (before, after) = (s.frames.range(..=k).next_back(), s.frames.range(k..).next());
        match (before, after) {
            (Some(a), Some(b)) => Some(if k - a.0 <= b.0 - k { a.1 } else { b.1 }),
            (a, b) => a.or(b).map(|x| x.1),
        }
        .map(|f| f.shot.clone())
    }

    /// Whether frame `k` is as good as it gets: at full size, or known to be unreadable.
    pub fn settled(&self, k: u64) -> bool {
        let (s, k) = (self.shared.lock(), k.min(self.last));
        s.frames.get(&k).is_some_and(|f| f.sharp) || s.missing.contains(&k)
    }

    /// Waits for frame `k` at full size (blocking; gives up after `patience`).
    pub fn ready(&self, k: u64, patience: Duration) {
        self.want(vec![k], true);
        let k = k.min(self.last);
        let done = |s: &mut State| s.frames.get(&k).is_none_or(|f| !f.sharp) && !s.missing.contains(&k);
        let _ = self.shared.came.wait_timeout_while(self.shared.lock(), patience, done);
    }

    /// Whether a frame that's on screen came in since the last call.
    pub fn take_news(&self) -> bool {
        std::mem::take(&mut self.shared.lock().news)
    }

    /// Images to free on the GPU.
    pub fn take_evicted(&self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.shared.lock().evicted)
    }

    /// Lets go of the frames kept for later, not the wanted ones; returns the images, to free on
    /// the GPU.
    pub fn trim(&self) -> Vec<Arc<RenderImage>> {
        let mut s = self.shared.lock();
        let spare: Vec<u64> = s.frames.keys().copied().filter(|k| !s.want.contains(k)).collect();
        for k in spare {
            let old = s.frames.remove(&k);
            s.drop_shot(old);
        }
        std::mem::take(&mut s.evicted)
    }

    /// Lets go of every frame until something is wanted again; returns the images, to free on
    /// the GPU.
    pub fn release(&self) -> Vec<Arc<RenderImage>> {
        let mut s = self.shared.lock();
        s.want.clear();
        for (_, f) in std::mem::take(&mut s.frames) {
            s.drop_shot(Some(f));
        }
        std::mem::take(&mut s.evicted)
    }
}

impl Drop for FrameCache {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_one();
    }
}

/// `width`×`height` scaled down to at most `max_w` wide (even sizes, never upscaled).
pub fn fit(width: u32, height: u32, max_w: u32) -> (u32, u32) {
    let w = (width.min(max_w) / 2 * 2).max(2);
    let h = ((w as f64 * height as f64 / width.max(1) as f64 / 2.0).round() as u32 * 2).max(2);
    (w, h)
}

/// Reads frames in any order, going on from the last one when that's the quickest way.
struct Walk {
    reader: Frames,
    /// The frame read last and its index.
    now: Option<(u64, Picture)>,
    /// One read past the frame that was asked for (the file skips some).
    after: Option<(u64, Picture)>,
    reading: bool,
}

impl Walk {
    fn fetch(&mut self, k: u64) -> Option<Picture> {
        let at = self.now.as_ref().map(|n| n.0);
        if !self.reading || at.is_none_or(|i| k < i || k > i + NEAR) {
            (self.now, self.after) = (None, None);
            self.reading = self.reader.seek(k);
        }
        loop {
            if let Some((i, _)) = &self.after {
                if *i > k {
                    break;
                }
                self.now = self.after.take();
            }
            if self.now.as_ref().is_some_and(|n| n.0 == k) {
                break;
            }
            match self.reader.next() {
                Some(f) => self.after = Some(f),
                None => {
                    // The end: the last frame goes on showing.
                    self.reading = false;
                    break;
                }
            }
        }
        self.now.as_ref().map(|n| n.1.clone())
    }

    fn rest(&mut self) {
        (self.now, self.after, self.reading) = (None, None, false);
        self.reader.rest();
    }
}

fn worker(s: &Shared, reader: Frames, make: Make) {
    let mut walk = Walk { reader, now: None, after: None, reading: false };
    let mut resting = true;
    loop {
        let (k, sharp) = {
            let mut st = s.lock();
            loop {
                if st.stop {
                    return;
                }
                if let Some(k) = st.next() {
                    break (k, st.sharp);
                }
                if resting {
                    st = s.wake.wait(st).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                let (guard, timeout) = s.wake.wait_timeout(st, REST).unwrap_or_else(|e| e.into_inner());
                st = guard;
                if timeout.timed_out() && st.next().is_none() {
                    drop(st);
                    walk.rest();
                    resting = true;
                    st = s.lock();
                }
            }
        };
        resting = false;
        let (w, h) = if sharp { make.full } else { make.size };
        let shot = walk.fetch(k).and_then(|pic| match make.image {
            None => walk.reader.for_drawing(&pic, w, h).map(Shot::Video),
            Some(mirror) => {
                let bgra = walk.reader.for_reading(&pic, w, h)?.bgra(mirror);
                let image = image::RgbaImage::from_raw(w, h, bgra)?;
                Some(Shot::Image(Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(image)]))))
            }
        });
        let mut st = s.lock();
        // (Nothing wanted: it was released while this frame was decoded.)
        if st.want.is_empty() {
            continue;
        }
        match shot {
            Some(shot) => st.put(k, shot, sharp, make.keep),
            None => st.missing.push(k),
        }
        s.came.notify_all();
        // A frame read ahead is for later: nothing to draw yet.
        if st.want.iter().take(st.shown).any(|w| *w == k) {
            st.news = true;
            drop(st);
            crate::pulse::ring();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::Instant;

    fn wait(what: &str, mut ok: impl FnMut() -> bool) {
        let start = Instant::now();
        while !ok() {
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn luma(shot: &Shot) -> f64 {
        let (w, h) = shot.size();
        let bytes = shot.part((0, 0, w, h));
        bytes.chunks(4).map(|p| p[1] as f64).sum::<f64>() / (bytes.len() / 4) as f64
    }

    /// Frame `i` of the cache is the recording's frame at `i / FPS`: a counter video decodes
    /// to the right frames even when its streams start late in the file.
    #[test]
    fn decodes_the_requested_frames() {
        let dir = std::env::temp_dir().join(format!("clipper-frames-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let raw = dir.join("raw.mp4");
        // Brightness steps up every second (0.0 s dark … 2.x s bright), starting 0.1 s in.
        assert!(Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "color=black:s=320x200:r=30:d=3"])
            .args(["-vf", "geq=lum='floor(T)*100':cb=128:cr=128,setpts=PTS+0.1/TB", "-c:v", "libx264", "-g", "30", "-pix_fmt", "yuv420p"])
            .arg(&raw)
            .status()
            .unwrap()
            .success());
        let movie = crate::video::Movie::read(&raw).unwrap();
        let make = Make { size: (160, 100), full: (320, 200), image: None, keep: 0 };
        let cache = FrameCache::new(raw.clone(), movie.start, 90, make);
        cache.want(vec![45, 75], false);
        wait("frames 45 and 75", || cache.get(45).is_some() && cache.get(75).is_some());
        let (a, b) = (luma(&cache.get(45).unwrap()), luma(&cache.get(75).unwrap()));
        assert!((a - 98.0).abs() < 20.0, "frame 45 (1.5 s) luma {a}");
        assert!((b - 215.0).abs() < 20.0, "frame 75 (2.5 s) luma {b}");
        // The frames just before and after a second boundary; the others are let go.
        cache.want(vec![29, 30], false);
        wait("frames 29 and 30", || cache.get(29).is_some() && cache.get(30).is_some());
        assert!(luma(&cache.get(29).unwrap()) < 50.0 && luma(&cache.get(30).unwrap()) > 50.0, "frame-exact around 1.0 s");
        assert!(cache.get(45).is_none() && cache.get(75).is_none());
        // Paused: the same frame at full size, in place of the small one.
        cache.want(vec![30], true);
        wait("frame 30 at full size", || cache.settled(30));
        assert_eq!(cache.get(30).unwrap().size(), (320, 200));
        // Past the end: the last frame.
        cache.ready(500, Duration::from_secs(20));
        assert!(luma(&cache.get(500).unwrap()) > 180.0);
        // Released: nothing is left, also when a frame was being decoded just then.
        cache.want(vec![10, 70], false);
        cache.release();
        std::thread::sleep(Duration::from_millis(400));
        assert!(cache.near(30).is_none());
        // And it decodes again when asked for the same frames.
        cache.want(vec![10, 70], false);
        wait("frames after a release", || cache.get(10).is_some() && cache.get(70).is_some());
        // As images, mirrored or not, and the spare ones handed over for the GPU.
        let images = FrameCache::new(raw, movie.start, 90, Make { image: Some(true), keep: 1, ..make });
        for k in [5, 35, 65] {
            images.want(vec![k], false);
            wait("an image", || images.get(k).is_some());
        }
        assert!(matches!(images.get(35), Some(Shot::Image(_))) && images.get(5).is_none());
        assert_eq!(images.take_evicted().len(), 1);
        assert_eq!(images.near(40).unwrap().id(), images.get(35).unwrap().id());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Reads every frame of `raw` one after another and by jumping around: both ways agree.
    #[test]
    fn jumping_and_reading_on_agree() {
        let dir = std::env::temp_dir().join(format!("clipper-walk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let raw = dir.join("raw.mp4");
        // Every frame has its own brightness; the frame rate halves in the middle (a busy Mac
        // skips frames).
        assert!(Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "color=black:s=160x90:r=30:d=2"])
            .args(["-vf", "geq=lum='20+N*3':cb=128:cr=128,select='lt(n,20)+gte(n,20)*not(mod(n,2))'", "-fps_mode", "vfr", "-c:v", "libx264", "-g", "30", "-pix_fmt", "yuv420p"])
            .arg(&raw)
            .status()
            .unwrap()
            .success());
        let open = || Walk { reader: Frames::open(&raw, 0.0).unwrap(), now: None, after: None, reading: false };
        let mut walk = open();
        let mut light = |k: u64| {
            let pic = walk.fetch(k).unwrap();
            let shown = walk.reader.for_drawing(&pic, 160, 90).unwrap();
            luma(&Shot::Video(shown))
        };
        let straight: Vec<f64> = (0..58).map(&mut light).collect();
        for k in [57, 3, 40, 41, 20, 21, 22, 0, 33] {
            assert!((light(k) - straight[k as usize]).abs() < 1.5, "frame {k}: {} and {}", light(k), straight[k as usize]);
        }
        // A skipped frame is the one before it, still showing.
        assert!((straight[30] - straight[31]).abs() < 0.5 && straight[32] > straight[31] + 2.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
