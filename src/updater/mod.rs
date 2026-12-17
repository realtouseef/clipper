//! Automatic updates: what to do and when, without any UI (that's `updates_panel.rs`).
//!
//! `Updater` ties the pieces together and is driven by the app's tick:
//! - `state`: where an update is (Idle, Checking, Downloading, Ready, Failed, UpToDate).
//! - `schedule`: when to look for one by itself.
//! - `gate`: what it must never interrupt. Every install goes through `Updater::apply`.
//! - `version`: which versions count.
//! - `Engine`: what finds, downloads and installs on this system; `velo` is Velopack's.
//!
//! Checks and downloads run on a thread of their own and report back as `Event`s.

pub mod gate;
mod schedule;
mod state;
mod velo;
mod version;

pub use gate::{Busy, Saving};
pub use state::{Event, Problem, Release, State};
pub use velo::startup;
pub use version::Version;

use schedule::Schedule;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::SystemTime;

/// Where updates come from: a folder of static files on an HTTPS server, filled by
/// `.github/workflows/release.yml` (see RELEASING.md). It has to stay put: installed copies
/// only know this address.
pub const FEED_URL: &str = "https://github.com/realtouseef/clipper/releases/download/updates";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Beta,
}

impl Channel {
    pub const ALL: [Channel; 2] = [Channel::Stable, Channel::Beta];

    pub fn label(self) -> &'static str {
        match self {
            Channel::Stable => "Stable",
            Channel::Beta => "Beta",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Beta => "beta",
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// "Download updates automatically". Off: they're offered, and wait for a click.
    pub automatic: bool,
    pub channel: Channel,
}

impl Default for Settings {
    fn default() -> Self {
        Self { automatic: true, channel: Channel::Stable }
    }
}

/// `~/Library/Application Support/Clipper/updates.json`.
pub fn settings_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Library/Application Support/Clipper/updates.json")
}

impl Settings {
    fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    fn save(&self, path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}

/// Why this copy of Clipper can't update itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unavailable {
    /// Not installed from a release (`cargo run`, a plain `scripts/bundle.sh`).
    Development,
    /// Opened from the disk image.
    ReadOnly,
}

/// After the installer is done.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Then {
    Restart,
    /// The person quit: stay closed.
    Quit,
}

/// What finds, downloads and installs updates on this system.
pub trait Engine: Send + Sync {
    /// The version running now, with its release notes.
    fn installed(&self) -> Release;
    /// The newest version worth offering on `channel`. Blocks.
    fn check(&self, channel: Channel) -> Result<Option<Release>, Problem>;
    /// Gets and verifies what `check` found, reporting `Event::Progress`. Blocks. Anything that
    /// fails verification is deleted.
    fn download(&self, release: &Release, channel: Channel, events: &Sender<Event>, cancel: &Arc<AtomicBool>) -> Result<(), Problem>;
    /// A verified download waiting to be installed (from this run or an earlier one).
    fn downloaded(&self, channel: Channel) -> Option<Release>;
    /// Starts the installer, which waits for this process to end. The app must quit right after.
    fn apply(&self, release: &Release, channel: Channel, then: Then) -> Result<(), Problem>;
}

/// A check or download on its thread. Dropping it cancels the work and ignores what it still sends.
struct Job {
    events: Receiver<Event>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub struct Updater {
    engine: Result<Arc<dyn Engine>, Unavailable>,
    settings: Settings,
    settings_path: PathBuf,
    state: State,
    schedule: Schedule,
    job: Option<Job>,
    /// "Later" was pressed: no toast until the next launch. The dot stays.
    later: bool,
    /// The installer is waiting for this process to end (so it's never started twice).
    handed_over: bool,
}

impl Updater {
    pub fn new() -> Self {
        Self::with(velo::Velopack::locate().map(|v| Arc::new(v) as Arc<dyn Engine>), settings_path(), SystemTime::now())
    }

