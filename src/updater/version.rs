//! Which versions count as an update (semantic versions, https://semver.org).

use super::Channel;
pub use semver::Version;
use std::cmp::Ordering;

/// Whether `candidate` should be offered to someone on `current`. Never a downgrade or the same
/// version again (build metadata doesn't count); pre-releases only on the Beta channel.
pub fn is_update(channel: Channel, current: &Version, candidate: &Version) -> bool {
    candidate.cmp_precedence(current) == Ordering::Greater && (channel == Channel::Beta || candidate.pre.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered(channel: Channel, current: &str, candidate: &str) -> bool {
        is_update(channel, &Version::parse(current).unwrap(), &Version::parse(candidate).unwrap())
    }

    #[test]
    fn newer_versions_are_updates() {
        for (current, candidate) in [("1.0.0", "1.0.1"), ("1.0.9", "1.0.10"), ("1.9.0", "1.10.0"), ("1.9.9", "2.0.0"), ("0.8.4", "0.9.0")] {
            assert!(offered(Channel::Stable, current, candidate), "{current} -> {candidate}");
            assert!(!offered(Channel::Stable, candidate, current), "never back: {candidate} -> {current}");
        }
        assert!(!offered(Channel::Stable, "1.0.0", "1.0.0"));
        assert!(!offered(Channel::Stable, "1.0.0+a", "1.0.0+b"), "a rebuild of the same version");
    }

    #[test]
    fn pre_releases_are_for_beta() {
        assert!(offered(Channel::Beta, "1.0.0", "1.1.0-beta.1"));
        assert!(!offered(Channel::Stable, "1.0.0", "1.1.0-beta.1"));
        // Numbers in a pre-release compare as numbers, and the release comes after all of them.
        assert!(offered(Channel::Beta, "1.1.0-beta.2", "1.1.0-beta.10"));
        assert!(offered(Channel::Beta, "1.1.0-beta.10", "1.1.0"));
        // Back on Stable with a beta installed: the next stable release, not an older one.
        assert!(offered(Channel::Stable, "1.1.0-beta.1", "1.1.0"));
        assert!(!offered(Channel::Stable, "1.1.0-beta.1", "1.0.9"));
    }
}
