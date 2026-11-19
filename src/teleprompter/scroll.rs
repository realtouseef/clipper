//! The scroll engine. The reading position is a word position, advanced by a clock at the
//! chosen words per minute; the laid-out lines turn it into pixels. So the scroll speed
//! follows the real text (a short line passes quicker than a long one), a new text size or
//! width keeps your place, and the clock alone decides how far it moves: give it the
//! recording's clock and pausing the recording pauses the script, with no jump on resume.

/// A blank line (paragraph break) holds the reader as long as this many words.
pub const BLANK_WORDS: f64 = 1.0;
/// Words-per-minute range, default and step.
pub const WPM_MIN: f64 = 60.0;
pub const WPM_MAX: f64 = 260.0;
pub const WPM_DEFAULT: f64 = 140.0;
pub const WPM_STEP: f64 = 10.0;
/// Rewind button: this many seconds of text.
pub const REWIND_SECS: f64 = 5.0;

/// One laid-out line.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    pub words: usize,
}

/// The script as it's laid out in the island: lines of equal height.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub lines: Vec<Line>,
    pub line_h: f64,
    /// Reading time of each line in words, smoothed over its neighbours so the speed eases
    /// between short and long lines.
    weight: Vec<f64>,
    /// Word position at the top of each line (len = lines + 1).
    start: Vec<f64>,
}

pub fn count_words(text: &str) -> usize {
    text.split_whitespace().filter(|w| w.chars().any(|c| c.is_alphanumeric())).count()
}

impl Layout {
    pub fn new(lines: Vec<Line>, line_h: f64) -> Self {
        let raw: Vec<f64> = lines.iter().map(|l| (l.words as f64).max(BLANK_WORDS)).collect();
        let n = raw.len();
        let mut weight: Vec<f64> = (0..n)
            .map(|i| {
                let prev = raw[i.saturating_sub(1)];
                let next = raw[(i + 1).min(n - 1)];
                (prev + 2.0 * raw[i] + next) / 4.0
            })
            .collect();
        // Smoothing moves time between lines, never adds or removes any.
        let (sum_raw, sum_w) = (raw.iter().sum::<f64>(), weight.iter().sum::<f64>());
        if sum_w > 0.0 {
            weight.iter_mut().for_each(|w| *w *= sum_raw / sum_w);
        }
        let mut start = Vec::with_capacity(n + 1);
        let mut acc = 0.0;
        start.push(0.0);
        for w in &weight {
            acc += w;
            start.push(acc);
        }
        Self { lines, line_h: line_h.max(1.0), weight, start }
    }

    /// Wraps `text` into lines. `wrap` gets one paragraph and returns the byte offsets where
    /// its lines break (the real text layout of the island's font, size and width).
    pub fn wrap(text: &str, line_h: f64, mut wrap: impl FnMut(&str) -> Vec<usize>) -> Self {
        let mut lines = Vec::new();
        for para in text.lines() {
            let para = para.trim_end();
            if para.trim().is_empty() {
                // One blank line per paragraph break.
                if lines.last().is_some_and(|l: &Line| !l.text.is_empty()) {
                    lines.push(Line { text: String::new(), words: 0 });
                }
                continue;
            }
            let mut from = 0;
            let mut breaks = wrap(para);
            breaks.retain(|&b| b > 0 && b < para.len() && para.is_char_boundary(b));
            breaks.sort_unstable();
            breaks.dedup();
            breaks.push(para.len());
            for b in breaks {
                let piece = para[from..b].trim();
                from = b;
                if !piece.is_empty() {
                    lines.push(Line { text: piece.to_string(), words: count_words(piece) });
                }
            }
        }
        while lines.last().is_some_and(|l| l.text.is_empty()) {
            lines.pop();
        }
        Self::new(lines, line_h)
    }

    /// Word position of the end of the script.
    pub fn total(&self) -> f64 {
        *self.start.last().unwrap_or(&0.0)
    }

    pub fn height(&self) -> f64 {
        self.lines.len() as f64 * self.line_h
    }

