//! The real engine: Velopack finds, verifies and installs updates on this Mac.
//!
//! Two places where this differs from Velopack's defaults, both on purpose:
//! - The feed is read by `HttpsFeed`, not Velopack's own HTTP source, which also accepts plain
//!   http and sends a per-install id with every check.
//! - Velopack's installer waits 60 s for the app to exit and then replaces it anyway, so once
//!   it's started, this process always ends well before that (`exit_for_sure`).

use super::{Channel, Engine, Event, Problem, Release, Then, Unavailable, version};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use velopack::bundle::Manifest;
use velopack::locator::{LocationContext, VelopackLocator, auto_locate_app_manifest, find_local_full_packages};
use velopack::sources::{NoneSource, UpdateSource};
use velopack::{UpdateCheck, UpdateInfo, UpdateManager, UpdateOptions, VelopackAsset, VelopackAssetFeed};

/// The build this is, as in the feed's file names (`releases.osx-arm64-stable.json`).
#[cfg(target_arch = "aarch64")]
const TARGET: &str = "osx-arm64";
#[cfg(not(target_arch = "aarch64"))]
const TARGET: &str = "osx-x64";

/// Velopack's name for `channel` (what `vpk pack --channel` was given).
fn feed_name(channel: Channel) -> String {
    format!("{TARGET}-{}", channel.id())
}

/// Velopack's startup step, first thing in `main`. It never installs anything by itself here: a
/// downloaded update goes through the gate (`Updater::apply`) like any other.
pub fn startup() {
    velopack::VelopackApp::build().set_auto_apply_on_startup(false).run();
}

pub struct Velopack {
    locator: VelopackLocator,
    /// What the last check found, for `download`.
    found: Mutex<Option<UpdateInfo>>,
    /// One check or download at a time (a cancelled one may still be winding down).
    working: Mutex<()>,
}

impl Velopack {
    pub fn locate() -> Result<Self, Unavailable> {
        let locator = auto_locate_app_manifest(LocationContext::FromCurrentExe).map_err(|_| Unavailable::Development)?;
        if !replaceable(&locator.get_root_dir()) {
            return Err(Unavailable::ReadOnly);
        }
        let this = Self { locator, found: Mutex::new(None), working: Mutex::new(()) };
        this.clean();
        Ok(this)
    }

    fn manager(&self, source: Box<dyn UpdateSource>, channel: Channel) -> Result<UpdateManager, Problem> {
        let options = UpdateOptions { ExplicitChannel: Some(feed_name(channel)), ..Default::default() };
        UpdateManager::new_boxed(source, Some(options), None).map_err(problem)
    }

    /// Downloaded packages of versions newer than this one.
    fn newer(&self) -> Vec<(PathBuf, Manifest)> {
        let current = self.locator.get_manifest_version();
        find_local_full_packages(&self.locator.get_packages_dir()).into_iter().filter(|(_, m)| m.version > current).collect()
    }

