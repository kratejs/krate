//! What the windows of Windows compute, without calling the system.

use std::time::{Duration, Instant};

use krate_native_platform::layout::Rect;

/// One step of a wheel in the messages of Windows.
const NOTCH: i32 = 120;
/// The lines a step scrolls unless the user chose otherwise.
const LINES: f64 = 3.0;
/// What browsers on Windows scroll for that, in the pixels of a page.
pub const STEP: f64 = 100.0;
/// The setting "one screen at a time".
const PAGE: u32 = u32::MAX;
/// A gesture of a touchpad pauses no longer than this.
const GESTURE: Duration = Duration::from_millis(400);

/// How far to scroll.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Turn {
    /// Steps of a wheel, which the page scrolls smoothly.
    Steps(f64),
    /// Pixels of the device, which it follows at once.
    Pixels(f64),
}

/// Tells wheels, which turn by whole steps, from touchpads.
#[derive(Debug, Default)]
pub struct Wheel {
    fine: Option<Instant>,
    /// Parts of a step a menu has not scrolled yet.
    rest: i32,
}

impl Wheel {
    /// `setting` is the number of lines or characters the user chose for a step,
    /// `screen` the length of the window and `scale` that of the display.
    pub fn turn(
        &mut self,
        delta: i32,
        setting: u32,
        screen: f64,
        scale: f64,
        now: Instant,
    ) -> Turn {
        let steps = f64::from(delta) / f64::from(NOTCH);
        let going = self
            .fine
            .is_some_and(|last| now.saturating_duration_since(last) < GESTURE);
        let fine = delta % NOTCH != 0 || going;
        self.fine = fine.then_some(now);
        if setting == PAGE {
            // A little of the last screen stays in sight.
            return Turn::Pixels(steps * screen * 0.9);
        }
        let steps = steps * f64::from(setting) / LINES;
        if fine {
            Turn::Pixels(steps * STEP * scale)
        } else {
            Turn::Steps(steps)
        }
    }

    /// Whole steps, for what scrolls only by those.
    pub fn whole(&mut self, delta: i32) -> i32 {
        self.rest += delta;
        let steps = self.rest / NOTCH;
        self.rest -= steps * NOTCH;
        steps
    }
}

/// The signed halves of `lParam`.
pub fn point(l: isize) -> (i32, i32) {
    (
        i32::from(l as u16 as i16),
        i32::from((l >> 16) as u16 as i16),
    )
}

/// The parts of a window that were not there before it grew.
pub fn grown(old: (i32, i32), new: (i32, i32)) -> Vec<Rect> {
    let right = Rect::new(old.0, 0, new.0 - old.0, new.1);
    let below = Rect::new(0, old.1, new.0.min(old.0), new.1 - old.1);
    let all = [right, below].into_iter();
    all.filter(|r| r.width > 0 && r.height > 0).collect()
}

pub fn cut(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    Rect::new(x, y, (right - x).max(0), (bottom - y).max(0))
}

/// Over the frame that the system extends into a window it blends by the upper
/// byte. The pixels in the first `rows` get one that covers, but those in the
/// `hole` show the buttons the system draws below.
pub fn cover(pixels: &mut [u32], width: i32, damage: &[Rect], rows: i32, hole: Option<Rect>) {
    let above = Rect::new(0, 0, width, rows);
    for part in damage {
        each(pixels, width, cut(*part, above), |px| *px |= 0xff00_0000);
        if let Some(hole) = hole {
            each(pixels, width, cut(*part, hole), |px| *px = 0);
        }
    }
}

fn each(pixels: &mut [u32], width: i32, r: Rect, change: impl Fn(&mut u32)) {
    for y in r.y..r.y + r.height {
        let at = (y * width + r.x) as usize;
        let row = pixels.get_mut(at..at + r.width as usize);
        row.into_iter().flatten().for_each(&change);
    }
}

/// How many bytes to have for pixels, when there are `have`. A window that is
/// being resized asks for a new number with each step, and one that got much
/// smaller gives memory back.
pub fn room(have: usize, need: usize) -> usize {
    const STEP: usize = 1 << 20;
    if need <= have && have <= need.saturating_mul(3).max(STEP) {
        return have;
    }
    (need + need / 4).next_multiple_of(STEP)
}

/// When to draw a window that asked for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Now,
    /// With the next picture of the display.
    Frame,
    At(Instant),
}