    fn with(engine: Result<Arc<dyn Engine>, Unavailable>, settings_path: PathBuf, now: SystemTime) -> Self {
        let settings = Settings::load(&settings_path);
        // Downloaded in an earlier run and not installed yet.
        let waiting = engine.as_ref().ok().and_then(|e| e.downloaded(settings.channel));
        Self {
            engine,
            settings,
            settings_path,
            state: waiting.map_or(State::Idle { offered: None }, State::Ready),
            schedule: Schedule::new(now),
            job: None,
            later: false,
            handed_over: false,
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn unavailable(&self) -> Option<Unavailable> {
        self.engine.as_ref().err().copied()
    }

    /// The version running now, with its release notes.
    pub fn installed(&self) -> Release {
        match &self.engine {
            Ok(e) => e.installed(),
            Err(_) => Release { version: Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo.toml has a semantic version"), notes: String::new() },
        }
    }

    /// The version whose notes "What's new" shows: the one on its way, else the current one.
    pub fn newest(&self) -> Release {
        match &self.state {
            State::Ready(r) | State::Downloading { release: r, .. } | State::Idle { offered: Some(r) } => r.clone(),
            _ => self.installed(),
        }
    }

    /// An update is waiting to be applied (the dot).
    pub fn ready(&self) -> bool {
        matches!(self.state, State::Ready(_))
    }

    /// Whether to show the "Update ready" toast: never over something that's going on.
    pub fn announce(&self, busy: &[Busy]) -> bool {
        self.ready() && !self.later && gate::may_apply(busy).is_ok()
    }

    pub fn later(&mut self) {
        self.later = true;
    }

    /// Called all the time by the app: takes in what the background work reports, and starts a
    /// check when one is due and nothing else is going on. True when something changed.
    pub fn tick(&mut self, now: SystemTime, busy: &[Busy]) -> bool {
        let before = self.state.clone();
        while let Some(job) = &self.job {
            match job.events.try_recv() {
                Ok(event) => self.handle(event),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.job = None,
            }
        }
        if self.engine.is_ok() && self.job.is_none() && !self.ready() && busy.is_empty() && self.schedule.due(now) {
            self.check(false, now);
        }
        self.state != before
    }

    fn handle(&mut self, event: Event) {
        self.state = state::next(std::mem::replace(&mut self.state, State::Idle { offered: None }), event);
    }

    /// Looks for an update; `asked` by "Check now".
    pub fn check(&mut self, asked: bool, now: SystemTime) {
        let Ok(engine) = &self.engine else { return };
        let engine = engine.clone();
        let running = matches!(self.state, State::Checking { .. } | State::Downloading { .. });
        self.handle(Event::Check { asked });
        if running || !matches!(self.state, State::Checking { .. }) {
            return;
        }
        self.schedule.checked(now);
        let Settings { automatic, channel } = self.settings;
        self.work(move |events, cancel| {
            let found = match engine.check(channel) {
                Ok(Some(release)) if automatic => release,
                Ok(Some(release)) => return Event::Found { release, download: false },
                Ok(None) => return Event::NoUpdate,
                Err(p) => return Event::Failed(p),
            };
            let _ = events.send(Event::Found { release: found.clone(), download: true });
            finished(engine.download(&found, channel, events, cancel))
        });
    }

    /// Download was clicked on an offered update.
    pub fn download(&mut self) {
        let (Ok(engine), State::Idle { offered: Some(release) }) = (&self.engine, &self.state) else { return };
        let (engine, release, channel) = (engine.clone(), release.clone(), self.settings.channel);
        self.handle(Event::Download);
        self.work(move |events, cancel| finished(engine.download(&release, channel, events, cancel)));
    }

    /// Runs `f` on a thread; what it returns is its last event. Replaces (and cancels) a job that
    /// is still winding down.
    fn work(&mut self, f: impl FnOnce(&Sender<Event>, &Arc<AtomicBool>) -> Event + Send + 'static) {
        let (tx, events) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        std::thread::spawn(move || {
            let last = f(&tx, &c);
            let _ = tx.send(last);
        });
        self.job = Some(Job { events, cancel });
    }

    pub fn set_automatic(&mut self, on: bool) {
        self.settings.automatic = on;
        self.settings.save(&self.settings_path);
        // An offer that was waiting for this.
        if on && matches!(self.state, State::Idle { offered: Some(_) }) {
            self.download();
        }
    }

    /// Switches channel, drops what the old one had, and looks at the new one.
    pub fn set_channel(&mut self, channel: Channel, now: SystemTime) {
        if channel == self.settings.channel || self.handed_over {
            return;
        }
        self.settings.channel = channel;
        self.settings.save(&self.settings_path);
        self.job = None;
        self.handle(Event::Reset);
        self.later = false;
        self.check(true, now);
    }

    /// The only way an update gets installed: one is ready, and nothing is going on. `Ok(true)`
    /// means the installer is waiting for this process, so the app has to quit now; `Ok(false)`
    /// that there's nothing to install; `Err` what it has to wait for.
    pub fn apply(&mut self, then: Then, busy: &[Busy]) -> Result<bool, Busy> {
        let (State::Ready(release), Ok(engine), false) = (&self.state, &self.engine, self.handed_over) else { return Ok(false) };
        gate::may_apply(busy)?;
        if engine.apply(release, self.settings.channel, then).is_err() {
            self.handle(Event::NotApplied);
            return Ok(false);
        }
        self.handed_over = true;
        Ok(true)
    }

    /// Dev: a made-up state, to look at the UI (`CLIPPER_UPDATE`).
    #[cfg(debug_assertions)]
    pub fn pretend(&mut self, name: &str) {
        let release = Release {
            version: Version::new(1, 0, 1),
            notes: "### New\n- Record a window on its own\n- Captions in 12 more languages\n\n### Fixed\n- The webcam no longer flickers when you pause\n- Exports with a blur start faster".into(),
        };
        self.engine = Ok(Arc::new(Pretend));
        self.schedule.checked(SystemTime::now());
        self.state = match name {
            "checking" => State::Checking { asked: true },
            "downloading" => State::Downloading { release, percent: 42, asked: false },
            "ready" => State::Ready(release),
            "offline" => State::Failed(Problem::Offline),
            "damaged" => State::Failed(Problem::Damaged),
            "offered" => State::Idle { offered: Some(release) },
            "uptodate" => State::UpToDate,
            _ => State::Idle { offered: None },
        };
    }
}

fn finished(result: Result<(), Problem>) -> Event {
    result.map_or_else(Event::Failed, |()| Event::Downloaded)
}

/// Dev: an engine that never finds or installs anything.
#[cfg(debug_assertions)]
struct Pretend;

#[cfg(debug_assertions)]
impl Engine for Pretend {
    fn installed(&self) -> Release {
        Release { version: Version::new(1, 0, 0), notes: "- The first release with updates built in".into() }
    }
    fn check(&self, _: Channel) -> Result<Option<Release>, Problem> {
        std::thread::sleep(std::time::Duration::from_secs(1));
        Ok(None)
    }
    fn download(&self, _: &Release, _: Channel, _: &Sender<Event>, _: &Arc<AtomicBool>) -> Result<(), Problem> {
        Err(Problem::Offline)
    }
    fn downloaded(&self, _: Channel) -> Option<Release> {
        None
    }
    fn apply(&self, _: &Release, _: Channel, _: Then) -> Result<(), Problem> {
        Err(Problem::Disk)
    }
}

#[cfg(test)]
mod tests;
