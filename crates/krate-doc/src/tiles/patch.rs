//! A tile of which a part changed: only that part is rasterized, into a copy of
//! the tile that was at its place. A caret, a line of text or the mark of a
//! list then costs what it covers and not what lies around it.

use super::*;

/// What one command is to a tile, as the key of the tile has it.
#[derive(Clone, Copy)]
pub(super) struct Mark {
    hash: u64,
    /// Where it is, from the corner of the tile.
    at: (i64, i64),
    /// 1 for a command that opens a layer, -1 for one that closes one.
    depth: i8,
    bounds: Rect,
}

impl PartialEq for Mark {
    /// The bounds follow from the rest.
    fn eq(&self, other: &Self) -> bool {
        (self.hash, self.at, self.depth) == (other.hash, other.at, other.depth)
    }
}

/// Where a tile is: its layer and its corner, in the page or, for what is fixed
/// to it, in the viewport.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Place {
    pub layer: u32,
    pub fixed: bool,
    pub opaque: bool,
    pub x: i64,
    pub y: i64,
}

/// What a tile was made from.
#[derive(Clone, Copy, Debug)]
pub struct Since {
    /// The key of the tile it is a changed copy of.
    pub key: u64,
    /// Outside of this part (left, top, right, bottom) both are the same.
    pub area: [u32; 4],
}

/// The largest part that is worth it: a tile that changed all over is better
/// made with others on several threads.
const MOST: u32 = TILE * TILE / 4;

/// Rasters begin and end on these, as the strips of the rasterizer do.
const STEP: f64 = 4.0;

/// The marks of the commands of a tile. None when one of them is a filter,
/// which reads beside what changed.
pub(super) fn marks(frame: &Frame, commands: &[u32], origin: (f64, f64)) -> Option<Box<[Mark]>> {
    let side = f64::from(TILE);
    let whole = Rect::new(0.0, 0.0, side, side);
    let of = |&i: &u32| {
        let item = &frame.items[i as usize];
        if item.filter.is_some() || (item.backdrop.is_some() && !item.composited) {
            return None;
        }
        let bounds = (item.bounds - Vec2::from(origin)).intersect(whole);
        let covers = bounds == whole;
        let (mut hash, mut at) = (item.hash, (0, 0));
        let depth = match &frame.scene.commands[i as usize] {
            RenderCommand::PopLayer => -1,
            RenderCommand::PushLayer(_)
            | RenderCommand::PushClipLayer(_)
            | RenderCommand::PushMaskLayer(_) => 1,
            _ => 0,
        };
        match item.flood.filter(|_| covers) {
            Some(flood) => hash = flood,
            None if depth >= 0 => {
                at = (
                    quantize(item.anchor.x - origin.0),
                    quantize(item.anchor.y - origin.1),
                );
            }
            None => {}
        }
        Some(Mark {
            hash,
            at,
            depth,
            bounds,
        })
    };
    commands.iter().map(of).collect()
}

/// The part of a tile in which two lists of commands can differ, or nothing
/// when that cannot be told: a layer begins or ends elsewhere, and with it
/// what it holds.
fn differing(before: &[Mark], now: &[Mark]) -> Option<Rect> {
    let start = before.iter().zip(now).take_while(|(a, b)| a == b).count();
    let (before, now) = (&before[start..], &now[start..]);
    let end = before.iter().rev().zip(now.iter().rev());
    let end = end.take_while(|(a, b)| a == b).count();
    let mut part: Option<Rect> = None;
    for list in [&before[..before.len() - end], &now[..now.len() - end]] {
        let mut depth = 0;
        for mark in list {
            depth += i32::from(mark.depth);
            if depth < 0 {
                return None;
            }
            if mark.depth >= 0 && mark.bounds.width() > 0.0 && mark.bounds.height() > 0.0 {
                part = Some(part.map_or(mark.bounds, |p| p.union(mark.bounds)));
            }
        }
        if depth != 0 {
            return None;
        }
    }
    Some(part.unwrap_or(Rect::ZERO))
}

/// The commands of a list that can show in `rect`, with the layers around them.
fn within(frame: &Frame, commands: &[u32], rect: Rect) -> Vec<u32> {
    let mut skip_to = 0;
    let mut out = Vec::new();
    for &i in commands {
        if i < skip_to {
            continue;
        }
        let item = &frame.items[i as usize];
        match &frame.scene.commands[i as usize] {
            RenderCommand::PopLayer => out.push(i),
            _ if overlaps(item.bounds, rect) => out.push(i),
            RenderCommand::PushLayer(_)
            | RenderCommand::PushClipLayer(_)
            | RenderCommand::PushMaskLayer(_) => skip_to = item.pair.saturating_add(1),
            _ => {}
        }
    }
    out
}

/// What there is to do to turn one tile into another.
pub(super) struct Patch {
    /// The key of the tile it starts from.
    pub(super) key: u64,
    marks: Box<[Mark]>,
    /// Left, top, right, bottom.
    area: [u32; 4],
}

