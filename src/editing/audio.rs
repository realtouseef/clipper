//! The mic track cut to the edit, shared by the preview player and the export so both sound
//! the same. Each cut gets a 15 ms crossfade centered on it: the audio before the cut runs
//! 7.5 ms past it while fading out, the audio after starts 7.5 ms early while fading in.
//! The fades sum to one, and every kept sample stays at its exact output time, so audio
//! and video stay in sync after any number of cuts.

use super::EditList;
use anyhow::Result;
use std::io::Write as _;
use std::path::Path;

/// Crossfade length at each cut, in seconds.
pub const CROSSFADE: f64 = 0.015;

/// The edit in samples: turns sound on the raw timeline into sound on the output timeline, a
/// piece at a time, so a long recording never has to be in memory.
pub struct Cutter {
    runs: Vec<Run>,
    len: usize,
}

/// A kept stretch: where it starts on either timeline, its length, and half the crossfade at
/// either end (none at the clip's own ends).
struct Run {
    out: i64,
    src: i64,
    len: i64,
    fade_in: i64,
    fade_out: i64,
}

impl Cutter {
    pub fn new(edit: &EditList, rate: u32) -> Self {
        let r = rate as f64;
        let runs = edit.runs();
        let half = ((CROSSFADE / 2.0) * r).round() as i64;
        let mut acc = 0.0;
        let list = runs
            .iter()
            .enumerate()
            .map(|(k, &(a, b))| {
                let out = (acc * r).round() as i64;
                let len = ((acc + (b - a)) * r).round() as i64 - out;
                acc += b - a;
                Run { out, src: (a * r).round() as i64, len, fade_in: if k > 0 { half } else { 0 }, fade_out: if k + 1 < runs.len() { half } else { 0 } }
            })
            .collect();
        Self { runs: list, len: (edit.output_duration() * r).round() as usize }
    }

    /// Length of the result.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Where a piece that would end at `to` should end instead: never inside a crossfade, so
    /// that pieces read one after another read their source in order.
    fn whole(&self, to: usize) -> usize {
        let inside = |r: &&Run| r.fade_in > 0 && (to as i64) > r.out - r.fade_in && (to as i64) < r.out + r.fade_in;
        self.runs.iter().find(inside).map_or(to, |r| (r.out + r.fade_in) as usize).min(self.len)
    }

    /// Fills `out` with the result from sample `at` on. `read` fills a piece of the source from
    /// the given sample on (silence outside it).
    pub fn render(&self, at: usize, out: &mut [f32], mut read: impl FnMut(i64, &mut [f32])) {
        out.fill(0.0);
        let (from, to) = (at as i64, (at + out.len()).min(self.len) as i64);
        let mut piece = Vec::new();
        for r in &self.runs {
            let (hl, hr) = (r.fade_in, r.fade_out);
            let (a, b) = (from.max(r.out - hl) - r.out, to.min(r.out + r.len + hr) - r.out);
            if a >= b {
                continue;
            }
            piece.resize((b - a) as usize, 0.0);
            read(r.src + a, &mut piece);
            for (i, v) in (a..b).zip(&piece) {
                let mut g = 1.0f64;
                if i < hl {
                    // Fade in across [-hl, hl).
                    g *= (std::f64::consts::FRAC_PI_2 * (i + hl) as f64 / (2 * hl) as f64).sin().powi(2);
                }
                if i >= r.len - hr {
                    // Fade out across [len - hr, len + hr).
                    g *= (std::f64::consts::FRAC_PI_2 * (i - (r.len - hr)) as f64 / (2 * hr) as f64).cos().powi(2);
                }
                out[(r.out + i - from) as usize] += v * g as f32;
            }
        }
    }

    /// The whole result in pieces of about `size` samples, in order.
    pub fn pieces(&self, size: usize, mut read: impl FnMut(i64, &mut [f32]), mut each: impl FnMut(&[f32]) -> Result<()>) -> Result<()> {
        let (mut at, mut buf) = (0, Vec::new());
        while at < self.len {
            let end = self.whole(at + size);
            buf.resize(end - at, 0.0);
            self.render(at, &mut buf, &mut read);
            each(&buf)?;
            at = end;
        }
        Ok(())
    }
}

