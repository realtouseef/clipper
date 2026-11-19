//! The island must never be in a recording or screenshot, and must not cost the recorder
//! frames. These record the real screen, so they're ignored by default; run them from a
//! terminal that has Screen Recording permission, after `cargo build` (they launch the debug
//! app to show the island):
//!
//! ```text
//! cargo build && cargo test island::capture_tests -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The island is painted pure green (`CLIPPER_ISLAND_PROBE=1`) and keeps morphing through
//! its states (`CLIPPER_ISLAND=cycle`); the frames are then searched for that green inside
//! the band at the top of the display where the island lives.

use crate::recorder;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

fn app_binary() -> PathBuf {
    // target/debug/deps/clipper-<hash> -> target/debug/clipper
    let exe = std::env::current_exe().unwrap();
    let bin = exe.parent().and_then(|d| d.parent()).unwrap().join("clipper");
    assert!(bin.exists(), "build the app first: cargo build ({})", bin.display());
    bin
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("clipper-island-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The debug app showing the probe island, morphing. `capturable` skips the window's own
/// capture exclusion (the control run, proving the detector sees it).
struct App(Child);

impl App {
    fn launch(capturable: bool, home: &Path) -> Self {
        let mut c = Command::new(app_binary());
        c.env("HOME", home)
            .env("CLIPPER_ISLAND", "cycle")
            .env("CLIPPER_ISLAND_PROBE", "1")
            .env("CLIPPER_NO_ACTIVATE", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if capturable {
            c.env("CLIPPER_BAR_CAPTURABLE", "1");
        }
        let child = c.spawn().unwrap();
        // Launch, open the preview, finish the first expand.
        std::thread::sleep(Duration::from_millis(3500));
        App(child)
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn main_display() -> crate::region::Display {
    crate::cursor::displays()[0]
}

/// Records `secs` of the main display (or a region in points) with Clipper's capture helper,
/// leaving out the windows of process `exclude`. Returns the file and the helper's
/// "stats:" line.
fn record(out: &Path, exclude: u32, secs: f64, fps: u32, rect: Option<(f64, f64, f64, f64)>) -> String {
    let helper = recorder::helper("clipper-capture", env!("CLIPPER_CAPTURE_HELPER"));
    let mut cmd = Command::new(helper);
    cmd.arg("--out").arg(out).args(["--exclude-pid", &exclude.to_string(), "--display-id", &main_display().id.to_string(), "--fps", &fps.to_string()]);
    if let Some((x, y, w, h)) = rect {
        cmd.args(["--rect", &format!("{x},{y},{w},{h}")]);
    }
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    std::thread::sleep(Duration::from_secs_f64(secs + 0.6)); // + start-up
    child.stdin.as_mut().unwrap().write_all(b"q\n").unwrap();
    let out = child.wait_with_output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(out.status.success(), "capture failed (Screen Recording permission?):\n{log}");
    log.lines().find(|l| l.starts_with("stats:")).unwrap_or("").to_string()
}

/// Green probe pixels per frame, in the top band of each frame (where the island sits),
/// from frames sampled at 5 fps and scaled to 640 px wide.
fn probe_pixels(video: &Path) -> Vec<usize> {
    let (w, band) = (640usize, 140usize);
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(video)
        .args(["-vf", &format!("fps=5,scale={w}:-2,crop={w}:{band}:0:0"), "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .unwrap();
    out.stdout
        .chunks(w * band * 3)
        .filter(|f| f.len() == w * band * 3)
        .map(|f| f.chunks(3).filter(|p| p[1] > 200 && p[0] < 70 && p[2] < 70).count())
        .collect()
}

/// Production setup: Clipper records with its own windows left out (its helper excludes
/// the app by process). The island is visible on screen the whole time and morphs.
#[test]
#[ignore]
fn island_never_in_recordings_or_screenshots() {
    let dir = scratch("frames");
    // Control: a capturable island is found (so a zero below means something).
    let control = {
        let app = App::launch(true, &dir);
        let f = dir.join("control.mp4");
        record(&f, 0, 3.0, 30, None);
        drop(app);
        probe_pixels(&f)
    };
    let seen = control.iter().filter(|&&n| n > 200).count();
    println!("control: island pixels per frame {control:?}");
    assert!(seen * 2 >= control.len(), "the detector didn't find the capturable island in most frames");

    // The real thing: 3 s with the island visible and moving.
    let app = App::launch(false, &dir);
    let f = dir.join("recording.mp4");
    let stats = record(&f, app.pid(), 3.0, 30, None);
    let frames = probe_pixels(&f);
    println!("recording ({stats}): island pixels per frame {frames:?}");
    assert!(frames.len() >= 12, "too few frames: {}", frames.len());
    assert!(frames.iter().all(|&n| n < 5), "island pixels in the recording: {frames:?}");

    // A screenshot with Clipper's screenshot helper, same exclusion.
    let shot = dir.join("shot.png");
    let helper = recorder::helper("clipper-shot", env!("CLIPPER_SHOT_HELPER"));
    let ok = Command::new(helper)
        .arg("--out")
        .arg(&shot)
        .args(["--exclude-pid", &app.pid().to_string(), "--display-id", &main_display().id.to_string()])
        .status()
        .unwrap()
        .success();
    assert!(ok, "screenshot failed");
    let in_shot = probe_pixels(&shot);
    println!("screenshot: island pixels {in_shot:?}");
    assert!(in_shot.iter().all(|&n| n < 5), "island in the screenshot");
    drop(app);
    if std::env::var_os("CLIPPER_KEEP").is_none() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Other capture tools: only the window's own exclusion (`NSWindowSharingNone`) protects
/// it here, since the recorder isn't told to leave Clipper out.
#[test]
#[ignore]
fn island_hidden_from_other_capture_tools() {
    let dir = scratch("other");
    let app = App::launch(false, &dir);
    let f = dir.join("other.mp4");
    record(&f, 0, 3.0, 30, None);
    let frames = probe_pixels(&f);
    println!("capture without the app filter: island pixels per frame {frames:?}");
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
    assert!(frames.iter().all(|&n| n < 5), "this macOS ignores the window sharing type for ScreenCaptureKit; Clipper's own recordings still exclude it by process");
}

/// Frame drops at 1080p 60 fps: a moving test pattern (ffplay, 60 fps) under the recorded
/// region, recorded 6 s without and then with the island expanded and morphing. Prints the
/// frames ScreenCaptureKit delivered and the repeats the helper wrote to fill gaps.
#[test]
#[ignore]
fn island_costs_no_capture_frames() {
    let dir = scratch("perf");
    let d = main_display();
    // 1920 × 1080 pixels at the display's scale, at the top left (the island overlaps it).
    let (w, h) = (1920.0 / d.scale, 1080.0 / d.scale);
    let rect = (0.0, 0.0, w.min(d.size.0), h.min(d.size.1));
    let player = Command::new("ffplay")
        .args(["-loglevel", "quiet", "-noborder", "-left", "40", "-top", "120", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=60"])
        .stdin(Stdio::null())
        .spawn();
    let Ok(mut player) = player else { panic!("ffplay is needed for the moving test pattern") };
    std::thread::sleep(Duration::from_secs(2));
    let secs = 6.0;
    let run = |label: &str, exclude: u32| {
        let f = dir.join(format!("{label}.mp4"));
        let stats = record(&f, exclude, secs, 60, Some(rect));
        let num = |k: &str| stats.split_whitespace().find_map(|p| p.strip_prefix(k)).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        let (received, repeated) = (num("received="), num("repeated="));
        println!("{label}: received {received:.0} new frames, {repeated:.0} repeats (~{:.1} fps of new content)", received / secs);
        (received, repeated)
    };
    let (base_rx, base_rep) = run("without-island", 0);
    let app = App::launch(false, &dir);
    let (isl_rx, isl_rep) = run("with-island", app.pid());
    drop(app);
    let _ = player.kill();
    let _ = player.wait();
    let _ = std::fs::remove_dir_all(dir);
    println!("delivered frames: {base_rx:.0} -> {isl_rx:.0}; repeats {base_rep:.0} -> {isl_rep:.0}");
    // Within 2 % of the run without the island (run to run noise).
    assert!(isl_rx >= base_rx * 0.98, "the island cost capture frames: {base_rx} -> {isl_rx}");
}
