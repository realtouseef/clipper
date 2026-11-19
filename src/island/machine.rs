//! The island's states and how events move between them, plus the content choreography
//! (what's drawn inside the shape while it morphs). Pure; `now` is the island's clock in
//! seconds.
//!
//! Any event is accepted in any state, including mid-animation: the springs carry the shape
//! from wherever it is to the new state's shape.

use super::layout::{self, COMPACT, COUNTDOWN, PROMPTER_H, SAVED};
use super::spring::MotionConfig;

/// How long "Saved" shows before the island leaves.
pub const SAVED_SECS: f64 = 1.2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Hidden,
    /// Counting down to the recording (`secs` from `at`); holds on 1 until capture is live.
    Countdown { at: f64, secs: u8 },
    /// Recording dot, time and mic level.
    Compact,
    /// The script.
    Teleprompter,
    /// Recording paused. `expanded`: shown as the teleprompter (dimmed) rather than the pill.
    Paused { expanded: bool },
    /// Recording stopped at `at`: "Saved", then hidden.
    Ended { at: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Recording requested: count down `secs` (0 skips the countdown).
    Start { secs: u8 },
    /// Capture is live.
    Go,
    Pause,
    Resume,
    Expand,
    Collapse,
    Toggle,
    /// Recording stopped (or cancelled while starting).
    Stop,
    Hide,
    /// The settings preview opened.
    Preview,
}

/// The state after `event`. `script`: a script is loaded (otherwise the pill is the only
/// shape; expanding does nothing).
pub fn next(state: State, event: Event, script: bool, now: f64) -> State {
    use State::*;
    let open = |expanded: bool| if expanded && script { Teleprompter } else { Compact };
    match (state, event) {
        (_, Event::Start { secs }) => Countdown { at: now, secs },
        (_, Event::Preview) => open(true),
        (_, Event::Hide) => Hidden,
        (Countdown { .. }, Event::Go) => open(true),
        (Countdown { .. } | Hidden, Event::Stop) => Hidden,
        (Ended { at }, Event::Stop) => Ended { at },
        (_, Event::Stop) => Ended { at: now },
        (Compact, Event::Pause) => Paused { expanded: false },
        (Teleprompter, Event::Pause) => Paused { expanded: true },
        (Paused { expanded }, Event::Resume) => open(expanded),
        (Compact, Event::Expand | Event::Toggle) if script => Teleprompter,
        (Teleprompter, Event::Collapse | Event::Toggle) => Compact,
        (Paused { expanded: false }, Event::Expand | Event::Toggle) if script => Paused { expanded: true },
        (Paused { expanded: true }, Event::Collapse | Event::Toggle) => Paused { expanded: false },
        (s, _) => s,
    }
}

/// An event due by time alone (the end of "Saved").
pub fn due(state: State, now: f64) -> Option<Event> {
    match state {
        State::Ended { at } if now - at >= SAVED_SECS => Some(Event::Hide),
        _ => None,
    }
}

/// The countdown digit to show (3, 2, 1), holding on 1 until capture is live.
pub fn countdown_digit(state: State, now: f64) -> Option<u8> {
    match state {
        State::Countdown { at, secs } => {
            let left = (secs as f64 - (now - at)).ceil();
            Some(left.clamp(1.0, secs.max(1) as f64) as u8)
        }
        _ => None,
    }
}

/// What's drawn inside the shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    None,
    Countdown,
    Compact,
    /// Script and controls (`paused` dims the text).
    Prompter,
    Saved,
}

pub fn face(state: State) -> Face {
    match state {
        State::Hidden => Face::None,
        State::Countdown { .. } => Face::Countdown,
        State::Compact | State::Paused { expanded: false } => Face::Compact,
        State::Teleprompter | State::Paused { expanded: true } => Face::Prompter,
        State::Ended { .. } => Face::Saved,
    }
}

/// The shape (width, height) for a face. `width` is the teleprompter width setting.
pub fn shape(face: Face, width: f64) -> (f64, f64) {
    match face {
        Face::None => (0.0, 0.0),
        Face::Countdown => COUNTDOWN,
        Face::Compact => COMPACT,
        Face::Prompter => (width.clamp(layout::WIDTH_MIN, layout::WIDTH_MAX), PROMPTER_H),
        Face::Saved => SAVED,
    }
}

