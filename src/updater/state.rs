//! Where an update is, as one enum, and the only way it moves: `next`.

use super::Version;

/// A version in the feed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Release {
    pub version: Version,
    /// Release notes, in Markdown (may be empty).
    pub notes: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Problem {
    Offline,
    /// The feed can't be read, or doesn't have what it says.
    Feed,
    /// The download isn't what was published. It's deleted.
    Damaged,
    /// It can't be written or installed here.
    Disk,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum State {
    /// Nothing going on. `offered` waits for a click on Download ("Download updates
    /// automatically" is off, or an automatic download didn't work out).
    Idle { offered: Option<Release> },
    /// `asked`: by "Check now", so the person sees how it ends. Automatic checks fail silently.
    Checking { asked: bool },
    Downloading { release: Release, percent: u8, asked: bool },
    /// Downloaded and verified; applied on "Restart to update" or the next quit.
    Ready(Release),
    Failed(Problem),
    UpToDate,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Event {
    Check { asked: bool },
    NoUpdate,
    /// A newer version; `download` starts getting it right away.
    Found { release: Release, download: bool },
    /// Download was clicked.
    Download,
    Progress(u8),
    Downloaded,
    Failed(Problem),
    /// The downloaded update couldn't be handed over to the installer.
    NotApplied,
    /// The channel changed: forget what the old one had.
    Reset,
}

/// Events that don't belong to the current state change nothing (a late answer, a double click).
pub fn next(state: State, event: Event) -> State {
    use State::*;
    match (state, event) {
        (_, Event::Reset) => Idle { offered: None },
        // "Check now" during an automatic check: the person waits for this one now.
        (Checking { asked }, Event::Check { asked: now }) => Checking { asked: asked || now },
        (Idle { .. } | Failed(_) | UpToDate, Event::Check { asked }) => Checking { asked },
        (Checking { .. }, Event::NoUpdate) => UpToDate,
        (Checking { asked }, Event::Found { release, download: true }) => Downloading { release, percent: 0, asked },
        (Checking { .. }, Event::Found { release, download: false }) => Idle { offered: Some(release) },
        (Checking { asked: true }, Event::Failed(p)) => Failed(p),
        (Checking { asked: false }, Event::Failed(_)) => Idle { offered: None },
        (Idle { offered: Some(release) }, Event::Download) => Downloading { release, percent: 0, asked: true },
        // Never backwards: falling back from a small download to the whole one starts over.
        (Downloading { release, percent, asked }, Event::Progress(p)) => Downloading { release, percent: percent.max(p.min(100)), asked },
        (Downloading { release, .. }, Event::Downloaded) => Ready(release),
        (Downloading { asked: true, .. }, Event::Failed(p)) => Failed(p),
        (Downloading { release, asked: false, .. }, Event::Failed(_)) => Idle { offered: Some(release) },
        (Ready(_), Event::NotApplied) => Failed(Problem::Disk),
        (state, _) => state,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(v: &str) -> Release {
        Release { version: Version::parse(v).unwrap(), notes: String::new() }
    }

    fn run(from: State, events: impl IntoIterator<Item = Event>) -> State {
        events.into_iter().fold(from, next)
    }

    const IDLE: State = State::Idle { offered: None };

    #[test]
    fn an_update_comes_in_by_itself() {
        let r = release("1.0.1");
        let s = run(IDLE, [Event::Check { asked: false }]);
        assert_eq!(s, State::Checking { asked: false });
        let s = next(s, Event::Found { release: r.clone(), download: true });
        assert_eq!(s, State::Downloading { release: r.clone(), percent: 0, asked: false });
        let s = run(s, [Event::Progress(40), Event::Progress(10), Event::Progress(250)]);
        assert_eq!(s, State::Downloading { release: r.clone(), percent: 100, asked: false });
        assert_eq!(next(s, Event::Downloaded), State::Ready(r));
    }

    #[test]
    fn without_automatic_downloads_it_waits_for_a_click() {
        let r = release("1.0.1");
        let s = run(IDLE, [Event::Check { asked: false }, Event::Found { release: r.clone(), download: false }]);
        assert_eq!(s, State::Idle { offered: Some(r.clone()) });
        assert_eq!(next(s, Event::Download), State::Downloading { release: r, percent: 0, asked: true });
        assert_eq!(next(IDLE, Event::Download), IDLE, "nothing to download");
    }

    #[test]
    fn problems_show_only_when_someone_asked() {
        let found = || Event::Found { release: release("1.0.1"), download: true };
        for p in [Problem::Offline, Problem::Feed, Problem::Damaged, Problem::Disk] {
            assert_eq!(run(IDLE, [Event::Check { asked: false }, Event::Failed(p)]), IDLE);
            assert_eq!(run(IDLE, [Event::Check { asked: true }, Event::Failed(p)]), State::Failed(p));
            // A download nobody asked for: no error, but it can be started by hand.
            assert_eq!(run(IDLE, [Event::Check { asked: false }, found(), Event::Failed(p)]), State::Idle { offered: Some(release("1.0.1")) });
            assert_eq!(run(IDLE, [Event::Check { asked: true }, found(), Event::Failed(p)]), State::Failed(p));
        }
        // "Check now" while an automatic check runs.
        assert_eq!(run(IDLE, [Event::Check { asked: false }, Event::Check { asked: true }, Event::Failed(Problem::Offline)]), State::Failed(Problem::Offline));
        // And it can be tried again.
        assert_eq!(next(State::Failed(Problem::Feed), Event::Check { asked: true }), State::Checking { asked: true });
    }

    #[test]
    fn a_ready_update_stays_ready() {
        let ready = State::Ready(release("1.0.1"));
        for e in [Event::Check { asked: true }, Event::NoUpdate, Event::Progress(3), Event::Downloaded, Event::Download, Event::Failed(Problem::Feed), Event::Found { release: release("2.0.0"), download: true }] {
            assert_eq!(next(ready.clone(), e.clone()), ready, "{e:?}");
        }
        assert_eq!(next(ready.clone(), Event::NotApplied), State::Failed(Problem::Disk));
        assert_eq!(next(ready, Event::Reset), IDLE);
    }

    #[test]
    fn late_answers_change_nothing() {
        for s in [IDLE, State::UpToDate, State::Failed(Problem::Offline)] {
            for e in [Event::NoUpdate, Event::Progress(50), Event::Downloaded, Event::Failed(Problem::Feed), Event::Found { release: release("9.0.0"), download: true }] {
                assert_eq!(next(s.clone(), e.clone()), s, "{s:?} {e:?}");
            }
        }
        let checking = State::Checking { asked: false };
        assert_eq!(next(checking.clone(), Event::Downloaded), checking);
    }
}
