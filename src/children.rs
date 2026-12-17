//! The ffmpeg runs behind exports, size estimates and previews, and what happens to them when
//! Clipper quits.
//!
//! A child process outlives the app that started it: ffmpeg would keep rendering in the
//! background and leave half a video in the save folder. So these runs start through `spawn`,
//! which remembers each one and the file it's making, and `quit` (called once, as the app
//! quits) stops them and deletes the files they didn't finish. Work files between steps are a
//! `Scratch`, deleted when the step is over, or on quit.
//!
//! Not for anything that saves a recording: joining its parts after Stop has to finish even when
//! the app is gone.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How often a child is checked for having ended.
const POLL: Duration = Duration::from_millis(5);
/// How long quitting waits for a killed child. (It's gone in a few ms, unless its disk hangs.)
const PATIENCE: Duration = Duration::from_millis(500);

static ALL: Registry = Registry::new();

/// Starts `cmd`, which makes `output` (if it writes a file). Fails once the app is quitting.
pub fn spawn(cmd: &mut Command, output: Option<&Path>) -> io::Result<Running> {
    ALL.spawn(cmd, output)
}

/// A work file at `path`, which may not exist yet. Fails once the app is quitting.
pub fn scratch(path: PathBuf) -> io::Result<Scratch> {
    ALL.scratch(path)
}

/// The app is quitting: stops everything started here, deletes what wasn't finished, and lets
/// nothing new start. Takes a few ms.
pub fn quit() {
    ALL.quit();
}

struct Registry(Mutex<Inner>);

struct Inner {
    quitting: bool,
    next: u64,
    running: BTreeMap<u64, Tracked>,
    scratch: BTreeMap<u64, PathBuf>,
}

#[derive(Clone)]
struct Tracked {
    child: Arc<Mutex<Child>>,
    output: Option<PathBuf>,
}

/// A panic elsewhere must not keep the app from cleaning up.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Registry {
    const fn new() -> Self {
        Self(Mutex::new(Inner { quitting: false, next: 0, running: BTreeMap::new(), scratch: BTreeMap::new() }))
    }

    /// The registry, unless the app is quitting. Held while something starts, so `quit` either
    /// sees it or keeps it from starting.
    fn open(&self) -> io::Result<MutexGuard<'_, Inner>> {
        let mut inner = lock(&self.0);
        if inner.quitting {
            return Err(io::Error::other("Clipper is quitting"));
        }
        inner.next += 1;
        Ok(inner)
    }

    fn spawn(&'static self, cmd: &mut Command, output: Option<&Path>) -> io::Result<Running> {
        let mut inner = self.open()?;
        let child = Arc::new(Mutex::new(cmd.spawn()?));
        let id = inner.next;
        inner.running.insert(id, Tracked { child: child.clone(), output: output.map(Path::to_path_buf) });
        Ok(Running { child, id, registry: self })
    }

    fn scratch(&'static self, path: PathBuf) -> io::Result<Scratch> {
        let mut inner = self.open()?;
        let id = inner.next;
        inner.scratch.insert(id, path.clone());
        Ok(Scratch { path, id, registry: self })
    }

    fn quit(&self) {
        let (running, scratch) = {
            let mut inner = lock(&self.0);
            inner.quitting = true;
            (inner.running.clone(), inner.scratch.clone())
        };
        for t in running.values() {
            // (Does nothing to one that has ended: its process id may belong to another by now.)
            let _ = lock(&t.child).kill();
        }
        let deadline = Instant::now() + PATIENCE;
        for t in running.into_values() {
            let finished = wait(&t.child, Some(deadline)).is_ok_and(|s| s.is_some_and(|s| s.success()));
            // One that ended well just before was finished, so its file stays.
            if let (false, Some(output)) = (finished, t.output) {
                let _ = std::fs::remove_file(output);
            }
        }
        for path in scratch.into_values() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Waits for `child` to end, or until `deadline` (then `None`). It's locked only to look, so
/// `quit` can get at it meanwhile.
fn wait(child: &Mutex<Child>, deadline: Option<Instant>) -> io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = lock(child).try_wait()? {
            return Ok(Some(status));
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Ok(None);
        }
        std::thread::sleep(POLL);
    }
}

/// A child process. Dropping it before it ended stops it.
pub struct Running {
    child: Arc<Mutex<Child>>,
    id: u64,
    registry: &'static Registry,
}

impl Running {
    /// Its end of each pipe, once.
    pub fn stdin(&self) -> Option<ChildStdin> {
        lock(&self.child).stdin.take()
    }

