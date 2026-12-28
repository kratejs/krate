//! Krate patch: the results of layout that a box keeps.
//!
//! As `taffy::Cache` 0.16.1 (MIT) decides what is found and what is replaced,
//! with the sizes in a list: that one has room for nine of them, 360 bytes, in
//! every box, and most boxes are never asked for a size.

use std::sync::atomic::{AtomicU16, Ordering};

use taffy::{
    AvailableSpace, CollapsibleMarginSet, LayoutInput, LayoutOutput, RequestedAxis, RunMode, Size,
    SizingMode,
};

/// The most sizes that are kept.
const SIZES: usize = 9;

/// What a result was made for: two `f32` in each number. Those of `parent` are never negative,
/// so that their signs hold the axes that were asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    space: u64,
    parent: u64,
    definite: (bool, bool),
}

const WIDTH_AXIS: u64 = 1 << 63;
const HEIGHT_AXIS: u64 = 1 << 31;
const AXES: u64 = WIDTH_AXIS | HEIGHT_AXIS;

fn pair(width: u32, height: u32) -> u64 {
    u64::from(width) << 32 | u64::from(height)
}

impl Key {
    fn new(input: &LayoutInput) -> Self {
        let space = |known: Option<f32>, space: AvailableSpace| match (known, space) {
            (Some(known), _) => known.to_bits(),
            (None, AvailableSpace::Definite(value)) => (-value).to_bits(),
            (None, AvailableSpace::MinContent) => f32::NEG_INFINITY.to_bits(),
            (None, AvailableSpace::MaxContent) => f32::INFINITY.to_bits(),
        };
        let (known, sizes, parent) = (
            input.known_dimensions,
            input.available_space,
            input.parent_size,
        );
        let axes = match input.axis {
            RequestedAxis::Horizontal => WIDTH_AXIS,
            RequestedAxis::Vertical => HEIGHT_AXIS,
            RequestedAxis::Both => AXES,
        };
        let side = |side: Option<f32>| side.unwrap_or(f32::INFINITY).to_bits();
        let definite = input.known_dimensions_are_definite;
        Self {
            space: pair(
                space(known.width, sizes.width),
                space(known.height, sizes.height),
            ),
            parent: pair(side(parent.width), side(parent.height)) & !AXES | axes,
            definite: (
                definite.width || known.width.is_none(),
                definite.height || known.height.is_none(),
            ),
        }
    }

    /// Whether a size made for `self` answers `asked`: heights of the parent do not matter, and a
    /// size made for one axis says nothing about the other.
    fn answers(&self, asked: &Self) -> bool {
        let width = |key: &Self| (key.parent & !AXES) >> 32;
        self.space == asked.space
            && self.definite == asked.definite
            && width(self) == width(asked)
            && (self.parent & AXES == AXES || self.parent & AXES == asked.parent & AXES)
    }
}

/// The inputs that are the same for all that a cache holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mode(bool, bool, bool);

impl Mode {
    fn new(input: &LayoutInput) -> Self {
        let margins = input.vertical_margins_are_collapsible;
        let inherent = matches!(input.sizing_mode, SizingMode::InherentSize);
        Self(inherent, margins.start, margins.end)
    }
}

/// The last layout of a box, and sizes it was asked for before.
#[derive(Debug)]
pub struct Cache {
    layout: Option<(Key, LayoutOutput)>,
    sizes: Vec<(Key, Size<f32>)>,
    /// Which sizes were used since `next` went past them. A lost write costs nothing.
    used: AtomicU16,
    /// The size to replace next.
    next: u8,
    mode: Mode,
}

impl Default for Cache {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for Cache {
    fn clone(&self) -> Self {
        Self {
            layout: self.layout.clone(),
            sizes: self.sizes.clone(),
            used: AtomicU16::new(self.used.load(Ordering::Relaxed)),
            next: self.next,
            mode: self.mode,
        }
    }
}

impl Cache {
    pub const fn new() -> Self {
        Self {
            layout: None,
            sizes: Vec::new(),
            used: AtomicU16::new(0),
            next: 0,
            mode: Mode(false, false, false),
        }
    }

    pub fn get(&self, input: &LayoutInput) -> Option<LayoutOutput> {
        if self.mode != Mode::new(input) {
            return None;
        }
        let key = Key::new(input);
        match input.run_mode {
            RunMode::PerformLayout => {
                let (_, output) = self.layout.as_ref().filter(|(of, _)| *of == key)?;
                Some(output.clone())
            }
            RunMode::ComputeSize => {
                let at = self.sizes.iter().position(|(of, _)| of.answers(&key))?;
                let used = self.used.load(Ordering::Relaxed);
                self.used.store(used | 1 << at, Ordering::Relaxed);
                Some(LayoutOutput::from_outer_size(self.sizes[at].1))
            }
            RunMode::PerformHiddenLayout => None,
        }
    }

    pub fn store(&mut self, input: &LayoutInput, output: LayoutOutput) {
        if input.run_mode == RunMode::PerformHiddenLayout {
            return;
        }
        let mode = Mode::new(input);
        if self.mode != mode {
            self.clear();
            self.mode = mode;
        }
        let key = Key::new(input);
        if input.run_mode == RunMode::PerformLayout {
            self.layout = Some((key, output));
            return;
        }
        // A size does not say how margins collapse.
        if output.margins_can_collapse_through
            || output.top_margin != CollapsibleMarginSet::ZERO
            || output.bottom_margin != CollapsibleMarginSet::ZERO
        {
            return;
        }
        let used = self.used.get_mut();
        if let Some(at) = self.sizes.iter().position(|(of, _)| *of == key) {
            self.sizes[at].1 = output.size;
            *used |= 1 << at;
            return;
        }
        while *used & 1 << self.next != 0 {
            *used &= !(1 << self.next);
            self.next = (self.next + 1) % SIZES as u8;
        }
        let at = self.next as usize;
        *used |= 1 << at;
        self.next = (self.next + 1) % SIZES as u8;
        if let Some(old) = self.sizes.get_mut(at) {
            *old = (key, output.size);
            return;
        }
        if self.sizes.len() == self.sizes.capacity() {
            let more = self.sizes.len().max(1).min(SIZES - self.sizes.len());
            self.sizes.reserve_exact(more);
        }
        self.sizes.push((key, output.size));
    }

    /// Forgets everything, and keeps the memory: it is mostly asked again at once.
    pub fn clear(&mut self) {
        self.layout = None;
        self.sizes.clear();
        *self.used.get_mut() = 0;
        self.next = 0;
    }
}
