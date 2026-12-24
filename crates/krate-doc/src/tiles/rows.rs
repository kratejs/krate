//! The pixels of a tile, as runs of its rows.
//!
//! Most of a page is one colour, and many rows are the row above them. A tile of
//! text takes a fraction of its pixels, and copying it to a window reads as little.
//! An opaque tile gets them when it is shown for a while: what moves is another
//! tile with every picture, and finding the runs would be all they are for.

use std::cell::RefCell;

use fearless_simd::{Level, Simd, dispatch};

use super::Coverage;

/// The low two bits of a token say what the others count.
const CLEAR: u32 = 0;
/// One colour, which follows.
const FILL: u32 = 1;
/// Opaque pixels, which follow.
const COPY: u32 = 2;
/// Pixels with alpha, which follow.
const MIX: u32 = 3;
/// Shorter runs of one colour stay among the pixels around them.
const RUN: usize = 16;

thread_local! {
    /// Where the tokens of a tile are written, which nobody knows the number of.
    static TOKENS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

/// Premultiplied `0xAARRGGBB` pixels.
pub(super) struct Rows {
    width: usize,
    /// Where the tokens of each row begin: rows that are the same share them.
    at: Box<[u32]>,
    tokens: Box<[u32]>,
}

/// How many pixels from the start of `row` have its first colour.
#[inline(always)]
fn run(row: &[u32]) -> usize {
    let first = row[0];
    if row.get(1) != Some(&first) {
        return 1;
    }
    let blocks = row.as_chunks::<8>().0;
    let same = blocks.iter().take_while(|b| **b == [first; 8]).count() * 8;
    same + row[same..].iter().take_while(|px| **px == first).count()
}

#[inline(always)]
fn put(tokens: &mut Vec<u32>, pixels: &[u32]) {
    if !pixels.is_empty() {
        let opaque = pixels.iter().fold(u32::MAX, |all, px| all & px) >> 24 == 255;
        let kind = if opaque { COPY } else { MIX };
        tokens.push((pixels.len() as u32) << 2 | kind);
        tokens.extend_from_slice(pixels);
    }
}

#[inline(always)]
fn pack(tokens: &mut Vec<u32>, row: &[u32]) {
    let (mut at, mut from) = (0, 0);
    while at < row.len() {
        let same = run(&row[at..]);
        if same < RUN && same < row.len() {
            at += same;
            continue;
        }
        put(tokens, &row[from..at]);
        if row[at] == 0 {
            tokens.push((same as u32) << 2 | CLEAR);
        } else {
            tokens.extend([(same as u32) << 2 | FILL, row[at]]);
        }
        at += same;
        from = at;
    }
    put(tokens, &row[from..]);
}

/// Packs all rows. `S` says which instructions the compiler may use for the loops.
#[inline(always)]
fn pack_all<S: Simd>(_: S, pixels: &[u32], width: usize, at: &mut Vec<u32>, tokens: &mut Vec<u32>) {
    let mut before: &[u32] = &[];
    for row in pixels.chunks_exact(width) {
        if row == before {
            at.extend(at.last().copied());
            continue;
        }
        at.push(tokens.len() as u32);
        pack(tokens, row);
        before = row;
    }
}

/// What a tile holds.
pub(super) enum Pixels {
    /// Those of a new opaque tile.
    Fresh(Vec<u32>),
    Rows(Rows),
}

impl Pixels {
    /// Finds the runs. The memory of the pixels, when there were any.
    pub fn pack(&mut self, width: usize) -> Option<Vec<u32>> {
        let Self::Fresh(pixels) = self else {
            return None;
        };
        let rows = Rows::new(pixels, width);
        match std::mem::replace(self, Self::Rows(rows)) {
            Self::Fresh(pixels) => Some(pixels),
            Self::Rows(_) => None,
        }
    }

    pub fn all(&self) -> Vec<u32> {
        match self {
            Self::Fresh(pixels) => pixels.clone(),
            Self::Rows(rows) => rows.pixels(),
        }
    }

    pub fn coverage(&self) -> Coverage {
        match self {
            Self::Fresh(_) => Coverage::Opaque,
            Self::Rows(rows) => rows.coverage(),
        }
    }

    pub fn bytes(&self) -> usize {
        match self {
            Self::Fresh(pixels) => 4 * pixels.len(),
            Self::Rows(rows) => rows.bytes(),
        }
    }

    /// The same with other pixels in the rectangle at `x`, `y`, which is `part` wide.
    /// `memory` is for the pixels of a tile that is fresh.
    pub fn with(
        &self,
        width: usize,
        (x, y): (usize, usize),
        part: usize,
        pixels: &[u32],
        mut memory: Vec<u32>,
    ) -> Self {
        let from = match self {
            Self::Fresh(from) => from,
            Self::Rows(rows) => return Self::Rows(rows.with((x, y), part, pixels)),
        };
        memory.clear();
        memory.extend_from_slice(from);
        for (row, new) in pixels.chunks_exact(part.max(1)).enumerate() {
            let at = (y + row) * width + x;
            memory[at..at + part].copy_from_slice(new);
        }
        Self::Fresh(memory)
    }
}

impl Rows {
    pub fn new(pixels: &[u32], width: usize) -> Self {
        TOKENS.with_borrow_mut(|tokens| {
            tokens.clear();
            let mut at = Vec::with_capacity(pixels.len() / width.max(1));
            let width = width.max(1);
            dispatch!(Level::new(), simd => pack_all(simd, pixels, width, &mut at, tokens));
            Self::of(width, at, tokens)
        })
    }

    fn of(width: usize, at: Vec<u32>, tokens: &[u32]) -> Self {
        Self {
            width,
            at: at.into(),
            tokens: tokens.into(),
        }
    }

    /// Calls `each` with the kind, the place, the length and what follows of the
    /// runs of a row.
    #[inline(always)]
    fn walk(&self, row: usize, mut each: impl FnMut(u32, usize, usize, &[u32])) {
        let mut rest = &self.tokens[self.at[row] as usize..];
        let mut x = 0;
        while x < self.width {
            let (kind, n) = (rest[0] & 3, (rest[0] >> 2) as usize);
            let size = match kind {
                CLEAR => 0,
                FILL => 1,
                _ => n,
            };
            each(kind, x, n, &rest[1..=size]);
            rest = &rest[1 + size..];
            x += n;
        }
    }

    /// Puts the pixels of a row from `x` on over those of `out`. `over` mixes one
    /// with what is under it.
    #[inline(always)]
    pub fn draw(&self, row: usize, x: usize, out: &mut [u32], over: impl Fn(u32, u32) -> u32) {
        let end = x + out.len();
        self.walk(row, |kind, at, n, what| {
            let (from, to) = (at.max(x), (at + n).min(end));
            if from >= to || kind == CLEAR {
                return;
            }
            let out = &mut out[from - x..to - x];
            match (kind, what) {
                (FILL, [color]) if color >> 24 == 255 => out.fill(*color),
                (FILL, [color]) => out.iter_mut().for_each(|px| *px = over(*px, *color)),
                (COPY, _) => out.copy_from_slice(&what[from - at..to - at]),
                _ => {
                    for (px, new) in out.iter_mut().zip(&what[from - at..to - at]) {
                        *px = over(*px, *new);
                    }
                }
            }
        });
    }

    /// The pixels of a row as they are.
    fn read(&self, row: usize, out: &mut [u32]) {
        out.fill(0);
        self.draw(row, 0, out, |_, new| new);
    }

    pub fn pixels(&self) -> Vec<u32> {
        let mut out = vec![0; self.width * self.at.len()];
        for (row, out) in out.chunks_exact_mut(self.width.max(1)).enumerate() {
            self.read(row, out);
        }
        out
    }

    /// The same with other pixels in the rectangle at `x`, `y`, which is `width` wide.
    pub fn with(&self, (x, y): (usize, usize), width: usize, pixels: &[u32]) -> Self {
        let height = pixels.len() / width.max(1);
        TOKENS.with_borrow_mut(|tokens| {
            tokens.clear();
            self.with_in(tokens, (x, y), (width, height), pixels)
        })
    }

    fn with_in(
        &self,
        tokens: &mut Vec<u32>,
        (x, y): (usize, usize),
        (width, height): (usize, usize),
        pixels: &[u32],
    ) -> Self {
        let mut at: Vec<u32> = Vec::with_capacity(self.at.len());
        let mut line = vec![0; self.width];
        for row in 0..self.at.len() {
            if (y..y + height).contains(&row) {
                self.read(row, &mut line);
                let from = (row - y) * width;
                line[x..x + width].copy_from_slice(&pixels[from..from + width]);
                at.push(tokens.len() as u32);
                pack(tokens, &line);
                continue;
            }
            let start = self.at[row];
            // The row above has the same tokens, and was copied with them.
            if row > 0 && start == self.at[row - 1] && row != y + height {
                at.extend(at.last().copied());
                continue;
            }
            let end = self.at[row..].iter().find(|next| **next != start);
            let end = end.map_or(self.tokens.len(), |end| *end as usize);
            at.push(tokens.len() as u32);
            tokens.extend_from_slice(&self.tokens[start as usize..end]);
        }
        Self::of(self.width, at, tokens)
    }

    pub fn coverage(&self) -> Coverage {
        let (mut clear, mut opaque) = (true, true);
        for row in 0..self.at.len() {
            if row > 0 && self.at[row] == self.at[row - 1] {
                continue;
            }
            self.walk(row, |kind, _, _, what| {
                clear &= kind == CLEAR;
                opaque &= kind == COPY || (kind == FILL && what[0] >> 24 == 255);
            });
        }
        match (clear, opaque) {
            (true, _) => Coverage::Clear,
            (_, true) => Coverage::Opaque,
            _ => Coverage::Mixed,
        }
    }

    pub fn bytes(&self) -> usize {
        4 * (self.at.len() + self.tokens.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Noise(u32);

    impl Noise {
        fn next(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            self.0 >> 8 ^ self.0 << 24
        }

        /// Flat parts of all lengths, clear ones, single pixels, and rows that repeat.
        fn picture(&mut self, width: usize, height: usize) -> Vec<u32> {
            let mut out: Vec<u32> = Vec::new();
            while out.len() < width * height {
                if out.len() >= width && self.next().is_multiple_of(3) {
                    out.extend_from_within(out.len() - width..);
                }
                let row = out.len() + width;
                while out.len() < row {
                    let (n, color) = (self.next() as usize % 40, self.next());
                    match color % 4 {
                        0 => out.extend((0..n).map(|_| self.next())),
                        1 => out.extend((0..n).map(|_| 0)),
                        2 => out.extend((0..n).map(|_| color)),
                        _ => out.extend((0..n).map(|_| color | 0xff00_0000)),
                    }
                }
                out.truncate(row);
            }
            out.truncate(width * height);
            out
        }
    }

    const SIZES: [(usize, usize); 4] = [(1, 9), (7, 5), (64, 40), (256, 256)];

    #[test]
    fn pixels_come_back_with_their_alpha() {
        let mut noise = Noise(3);
        for (width, height) in SIZES.repeat(5) {
            let pixels = noise.picture(width, height);
            assert!(Rows::new(&pixels, width).pixels() == pixels);
        }
        assert!(Rows::new(&[], 0).pixels().is_empty());
        assert!(Rows::new(&vec![7; 65536], 256).bytes() < 1100);
    }

    #[test]
    fn a_part_of_a_row_is_drawn_over_what_is_there() {
        let mut noise = Noise(5);
        let over = |under: u32, px: u32| under.wrapping_mul(31) ^ px;
        for (width, height) in SIZES.repeat(5) {
            let pixels = noise.picture(width, height);
            let rows = Rows::new(&pixels, width);
            for (row, of) in pixels.chunks_exact(width).enumerate() {
                let from = noise.next() as usize % width;
                let to = from + noise.next() as usize % (width - from + 1);
                let mut out = vec![9; to - from];
                rows.draw(row, from, &mut out, over);
                let want = of[from..to].iter().map(|px| match px {
                    0 => 9,
                    px if px >> 24 == 255 => *px,
                    px => over(9, *px),
                });
                // Opaque pixels among others are mixed, which changes none of them.
                let same =
                    |(got, (want, px)): (&u32, (u32, &u32))| *got == want || *got == over(9, *px);
                assert!(out.iter().zip(want.zip(&of[from..to])).all(same));
            }
        }
    }

    #[test]
    fn other_pixels_in_a_part() {
        let mut noise = Noise(8);
        for (width, height) in SIZES.repeat(20) {
            let mut pixels = noise.picture(width, height);
            let rows = Rows::new(&pixels, width);
            let (x, y) = (
                noise.next() as usize % width,
                noise.next() as usize % height,
            );
            let (w, h) = (
                1 + noise.next() as usize % (width - x),
                1 + noise.next() as usize % (height - y),
            );
            let piece = noise.picture(w, h);
            for (row, piece) in piece.chunks_exact(w).enumerate() {
                let at = (y + row) * width + x;
                pixels[at..at + w].copy_from_slice(piece);
            }
            let new = rows.with((x, y), w, &piece);
            assert!(new.pixels() == pixels, "{width} {height}: {x} {y} {w} {h}");
        }
    }

    #[test]
    fn what_a_tile_covers() {
        let of = |pixels: &[u32]| Rows::new(pixels, 20).coverage();
        assert_eq!(of(&[0; 40]), Coverage::Clear);
        assert_eq!(of(&[0xff00_0001; 40]), Coverage::Opaque);
        assert_eq!(of(&[0x8000_0001; 40]), Coverage::Mixed);
        let mut pixels: Vec<u32> = (0..40).map(|i| 0xff00_0000 | i).collect();
        assert_eq!(of(&pixels), Coverage::Opaque);
        pixels[33] = 0;
        assert_eq!(of(&pixels), Coverage::Mixed);
    }
}
