//! Wheels, trackpads and pinches.

use krate_doc::{Swipe, SwipePhase, SwipeSource};

/// How many points a step of a wheel moves a page, as in WebKit. The system has
/// made the steps larger already when the wheel turns fast.
const STEP: f64 = 40.0;

// Bits of `NSEventPhase`.
const BEGAN: u64 = 1;
const STATIONARY: u64 = 2;
const CHANGED: u64 = 4;
const ENDED: u64 = 8;
const CANCELLED: u64 = 16;
const MAY_BEGIN: u64 = 32;

/// What a scroll event of AppKit says, whose distances tell how the content moves.
/// `None` when nothing has happened yet.
pub fn scroll(
    (dx, dy): (f64, f64),
    precise: bool,
    (phase, momentum): (u64, u64),
    scale: f64,
) -> Option<Swipe> {
    let by = if precise { scale } else { STEP * scale };
    // No negative zero, which a page would see.
    let (dx, dy) = (0.0 - dx * by, 0.0 - dy * by);
    let (now, source) = match (phase, momentum) {
        (0, 0) => (CHANGED, SwipeSource::Wheel),
        (phase, 0) => (phase, SwipeSource::Fingers),
        (_, momentum) => (momentum, SwipeSource::Momentum),
    };
    let phase = match now {
        // The fingers rest and may do anything.
        n if n & MAY_BEGIN != 0 => return None,
        n if n & BEGAN != 0 => SwipePhase::Began,
        n if n & CANCELLED != 0 => SwipePhase::Cancelled,
        n if n & ENDED != 0 => SwipePhase::Ended,
        n if n & (CHANGED | STATIONARY) != 0 => SwipePhase::Moved,
        _ => return None,
    };
    let still = dx == 0.0 && dy == 0.0;
    let swipe = Swipe {
        dx,
        dy,
        source,
        phase,
    };
    (!still || phase != SwipePhase::Moved).then_some(swipe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swipe_has_a_beginning_and_a_glide() {
        let of = |by, phase, momentum| scroll(by, true, (phase, momentum), 2.0);
        let swipe = |dx, dy, phase, momentum| {
            let source = if momentum {
                SwipeSource::Momentum
            } else {
                SwipeSource::Fingers
            };
            Some(Swipe {
                dx,
                dy,
                source,
                phase,
            })
        };
        assert_eq!(of((0.0, 0.0), MAY_BEGIN, 0), None);
        assert_eq!(
            of((0.0, -3.0), BEGAN, 0),
            swipe(0.0, 6.0, SwipePhase::Began, false)
        );
        assert_eq!(
            of((1.5, -9.0), CHANGED, 0),
            swipe(-3.0, 18.0, SwipePhase::Moved, false)
        );
        assert_eq!(
            of((0.0, 0.0), ENDED, 0),
            swipe(0.0, 0.0, SwipePhase::Ended, false)
        );
        assert_eq!(
            of((0.0, -8.0), 0, BEGAN),
            swipe(0.0, 16.0, SwipePhase::Began, true)
        );
        assert_eq!(
            of((0.0, 0.0), 0, ENDED),
            swipe(0.0, 0.0, SwipePhase::Ended, true)
        );
        assert_eq!(
            of((0.0, 0.0), CANCELLED, 0),
            swipe(0.0, 0.0, SwipePhase::Cancelled, false)
        );
    }

    #[test]
    fn a_wheel_moves_by_steps() {
        let of = |by, precise| {
            let swipe = scroll(by, precise, (0, 0), 2.0)?;
            assert_eq!(swipe.source, SwipeSource::Wheel);
            Some((swipe.dx, swipe.dy))
        };
        assert_eq!(of((0.0, -1.0), false), Some((0.0, 80.0)));
        // A mouse whose driver counts in points.
        assert_eq!(of((0.0, 4.0), true), Some((0.0, -8.0)));
        assert_eq!(of((0.0, 0.0), false), None);
    }
}