/// The choreography for one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beat {
    /// The content to draw now.
    pub shown: Face,
    /// The face whose shape the springs head for.
    pub shape: Face,
    /// Where content opacity heads.
    pub opacity: f64,
}

/// Content fades in only once the width is within reach of its target, and fades out
/// before the shape shrinks; a growing shape starts at once.
///
/// `shown`: the content drawn so far; `wanted`: the state's face; `opacity` and `width`: the
/// current content opacity and shape width.
pub fn choreograph(shown: Face, wanted: Face, opacity: f64, width: f64, prompter_w: f64, cfg: &MotionConfig) -> Beat {
    let area = |f: Face| {
        let (w, h) = shape(f, prompter_w);
        w * h
    };
    let shown = if shown != wanted && (opacity <= cfg.swap_below || shown == Face::None) { wanted } else { shown };
    if shown != wanted {
        // Fade the old content out first; grow at once, but hold the shape while shrinking.
        let hold = area(wanted) < area(shown);
        return Beat { shown, shape: if hold { shown } else { wanted }, opacity: 0.0 };
    }
    let target = shape(wanted, prompter_w).0;
    let near = if target <= 0.0 || width <= 0.0 { 0.0 } else { width.min(target) / width.max(target) };
    let visible = wanted != Face::None && near >= cfg.reveal_at;
    Beat { shown, shape: wanted, opacity: if visible { 1.0 } else { 0.0 } }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::island::spring::MOTION;
    use Event::*;
    use State::*;

    fn run(events: &[Event], script: bool) -> State {
        events.iter().fold(Hidden, |s, &e| next(s, e, script, 0.0))
    }

    #[test]
    fn recording_flow() {
        assert_eq!(run(&[Start { secs: 3 }], true), Countdown { at: 0.0, secs: 3 });
        assert_eq!(run(&[Start { secs: 3 }, Go], true), Teleprompter);
        assert_eq!(run(&[Start { secs: 3 }, Go, Pause], true), Paused { expanded: true });
        assert_eq!(run(&[Start { secs: 3 }, Go, Pause, Resume], true), Teleprompter);
        assert_eq!(run(&[Start { secs: 3 }, Go, Collapse, Pause, Resume], true), Compact);
        assert_eq!(run(&[Start { secs: 3 }, Go, Stop], true), Ended { at: 0.0 });
        assert_eq!(run(&[Start { secs: 3 }, Go, Stop, Hide], true), Hidden);
    }

    #[test]
    fn without_a_script_only_the_pill() {
        assert_eq!(run(&[Start { secs: 0 }, Go], false), Compact);
        assert_eq!(run(&[Start { secs: 0 }, Go, Expand], false), Compact);
        assert_eq!(run(&[Start { secs: 0 }, Go, Toggle], false), Compact);
        assert_eq!(run(&[Start { secs: 0 }, Go, Pause, Expand], false), Paused { expanded: false });
        assert_eq!(run(&[Preview], false), Compact);
    }

    #[test]
    fn expand_and_collapse() {
        let s = run(&[Start { secs: 3 }, Go], true);
        assert_eq!(next(s, Collapse, true, 0.0), Compact);
        assert_eq!(next(Compact, Toggle, true, 0.0), Teleprompter);
        assert_eq!(next(Teleprompter, Toggle, true, 0.0), Compact);
        assert_eq!(next(Paused { expanded: true }, Toggle, true, 0.0), Paused { expanded: false });
        assert_eq!(next(Paused { expanded: false }, Expand, true, 0.0), Paused { expanded: true });
    }

    #[test]
    fn interruptions_from_any_state() {
        let all = [
            Hidden,
            Countdown { at: 0.0, secs: 3 },
            Compact,
            Teleprompter,
            Paused { expanded: true },
            Paused { expanded: false },
            Ended { at: 0.0 },
        ];
        for s in all {
            // Stop mid-countdown cancels; elsewhere it ends.
            let stopped = next(s, Stop, true, 5.0);
            match s {
                Hidden | Countdown { .. } => assert_eq!(stopped, Hidden, "{s:?}"),
                Ended { at } => assert_eq!(stopped, Ended { at }, "{s:?}: a second stop keeps the timer"),
                _ => assert_eq!(stopped, Ended { at: 5.0 }, "{s:?}"),
            }
            // A new recording can start from anywhere, even while "Saved" shows.
            assert_eq!(next(s, Start { secs: 5 }, true, 1.0), Countdown { at: 1.0, secs: 5 });
            assert_eq!(next(s, Hide, true, 1.0), Hidden);
            // Unrelated events leave the state alone.
            if !matches!(s, Countdown { .. }) {
                assert_eq!(next(s, Go, true, 0.0), s, "{s:?}");
            }
        }
        // Pause mid-countdown waits for capture.
        assert_eq!(next(Countdown { at: 0.0, secs: 3 }, Pause, true, 1.0), Countdown { at: 0.0, secs: 3 });
    }

    #[test]
    fn saved_then_hidden() {
        let s = Ended { at: 10.0 };
        assert_eq!(due(s, 10.5), None);
        assert_eq!(due(s, 11.21), Some(Hide));
        assert_eq!(due(Teleprompter, 99.0), None);
    }

    #[test]
    fn countdown_digits() {
        let s = Countdown { at: 2.0, secs: 3 };
        assert_eq!(countdown_digit(s, 2.0), Some(3));
        assert_eq!(countdown_digit(s, 3.2), Some(2));
        assert_eq!(countdown_digit(s, 4.5), Some(1));
        assert_eq!(countdown_digit(s, 9.0), Some(1), "holds on 1 until capture is live");
        assert_eq!(countdown_digit(Compact, 0.0), None);
    }

    #[test]
    fn content_waits_for_width_when_growing() {
        // Compact -> teleprompter: the shape grows at once while the pill content fades out.
        let b = choreograph(Face::Compact, Face::Prompter, 1.0, 148.0, 560.0, &MOTION);
        assert_eq!(b, Beat { shown: Face::Compact, shape: Face::Prompter, opacity: 0.0 });
        // Faded out: the script swaps in but stays hidden until the width is at 60 %.
        let b = choreograph(Face::Compact, Face::Prompter, 0.01, 200.0, 560.0, &MOTION);
        assert_eq!(b, Beat { shown: Face::Prompter, shape: Face::Prompter, opacity: 0.0 });
        let b = choreograph(Face::Prompter, Face::Prompter, 0.0, 0.62 * 560.0, 560.0, &MOTION);
        assert_eq!(b.opacity, 1.0);
    }

    #[test]
    fn content_fades_out_before_shrinking() {
        // Teleprompter -> compact: hold the big shape until the script has faded.
        let b = choreograph(Face::Prompter, Face::Compact, 0.8, 560.0, 560.0, &MOTION);
        assert_eq!(b, Beat { shown: Face::Prompter, shape: Face::Prompter, opacity: 0.0 });
        let b = choreograph(Face::Prompter, Face::Compact, 0.02, 560.0, 560.0, &MOTION);
        assert_eq!(b.shape, Face::Compact);
        assert_eq!(b.shown, Face::Compact);
        // Then the pill content shows as the shape closes in.
        assert_eq!(choreograph(Face::Compact, Face::Compact, 0.0, 400.0, 560.0, &MOTION).opacity, 0.0);
        assert_eq!(choreograph(Face::Compact, Face::Compact, 0.0, 200.0, 560.0, &MOTION).opacity, 1.0);
    }

    #[test]
    fn hidden_has_no_content() {
        let b = choreograph(Face::Saved, Face::None, 0.0, 112.0, 560.0, &MOTION);
        assert_eq!(b, Beat { shown: Face::None, shape: Face::None, opacity: 0.0 });
        // Nothing drawn yet: the first content swaps in at once.
        let b = choreograph(Face::None, Face::Countdown, 0.0, 148.0, 560.0, &MOTION);
        assert_eq!(b.shown, Face::Countdown);
    }
}
