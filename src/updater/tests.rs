//! The updater as a whole, with a made-up engine: scheduling, the flow, and above all the gate.

use super::*;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

/// Answers like a feed, and writes down every install.
struct Fake {
    newest: Mutex<Result<Option<&'static str>, Problem>>,
    download: Mutex<Result<(), Problem>>,
    waiting: Option<&'static str>,
    checks: AtomicUsize,
    applied: Mutex<Vec<(String, Then)>>,
    apply_fails: AtomicBool,
}

fn release(v: &str) -> Release {
    Release { version: Version::parse(v).unwrap(), notes: format!("Notes for {v}") }
}

impl Fake {
    fn new(newest: Result<Option<&'static str>, Problem>) -> Arc<Self> {
        Self::waiting(newest, None)
    }

    fn waiting(newest: Result<Option<&'static str>, Problem>, waiting: Option<&'static str>) -> Arc<Self> {
        Arc::new(Self { newest: Mutex::new(newest), download: Mutex::new(Ok(())), waiting, checks: AtomicUsize::new(0), applied: Mutex::default(), apply_fails: AtomicBool::new(false) })
    }

    fn checks(&self) -> usize {
        self.checks.load(Ordering::SeqCst)
    }

    fn applied(&self) -> Vec<(String, Then)> {
        self.applied.lock().unwrap().clone()
    }
}

