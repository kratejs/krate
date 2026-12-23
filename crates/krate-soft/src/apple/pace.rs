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

#[cfg(test)]
mod tests {
    use super::*;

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
