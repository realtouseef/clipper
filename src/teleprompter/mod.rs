//! Teleprompter scripts and settings: several named scripts, one active, stored on this Mac
//! only (`~/Library/Application Support/Clipper/teleprompter.json`). The scroll engine is in
//! `scroll`; the island draws it (`crate::island`).

pub mod scroll;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Script {
    pub id: u64,
    pub name: String,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
}

/// Countdown choices (seconds).
pub const COUNTDOWNS: [u8; 3] = [0, 3, 5];
/// Text size range and default (px).
pub const SIZE_MIN: f32 = 18.0;
pub const SIZE_MAX: f32 = 48.0;
pub const SIZE_DEFAULT: f32 = 22.0;
pub const SIZE_STEP: f32 = 2.0;
pub const LINE_HEIGHT: f32 = 1.45;
/// Opacity range for the lines above the reading line. The low end keeps 7:1 contrast on
/// the island (checked in `crate::theme` tests).
pub const DIM_MIN: f32 = 0.65;
pub const DIM_MAX: f32 = 1.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub wpm: f64,
    pub text_size: f32,
    pub align: Align,
    /// Opacity of the lines already read (lines below the reading line sit halfway to full).
    pub dim: f32,
    /// Island width when expanded (px).
    pub width: f64,
    /// Seconds of countdown before recording (0, 3 or 5).
    pub countdown: u8,
    pub start_with_recording: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            wpm: scroll::WPM_DEFAULT,
            text_size: SIZE_DEFAULT,
            align: Align::Center,
            dim: 0.65,
            width: crate::island::layout::WIDTH_DEFAULT,
            countdown: 3,
            start_with_recording: true,
        }
    }
}

impl Settings {
    /// Brings every value into its range (after loading or a change).
    pub fn clamp(&mut self) {
        self.wpm = self.wpm.clamp(scroll::WPM_MIN, scroll::WPM_MAX);
        self.text_size = self.text_size.clamp(SIZE_MIN, SIZE_MAX);
        self.dim = self.dim.clamp(DIM_MIN, DIM_MAX);
        self.width = self.width.clamp(crate::island::layout::WIDTH_MIN, crate::island::layout::WIDTH_MAX);
        if !COUNTDOWNS.contains(&self.countdown) {
            self.countdown = 3;
        }
    }
}

/// Everything stored: scripts, the active one, and the settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Store {
    pub scripts: Vec<Script>,
    pub active: Option<u64>,
    pub settings: Settings,
}

impl Store {
    pub fn path() -> PathBuf {
        // Dev: a scratch store, so demo scripts never reach the real one.
        if let Some(p) = std::env::var_os("CLIPPER_PROMPTER_FILE").filter(|_| cfg!(debug_assertions)) {
            return PathBuf::from(p);
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(home).join("Library/Application Support/Clipper/teleprompter.json")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Self {
        let mut s: Store = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        s.settings.clamp();
        if s.active.is_some_and(|id| !s.scripts.iter().any(|x| x.id == id)) {
            s.active = s.scripts.first().map(|x| x.id);
        }
        s
    }

    pub fn save(&self) {
        self.save_to(&Self::path());
    }

    pub fn save_to(&self, path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            // Write then rename, so a crash never leaves half a file.
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, path);
            }
        }
    }

    pub fn active(&self) -> Option<&Script> {
        self.active.and_then(|id| self.scripts.iter().find(|s| s.id == id))
    }

    pub fn active_mut(&mut self) -> Option<&mut Script> {
        let id = self.active?;
        self.scripts.iter_mut().find(|s| s.id == id)
    }

    /// The active script's text, if it has any words.
    pub fn active_text(&self) -> Option<&str> {
        self.active().map(|s| s.text.as_str()).filter(|t| scroll::count_words(t) > 0)
    }

    /// Adds a script and makes it active.
    pub fn add(&mut self, name: &str, text: &str) -> u64 {
        let id = self.scripts.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        let name = if name.trim().is_empty() { format!("Script {id}") } else { name.trim().to_string() };
        self.scripts.push(Script { id, name, text: text.to_string() });
        self.active = Some(id);
        id
    }

    /// Removes a script; the next one (or none) becomes active.
    pub fn remove(&mut self, id: u64) {
        let Some(i) = self.scripts.iter().position(|s| s.id == id) else { return };
        self.scripts.remove(i);
        if self.active == Some(id) {
            self.active = self.scripts.get(i.min(self.scripts.len().saturating_sub(1))).map(|s| s.id);
        }
    }

    /// Reads a .txt or .md file into a new script named after the file.
    pub fn import(&mut self, path: &Path) -> std::io::Result<u64> {
        let raw = std::fs::read_to_string(path)?;
        let md = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"));
        let text = if md { strip_markdown(&raw) } else { raw.replace("\r\n", "\n") };
        let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        Ok(self.add(&name, text.trim()))
    }
}