    fn line_of(&self, words: f64) -> usize {
        let n = self.lines.len();
        if n == 0 {
            return 0;
        }
        // Last line whose start is at or before `words`.
        self.start[..n].partition_point(|&s| s <= words).saturating_sub(1).min(n - 1)
    }

    /// Pixels from the top of the text to a word position (the reading point).
    pub fn px_at(&self, words: f64) -> f64 {
        if self.lines.is_empty() {
            return 0.0;
        }
        let w = words.clamp(0.0, self.total());
        let i = self.line_of(w);
        let frac = ((w - self.start[i]) / self.weight[i]).clamp(0.0, 1.0);
        (i as f64 + frac) * self.line_h
    }

    /// The word position at `px` from the top of the text.
    pub fn words_at(&self, px: f64) -> f64 {
        if self.lines.is_empty() {
            return 0.0;
        }
        let p = (px / self.line_h).clamp(0.0, self.lines.len() as f64);
        let i = (p.floor() as usize).min(self.lines.len() - 1);
        self.start[i] + (p - i as f64).min(1.0) * self.weight[i]
    }

    /// The line being read at a word position.
    pub fn reading_line(&self, words: f64) -> usize {
        self.line_of(words.clamp(0.0, self.total()))
    }

    /// Seconds to read the whole script at `wpm`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn read_secs(&self, wpm: f64) -> f64 {
        self.total() / words_per_sec(wpm)
    }
}

fn words_per_sec(wpm: f64) -> f64 {
    wpm.clamp(1.0, 10_000.0) / 60.0
}

/// Scroll speed in pixels per second at word position `at`, for the laid-out script at
/// `wpm`: the line height over the time that line takes to read.
#[cfg_attr(not(test), allow(dead_code))] // the engine moves in words; this is the same speed in pixels
pub fn px_per_sec(layout: &Layout, wpm: f64, at: f64) -> f64 {
    if layout.lines.is_empty() {
        return 0.0;
    }
    let i = layout.reading_line(at);
    layout.line_h * words_per_sec(wpm) / layout.weight[i]
}

/// Where the reader is, and whether the script moves.
#[derive(Clone, Debug, PartialEq)]
pub struct Scroller {
    /// Word position of the reading line.
    pub words: f64,
    /// Scrolling (independently of the recording, which drives the clock).
    pub playing: bool,
    /// The clock reading at the last update.
    last: Option<f64>,
}

impl Scroller {
    pub fn new(playing: bool) -> Self {
        Self { words: 0.0, playing, last: None }
    }

    /// Advances to clock reading `clock` (seconds). The clock is the recording's (it stands
    /// still while recording is paused), so only recorded time moves the script. Returns
    /// true while the position changed.
    pub fn update(&mut self, clock: f64, wpm: f64, layout: &Layout) -> bool {
        let dt = self.last.map_or(0.0, |l| (clock - l).max(0.0));
        self.last = Some(clock);
        if !self.playing || dt == 0.0 {
            return false;
        }
        let before = self.words;
        self.words = (self.words + dt * words_per_sec(wpm)).min(layout.total());
        if self.at_end(layout) {
            self.playing = false;
        }
        self.words != before
    }

    pub fn at_end(&self, layout: &Layout) -> bool {
        !layout.lines.is_empty() && self.words >= layout.total() - 1e-9
    }

    /// Back by `secs` of reading at `wpm`.
    pub fn rewind(&mut self, secs: f64, wpm: f64) {
        self.words = (self.words - secs * words_per_sec(wpm)).max(0.0);
    }

    pub fn restart(&mut self) {
        self.words = 0.0;
    }

    /// Moves the text by `dy` pixels (mouse wheel; positive moves further into the script).
    pub fn nudge(&mut self, dy: f64, layout: &Layout) {
        self.words = layout.words_at(layout.px_at(self.words) + dy).clamp(0.0, layout.total());
    }

    pub fn toggle(&mut self) {
        self.playing = !self.playing;
    }
}

