//! The mic track: what plays in the editor, its level for the timeline, and the decoding behind
//! exports and transcription. Playback reads the recording as it goes (`video::Samples`), so a
//! clip's sound is never in memory as a whole.

use crate::editing::EditList;
use crate::editing::audio::Cutter;
use crate::recorder::{self, Recording};
use crate::video::Samples;
use anyhow::{Context as _, Result, anyhow};
use rodio::{OutputStream, OutputStreamHandle, Sink, Source};
use std::io::Read as _;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const RATE: u32 = 48_000;

/// Level per 1/`WAVE_RATE` s of a clip: 10 ms is finer than a pixel at the default zoom.
pub const WAVE_RATE: f64 = 100.0;

/// A clip's sound, read from the recording as it plays. Sample `i` is at `i / RATE` seconds.
#[derive(Clone)]
pub struct Sound(Arc<Mutex<Samples>>);

impl Sound {
    /// `start` is the file time the clip starts at. `None` when there's no mic track.
    pub fn open(raw: &Path, start: f64) -> Option<Self> {
        Some(Self(Arc::new(Mutex::new(Samples::open(raw, start, RATE)?))))
    }
}

/// Peak level per 1/`WAVE_RATE` s of the first `duration` seconds. Read once, then kept in
/// `cache`.
pub fn levels(raw: &Path, start: f64, duration: f64, cache: &Path) -> Option<Vec<f32>> {
    let n = (duration * WAVE_RATE).ceil() as usize;
    if let Some(b) = std::fs::read(cache).ok().filter(|b| b.len() == n * 4) {
        return Some(b.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect());
    }
    let mut samples = Samples::open(raw, start, RATE)?;
    let per = (RATE as f64 / WAVE_RATE) as usize;
    let mut buf = vec![0.0; per * 100];
    let mut out = Vec::with_capacity(n + 100);
    while out.len() < n {
        samples.read((out.len() * per) as i64, &mut buf);
        out.extend(buf.chunks(per).map(|c| c.iter().fold(0.0f32, |m, v| m.max(v.abs()))));
    }
    out.truncate(n);
    let _ = std::fs::create_dir_all(cache.parent().unwrap_or(Path::new(".")));
    let _ = std::fs::write(cache, out.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>());
    Some(out)
}

/// The mic track being decoded with the same alignment as the video (shifted by the video
/// start, gaps filled).
pub struct Decoder {
    child: Child,
    stdout: Option<ChildStdout>,
}

impl Decoder {
    /// Mono 32-bit floats, from the clip's start.
    pub fn output(&mut self) -> std::io::BufReader<ChildStdout> {
        std::io::BufReader::new(self.stdout.take().expect("read once"))
    }

    pub fn finish(mut self) -> Result<()> {
        let mut err = String::new();
        if let Some(mut e) = self.child.stderr.take() {
            let _ = e.read_to_string(&mut err);
        }
        // Stopped early when a cut ends before the clip does: that's no failure.
        let ok = self.child.wait()?.success() || err.trim().is_empty() || err.contains("Broken pipe");
        if ok { Ok(()) } else { Err(anyhow!("Could not decode audio: {}", err.trim())) }
    }
}

