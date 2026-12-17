//! What an update has to wait for. Nothing is ever applied while one of these is going on.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Something a restart would cut short.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Busy {
    /// The countdown before a recording, and capture starting up.
    Countdown,
    /// Recording, paused included.
    Recording,
    /// Putting a finished recording together, or opening one.
    Processing,
    Exporting,
    Transcribing,
    /// A speech or background removal model.
    Downloading,
    /// A batch in the Image tools.
    Images,
    /// A screenshot or a region being picked.
    Capturing,
    /// A file being written (see `Saving`).
    Saving,
}

impl Busy {
    #[cfg(test)]
    pub const ALL: [Busy; 9] =
        [Busy::Countdown, Busy::Recording, Busy::Processing, Busy::Exporting, Busy::Transcribing, Busy::Downloading, Busy::Images, Busy::Capturing, Busy::Saving];

    /// What the update waits for, after "Ready to install when ".
    pub fn label(self) -> &'static str {
        match self {
            Busy::Countdown | Busy::Recording => "your recording is done",
            Busy::Processing => "your recording is ready",
            Busy::Exporting => "your export is done",
            Busy::Transcribing => "your captions are done",
            Busy::Downloading => "your download is done",
            Busy::Images => "your pictures are done",
            Busy::Capturing => "your screenshot is done",
            Busy::Saving => "your file is saved",
        }
    }
}

/// The one door every update goes through: `Err` with what to wait for.
pub fn may_apply(busy: &[Busy]) -> Result<(), Busy> {
    busy.first().map_or(Ok(()), |b| Err(*b))
}

static SAVING: AtomicUsize = AtomicUsize::new(0);

/// Held by a background task while it writes a file no other state tracks (a saved picture).
pub struct Saving(());

impl Saving {
    pub fn start() -> Self {
        SAVING.fetch_add(1, Ordering::SeqCst);
        Saving(())
    }

    pub fn any() -> bool {
        SAVING.load(Ordering::SeqCst) > 0
    }
}

impl Drop for Saving {
    fn drop(&mut self) {
        SAVING.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anything_going_on_closes_the_gate() {
        assert_eq!(may_apply(&[]), Ok(()));
        for b in Busy::ALL {
            assert_eq!(may_apply(&[b]), Err(b));
            assert_eq!(may_apply(&[b, Busy::Saving]), Err(b), "the first is the one named");
            assert!(!b.label().is_empty());
        }
    }

    #[test]
    fn saving_lasts_as_long_as_its_guard() {
        let (a, b) = (Saving::start(), Saving::start());
        drop(a);
        assert!(Saving::any());
        // A task that panics or is dropped lets go too.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _held = b;
            panic!("while saving");
        }));
        assert!(!Saving::any());
    }
}