/// The next speed after a faster (+1) / slower (-1) step.
pub fn step_wpm(wpm: f64, dir: i32) -> f64 {
    (wpm + WPM_STEP * dir as f64).clamp(WPM_MIN, WPM_MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Greedy wrap by character count, standing in for the font layout.
    fn chars(max: usize) -> impl FnMut(&str) -> Vec<usize> {
        move |p: &str| {
            let mut breaks = Vec::new();
            let mut line_start = 0;
            let mut last_space = None;
            for (i, c) in p.char_indices() {
                if c == ' ' {
                    last_space = Some(i);
                }
                if i - line_start >= max {
                    if let Some(s) = last_space.filter(|&s| s > line_start) {
                        breaks.push(s);
                        line_start = s + 1;
                    }
                }
            }
            breaks
        }
    }

    fn uniform(lines: usize, words: usize, lh: f64) -> Layout {
        let text = vec!["w"; words].join(" ");
        Layout::new((0..lines).map(|_| Line { text: text.clone(), words }).collect(), lh)
    }

    const SAMPLE: &str = "Hi, I'm going to show you how to record a quick product demo in under a minute.\n\n\
        First, pick the display you want to record and choose a region if you only need part of the screen. \
        Then press record, and wait for the countdown.\n\n\
        While you talk, the script scrolls at a steady pace, so you can look at the camera and still know \
        exactly what comes next. If you need a moment, pause the recording, and the script waits with you.\n\n\
        When you're done, press stop. Your clip opens in the editor, where you can trim the start, cut \
        mistakes, and add zooms that follow your cursor. That's it. Thanks for watching.";

    #[test]
    fn wpm_to_px_per_sec_uniform() {
        // 7 words per 40 px line at 140 wpm: 1/3 line per second.
        let l = uniform(10, 7, 40.0);
        assert!((px_per_sec(&l, 140.0, 3.0) - 40.0 / 3.0).abs() < 1e-9);
        // Doubling the speed doubles the pixels per second.
        assert!((px_per_sec(&l, 280.0, 3.0) - 80.0 / 3.0).abs() < 1e-9);
        // Bigger text (taller lines) scrolls more pixels for the same words.
        let big = uniform(10, 7, 60.0);
        assert!((px_per_sec(&big, 140.0, 3.0) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn short_lines_pass_quicker() {
        let lines = vec![
            Line { text: "a b c d e f g h".into(), words: 8 },
            Line { text: "a b c d e f g h".into(), words: 8 },
            Line { text: "a b".into(), words: 2 },
            Line { text: "a b c d e f g h".into(), words: 8 },
            Line { text: "a b c d e f g h".into(), words: 8 },
        ];
        let l = Layout::new(lines, 40.0);
        let long = px_per_sec(&l, 140.0, 0.5);
        let short = px_per_sec(&l, 140.0, l.start[2] + 0.1);
        assert!(short > long * 1.5, "short {short} long {long}");
    }

    #[test]
    fn natural_pace_at_140_wpm() {
        let l = Layout::wrap(SAMPLE, 40.0, chars(38));
        let words = count_words(SAMPLE);
        assert!(l.lines.len() > 6);
        assert_eq!(l.lines.iter().map(|l| l.words).sum::<usize>(), words, "wrapping keeps every word");
        // Reading time is the word count at 140 wpm, plus a beat per paragraph break.
        let secs = l.read_secs(140.0);
        let plain = words as f64 / 140.0 * 60.0;
        assert!(secs >= plain && secs < plain * 1.1, "{secs:.1}s vs {plain:.1}s for {words} words");
        // Scrolling the whole script with a clock at 140 wpm ends right then.
        let mut s = Scroller::new(true);
        let mut t = 0.0;
        while !s.at_end(&l) && t < 600.0 {
            s.update(t, 140.0, &l);
            t += 1.0 / 60.0;
        }
        assert!((t - secs).abs() < 0.1, "ended at {t:.2}s, expected {secs:.2}s");
        assert!(!s.playing, "stops at the end of the script");
    }

    #[test]
    fn pause_and_resume_follow_the_recording_clock() {
        let l = uniform(40, 7, 40.0);
        let mut s = Scroller::new(true);
        // Recording clock runs 0..2 s.
        for i in 0..=120 {
            s.update(i as f64 / 60.0, 140.0, &l);
        }
        let at_pause = s.words;
        assert!((at_pause - 2.0 * 140.0 / 60.0).abs() < 1e-9);
        // Paused: the recording clock stands still (wall time passes, nothing moves).
        for _ in 0..300 {
            assert!(!s.update(2.0, 140.0, &l));
        }
        assert_eq!(s.words, at_pause);
        // Resumed: continues from the same place, no jump.
        s.update(2.0 + 1.0 / 60.0, 140.0, &l);
        let step = s.words - at_pause;
        assert!((step - 140.0 / 60.0 / 60.0).abs() < 1e-9, "first step after resume {step}");
        // A clock that goes backwards (new session) doesn't rewind or jump.
        let before = s.words;
        s.update(0.5, 140.0, &l);
        assert_eq!(s.words, before);
    }

    #[test]
    fn manual_controls() {
        let l = uniform(40, 7, 40.0);
        let mut s = Scroller::new(true);
        s.update(0.0, 120.0, &l);
        s.update(10.0, 120.0, &l);
        assert!((s.words - 20.0).abs() < 1e-9);
        s.rewind(REWIND_SECS, 120.0);
        assert!((s.words - 10.0).abs() < 1e-9);
        s.rewind(60.0, 120.0);
        assert_eq!(s.words, 0.0);
        // Paused scroll: the clock runs, the text doesn't.
        s.toggle();
        s.update(20.0, 120.0, &l);
        assert_eq!(s.words, 0.0);
        s.toggle();
        s.update(21.0, 120.0, &l);
        assert!((s.words - 2.0).abs() < 1e-9);
        s.restart();
        assert_eq!(s.words, 0.0);
        // Wheel: one line down is one line of words.
        s.nudge(40.0, &l);
        assert!((s.words - 7.0).abs() < 1e-9);
        s.nudge(-1000.0, &l);
        assert_eq!(s.words, 0.0);
        assert_eq!(step_wpm(140.0, 1), 150.0);
        assert_eq!(step_wpm(255.0, 1), WPM_MAX);
        assert_eq!(step_wpm(65.0, -1), WPM_MIN);
    }

    #[test]
    fn px_and_words_round_trip() {
        let l = Layout::wrap(SAMPLE, 36.0, chars(30));
        for k in 0..200 {
            let w = l.total() * k as f64 / 199.0;
            let back = l.words_at(l.px_at(w));
            assert!((back - w).abs() < 1e-6, "{w} -> {back}");
        }
        assert_eq!(l.px_at(l.total()), l.height());
        // Monotonic.
        let mut last = -1.0;
        for k in 0..500 {
            let p = l.px_at(l.total() * k as f64 / 499.0);
            assert!(p >= last);
            last = p;
        }
    }

    #[test]
    fn relayout_keeps_the_place() {
        let narrow = Layout::wrap(SAMPLE, 40.0, chars(25));
        let wide = Layout::wrap(SAMPLE, 56.0, chars(45));
        let mut s = Scroller::new(true);
        s.words = 40.0;
        // The same word is being read in both layouts.
        let a = &narrow.lines[narrow.reading_line(s.words)].text;
        let b = &wide.lines[wide.reading_line(s.words)].text;
        let shared = a.split_whitespace().any(|w| b.split_whitespace().any(|v| v == w));
        assert!(shared, "{a:?} vs {b:?}");
    }

    #[test]
    fn paragraphs_and_empty_text() {
        let l = Layout::wrap("One two.\n\n\n\nThree four.\n\n", 30.0, chars(80));
        assert_eq!(l.lines.len(), 3, "{:?}", l.lines);
        assert_eq!(l.lines[1].text, "");
        let empty = Layout::wrap("", 30.0, chars(80));
        assert_eq!(empty.total(), 0.0);
        assert_eq!(px_per_sec(&empty, 140.0, 0.0), 0.0);
        let mut s = Scroller::new(true);
        assert!(!s.update(1.0, 140.0, &empty));
        assert!(!s.at_end(&empty));
    }
}