    /// Deletes what an interrupted or refused download left behind.
    fn clean(&self) {
        let Ok(dir) = std::fs::read_dir(self.locator.get_packages_dir()) else { return };
        for path in dir.flatten().map(|e| e.path()) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name.ends_with(".partial") || name.ends_with("-delta.nupkg") {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

impl Engine for Velopack {
    fn installed(&self) -> Release {
        Release { version: self.locator.get_manifest_version(), notes: self.locator.get_manifest().release_notes }
    }

    fn check(&self, channel: Channel) -> Result<Option<Release>, Problem> {
        let _working = self.working.lock().unwrap();
        // A download from the other channel is no longer wanted.
        let wanted = feed_name(channel);
        for (path, _) in self.newer().iter().filter(|(_, m)| m.channel != wanted) {
            let _ = std::fs::remove_file(path);
        }
        let feed = HttpsFeed::new(super::FEED_URL, Arc::default()).map_err(problem)?;
        let found = match self.manager(Box::new(feed), channel)?.check_for_updates().map_err(problem)? {
            UpdateCheck::UpdateAvailable(info) => Some(*info),
            UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty => None,
        };
        let release = found.as_ref().and_then(|info| release_of(&info.TargetFullRelease)).filter(|r| version::is_update(channel, &self.locator.get_manifest_version(), &r.version));
        *self.found.lock().unwrap() = found.filter(|_| release.is_some());
        Ok(release)
    }

    fn download(&self, release: &Release, channel: Channel, events: &Sender<Event>, cancel: &Arc<AtomicBool>) -> Result<(), Problem> {
        let _working = self.working.lock().unwrap();
        let info = self.found.lock().unwrap().clone().filter(|i| release_of(&i.TargetFullRelease).as_ref() == Some(release)).ok_or(Problem::Feed)?;
        let feed = HttpsFeed::new(super::FEED_URL, cancel.clone()).map_err(problem)?;
        let manager = self.manager(Box::new(feed), channel)?;
        let (tx, rx) = std::sync::mpsc::channel();
        // Small packages with just the changes when there are some for this version, else the
        // whole app. Velopack checks size and SHA256 of each before it's kept.
        let done = std::thread::scope(|s| {
            let job = s.spawn(move || manager.download_updates(&info, Some(tx)));
            for percent in rx {
                let _ = events.send(Event::Progress(percent.clamp(0, 100) as u8));
            }
            job.join()
        });
        done.map_err(|_| Problem::Disk)?.map_err(|e| {
            self.clean();
            problem(e)
        })
    }

    fn downloaded(&self, channel: Channel) -> Option<Release> {
        let (wanted, current) = (feed_name(channel), self.locator.get_manifest_version());
        self.newer()
            .into_iter()
            .filter(|(_, m)| m.channel == wanted && version::is_update(channel, &current, &m.version))
            .max_by(|(_, a), (_, b)| a.version.cmp(&b.version))
            .map(|(_, m)| Release { version: m.version, notes: m.release_notes })
    }

    fn apply(&self, release: &Release, channel: Channel, then: Then) -> Result<(), Problem> {
        let wanted = feed_name(channel);
        let (path, _) = self.newer().into_iter().find(|(_, m)| m.version == release.version && m.channel == wanted).ok_or(Problem::Disk)?;
        let package = VelopackAsset { FileName: path.file_name().unwrap_or_default().to_string_lossy().into_owned(), ..Default::default() };
        let restart = then == Then::Restart;
        // On quit nothing may pop up; on "Restart to update" macOS may have to ask for a password.
        self.manager(Box::new(NoneSource {}), channel)?.wait_exit_then_apply_updates(package, !restart, restart, Vec::<String>::new()).map_err(problem)?;
        exit_for_sure();
        Ok(())
    }
}

/// Ends the process even if quitting hangs: the installer doesn't wait forever.
fn exit_for_sure() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(20));
        std::process::exit(0);
    });
}

/// Whether the app at `root` can be swapped for a new one: not when it's opened from the disk
/// image, or run by macOS from a hidden read-only copy because it was never moved.
fn replaceable(root: &Path) -> bool {
    let path = root.to_string_lossy();
    !path.starts_with("/Volumes/") && !path.contains("/AppTranslocation/")
}

fn release_of(asset: &VelopackAsset) -> Option<Release> {
    Some(Release { version: version::Version::parse(&asset.Version).ok()?, notes: asset.NotesMarkdown.clone() })
}

fn problem(e: velopack::Error) -> Problem {
    use std::io::ErrorKind;
    use velopack::Error as E;
    match e {
        E::ChecksumInvalid(..) | E::SizeInvalid(..) | E::InvalidPackage(_) | E::Zip(_) => Problem::Damaged,
        E::Io(e) if e.kind() == ErrorKind::NotConnected => Problem::Offline,
        E::Io(_) | E::FileNotFound(_) => Problem::Disk,
        _ => Problem::Feed,
    }
}

// ---------- the feed ----------

/// Reads the feed from a folder on an HTTPS server: `releases.<channel>.json` and the packages
/// it lists. Requests carry nothing but the file's name.
struct HttpsFeed {
    base: String,
    client: reqwest::blocking::Client,
    cancel: Arc<AtomicBool>,
}

impl HttpsFeed {
    fn new(base: &str, cancel: Arc<AtomicBool>) -> Result<Self, velopack::Error> {
        let mut base = base.to_string();
        // Waits of up to 30 s for an answer or the next bytes, never for a whole download.
        let client = reqwest::blocking::Client::builder().user_agent("Clipper").https_only(true).connect_timeout(Duration::from_secs(15)).timeout(Duration::from_secs(30));
        // Dev: CLIPPER_FEED=https://localhost:8443 reads another feed, and CLIPPER_FEED_CA=<pem>
        // trusts its certificate. Not in release builds.
        #[cfg(debug_assertions)]
        let client = {
            if let Ok(url) = std::env::var("CLIPPER_FEED") {
                base = url;
            }
            match std::env::var_os("CLIPPER_FEED_CA").and_then(|p| std::fs::read(p).ok()).and_then(|pem| reqwest::Certificate::from_pem(&pem).ok()) {
                Some(cert) => client.tls_certs_merge([cert]),
                None => client,
            }
        };
        if !base.starts_with("https://") {
            return Err(velopack::Error::NotSupported("the update feed must use https".into()));
        }
        while base.ends_with('/') {
            base.pop();
        }
        let client = client.build().map_err(|e| velopack::Error::Other(e.to_string()))?;
        Ok(Self { base, client, cancel })
    }

