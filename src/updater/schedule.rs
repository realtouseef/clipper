//! When to look for updates: shortly after launch, then twice a day.

use std::time::{Duration, SystemTime};

/// After launch, so checking never slows the app's start.
pub const FIRST: Duration = Duration::from_secs(10);
pub const EVERY: Duration = Duration::from_secs(12 * 60 * 60);

/// The next automatic check. On the wall clock: `Instant` stands still while the Mac sleeps, so
/// a laptop would go days between checks.
pub struct Schedule {
    next: SystemTime,
}

impl Schedule {
    pub fn new(launched: SystemTime) -> Self {
        Self { next: launched + FIRST }
    }

    /// Also when `next` is further off than it can be: the clock was set back.
    pub fn due(&self, now: SystemTime) -> bool {
        self.next.duration_since(now).map_or(true, |left| left.is_zero() || left > EVERY)
    }

    /// A check started (an automatic one or "Check now").
    pub fn checked(&mut self, now: SystemTime) {
        self.next = now + EVERY;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn checks_after_launch_then_every_twelve_hours() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let mut s = Schedule::new(t0);
        assert!(!s.due(t0));
        assert!(!s.due(t0 + FIRST - S));
        assert!(s.due(t0 + FIRST));
        // Busy at that moment: it stays due until a check really starts.
        let started = t0 + FIRST + 600 * S;
        assert!(s.due(started));
        s.checked(started);
        assert!(!s.due(started + S));
        assert!(!s.due(started + EVERY - S));
        assert!(s.due(started + EVERY));
        // Asleep for a weekend: due on waking, once.
        let woke = started + 5 * EVERY;
        assert!(s.due(woke));
        s.checked(woke);
        assert!(!s.due(woke + S));
    }

    #[test]
    fn a_clock_set_back_doesnt_stop_the_checks() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let mut s = Schedule::new(t0);
        s.checked(t0);
        assert!(s.due(t0 - 48 * EVERY));
    }
}
