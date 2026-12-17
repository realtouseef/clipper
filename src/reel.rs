//! What the editor reads from an open recording's files: the preview's picture, the webcam's, the
//! timeline's little pictures and the mic track. Opening one reads next to nothing, whatever the
//! length; each frame is decoded when it's shown (`frames`), each bit of sound when it plays
//! (`audio`). The files themselves are never changed.

use crate::audio::Sound;
use crate::editing::EditList;
use crate::frames::{self, AHEAD, FrameCache, Make, PLAY_WIDTH, STILL_MAX_WIDTH, Shot};
use crate::recorder::{FPS, Recording};
use crate::video::Movie;
use anyhow::{Result, anyhow};
use gpui::RenderImage;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Width of the webcam's frames.
const CAM_WIDTH: u32 = 640;
/// Width of the timeline's pictures in pixels (64 pt on a Retina screen), and how many stay
/// around for scrolling back and forth.
const STRIP_WIDTH: u32 = 128;
const STRIP_KEEP: usize = 120;
/// Width of the zoom picker's picture.
const PICKER_WIDTH: u32 = 640;

pub struct Reel {
    screen: FrameCache,
    cam: Option<FrameCache>,
    strip: FrameCache,
    picker: FrameCache,
    pub sound: Option<Sound>,
    /// File time the clip starts at.
    start: f64,
    /// Frames in the clip.
    count: u64,
}

/// The frame showing at `t` seconds of a recording.
pub fn frame_at(t: f64) -> u64 {
    (t.max(0.0) * FPS as f64 + 1e-6) as u64
}

/// What's read around the playhead.
pub enum Around<'a> {
    /// Paused: this frame, with every pixel.
    Still,
    /// Playing through this edit: this frame and the ones after it.
    Playing(&'a EditList),
}

impl Reel {
    pub fn open(rec: &Recording, mirror: bool) -> Result<Self> {
        let movie = Movie::read(&rec.raw).ok_or_else(|| anyhow!("Could not read recording"))?;
        let count = ((rec.duration * FPS as f64).round() as u64).max(1);
        let video = |size, full, image, keep| FrameCache::new(rec.raw.clone(), movie.start, count, Make { size, full, image, keep });
        let fit = |w| frames::fit(rec.width, rec.height, w);
        Ok(Self {
            screen: video(fit(PLAY_WIDTH), fit(STILL_MAX_WIDTH), None, 0),
            cam: Self::open_cam(rec, count, mirror),
            strip: video(fit(STRIP_WIDTH), fit(STRIP_WIDTH), Some(false), STRIP_KEEP),
            picker: video(fit(PICKER_WIDTH), fit(PICKER_WIDTH), Some(false), 0),
            sound: movie.has_audio().then(|| Sound::open(&rec.raw, movie.start)).flatten(),
            start: movie.start,
            count,
        })
    }

    fn open_cam(rec: &Recording, count: u64, mirror: bool) -> Option<FrameCache> {
        let track = rec.webcam.as_ref()?;
        let start = Movie::read(&track.path)?.start;
        let size = frames::fit(track.width, track.height, CAM_WIDTH);
        Some(FrameCache::new(track.path.clone(), start, count, Make { size, full: size, image: Some(mirror), keep: 0 }))
    }

    /// The webcam mirrored, or not any more. Returns images to free on the GPU.
    pub fn set_mirror(&mut self, rec: &Recording, mirror: bool) -> Vec<Arc<RenderImage>> {
        let old = std::mem::replace(&mut self.cam, Self::open_cam(rec, self.count, mirror));
        old.map(|c| c.release()).unwrap_or_default()
    }

    /// Where the timeline's sound levels are kept, next to the recording.
    pub fn levels(rec: &Recording) -> PathBuf {
        rec.dir.join("preview").join("levels")
    }

    pub fn start(&self) -> f64 {
        self.start
    }