/// Nobody sees the window, but its page may wait for a frame.
const HIDDEN: Duration = Duration::from_millis(250);

pub fn next_paint(last: Option<Instant>, now: Instant, frame: Duration, seen: bool) -> Next {
    let Some(last) = last else { return Next::Now };
    let since = now.saturating_duration_since(last);
    if seen {
        if since >= frame {
            Next::Now
        } else {
            Next::Frame
        }
    } else if since >= HIDDEN {
        Next::Now
    } else {
        Next::At(last + HIDDEN)
    }
}

/// Extra sleep after `DwmFlush` when no display paced the call.
///
/// A real display can return in under 200 microseconds when asked right before
/// vblank, so only sleep when `DwmFlush` failed or two ticks would otherwise
/// arrive within half a refresh period.
pub fn clock_wait(
    done_ok: bool,
    took: Duration,
    since_last_tick: Option<Duration>,
    period: Duration,
) -> Option<Duration> {
    const TOO_FAST: Duration = Duration::from_micros(200);
    if !done_ok {
        let wait = since_last_tick.map_or_else(
            || period.saturating_sub(took),
            |since| period.saturating_sub(since),
        );
        return (!wait.is_zero()).then_some(wait);
    }
    if took < TOO_FAST
        && let Some(since) = since_last_tick
        && since < period / 2
    {
        let wait = period.saturating_sub(since);
        return (!wait.is_zero()).then_some(wait);
    }
    None
}

/// Total pixels covered by a list of damage rectangles.
pub fn damage_pixels(damage: &[Rect]) -> u64 {
    damage
        .iter()
        .map(|r| u64::try_from(r.width).unwrap_or(0) * u64::try_from(r.height).unwrap_or(0))
        .sum()
}

/// Pixels of the renderer, which are opaque, in the order of a bitmap of Windows.
pub fn bgra(rgba: &[u8], to: &mut [u8]) {
    for (from, to) in rgba.chunks_exact(4).zip(to.chunks_exact_mut(4)) {
        to.copy_from_slice(&[from[2], from[1], from[0], 0xff]);
    }
}