    pub fn stdout(&self) -> Option<ChildStdout> {
        lock(&self.child).stdout.take()
    }

    pub fn stderr(&self) -> Option<ChildStderr> {
        lock(&self.child).stderr.take()
    }

    /// Waits for it to end. Its pipes have to be read (or not exist), or it may never do.
    pub fn wait(self) -> io::Result<ExitStatus> {
        wait(&self.child, None)?.ok_or_else(|| io::Error::other("still running"))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        {
            let mut child = lock(&self.child);
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        lock(&self.registry.0).running.remove(&self.id);
    }
}

/// A work file: deleted when this goes away, or when the app quits.
pub struct Scratch {
    path: PathBuf,
    id: u64,
    registry: &'static Registry,
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        lock(&self.registry.0).scratch.remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A registry of the test's own: quitting the app's would stop every other test's ffmpeg.
    fn registry() -> &'static Registry {
        Box::leak(Box::new(Registry::new()))
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("clipper-children-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sh(script: &str, out: &Path) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script, "sh"]).arg(out);
        c
    }

    fn until(what: &str, f: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !f() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(POLL);
        }
    }

    #[test]
    fn quitting_stops_a_render_and_deletes_half_its_file() {
        let (r, d) = (registry(), dir("render"));
        let out = d.join("clip.mp4");
        // What was there before isn't this run's to delete.
        std::fs::write(d.join("earlier.mp4"), "done").unwrap();
        let run = r.spawn(&mut sh("echo half > \"$1\"; exec sleep 60", &out), Some(&out)).unwrap();
        until("the file appears", || out.exists());
        let begin = Instant::now();
        r.quit();
        assert!(begin.elapsed() < PATIENCE, "quitting is quick: {:?}", begin.elapsed());
        assert!(!run.wait().unwrap().success(), "stopped");
        assert!(!out.exists() && d.join("earlier.mp4").exists());
    }

    #[test]
    fn a_finished_file_stays() {
        let (r, d) = (registry(), dir("finished"));
        let (done, failed) = (d.join("done.mp4"), d.join("failed.mp4"));
        // Both ended, but nobody has looked yet: the app quits in that very moment.
        let a = r.spawn(&mut sh("echo all > \"$1\"", &done), Some(&done)).unwrap();
        let b = r.spawn(&mut sh("echo half > \"$1\"; exit 1", &failed), Some(&failed)).unwrap();
        until("both end", || [&a, &b].iter().all(|x| matches!(lock(&x.child).try_wait(), Ok(Some(_)))));
        r.quit();
        assert!(done.exists(), "a finished export is never deleted");
        assert!(!failed.exists());
        // And one that was already collected isn't looked at again.
        let r = registry();
        let kept = d.join("kept.mp4");
        assert!(r.spawn(&mut sh("echo all > \"$1\"", &kept), Some(&kept)).unwrap().wait().unwrap().success());
        r.quit();
        assert!(kept.exists());
    }

    #[test]
    fn nothing_starts_once_the_app_quits() {
        let (r, d) = (registry(), dir("late"));
        r.quit();
        let out = d.join("late.mp4");
        assert!(r.spawn(&mut sh("echo x > \"$1\"", &out), Some(&out)).is_err());
        assert!(r.scratch(d.join("late.tmp")).is_err());
        std::thread::sleep(Duration::from_millis(50));
        assert!(!out.exists());
    }

    #[test]
    fn work_files_go_when_their_step_ends_or_the_app_quits() {
        let (r, d) = (registry(), dir("scratch"));
        let s = r.scratch(d.join("palette.png")).unwrap();
        std::fs::write(&*s, "x").unwrap();
        drop(s);
        assert!(!d.join("palette.png").exists());
        let s = r.scratch(d.join("master.mp4")).unwrap();
        std::fs::write(&*s, "x").unwrap();
        r.quit();
        assert!(!s.exists());
    }

    #[test]
    fn giving_up_on_a_run_stops_it() {
        let (r, d) = (registry(), dir("drop"));
        let out = d.join("pid");
        let run = r.spawn(&mut sh("echo $$ > \"$1\"; exec sleep 60", &out), None).unwrap();
        until("it starts", || std::fs::read_to_string(&out).is_ok_and(|s| s.ends_with('\n')));
        let pid = std::fs::read_to_string(&out).unwrap();
        drop(run);
        assert!(!Command::new("kill").args(["-0", pid.trim()]).stderr(std::process::Stdio::null()).status().unwrap().success());
        assert!(lock(&r.0).running.is_empty());
    }
}