/// Starts decoding the mic track at `rate`; `None` when there is no audio.
pub fn decoder(rec: &Recording, rate: u32) -> Result<Option<Decoder>> {
    let (v0, has_audio) = recorder::av_layout(&rec.raw);
    if !has_audio {
        return Ok(None);
    }
    let dur = format!("{:.3}", rec.duration.max(0.1));
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-v", "error", "-nostdin", "-vn", "-i"])
        .arg(&rec.raw)
        .args(["-filter_complex", &format!("[0:a]asetpts=PTS-{v0:.6}/TB,aresample=async=1:min_hard_comp=0.01:first_pts=0,atrim=end={dur}[a]")])
        .args(["-map", "[a]", "-ac", "1", "-ar", &rate.to_string(), "-f", "f32le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("Failed to launch ffmpeg")?;
    let stdout = child.stdout.take();
    Ok(Some(Decoder { child, stdout }))
}

/// The mic track as mono f32 PCM at `rate` Hz on the clip timeline (sample `i` at `i / rate`
/// seconds of the final video), or `None` when there is no audio.
pub fn decode_at(rec: &Recording, rate: u32) -> Result<Option<Vec<f32>>> {
    let Some(mut d) = decoder(rec, rate)? else { return Ok(None) };
    let mut out = Vec::with_capacity((rec.duration * rate as f64) as usize + 1);
    let mut from = d.output();
    let mut buf = [0u8; 1 << 16];
    let mut held = 0;
    loop {
        let n = from.read(&mut buf[held..])?;
        let have = held + n;
        out.extend(buf[..have / 4 * 4].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
        buf.copy_within(have / 4 * 4..have, 0);
        held = have % 4;
        if n == 0 {
            break;
        }
    }
    drop(from);
    d.finish()?;
    Ok(Some(out))
}

/// Samples per piece handed to the player, and how many wait there (0.4 s in all).
const PIECE: usize = 4096;
const WAITING: usize = 4;
/// Sound comes in over this many samples, so starting in the middle of a wave doesn't click.
const RAMP: u32 = RATE / 125;

/// What the player plays: the pieces a thread reads ahead. A piece that comes too late is
/// played as silence and skipped, so the sound stays with the picture.
struct Stream {
    pieces: Receiver<Vec<f32>>,
    piece: std::vec::IntoIter<f32>,
    late: usize,
    ramp: u32,
    over: bool,
}

impl Iterator for Stream {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        loop {
            if let Some(v) = self.piece.next() {
                let g = self.ramp.min(RAMP) as f32 / RAMP as f32;
                self.ramp = self.ramp.saturating_add(1);
                return Some(v * g);
            }
            if self.over {
                return None;
            }
            match self.pieces.try_recv() {
                Ok(p) => {
                    let skip = self.late.min(p.len());
                    self.late -= skip;
                    self.piece = p.into_iter();
                    if skip > 0 {
                        self.piece.nth(skip - 1);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.late += 1;
                    self.ramp = 0;
                    return Some(0.0);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.over = true,
            }
        }
    }
}

impl Source for Stream {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        1
    }
    fn sample_rate(&self) -> u32 {
        RATE
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Reads the edited sound from sample `at` on into `pieces`, until it ends or nobody listens.
fn feed(sound: &Sound, cutter: &Cutter, mut at: usize, pieces: &SyncSender<Vec<f32>>) {
    while at < cutter.len() {
        let mut p = vec![0.0; PIECE.min(cutter.len() - at)];
        {
            let mut samples = sound.0.lock().unwrap_or_else(|e| e.into_inner());
            cutter.render(at, &mut p, |from, out| samples.read(from, out));
        }
        at += p.len();
        if pieces.send(p).is_err() {
            return;
        }
    }
}

/// Plays a `Sound` on the default output. Lives on the main thread (the output stream is
/// not `Send`); the device is opened on first use.
#[derive(Default)]
pub struct Player {
    output: Option<(OutputStream, OutputStreamHandle)>,
    sink: Option<Sink>,
}

impl Player {
    /// Plays `sound` cut to `edit` from `t` seconds of the result on, replacing whatever was
    /// playing.
    pub fn play_from(&mut self, sound: &Sound, edit: &EditList, t: f64) {
        self.stop();
        if self.output.is_none() {
            match OutputStream::try_default() {
                Ok(o) => self.output = Some(o),
                Err(e) => {
                    eprintln!("Clipper: no audio output ({e})");
                    return;
                }
            }
        }
        let Some((_, handle)) = &self.output else { return };
        let Ok(sink) = Sink::try_new(handle) else { return };
        let cutter = Cutter::new(edit, RATE);
        let start = (t.max(0.0) * RATE as f64) as usize;
        if start >= cutter.len() {
            return;
        }
        let (send, pieces) = sync_channel(WAITING);
        let sound = sound.clone();
        std::thread::spawn(move || feed(&sound, &cutter, start, &send));
        sink.append(Stream { pieces, piece: Vec::new().into_iter(), late: 0, ramp: 0, over: false });
        sink.play();
        self.sink = Some(sink);
    }

    pub fn stop(&mut self) {
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
    }

    pub fn is_playing(&self) -> bool {
        self.sink.as_ref().is_some_and(|s| !s.empty() && !s.is_paused())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A beep at 1.0 s in a raw whose streams start late must land at 1.0 s on the clip timeline.
    #[test]
    fn decode_aligns_to_clip_timeline() {
        let dir = std::env::temp_dir().join(format!("clipper-audio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let raw = dir.join("raw.mp4");
        assert!(Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-y"])
            .args(["-f", "lavfi", "-i", "color=black:s=320x240:r=30:d=2"])
            .args(["-f", "lavfi", "-i", "sine=f=1000:r=48000:d=2"])
            .args([
                "-filter_complex",
                "[0:v]setpts=PTS+0.1/TB[v];[1:a]volume=enable='not(between(t,1,1.2))':volume=0,adelay=100:all=1[a]",
            ])
            .args(["-map", "[v]", "-map", "[a]", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .arg(&raw)
            .status()
            .unwrap()
            .success());
        let rec = Recording { dir: dir.clone(), raw, width: 320, height: 240, duration: 2.0, samples: Vec::new(), webcam: None, px_per_pt: 1.0 };
        let s = &decode_at(&rec, RATE).unwrap().expect("audio track");
        assert!((s.len() as f64 / RATE as f64 - 2.0).abs() < 0.05, "length {}", s.len());
        let onset = s.iter().position(|v| v.abs() > 0.05).unwrap() as f64 / RATE as f64;
        println!("beep at {onset:.3}s");
        assert!((onset - 1.0).abs() < 0.04, "beep at {onset}");

        // The editor's own reader puts every sample in the same place as the exports do, in any
        // order it's asked.
        let movie = crate::video::Movie::read(&rec.raw).unwrap();
        assert!(movie.has_audio() && (movie.start - 0.1).abs() < 0.002, "{movie:?}");
        let mut samples = Samples::open(&rec.raw, movie.start, RATE).unwrap();
        let mut own = vec![0.0; s.len()];
        for at in [40_000, 0, 60_000, 20_000, 80_000] {
            let end = (at + 20_000).min(own.len());
            samples.read(at as i64, &mut own[at..end]);
        }
        let (far, loud) = own.iter().zip(s).skip(2000).fold((0.0f64, 0.0f64), |(d, l), (a, b)| (d + ((a - b) as f64).powi(2), l + (*b as f64).powi(2)));
        println!("off by {:.4} of the sound", (far / loud).sqrt());
        assert!((far / loud).sqrt() < 0.05, "the two decoders disagree: {far} of {loud}");

        // Played with a piece cut out: silence stands in for what's late, and the rest is on time.
        let edit = EditList { segments: vec![(0.0, 0.5), (0.9, 2.0)] };
        let (cutter, (send, pieces)) = (Cutter::new(&edit, RATE), sync_channel(1000));
        feed(&Sound::open(&rec.raw, movie.start).unwrap(), &cutter, 0, &send);
        drop(send);
        let played: Vec<f32> = Stream { pieces, piece: Vec::new().into_iter(), late: 10_000, ramp: 0, over: false }.collect();
        assert_eq!(played.len(), cutter.len() - 10_000);
        let onset = (played.iter().position(|v| v.abs() > 0.05).unwrap() + 10_000) as f64 / RATE as f64;
        assert!((onset - 0.6).abs() < 0.04, "beep at {onset} after the cut");

        // The timeline's levels, read once and then from the cache.
        let cache = dir.join("preview/levels");
        let wave = levels(&rec.raw, movie.start, 2.0, &cache).unwrap();
        assert_eq!(wave.len(), 200);
        assert!(wave[50] < 0.01 && wave[110] > 0.05 && wave[150] < 0.01);
        assert_eq!(levels(&rec.raw, movie.start, 2.0, &cache).unwrap(), wave);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
