//! The recording island: a floating, shape-shifting window at the top of the screen that
//! morphs between a compact recording pill and an expanded teleprompter.
//!
//! - `spring`: the fixed-step spring solver (pure, tested).
//! - `machine`: states, events and content choreography (pure, tested).
//! - `layout`: shapes, corner radius, snap points, on-screen placement (pure, tested).
//!
//! The island is never in a recording or screenshot: the capture helpers leave out every
//! Clipper window (ScreenCaptureKit content filter), and the window is also marked
//! `NSWindowSharingNone` for other capture tools.

pub mod layout;
pub mod machine;
pub mod platform;
pub mod spring;
pub mod view;

use layout::Anchor;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Where the island rests on each display (by display id).
pub(crate) fn positions_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Library/Application Support/Clipper/island.json")
}

fn load_positions() -> BTreeMap<u32, Anchor> {
    std::fs::read_to_string(positions_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn load_anchor(display: u32) -> Anchor {
    load_positions().get(&display).copied().unwrap_or_default()
}

pub fn save_anchor(display: u32, anchor: Anchor) {
    let mut all = load_positions();
    all.insert(display, anchor);
    let path = positions_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(&all) {
        let _ = std::fs::write(path, text);
    }
}

/// Back to top center on every display.
pub fn reset_anchors() {
    let _ = std::fs::remove_file(positions_path());
}

#[cfg(test)]
mod capture_tests;