/// Sound that can only be read from start to end (a decoder's output), for `Cutter::pieces`:
/// keeps the last moments, because two kept stretches can overlap by a crossfade.
pub struct Tape<R> {
    from: R,
    held: std::collections::VecDeque<f32>,
    /// The sample after the last one held.
    end: i64,
    over: bool,
}

/// Longer than a crossfade at any rate in use.
const HELD: usize = 4096;

impl<R: std::io::Read> Tape<R> {
    /// `from` gives mono 32-bit little-endian floats.
    pub fn new(from: R) -> Self {
        Self { from, held: Default::default(), end: 0, over: false }
    }

    pub fn read(&mut self, at: i64, out: &mut [f32]) {
        out.fill(0.0);
        let mut buf = [0u8; 16384];
        for (k, v) in out.chunks_mut(HELD / 2).enumerate().map(|(i, c)| (at + (i * HELD / 2) as i64, c)) {
            while !self.over && self.end < k + v.len() as i64 {
                let mut n = 0;
                while n < buf.len() {
                    match self.from.read(&mut buf[n..]) {
                        Ok(0) | Err(_) => break,
                        Ok(m) => n += m,
                    }
                }
                self.over = n < buf.len();
                self.held.extend(buf[..n].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
                self.end += n as i64 / 4;
                let spare = self.held.len().saturating_sub(2 * HELD);
                self.held.drain(..spare);
            }
            let first = self.end - self.held.len() as i64;
            for (i, v) in v.iter_mut().enumerate() {
                let i = k + i as i64 - first;
                *v = if i >= 0 { self.held.get(i as usize).copied().unwrap_or(0.0) } else { 0.0 };
            }
        }
    }
}

/// PCM on the raw timeline (sample `i` at `i / rate` s) → PCM on the output timeline.
#[cfg(test)]
pub fn cut(src: &[f32], rate: u32, edit: &EditList) -> Vec<f32> {
    let cutter = Cutter::new(edit, rate);
    let mut out = vec![0.0; cutter.len()];
    cutter.render(0, &mut out, |at, piece| {
        for (i, v) in piece.iter_mut().enumerate() {
            *v = usize::try_from(at + i as i64).ok().and_then(|i| src.get(i)).copied().unwrap_or(0.0);
        }
    });
    out
}

/// Writes a mono 32-bit float WAV of `len` samples, for the export's audio input. `fill` gets
/// what to call with each piece of it.
pub fn write_wav(path: &Path, len: usize, rate: u32, fill: impl FnOnce(&mut dyn FnMut(&[f32]) -> Result<()>) -> Result<()>) -> Result<()> {
    let data = len as u32 * 4;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&3u16.to_le_bytes())?; // IEEE float
    f.write_all(&1u16.to_le_bytes())?; // mono
    f.write_all(&rate.to_le_bytes())?;
    f.write_all(&(rate * 4).to_le_bytes())?;
    f.write_all(&4u16.to_le_bytes())?;
    f.write_all(&32u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data.to_le_bytes())?;
    fill(&mut |samples| {
        for s in samples {
            f.write_all(&s.to_le_bytes())?;
        }
        Ok(())
    })?;
    f.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn tone(secs: f64, f: impl Fn(f64) -> f32) -> Vec<f32> {
        (0..(secs * RATE as f64) as usize).map(|i| f(i as f64 / RATE as f64)).collect()
    }

