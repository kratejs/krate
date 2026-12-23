//! Krate patch: counts of the work the engine did, for tests that a change
//! costs what it changes and not the size of the document. Times would depend on
//! the machine.

use std::sync::atomic::{AtomicU64, Ordering};

/// One count. The document is worked on by one thread at a time where these are
/// used, so that adding needs no locked instruction.
#[derive(Debug, Default)]
pub struct Count(AtomicU64);

impl Count {
    pub(crate) fn add(&self, n: u64) {
        self.0.store(self.get() + n, Ordering::Relaxed);
    }

    pub fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// Counts since the document was made.
#[derive(Debug, Default)]
pub struct Work {
    /// Boxes whose layout was rounded.
    pub rounded: Count,
    /// Boxes a hit test looked at.
    pub hit_tested: Count,
    /// Boxes the painter looked at.
    pub painted: Count,
    /// Children whose places were noted (see `layout::paint_index`).
    pub indexed: Count,
    /// Nodes looked at to find the sticky boxes.
    pub sticky: Count,
    /// Nodes looked at to find the place of one among its siblings.
    pub siblings: Count,
}

impl Work {
    /// The painter is a crate of its own.
    pub fn count_painted(&self) {
        self.painted.add(1);
    }
}