    /// Asks for what's on screen at `t` seconds of the recording.
    pub fn want(&self, t: f64, around: Around) {
        let k = frame_at(t);
        let list: Vec<u64> = match around {
            Around::Still => vec![k],
            Around::Playing(edit) => {
                let o = edit.source_to_output(t);
                std::iter::once(k).chain((1..AHEAD).map(|j| frame_at(edit.output_to_source(o + j as f64 / FPS as f64)))).collect()
            }
        };
        if list.len() == 1 {
            self.screen.want(list.clone(), true);
        } else {
            self.screen.want_ahead(list.clone());
        }
        if let Some(cam) = &self.cam {
            cam.want_ahead(list);
        }
    }

    /// The preview's picture at `t`: the frame itself, else the closest one there is (the last
    /// one shown, for the moment it takes to decode).
    pub fn picture(&self, t: f64) -> Option<Shot> {
        self.screen.near(frame_at(t))
    }

    pub fn cam_picture(&self, t: f64) -> Option<Shot> {
        self.cam.as_ref().and_then(|c| c.near(frame_at(t)))
    }

    /// Whether the picture at `t` is there with every pixel (or never will be), and the webcam's.
    pub fn settled(&self, t: f64) -> bool {
        let k = frame_at(t);
        self.screen.settled(k) && self.cam.as_ref().is_none_or(|c| c.get(k).is_some() || c.settled(k))
    }

    /// Whether the exact frame at `t` is there, at any size.
    #[cfg(feature = "snapshot")]
    pub fn has(&self, t: f64) -> bool {
        self.screen.get(frame_at(t)).is_some()
    }

    /// Waits for the picture at `t`, and the webcam's (blocking, at most `patience`).
    pub fn ready(&self, t: f64, patience: Duration) {
        let begin = Instant::now();
        self.want(t, Around::Still);
        self.screen.ready(frame_at(t), patience);
        if let Some(cam) = &self.cam {
            cam.ready(frame_at(t), patience.saturating_sub(begin.elapsed()));
        }
    }

    /// The timeline's little picture for `t`: the closest one there is until its own is decoded.
    pub fn strip(&self, t: f64) -> Option<Arc<RenderImage>> {
        Self::image(self.strip.near(frame_at(t)))
    }

    /// Asks for the timeline's pictures in view.
    pub fn want_strip(&self, times: &[f64]) {
        self.strip.want(times.iter().map(|t| frame_at(*t)).collect(), false);
    }

    /// The whole screen at `t`, for picking a zoom's focus.
    pub fn picker(&self, t: f64) -> Option<Arc<RenderImage>> {
        self.picker.want(vec![frame_at(t)], false);
        Self::image(self.picker.near(frame_at(t)))
    }

    fn image(shot: Option<Shot>) -> Option<Arc<RenderImage>> {
        match shot? {
            Shot::Image(i) => Some(i),
            Shot::Video(_) => None,
        }
    }

    fn all(&self) -> impl Iterator<Item = &FrameCache> {
        [&self.screen, &self.strip, &self.picker].into_iter().chain(&self.cam)
    }

    /// Whether a picture came in since the last call.
    pub fn take_news(&self) -> bool {
        self.all().fold(false, |news, c| c.take_news() || news)
    }

    /// Images to free on the GPU.
    pub fn take_evicted(&self) -> Vec<Arc<RenderImage>> {
        self.all().flat_map(|c| c.take_evicted()).collect()
    }

    /// The window closed: lets go of every picture but the timeline's in view (a megabyte or so
    /// that takes longer to read again). Returns the images to free on the GPU.
    pub fn rest(&self) -> Vec<Arc<RenderImage>> {
        let big = [&self.screen, &self.picker].into_iter().chain(&self.cam).flat_map(|c| c.release());
        big.chain(self.strip.trim()).collect()
    }

    /// Lets go of every picture. Returns the images to free on the GPU.
    pub fn release(self) -> Vec<Arc<RenderImage>> {
        self.all().flat_map(|c| c.release()).collect()
    }
}