impl Patch {
    /// The way from the tile `from` to one that shows `commands`, when it is a
    /// short one.
    pub(super) fn new(
        from: &Rc<Tile>,
        frame: &Frame,
        commands: &[u32],
        origin: (i32, i32),
    ) -> Option<Self> {
        if (from.width, from.height) != (TILE, TILE) {
            return None;
        }
        let before = from.marks.as_ref()?;
        let marks = marks(frame, commands, (origin.0.into(), origin.1.into()))?;
        let part = differing(before, &marks)?;
        let side = f64::from(TILE);
        let (down, up) = (
            |v: f64| ((v / STEP).floor() * STEP).clamp(0.0, side) as u32,
            |v: f64| ((v / STEP).ceil() * STEP).clamp(0.0, side) as u32,
        );
        let area = [down(part.x0), down(part.y0), up(part.x1), up(part.y1)];
        let size = (area[2] - area[0]) * (area[3] - area[1]);
        (size <= MOST).then(|| Self {
            key: from.key,
            marks,
            area,
        })
    }

    pub(super) fn make(
        self,
        key: u64,
        (mut pixels, mut runs): (Vec<u32>, Vec<Run>),
        frame: &Frame,
        commands: &[u32],
        origin: (i32, i32),
        opaque: bool,
    ) -> Tile {
        let [x0, y0, x1, y1] = self.area;
        let size = (x1 - x0, y1 - y0);
        if size.0 > 0 && size.1 > 0 {
            let corner = (origin.0 + x0 as i32, origin.1 + y0 as i32);
            let at = Point::new(corner.0.into(), corner.1.into());
            let rect = Rect::from_origin_size(at, (f64::from(size.0), f64::from(size.1)));
            let commands = within(frame, commands, rect);
            PIECE.with_borrow_mut(|piece| {
                let piece = piece.get_or_insert_with(|| Piece::new(size));
                if piece.size != size {
                    piece.renderer.resize(size.0, size.1);
                    piece.size = size;
                }
                let rgba = &mut piece.rgba;
                raster(
                    &mut piece.renderer,
                    frame,
                    &commands,
                    corner,
                    size,
                    0,
                    opaque,
                    rgba,
                );
                let rgba = rgba.as_chunks::<4>().0;
                piece.pixels.resize(rgba.len(), 0);
                dispatch!(Level::new(), simd => window_pixels(simd, &mut piece.pixels, rgba, opaque));
                let rows = piece.pixels.chunks_exact(size.0 as usize);
                for (y, row) in (y0..y1).zip(rows) {
                    let at = (y * TILE + x0) as usize;
                    pixels[at..at + row.len()].copy_from_slice(row);
                }
            });
            if !opaque {
                let (top, bottom) = (y0 as usize * TILE as usize, y1 as usize * TILE as usize);
                let mut new = super::runs(&pixels[top..bottom], TILE as usize);
                new.iter_mut().for_each(|run| run.row += y0 as u16);
                let from = runs.partition_point(|run| u32::from(run.row) < y0);
                let to = runs.partition_point(|run| u32::from(run.row) < y1);
                runs.splice(from..to, new);
            }
        }
        let mut tile = Tile::with(key, (TILE, TILE), pixels, runs, opaque);
        tile.marks = Some(self.marks);
        tile.since = Some(Since {
            key: self.key,
            area: self.area,
        });
        tile
    }
}

/// The renderer of parts, as large as the last one: what changes tends to be the
/// same thing for a while.
struct Piece {
    renderer: VelloCpuImageRenderer,
    size: (u32, u32),
    rgba: Vec<u8>,
    pixels: Vec<u32>,
}

impl Piece {
    fn new(size: (u32, u32)) -> Self {
        Self {
            renderer: VelloCpuImageRenderer::new(size.0, size.1),
            size,
            rgba: Vec::new(),
            pixels: Vec::new(),
        }
    }
}

thread_local! {
    static PIECE: std::cell::RefCell<Option<Piece>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(hash: u64, depth: i8, x: f64) -> Mark {
        Mark {
            hash,
            at: (x as i64, 0),
            depth,
            bounds: Rect::new(x, 0.0, x + 10.0, 10.0),
        }
    }

    #[test]
    fn lists_differ_where_their_commands_do() {
        let (a, b, c) = (mark(1, 0, 0.0), mark(2, 0, 50.0), mark(3, 0, 90.0));
        assert_eq!(differing(&[a, b, c], &[a, b, c]), Some(Rect::ZERO));
        // One that went, one that came, one that moved.
        assert_eq!(differing(&[a, b, c], &[a, c]), Some(b.bounds));
        assert_eq!(differing(&[a, c], &[a, b, c]), Some(b.bounds));
        let moved = mark(2, 0, 60.0);
        let both = Rect::new(50.0, 0.0, 70.0, 10.0);
        assert_eq!(differing(&[a, b, c], &[a, moved, c]), Some(both));
    }

    #[test]
    fn a_layer_that_begins_or_ends_elsewhere_is_not_a_part() {
        let (push, pop) = (mark(9, 1, 0.0), mark(8, -1, 0.0));
        let (a, b) = (mark(1, 0, 0.0), mark(2, 0, 50.0));
        assert_eq!(differing(&[push, a, b, pop], &[push, a, pop, b]), None);
        assert_eq!(differing(&[a, b], &[push, a, b]), None);
        // A whole layer more is, also around what was there.
        assert_eq!(differing(&[a, b], &[push, a, pop, b]), Some(push.bounds));
        assert_eq!(differing(&[b], &[push, a, pop, b]), Some(push.bounds));
    }
}
