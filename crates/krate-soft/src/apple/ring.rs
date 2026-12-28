//! Which of the pictures of a window is drawn into next, and what it lacks.
//!
//! The system may still show or read the last ones, so there are a few. Each holds
//! what was drawn when it was the newest, and misses what changed since.

use krate_native_platform::layout::Rect;

/// The most pictures: one is shown, one waits, and one is drawn.
const MOST: usize = 3;
/// With more rectangles than these all of it counts as missing.
const PIECES: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Use(usize),
    /// Another one has to be made, with this number.
    Make(usize),
    /// The system has all of them.
    Wait,
}

#[derive(Debug, Default)]
pub struct Ring {
    /// What each one misses.
    missing: Vec<Vec<Rect>>,
    newest: Option<usize>,
}

fn covers(outer: &Rect, inner: &Rect) -> bool {
    outer.x <= inner.x
        && outer.y <= inner.y
        && outer.x + outer.width >= inner.x + inner.width
        && outer.y + outer.height >= inner.y + inner.height
}

impl Ring {
    /// Whether there is a picture to go on from.
    pub fn is_lost(&self) -> bool {
        self.newest.is_none()
    }

    pub fn newest(&self) -> Option<usize> {
        self.newest
    }

    /// The one to draw into. The newest is never it: the system sees no change
    /// when it is given the same one again.
    pub fn next(&self, busy: impl Fn(usize) -> bool) -> Next {
        let all = 0..self.missing.len();
        let free = all.filter(|n| Some(*n) != self.newest && !busy(*n));
        // The one that misses least.
        match free.min_by_key(|n| self.missing[*n].len()) {
            Some(n) => Next::Use(n),
            None if self.missing.len() < MOST => Next::Make(self.missing.len()),
            None => Next::Wait,
        }
    }

    /// One more was made, with nothing in it.
    pub fn add(&mut self, whole: Rect) {
        self.missing.push(vec![whole]);
    }

    /// Forgets all but the newest one, which is the first then. The result is where
    /// it was.
    pub fn trim(&mut self) -> Option<usize> {
        let newest = self.newest?;
        self.missing = vec![Vec::new()];
        self.newest = Some(0);
        Some(newest)
    }

    /// What has to be copied into a picture from the newest one, when `damage` is
    /// drawn anew.
    pub fn repair(&self, to: usize, damage: &[Rect]) -> Vec<Rect> {
        let missing = self.missing[to].iter().copied();
        missing
            .filter(|m| !damage.iter().any(|d| covers(d, m)))
            .collect()
    }

    /// A picture is complete, and is the newest now.
    pub fn drawn(&mut self, which: usize, damage: &[Rect], whole: Rect) {
        for (n, missing) in self.missing.iter_mut().enumerate() {
            if n == which {
                missing.clear();
                continue;
            }
            for rect in damage {
                if !missing.iter().any(|m| covers(m, rect)) {
                    missing.retain(|m| !covers(rect, m));
                    missing.push(*rect);
                }
            }
            if missing.len() > PIECES {
                *missing = vec![whole];
            }
        }
        self.newest = Some(which);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: Rect = Rect {
        x: 0,
        y: 0,
        width: 40,
        height: 30,
    };

    /// Draws random rectangles the way a window does, into pictures that are only
    /// changed where the ring says, and compares each with all of it drawn.
    #[test]
    fn every_picture_is_complete() {
        let mut state = 7u32;
        let mut random = move |below: i32| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            ((state >> 16) as i32) % below
        };
        let fill = |to: &mut Vec<i32>, r: Rect, value: &dyn Fn(usize) -> i32| {
            for y in r.y..r.y + r.height {
                for x in r.x..r.x + r.width {
                    let at = (y * WHOLE.width + x) as usize;
                    to[at] = value(at);
                }
            }
        };
        let mut ring = Ring::default();
        let mut pictures: Vec<Vec<i32>> = Vec::new();
        let mut truth = vec![0; 1200];
        let mut busy = [false; MOST];
        let mut waited = 0;
        for step in 1..3000 {
            if random(200) == 0 {
                // The window was hidden.
                let left = ring.trim().map(|n| pictures.swap_remove(n));
                pictures = left.into_iter().collect();
            }
            busy.iter_mut().for_each(|b| *b = random(3) == 0);
            let at = match ring.next(|n| busy[n]) {
                Next::Use(n) => n,
                Next::Make(n) => {
                    assert_eq!(n, pictures.len());
                    pictures.push(vec![-1; 1200]);
                    ring.add(WHOLE);
                    n
                }
                Next::Wait => {
                    waited += 1;
                    continue;
                }
            };
            assert_ne!(Some(at), ring.newest());
            let mut damage = Vec::new();
            for _ in 0..=random(3) {
                let (x, y) = (random(40), random(30));
                damage.push(Rect::new(x, y, 1 + random(40 - x), 1 + random(30 - y)));
            }
            if ring.is_lost() {
                damage = vec![WHOLE];
            }
            if let Some(from) = ring.newest() {
                let from = pictures[from].clone();
                for rect in ring.repair(at, &damage) {
                    fill(&mut pictures[at], rect, &|n| from[n]);
                }
            }
            for rect in &damage {
                fill(&mut pictures[at], *rect, &|_| step);
                fill(&mut truth, *rect, &|_| step);
            }
            ring.drawn(at, &damage, WHOLE);
            assert!(pictures[at] == truth, "step {step}");
        }
        assert!(waited > 0);
    }

    #[test]
    fn what_is_drawn_anyway_is_not_copied() {
        let mut ring = Ring::default();
        let (a, b) = (Rect::new(0, 0, 10, 10), Rect::new(20, 20, 5, 5));
        for n in 0..2 {
            assert_eq!(ring.next(|_| false), Next::Make(n));
            ring.add(WHOLE);
            ring.drawn(n, &[WHOLE], WHOLE);
        }
        ring.drawn(0, &[a, b], WHOLE);
        assert_eq!(ring.next(|_| false), Next::Use(1));
        assert_eq!(ring.repair(1, &[a]), [b]);
        assert!(ring.repair(1, &[WHOLE]).is_empty());
    }
}
