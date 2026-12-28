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

    /// From one of several threads that count at once.
    pub(crate) fn add_shared(&self, n: u64) {
        self.0.fetch_add(n, Ordering::Relaxed);
    }

    pub fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// Counts since the document was made.
#[derive(Debug, Default)]
pub struct Work {
    /// Times the document was resolved.
    pub resolved: Count,
    /// Elements whose style was looked at by a traversal.
    pub styled: Count,
    /// Runs of the layout algorithm of a box, to measure it or to place what is in it.
    pub laid_out: Count,
    /// Inline contexts whose text was shaped.
    pub shaped: Count,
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
    /// Nodes whose text was read for the caret or a selection.
    pub read: Count,
}

impl Work {
    /// Every count with its name.
    pub fn all(&self) -> [(&'static str, u64); 10] {
        [
            ("styled", self.styled.get()),
            ("laid_out", self.laid_out.get()),
            ("shaped", self.shaped.get()),
            ("rounded", self.rounded.get()),
            ("hit_tested", self.hit_tested.get()),
            ("painted", self.painted.get()),
            ("indexed", self.indexed.get()),
            ("sticky", self.sticky.get()),
            ("siblings", self.siblings.get()),
            ("read", self.read.get()),
        ]
    }

    /// The painter is a crate of its own.
    pub fn count_painted(&self) {
        self.painted.add(1);
    }

    /// So is the editor.
    pub fn count_read(&self) {
        self.read.add(1);
    }
}