    fn get(&self, file: &str) -> Result<reqwest::blocking::Response, velopack::Error> {
        let resp = self.client.get(format!("{}/{file}", self.base)).send().map_err(|e| if e.is_connect() || e.is_timeout() { no_connection() } else { velopack::Error::Other(e.without_url().to_string()) })?;
        resp.error_for_status().map_err(|e| velopack::Error::Other(e.without_url().to_string()))
    }
}

fn no_connection() -> velopack::Error {
    velopack::Error::Io(std::io::ErrorKind::NotConnected.into())
}

/// A package is saved under the name the feed gives it: only a plain file name is one.
fn plain_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || ".-_+".contains(c))
}

fn parse_feed(json: &str) -> Result<VelopackAssetFeed, velopack::Error> {
    let mut feed: VelopackAssetFeed = serde_json::from_str(json)?;
    feed.Assets.retain(|a| plain_name(&a.FileName));
    Ok(feed)
}

impl UpdateSource for HttpsFeed {
    fn get_release_feed(&self, channel: &str, _: &Manifest, _: &str) -> Result<VelopackAssetFeed, velopack::Error> {
        let json = self.get(&format!("releases.{channel}.json"))?.text().map_err(|_| no_connection())?;
        parse_feed(&json)
    }

    fn download_release_entry(&self, asset: &VelopackAsset, to: &Path, progress: Option<Sender<i16>>) -> Result<(), velopack::Error> {
        let mut from = self.get(&asset.FileName)?;
        let mut file = std::fs::File::create(to)?;
        let (mut buf, mut have, mut shown) = (vec![0u8; 256 * 1024], 0u64, -1);
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(velopack::Error::Other("cancelled".into()));
            }
            let n = from.read(&mut buf).map_err(|_| no_connection())?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            have += n as u64;
            let percent = (have * 100 / asset.Size.max(1)).min(100) as i16;
            if let Some(progress) = progress.as_ref().filter(|_| percent > shown) {
                shown = percent;
                let _ = progress.send(percent);
            }
        }
        file.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_outside_an_installed_app_has_no_updates() {
        assert_eq!(Velopack::locate().err(), Some(Unavailable::Development));
        // The startup step does nothing then (and doesn't end the process).
        startup();
    }

    #[test]
    fn only_https_feeds() {
        assert!(super::super::FEED_URL.starts_with("https://"));
        assert!(HttpsFeed::new(super::super::FEED_URL, Arc::default()).is_ok());
        for url in ["http://example.com/updates", "file:///tmp/feed", "/tmp/feed", ""] {
            assert!(HttpsFeed::new(url, Arc::default()).is_err(), "{url}");
        }
    }

    #[test]
    fn feed_files_are_named_by_system_and_channel() {
        assert!(feed_name(Channel::Stable).starts_with("osx-") && feed_name(Channel::Stable).ends_with("-stable"));
        assert!(feed_name(Channel::Beta).ends_with("-beta"));
    }

    #[test]
    fn the_feed_cant_name_files_elsewhere() {
        let json = r#"{"Assets":[
            {"PackageId":"Clipper","Version":"1.0.1","Type":"Full","FileName":"Clipper-1.0.1-osx-arm64-stable-full.nupkg","SHA1":"","SHA256":"","Size":1},
            {"PackageId":"Clipper","Version":"1.0.2","Type":"Full","FileName":"../../../Desktop/x-full.nupkg","SHA1":"","SHA256":"","Size":1},
            {"PackageId":"Clipper","Version":"1.0.3","Type":"Full","FileName":"/tmp/x-full.nupkg","SHA1":"","SHA256":"","Size":1}]}"#;
        let feed = parse_feed(json).unwrap();
        assert_eq!(feed.Assets.iter().map(|a| a.Version.as_str()).collect::<Vec<_>>(), ["1.0.1"]);
        assert!(parse_feed("<html>not a feed</html>").is_err());
        assert_eq!(problem(parse_feed("").unwrap_err()), Problem::Feed);
    }

    #[test]
    fn a_package_that_fails_verification_is_damaged() {
        let p = PathBuf::from("x");
        assert_eq!(problem(velopack::Error::ChecksumInvalid(p.clone(), "a".into(), "b".into())), Problem::Damaged);
        assert_eq!(problem(velopack::Error::SizeInvalid(p, 1, 2)), Problem::Damaged);
        assert_eq!(problem(no_connection()), Problem::Offline);
        assert_eq!(problem(velopack::Error::Io(std::io::ErrorKind::StorageFull.into())), Problem::Disk);
    }

    #[test]
    fn an_app_on_the_disk_image_cant_be_updated() {
        assert!(replaceable(Path::new("/Applications/Clipper.app")));
        assert!(!replaceable(Path::new("/Volumes/Clipper 1.0.0/Clipper.app")));
        assert!(!replaceable(Path::new("/private/var/folders/ab/T/AppTranslocation/1234/d/Clipper.app")));
    }
}
