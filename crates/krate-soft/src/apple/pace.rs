//! When a window is drawn. One that can be seen follows its display; the others
//! only go on, because their pages may wait for a frame.

use std::cell::Cell;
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

/// A display callback either consumes one request and keeps the link running,
/// or pauses it. A callback already in flight must leave timer work pending.
pub fn take_display(wants: &Cell<bool>, seen: bool, offscreen: bool) -> bool {
    seen && !offscreen && wants.replace(false)
}

/// Use an otherwise idle display callback to run an overdue app timer.
/// Already requested pictures must not wait for more scripts.
pub fn due_before_pause(
    wants: bool,
    seen: bool,
    offscreen: bool,
    due: Option<Instant>,
    now: Instant,
) -> bool {
    !wants && seen && !offscreen && due.is_some_and(|at| at <= now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_idle_visible_tick_can_service_a_due_turn() {
        let now = Instant::now();
        let later = now + Duration::from_millis(1);
        assert!(!due_before_pause(false, true, false, None, now));
        assert!(!due_before_pause(false, true, false, Some(later), now));
        assert!(!due_before_pause(true, true, false, Some(now), now));
        assert!(!due_before_pause(false, false, false, Some(now), now));
        assert!(!due_before_pause(false, true, true, Some(now), now));
        assert!(due_before_pause(false, true, false, Some(now), now));
        assert!(due_before_pause(false, true, false, Some(now), later));
    }

    #[test]
    fn the_first_idle_callback_stops_the_link() {
        let wants = Cell::new(true);
        assert!(take_display(&wants, true, false));
        assert!(!wants.get());
        // A redraw before the next callback uses the running link.
        wants.set(true);
        assert!(take_display(&wants, true, false));
        assert!(!take_display(&wants, true, false));
        assert_eq!(pace(wants.get(), true, false, None), Pace::Rest);
    }

    #[test]
    fn a_late_display_callback_does_not_steal_a_timer_paint() {
        let now = Instant::now();
        for (seen, offscreen, wait) in [(false, false, HIDDEN), (true, true, OFFSCREEN)] {
            let wants = Cell::new(true);
            assert!(!take_display(&wants, seen, offscreen));
            assert_eq!(
                pace(wants.get(), seen, offscreen, Some(now)),
                Pace::At(now + wait)
            );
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