impl Engine for Fake {
    fn installed(&self) -> Release {
        release("1.0.0")
    }
    fn check(&self, _: Channel) -> Result<Option<Release>, Problem> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        self.newest.lock().unwrap().map(|v| v.map(release))
    }
    fn download(&self, _: &Release, _: Channel, events: &Sender<Event>, _: &Arc<AtomicBool>) -> Result<(), Problem> {
        let _ = events.send(Event::Progress(50));
        *self.download.lock().unwrap()
    }
    fn downloaded(&self, _: Channel) -> Option<Release> {
        self.waiting.map(release)
    }
    fn apply(&self, release: &Release, _: Channel, then: Then) -> Result<(), Problem> {
        if self.apply_fails.load(Ordering::SeqCst) {
            return Err(Problem::Disk);
        }
        self.applied.lock().unwrap().push((release.version.to_string(), then));
        Ok(())
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("clipper-updater-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("updates.json")
}

const T0: SystemTime = SystemTime::UNIX_EPOCH;

fn updater(engine: &Arc<Fake>, name: &str) -> Updater {
    Updater::with(Ok(engine.clone()), scratch(name), T0)
}

/// Ticks until the background work is done.
fn settle(u: &mut Updater, now: SystemTime) {
    let start = Instant::now();
    u.tick(now, &[]);
    while u.job.is_some() {
        assert!(start.elapsed() < Duration::from_secs(10), "stuck in {:?}", u.state());
        std::thread::sleep(Duration::from_millis(1));
        u.tick(now, &[]);
    }
}

/// The promise of this feature: whatever is going on, an update waits. Both ways in (the
/// "Restart to update" button and quitting), for every kind of work.
#[test]
fn nothing_is_ever_applied_while_busy() {
    for then in [Then::Restart, Then::Quit] {
        let engine = Fake::waiting(Ok(None), Some("1.0.1"));
        let mut u = updater(&engine, &format!("gate-{then:?}"));
        assert!(u.ready());
        for busy in Busy::ALL {
            assert!(!u.announce(&[busy]), "no toast over {busy:?}");
            for _ in 0..3 {
                assert_eq!(u.apply(then, &[busy]), Err(busy));
                // Time passing doesn't open the gate, and nothing is started behind it.
                u.tick(T0 + schedule::EVERY * 3, &[busy]);
            }
            assert_eq!(engine.applied(), [], "{then:?} while {busy:?}");
            assert!(u.ready(), "it's kept for later");
        }
        // The same update once everything is done.
        assert!(u.announce(&[]));
        assert_eq!(u.apply(then, &[]), Ok(true));
        assert_eq!(engine.applied(), [("1.0.1".to_string(), then)]);
        // Quitting right after "Restart to update" comes through here again: not twice.
        assert_eq!(u.apply(Then::Quit, &[]), Ok(false));
        assert_eq!(engine.applied().len(), 1);
    }
}

#[test]
fn quitting_without_an_update_installs_nothing() {
    let engine = Fake::new(Ok(Some("1.0.1")));
    let mut u = updater(&engine, "quit");
    assert_eq!(u.apply(Then::Quit, &[]), Ok(false));
    u.set_automatic(false);
    u.check(true, T0);
    settle(&mut u, T0);
    assert_eq!(u.state(), &State::Idle { offered: Some(release("1.0.1")) });
    assert_eq!(u.apply(Then::Quit, &[]), Ok(false), "offered isn't downloaded");
    assert_eq!(engine.applied(), []);
}

#[test]
fn checks_after_ten_seconds_then_twice_a_day_but_not_while_busy() {
    let engine = Fake::new(Ok(None));
    let mut u = updater(&engine, "schedule");
    settle(&mut u, T0 + Duration::from_secs(9));
    assert_eq!(engine.checks(), 0);
    // A recording is running when it's due: after it.
    u.tick(T0 + Duration::from_secs(10), &[Busy::Recording]);
    assert!(u.job.is_none() && engine.checks() == 0);
    let first = T0 + Duration::from_secs(60);
    settle(&mut u, first);
    assert_eq!((engine.checks(), u.state()), (1, &State::UpToDate));
    settle(&mut u, first + schedule::EVERY - Duration::from_secs(1));
    assert_eq!(engine.checks(), 1);
    settle(&mut u, first + schedule::EVERY);
    assert_eq!(engine.checks(), 2);
}

#[test]
fn an_update_downloads_by_itself_and_waits() {
    let engine = Fake::new(Ok(Some("1.0.1")));
    let mut u = updater(&engine, "auto");
    settle(&mut u, T0 + schedule::FIRST);
    assert_eq!(u.state(), &State::Ready(release("1.0.1")));
    assert_eq!(u.newest().notes, "Notes for 1.0.1");
    assert!(u.announce(&[]));
    u.later();
    assert!(!u.announce(&[]) && u.ready(), "Later hides the toast, the dot stays");
    assert_eq!(engine.applied(), [], "ready is not installed");
    // Nothing more to look for until it's applied.
    settle(&mut u, T0 + schedule::EVERY * 5);
    assert_eq!(engine.checks(), 1);
}

#[test]
fn offline_is_silent_unless_asked() {
    let engine = Fake::new(Err(Problem::Offline));
    let mut u = updater(&engine, "offline");
    settle(&mut u, T0 + schedule::FIRST);
    assert_eq!(engine.checks(), 1);
    assert_eq!(u.state(), &State::Idle { offered: None });
    assert!(!u.announce(&[]));
    u.check(true, T0);
    settle(&mut u, T0);
    assert_eq!(u.state(), &State::Failed(Problem::Offline));
}

#[test]
fn a_damaged_download_keeps_the_current_version() {
    let engine = Fake::new(Ok(Some("1.0.1")));
    *engine.download.lock().unwrap() = Err(Problem::Damaged);
    let mut u = updater(&engine, "damaged");
    u.check(true, T0);
    settle(&mut u, T0);
    assert_eq!(u.state(), &State::Failed(Problem::Damaged));
    assert_eq!(u.apply(Then::Restart, &[]), Ok(false));
    assert_eq!(u.apply(Then::Quit, &[]), Ok(false));
    assert_eq!(engine.applied(), []);
    assert_eq!(u.installed(), release("1.0.0"));
}

#[test]
fn an_installer_that_doesnt_start_is_reported() {
    let engine = Fake::waiting(Ok(None), Some("1.0.1"));
    engine.apply_fails.store(true, Ordering::SeqCst);
    let mut u = updater(&engine, "no-installer");
    assert_eq!(u.apply(Then::Restart, &[]), Ok(false), "the app must not quit for nothing");
    assert_eq!(u.state(), &State::Failed(Problem::Disk));
}

#[test]
fn another_channel_starts_over() {
    let engine = Fake::waiting(Ok(Some("1.1.0-beta.1")), Some("1.0.1"));
    let mut u = updater(&engine, "channel");
    assert!(u.ready());
    u.set_channel(Channel::Beta, T0);
    assert!(!u.ready(), "the stable download is dropped");
    settle(&mut u, T0);
    assert_eq!(u.state(), &State::Ready(release("1.1.0-beta.1")));
}

#[test]
fn settings_are_kept() {
    let engine = Fake::new(Ok(None));
    let path = scratch("settings");
    let mut u = Updater::with(Ok(engine.clone()), path.clone(), T0);
    assert_eq!(u.settings(), &Settings { automatic: true, channel: Channel::Stable });
    u.set_automatic(false);
    u.set_channel(Channel::Beta, T0);
    let again = Updater::with(Ok(engine), path.clone(), T0);
    assert_eq!(again.settings(), &Settings { automatic: false, channel: Channel::Beta });
    std::fs::write(&path, "not json").unwrap();
    assert_eq!(Settings::load(&path), Settings::default());
}

#[test]
fn a_development_build_does_nothing() {
    let mut u = Updater::with(Err(Unavailable::Development), scratch("dev"), T0);
    u.check(true, T0);
    u.download();
    assert!(!u.tick(T0 + schedule::EVERY, &[]));
    assert_eq!(u.state(), &State::Idle { offered: None });
    assert_eq!(u.apply(Then::Quit, &[]), Ok(false));
    assert_eq!(u.installed().version.to_string(), env!("CARGO_PKG_VERSION"));
}

/// An update replaces the whole app. Everything that's the user's has to be somewhere else.
#[test]
fn user_data_lives_outside_the_app() {
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let data = [
        ("recordings", crate::recorder::working_root()),
        ("exports", crate::recorder::sessions_root()),
        ("screenshots", crate::screenshot::Settings::default().folder),
        ("screenshot settings", crate::screenshot::settings_path()),
        ("models", crate::models::models_dir()),
        ("backgrounds", crate::backgrounds::library::default_dir()),
        ("stickers", crate::editor::stickers::my_stickers_dir()),
        ("caption settings", crate::captions_panel::CaptionSettings::path()),
        ("image export settings", crate::editor::export::prefs_path()),
        ("image tools settings", crate::tools::prefs_path()),
        ("scripts", crate::teleprompter::Store::path()),
        ("island", crate::island::positions_path()),
        ("shortcuts", crate::hotkeys::config_path()),
        ("appearance", crate::theme::prefs_path()),
        ("region", crate::region::last_path()),
        ("welcome", crate::permissions::marker()),
        ("thumbnails", crate::home::cache_dir()),
        ("update settings", settings_path()),
    ];
    let installs = [PathBuf::from("/Applications/Clipper.app"), home.join("Applications/Clipper.app"), std::env::current_exe().unwrap().parent().unwrap().to_path_buf()];
    for (what, path) in &data {
        assert!(path.starts_with(&home), "{what}: {}", path.display());
        assert!(!path.components().any(|c| c.as_os_str().to_string_lossy().ends_with(".app")), "{what} is inside an app: {}", path.display());
        for app in &installs {
            assert!(!path.starts_with(app), "{what} is inside {}", app.display());
        }
    }
}

/// New code can't quietly put data next to the executable: these are the only places that ask
/// where it is (to run the helpers and ffmpeg that ship inside the app).
#[test]
fn only_the_bundled_helpers_are_found_next_to_the_app() {
    fn scan(dir: &Path, found: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let path = e.path();
            if path.is_dir() {
                scan(&path, found);
            } else if path.extension().is_some_and(|x| x == "rs") && std::fs::read_to_string(&path).unwrap().contains("current_exe()") {
                found.push(path.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
    }
    let mut found = Vec::new();
    scan(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
    found.sort();
    // capture_tests.rs and tests.rs are tests.
    assert_eq!(found, ["capture_tests.rs", "main.rs", "recorder.rs", "tests.rs"]);
}