/// The pressure of a contact from 0 to 1. A screen that does not measure it
/// reports a half, as browsers do.
pub fn pressure(raw: u32, measured: bool) -> f32 {
    if measured {
        raw.min(1024) as f32 / 1024.0
    } else {
        0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheels_and_touchpads() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut wheel = Wheel::default();
        assert_eq!(wheel.turn(120, 3, 600.0, 2.0, at(0)), Turn::Steps(1.0));
        assert_eq!(wheel.turn(-240, 6, 600.0, 1.0, at(1)), Turn::Steps(-4.0));
        assert_eq!(wheel.turn(120, 0, 600.0, 1.0, at(2)), Turn::Steps(0.0));
        let page = Turn::Pixels(540.0);
        assert_eq!(wheel.turn(120, u32::MAX, 600.0, 1.0, at(3)), page);
        // A touchpad, and a whole step in the middle of its gesture.
        assert_eq!(wheel.turn(30, 3, 600.0, 2.0, at(4)), Turn::Pixels(50.0));
        assert_eq!(wheel.turn(120, 3, 600.0, 1.0, at(100)), Turn::Pixels(100.0));
        assert_eq!(wheel.turn(120, 3, 600.0, 1.0, at(900)), Turn::Steps(1.0));
        assert_eq!([50, 50, 50, -60].map(|d| wheel.whole(d)), [0, 0, 1, 0]);
        assert_eq!(wheel.whole(-240), -2);
    }

    #[test]
    fn positions_left_of_the_first_display() {
        let l = (0xfff0_u32 << 16 | 0xff38).cast_signed() as isize;
        assert_eq!(point(l), (-200, -16));
        assert_eq!(point(7 << 16 | 5), (5, 7));
    }

    #[test]
    fn a_window_grows() {
        let r = Rect::new;
        let both = [r(10, 0, 5, 30), r(0, 20, 10, 10)];
        assert_eq!(grown((10, 20), (15, 30)), both);
        assert_eq!(grown((10, 20), (8, 30)), [r(0, 20, 8, 10)]);
        assert!(grown((10, 20), (10, 20)).is_empty());
        assert!(grown((10, 20), (4, 4)).is_empty());
    }

    #[test]
    fn the_frame_in_the_window_is_covered() {
        let mut pixels = vec![1u32; 4 * 4];
        let hole = Rect::new(2, 0, 9, 1);
        let whole = [Rect::new(0, 0, 4, 4)];
        cover(&mut pixels, 4, &whole, 2, Some(hole));
        let covered = 0xff00_0001;
        assert_eq!(pixels[..4], [covered, covered, 0, 0]);
        assert_eq!(pixels[4..8], [covered; 4]);
        assert_eq!(pixels[8..], [1; 8]);
        // Only where something was drawn.
        let mut pixels = vec![1u32; 4 * 4];
        cover(&mut pixels, 4, &[Rect::new(1, 0, 1, 4)], 1, None);
        assert_eq!(pixels[..5], [1, covered, 1, 1, 1]);
    }

    #[test]
    fn memory_for_pixels() {
        const MB: usize = 1 << 20;
        let have = room(0, 4 * MB);
        assert_eq!(have, 5 * MB);
        assert_eq!(room(have, 5 * MB), have, "a few steps larger");
        assert_eq!(room(have, 2 * MB), have, "and smaller");
        assert!(room(have, MB) < have);
        assert_eq!(room(MB, 10), MB);
    }

    #[test]
    fn when_to_draw() {
        let now = Instant::now();
        let ago = |ms| Some(now.checked_sub(Duration::from_millis(ms)).expect("a time"));
        let frame = Duration::from_millis(16);
        assert_eq!(next_paint(None, now, frame, false), Next::Now);
        assert_eq!(next_paint(ago(20), now, frame, true), Next::Now);
        assert_eq!(next_paint(ago(3), now, frame, true), Next::Frame);
        assert_eq!(next_paint(ago(300), now, frame, false), Next::Now);
        let later = next_paint(ago(50), now, frame, false);
        assert_eq!(later, Next::At(now + Duration::from_millis(200)));
    }

    #[test]
    fn pixels_of_a_bitmap() {
        let mut to = [0; 8];
        super::bgra(&[1, 2, 3, 4, 5, 6, 7, 8], &mut to);
        assert_eq!(to, [3, 2, 1, 255, 7, 6, 5, 255]);
    }

    #[test]
    fn the_pressure_of_a_contact() {
        assert_eq!(super::pressure(512, true), 0.5);
        assert_eq!(super::pressure(2000, true), 1.0);
        assert_eq!(super::pressure(0, false), 0.5);
    }

    #[test]
    fn clock_wait_avoids_stalling_near_real_vblank() {
        let hz60 = Duration::from_micros(16_667);
        let hz100 = Duration::from_millis(10);
        // Normal blocking DwmFlush needs no extra sleep.
        assert_eq!(
            clock_wait(true, Duration::from_millis(8), Some(hz60), hz60),
            None
        );
        // Asking right before a real vblank returns quickly, after a full frame elapsed.
        assert_eq!(
            clock_wait(true, Duration::from_micros(50), None, hz60),
            None
        );
        assert_eq!(
            clock_wait(
                true,
                Duration::from_micros(50),
                Some(Duration::from_millis(16)),
                hz60
            ),
            None
        );
        // Without a display, back-to-back quick returns are paced to the refresh period.
        assert_eq!(
            clock_wait(
                true,
                Duration::from_micros(10),
                Some(Duration::from_millis(2)),
                hz60
            ),
            Some(hz60 - Duration::from_millis(2))
        );
        assert_eq!(
            clock_wait(
                true,
                Duration::from_micros(10),
                Some(Duration::from_millis(2)),
                hz100
            ),
            Some(Duration::from_millis(8))
        );
        // Failed DwmFlush sleeps only the remaining part of the period.
        assert_eq!(
            clock_wait(false, Duration::from_micros(5), None, hz100),
            Some(hz100 - Duration::from_micros(5))
        );
        assert_eq!(
            clock_wait(
                false,
                Duration::from_micros(5),
                Some(Duration::from_millis(3)),
                hz100
            ),
            Some(Duration::from_millis(7))
        );
        assert_eq!(
            clock_wait(
                false,
                Duration::from_micros(5),
                Some(Duration::from_millis(20)),
                hz100
            ),
            None
        );
    }

    #[test]
    fn damage_pixels_sums_positive_areas() {
        let r = Rect::new;
        assert_eq!(damage_pixels(&[]), 0);
        assert_eq!(damage_pixels(&[r(0, 0, 10, 20), r(5, 5, 3, 4)]), 212);
        assert_eq!(damage_pixels(&[r(0, 0, -4, 10), r(0, 0, 5, 0)]), 0);
    }
}