/// Markdown as plain text: headings, list and quote markers, emphasis, code marks, links and
/// images (their text stays), rules and fences removed.
pub fn strip_markdown(md: &str) -> String {
    let mut out = Vec::new();
    let mut fenced = false;
    for line in md.replace("\r\n", "\n").lines() {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            out.push(line.to_string());
            continue;
        }
        if !t.is_empty() && t.chars().all(|c| matches!(c, '-' | '*' | '_' | ' ')) && t.chars().filter(|c| !c.is_whitespace()).count() >= 3 {
            continue; // horizontal rule
        }
        let mut s = t.trim_start_matches('>').trim_start();
        s = s.trim_start_matches('#').trim_start();
        // List markers: "- ", "* ", "+ ", "1. ", "1) ".
        if let Some(rest) = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")).or_else(|| s.strip_prefix("+ ")) {
            s = rest;
        } else {
            let digits = s.chars().take_while(|c| c.is_ascii_digit()).count();
            if digits > 0 && (s[digits..].starts_with(". ") || s[digits..].starts_with(") ")) {
                s = &s[digits + 2..];
            }
        }
        out.push(inline_markdown(s));
    }
    out.join("\n")
}

fn inline_markdown(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // [text](url) and ![alt](url) keep the text.
        if c == '[' || (c == '!' && chars.get(i + 1) == Some(&'[')) {
            let open = if c == '!' { i + 1 } else { i };
            if let Some(close) = (open + 1..chars.len()).find(|&j| chars[j] == ']') {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = (close + 2..chars.len()).find(|&j| chars[j] == ')') {
                        out.extend(&chars[open + 1..close]);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        // Emphasis and code marks (a lone `_` inside a word stays).
        let word_inner = |j: usize| j > 0 && j + 1 < chars.len() && chars[j - 1].is_alphanumeric() && chars[j + 1].is_alphanumeric();
        if matches!(c, '*' | '`' | '~') || (c == '_' && !word_inner(i)) {
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// A short sample script (debug previews and tests).
#[cfg_attr(not(debug_assertions), allow(dead_code))]
pub const SAMPLE: &str = "Hi, I'm going to show you how to record a quick product demo in under a minute.\n\n\
First, pick the display you want to record and choose a region if you only need part of the screen. \
Then press record, and wait for the countdown.\n\n\
While you talk, the script scrolls at a steady pace, so you can look at the camera and still know \
exactly what comes next. If you need a moment, pause the recording, and the script waits with you.\n\n\
When you're done, press stop. Your clip opens in the editor, where you can trim the start, cut \
mistakes, and add zooms that follow your cursor. That's it. Thanks for watching.";

/// "About 2 min" style read time for `words` at `wpm`.
pub fn read_time_label(words: usize, wpm: f64) -> String {
    let secs = (words as f64 / wpm.max(1.0) * 60.0).round() as u64;
    match secs {
        0 => "0 s".to_string(),
        s if s < 60 => format!("{s} s"),
        s => format!("{}:{:02} min", s / 60, s % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_becomes_plain_text() {
        let md = "# Intro\n\nHello **there**, this is _my_ [demo](https://x.y).\n\n- first point\n2. second `code`\n> quoted\n---\n![logo](a.png) snake_case stays\n```\nfn x()\n```";
        let t = strip_markdown(md);
        assert_eq!(
            t,
            "Intro\n\nHello there, this is my demo.\n\nfirst point\nsecond code\nquoted\nlogo snake_case stays\nfn x()"
        );
    }

    #[test]
    fn store_round_trip_and_active_script() {
        let dir = std::env::temp_dir().join(format!("clipper-tp-{}", std::process::id()));
        let path = dir.join("teleprompter.json");
        let mut s = Store::default();
        assert!(s.active_text().is_none());
        let a = s.add("Intro", "Hello world");
        let b = s.add("", "  ");
        assert_eq!(s.active, Some(b));
        assert_eq!(s.active().unwrap().name, format!("Script {b}"));
        assert!(s.active_text().is_none(), "a blank script counts as no script");
        s.active = Some(a);
        s.settings.wpm = 999.0;
        s.save_to(&path);
        let back = Store::load_from(&path);
        assert_eq!(back.scripts, s.scripts);
        assert_eq!(back.active_text(), Some("Hello world"));
        assert_eq!(back.settings.wpm, scroll::WPM_MAX, "loaded settings are clamped");
        s.remove(a);
        assert_eq!(s.active, Some(b));
        s.remove(b);
        assert_eq!(s.active, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn import_txt_and_md() {
        let dir = std::env::temp_dir().join(format!("clipper-tp-imp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("talk.md"), "## Part one\r\n**Bold** words").unwrap();
        std::fs::write(dir.join("plain.txt"), "Keep *these* marks").unwrap();
        let mut s = Store::default();
        s.import(&dir.join("talk.md")).unwrap();
        assert_eq!(s.active().unwrap().name, "talk");
        assert_eq!(s.active().unwrap().text, "Part one\nBold words");
        s.import(&dir.join("plain.txt")).unwrap();
        assert_eq!(s.active().unwrap().text, "Keep *these* marks");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn read_time() {
        assert_eq!(read_time_label(140, 140.0), "1:00 min");
        assert_eq!(read_time_label(35, 140.0), "15 s");
        assert_eq!(read_time_label(0, 140.0), "0 s");
    }
}