    /// Largest jump between neighboring samples in `s[from..to]`.
    fn max_step(s: &[f32], from: usize, to: usize) -> f32 {
        s[from..to].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn no_pop_at_cuts_and_stays_in_sync() {
        // A low tone whose phase is opposite on either side of the removed second: a hard
        // cut there would jump by about 1.6.
        let src = tone(4.0, |t| if t < 1.5 { (t * 2.0 * std::f64::consts::PI * 50.0).sin() as f32 * 0.8 } else { -(t * 2.0 * std::f64::consts::PI * 50.0).sin() as f32 * 0.8 });
        let edit = EditList { segments: vec![(0.0, 1.005), (2.0, 4.0)] };
        let out = cut(&src, RATE, &edit);
        assert_eq!(out.len(), (edit.output_duration() * RATE as f64).round() as usize);
        let at = (1.005 * RATE as f64) as usize;
        let hard = (src[at - 1] - src[(2.0 * RATE as f64) as usize]).abs();
        let smooth = max_step(&out, at - 600, at + 600);
        let normal = max_step(&src, 10_000, 20_000);
        assert!(hard > 0.5, "the test needs a discontinuity ({hard})");
        assert!(smooth < normal * 4.0, "pop at the cut: step {smooth} vs normal {normal}");

        // Away from the crossfade, every kept sample is at its exact output time.
        for (o, s) in [(0.5, 0.5), (1.5, 2.495), (2.9, 3.895)] {
            let (oi, si) = ((o * RATE as f64) as usize, (s * RATE as f64) as usize);
            assert!((out[oi] - src[si]).abs() < 1e-3, "output {o}s ≠ raw {s}s");
        }
    }

    #[test]
    fn plain_splits_and_unity_gain() {
        let src = tone(2.0, |_| 0.5);
        // A split with nothing removed: identical audio.
        let split = EditList { segments: vec![(0.0, 1.0), (1.0, 2.0)] };
        assert_eq!(cut(&src, RATE, &split), src);
        // A real cut through constant audio: the fades sum to one.
        let edit = EditList { segments: vec![(0.0, 0.8), (1.2, 2.0)] };
        let out = cut(&src, RATE, &edit);
        assert!(out.iter().all(|v| (v - 0.5).abs() < 1e-3), "crossfade changes the level");
    }

    /// Cut in pieces from a stream, as the export does, or in any pieces from anywhere, as
    /// playback does: the same samples as all at once.
    #[test]
    fn in_pieces_it_sounds_the_same() {
        let src = tone(6.0, |t| ((t * 700.0).sin() * (t * 3.0).cos()) as f32);
        let bytes: Vec<u8> = src.iter().flat_map(|v| v.to_le_bytes()).collect();
        // The second cut removes less than a crossfade, so its two sides share samples.
        for segments in [vec![(0.0, 6.0)], vec![(0.2, 1.1), (1.9, 3.0), (3.005, 4.0), (4.0, 5.95)]] {
            let edit = EditList { segments };
            let whole = cut(&src, RATE, &edit);
            let cutter = Cutter::new(&edit, RATE);
            for size in [1000, 4096, 50_000] {
                let (mut tape, mut out) = (Tape::new(&bytes[..]), Vec::new());
                cutter.pieces(size, |at, piece| tape.read(at, piece), |p| Ok(out.extend_from_slice(p))).unwrap();
                assert_eq!(out.len(), whole.len());
                let far = out.iter().zip(&whole).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                assert!(far < 1e-6, "pieces of {size}: {far} off");
            }
            let mut mid = vec![0.0; 3000];
            cutter.render(40_000, &mut mid, |at, piece| piece.iter_mut().enumerate().for_each(|(i, v)| *v = src.get((at + i as i64) as usize).copied().unwrap_or(0.0)));
            assert_eq!(mid[..], whole[40_000..43_000]);
        }
    }

    #[test]
    fn writes_a_wav_ffmpeg_reads() {
        let dir = std::env::temp_dir().join(format!("clipper-wav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.wav");
        let sound = tone(0.5, |t| (t * 2000.0).sin() as f32);
        write_wav(&p, sound.len(), RATE, |out| sound.chunks(1000).try_for_each(out)).unwrap();
        let probe = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
            .arg(&p)
            .output()
            .unwrap();
        let dur: f64 = String::from_utf8_lossy(&probe.stdout).trim().parse().unwrap();
        assert!((dur - 0.5).abs() < 0.01, "duration {dur}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
