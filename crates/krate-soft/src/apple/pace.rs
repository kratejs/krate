//! When a window is drawn. One that can be seen follows its display; the others
//! only go on, because their pages may wait for a frame.

use std::time::{Duration, Instant};

/// The time between two frames of a page that is only for pictures.
const OFFSCREEN: Duration = Duration::from_millis(16);
/// The same for a window nobody sees.
const HIDDEN: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// Nothing is to be drawn.
    Rest,
    /// With the next picture of the display.
    Display,
    At(Instant),
}

pub fn pace(wanted: bool, seen: bool, offscreen: bool, last: Option<Instant>) -> Pace {
    if !wanted {
        return Pace::Rest;
    }
    if seen && !offscreen {
        return Pace::Display;
    }
    let pause = if offscreen { OFFSCREEN } else { HIDDEN };
    Pace::At(last.map_or_else(Instant::now, |at| at + pause))
}

// Allow a regular display tick to paint. If the link stalls, an outstanding
// visible request may use the app timer. No request means no timer.
const MAX_WAIT: Duration = Duration::from_millis(24);

pub fn deadline(pace: Pace, requested: Option<Instant>, last: Option<Instant>) -> Option<Instant> {
    match pace {
        Pace::At(at) => Some(at),
        Pace::Rest => None,
        Pace::Display => {
            let requested = requested?;
            // For successive frames, budget from the start of the last one.
            // After a gap give the link a fresh chance to deliver a callback.
            let previous = last.filter(|at| requested.saturating_duration_since(*at) <= MAX_WAIT * 2);
            Some(previous.unwrap_or(requested) + MAX_WAIT)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pending_visible_paints_get_a_display_deadline() {
        let now = Instant::now();
        let request = Some(now + Duration::from_millis(14));
        let last = Some(now);
        assert_eq!(deadline(Pace::Rest, request, last), None);
        assert_eq!(deadline(Pace::Display, None, last), None);
        assert_eq!(deadline(Pace::Display, Some(now), None), Some(now + MAX_WAIT));
        assert_eq!(deadline(Pace::Display, request, last), Some(now + MAX_WAIT));
        let later = now + HIDDEN;
        assert_eq!(deadline(Pace::Display, Some(later), last), Some(later + MAX_WAIT));
        for at in [later, now + OFFSCREEN] {
            assert_eq!(deadline(Pace::At(at), request, last), Some(at));
        }
    }

    #[test]
    fn only_what_is_seen_follows_the_display() {
        let now = Instant::now();
        assert_eq!(pace(false, true, false, Some(now)), Pace::Rest);
        assert_eq!(pace(true, true, false, Some(now)), Pace::Display);
        assert_eq!(pace(true, false, false, Some(now)), Pace::At(now + HIDDEN));
        assert_eq!(pace(true, true, true, Some(now)), Pace::At(now + OFFSCREEN));
        assert!(matches!(pace(true, false, false, None), Pace::At(t) if t <= Instant::now()));
    }
}
