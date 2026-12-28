//! Krate patch: what several style threads write to one node. Upstream has these
//! in a `Cell`, where two children that flag their parent at the same time lose
//! one of the flags.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use selectors::matching::ElementSelectorFlags;

/// The flags that selector matching leaves on an element. They are only added.
pub struct SelectorFlags(AtomicUsize);

impl SelectorFlags {
    pub(crate) const fn new() -> Self {
        Self(AtomicUsize::new(0))
    }

    pub fn get(&self) -> ElementSelectorFlags {
        ElementSelectorFlags::from_bits_retain(self.0.load(Ordering::Relaxed))
    }

    pub(crate) fn insert(&self, flags: ElementSelectorFlags) {
        // Most of the time they are there already, and then the cache line
        // stays shared.
        if !self.get().contains(flags) {
            self.0.fetch_or(flags.bits(), Ordering::Relaxed);
        }
    }
}

/// A width and a height, or none.
pub struct SharedSize(AtomicU64);

impl SharedSize {
    /// Not a number: no size has it.
    const NONE: u64 = u64::MAX;

    pub(crate) const fn none() -> Self {
        Self(AtomicU64::new(Self::NONE))
    }

    pub(crate) fn get(&self) -> Option<(f32, f32)> {
        let bits = self.0.load(Ordering::Relaxed);
        let part = |shift: u32| f32::from_bits((bits >> shift) as u32);
        (bits != Self::NONE).then(|| (part(32), part(0)))
    }

    pub(crate) fn set(&self, size: Option<(f32, f32)>) {
        let bits = size.map_or(Self::NONE, |(w, h)| {
            u64::from(w.to_bits()) << 32 | u64::from(h.to_bits())
        });
        self.0.store(bits, Ordering::Relaxed);
    }
}
