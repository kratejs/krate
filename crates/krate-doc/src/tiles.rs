//! The viewport as a recorded list of drawing commands, and its CPU raster
//! in tiles that are aligned to the page and keyed by what they show, so
//! that scrolling and small changes rasterize only tiles whose content is
//! new.

use crate::filter::{self, Step};
use crate::glyphs::{self, Text};
use anyrender::recording::RenderCommand;
use anyrender::{ImageRenderer, MaskMode, Paint, PaintScene, Scene};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::BaseDocument;
use fearless_simd::{dispatch, Level, Simd};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape, Vec2};
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::mem::discriminant;
use std::rc::Rc;
use std::sync::Arc;

mod gradient;
mod patch;
mod rows;
pub use patch::Since;
use patch::{Patch, Place};
use rows::{Pixels, Rows};

/// Side of a tile in device pixels.
pub const TILE: u32 = 256;

/// The most pixels of tiles that are gone and kept for others.
const SPARE: usize = 8;

/// One command of a frame with what the tile cache needs to know about it.
pub struct Item {
    /// Device bounds in region coordinates, clipped by the enclosing layers.
    /// Empty when the command cannot show.
    pub bounds: Rect,
    /// Hash of everything but the position.
    pub hash: u64,
    /// The position: a point of the command in region coordinates.
    pub anchor: Point,
    /// For a push, the index of its pop; for a pop, of its push.
    pub pair: u32,
    /// For a rectangle filled with one colour: a hash of the colour alone.
    /// A tile that lies inside the rectangle looks the same wherever the
    /// rectangle begins and ends.
    pub flood: Option<u64>,
    /// For a layer with a `filter`: its functions, in device pixels. The
    /// whole content of the layer is drawn for a tile it shows in.
    pub(crate) filter: Option<Arc<[Step]>>,
    /// For a layer with a `backdrop-filter`: its functions.
    pub(crate) backdrop: Option<Arc<[Step]>>,
    /// The backdrop is made of the tiles under the layer (`Layer::backdrop`)
    /// and not with the content of the layer.
    composited: bool,
}

/// The drawing commands for the viewport and the tiles around it.
pub struct Frame {
    pub scene: Scene,
    pub items: Vec<Item>,
    /// Viewport size in device pixels.
    pub width: u32,
    pub height: u32,
    /// The window shows through where the page paints nothing: the canvas is not
    /// filled, and [`blit_clear`] keeps the alpha.
    pub clear: bool,
    /// The viewport's top left corner in the recorded region; both below
    /// `TILE`. The region starts on a tile boundary of the page.
    pub origin: (u32, u32),
    /// The region's size in device pixels, a multiple of `TILE`.
    pub region: (u32, u32),
    /// The region's corner in the page, in device pixels.
    pub page_origin: (i64, i64),
    pub scale: f64,
    /// The commands in paint order, split where content that scrolls with
    /// the page and content fixed to the viewport take turns. Never empty.
    pub layers: Vec<Layer>,
}

/// A run of commands of a frame that move together when the viewport
/// scrolls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layer {
    /// The commands: `start..end`.
    pub start: u32,
    pub end: u32,
    /// Drawn by boxes that are fixed to the viewport or stick to it now: it
    /// stays where it is in the window when the viewport scrolls.
    pub fixed: bool,
    /// The first command opens a layer with a `backdrop-filter`: what the
    /// layers before this one show there is filtered and goes under it.
    pub backdrop: bool,
    /// A track or a thumb of the page's scrollbars: it is kept as tiles of
    /// its own size where it is, so that a thumb that moves is not drawn
    /// again.
    pub bar: bool,
}

impl Frame {
    /// Records what `doc` shows in a viewport of `width` by `height` device
    /// pixels. Layout must be up to date.
    pub fn record(doc: &mut BaseDocument, width: u32, height: u32, scale: f64) -> Self {
        // A scroll offset between device pixels would move every glyph and
        // edge off the positions the page was rasterized at before.
        let scroll = doc.viewport_scroll();
        let sx = (scroll.x * scale).round().max(0.0);
        let sy = (scroll.y * scale).round().max(0.0);
        if (sx / scale - scroll.x).abs() > 1e-9 || (sy / scale - scroll.y).abs() > 1e-9 {
            doc.set_viewport_scroll(blitz_dom::Point {
                x: sx / scale,
                y: sy / scale,
            });
        }
        let origin = (
            (sx as u64 % TILE as u64) as u32,
            (sy as u64 % TILE as u64) as u32,
        );
        let region = (
            (origin.0 + width).div_ceil(TILE) * TILE,
            (origin.1 + height).div_ceil(TILE) * TILE,
        );
        let recording = crate::profile::span(crate::profile::Phase::Record);
        let mut scene = Scene::new();
        blitz_paint::paint_scene_with_surfaces(
            &mut scene,
            doc,
            scale,
            region.0,
            region.1,
            origin.0 as f64,
            origin.1 as f64,
            Some(raster_surface),
        );
        drop(recording);
        let _span = crate::profile::span(crate::profile::Phase::Describe);
        let layers = split_layers(&mut scene);
        let mut items = describe(&scene, region, scale);
        let layers = split_backdrops(layers, &scene, &mut items);
        crate::profile::count(|c| c.commands += items.len() as u64);
        Self {
            scene,
            items,
            width,
            height,
            origin,
            region,
            page_origin: (sx as i64 - origin.0 as i64, sy as i64 - origin.1 as i64),
            clear: false,
            scale,
            layers,
        }
    }

    /// Where a tile of a layer is that starts at `origin` (region coordinates).
    fn place(&self, (layer, fixed): (u32, bool), origin: (i32, i32), opaque: bool) -> Place {
        let (x, y) = (i64::from(origin.0), i64::from(origin.1));
        let (x, y) = if fixed {
            (x - i64::from(self.origin.0), y - i64::from(self.origin.1))
        } else {
            (x + self.page_origin.0, y + self.page_origin.1)
        };
        Place {
            layer,
            fixed,
            opaque,
            x,
            y,
        }
    }

    /// Tiles per row and per column of the region.
    pub fn grid(&self) -> (u32, u32) {
        (self.region.0 / TILE, self.region.1 / TILE)
    }

    /// The commands that can show in a rectangle of the region, in order,
    /// with the layers around them.
    pub fn commands_in(&self, rect: Rect, out: &mut Vec<u32>) {
        self.layer_commands_in(0..self.items.len() as u32, rect, out);
    }

    /// `commands_in` for the commands of one layer. Returns whether any of
    /// them draws (a list of layers alone shows nothing).
    pub fn layer_commands_in(
        &self,
        range: std::ops::Range<u32>,
        rect: Rect,
        out: &mut Vec<u32>,
    ) -> bool {
        out.clear();
        let mut skip_to = 0u32;
        let mut draws = false;
        for i in range {
            if i < skip_to {
                continue;
            }
            let item = &self.items[i as usize];
            match &self.scene.commands[i as usize] {
                RenderCommand::PushLayer(_)
                | RenderCommand::PushClipLayer(_)
                | RenderCommand::PushMaskLayer(_) => {
                    if !overlaps(item.bounds, rect) {
                        // Nothing inside can show here either.
                        skip_to = item.pair + 1;
                    } else if item.filter.is_some() && item.pair != u32::MAX {
                        // A filter reads beside what it shows: the layer
                        // is drawn whole.
                        out.extend(i..=item.pair);
                        skip_to = item.pair + 1;
                        draws = true;
                    } else {
                        out.push(i);
                        // A backdrop filter draws what is under the layer.
                        draws |= item.backdrop.is_some() && !item.composited;
                    }
                }
                RenderCommand::PopLayer => out.push(i),
                _ => {
                    if overlaps(item.bounds, rect) {
                        out.push(i);
                        draws = true;
                    }
                }
            }
        }
        draws
    }

    /// A key for what the given commands draw into the rectangle at
    /// `origin` (region coordinates).
    pub fn key(&self, commands: &[u32], origin: (f64, f64), size: (u32, u32), salt: u64) -> u64 {
        let mut h = DefaultHasher::new();
        salt.hash(&mut h);
        size.hash(&mut h);
        self.scale.to_bits().hash(&mut h);
        for &i in commands {
            let item = &self.items[i as usize];
            if let Some(flood) = item.flood {
                let b = item.bounds;
                if b.x0 <= origin.0
                    && b.y0 <= origin.1
                    && b.x1 >= origin.0 + size.0 as f64
                    && b.y1 >= origin.1 + size.1 as f64
                {
                    flood.hash(&mut h);
                    continue;
                }
            }
            item.hash.hash(&mut h);
            if let RenderCommand::Fill(c) = &self.scene.commands[i as usize]
                && matches!(c.brush, Paint::Gradient(_))
            {
                let (x, y) = gradient::anchor(self, i);
                (x + origin.0 as i64, y + origin.1 as i64).hash(&mut h);
            }
            if let Some(steps) = item.backdrop.as_ref().filter(|_| !item.composited) {
                // What lies under the layer within the filter's reach
                // shows through it, also from other layers of the frame.
                if let Some((x, y, w, hh)) = self.backdrop_area(i, origin, size, steps) {
                    // Scrolling can change the sampled part of a page tile.
                    (
                        quantize(f64::from(x) - origin.0),
                        quantize(f64::from(y) - origin.1),
                        w,
                        hh,
                    )
                        .hash(&mut h);
                    let mut under = Vec::new();
                    self.layer_commands_in(
                        0..i,
                        Rect::new(
                            x as f64,
                            y as f64,
                            (x + w as i32) as f64,
                            (y + hh as i32) as f64,
                        ),
                        &mut under,
                    );
                    self.key(&under, origin, size, salt).hash(&mut h);
                }
            }
            // A pop has no position: its distance from the tile would
            // change the key of a tile that moves with the viewport.
            if matches!(self.scene.commands[i as usize], RenderCommand::PopLayer) {
                continue;
            }
            quantize(item.anchor.x - origin.0).hash(&mut h);
            quantize(item.anchor.y - origin.1).hash(&mut h);
        }
        h.finish()
    }
}

impl Frame {
    /// The rectangle a backdrop filter needs of what is under its layer
    /// (command `push`) for the tile at `origin`: the part of the layer in
    /// the tile, grown by the filter's reach. Region coordinates.
    fn backdrop_area(
        &self,
        push: u32,
        origin: (f64, f64),
        size: (u32, u32),
        steps: &[Step],
    ) -> Option<(i32, i32, u32, u32)> {
        let tile = Rect::new(
            origin.0,
            origin.1,
            origin.0 + size.0 as f64,
            origin.1 + size.1 as f64,
        );
        let shown = self.items[push as usize].bounds.intersect(tile);
        if shown.width() <= 0.0 || shown.height() <= 0.0 {
            return None;
        }
        let reach = filter::reach(steps) as f64;
        // As for a composited backdrop, extend the viewport edge pixels.
        // Sampling outside the canvas would blur white into dark pages.
        let viewport = Rect::from_origin_size(
            (f64::from(self.origin.0), f64::from(self.origin.1)),
            (f64::from(self.width), f64::from(self.height)),
        );
        let area = shown.inflate(reach, reach).intersect(viewport);
        if area.width() <= 0.0 || area.height() <= 0.0 {
            return None;
        }
        let x0 = area.x0.floor() as i32;
        let y0 = area.y0.floor() as i32;
        let x1 = area.x1.ceil() as i32;
        let y1 = area.y1.ceil() as i32;
        Some((x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
    }
}

fn quantize(v: f64) -> i64 {
    (v * 1024.0).round() as i64
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && a.x1 > b.x0 && a.y0 < b.y1 && a.y1 > b.y0
}

/// Takes the markers of the painter out of a scene (`blitz_paint::
/// FIXED_MARK`: a clip layer around everything a viewport-fixed box draws)
/// and returns the layers they delimit. A marker inside another layer (a
/// fixed box painted within an ancestor's opacity or clip) is dropped
/// without a layer of its own: its content stays where it is in the paint
/// order and is rasterized with the page, at its place in the viewport.
fn split_layers(scene: &mut Scene) -> Vec<Layer> {
    // Whether a command is a marker, and if so whether that of a bar.
    let mark = |cmd: &RenderCommand| match cmd {
        RenderCommand::PushClipLayer(c) if c.transform == Affine::IDENTITY => {
            let clip = c.clip.bounding_box();
            (clip == blitz_paint::FIXED_MARK || clip == blitz_paint::BAR_MARK)
                .then_some(clip == blitz_paint::BAR_MARK)
        }
        _ => None,
    };
    let mut layers = Vec::new();
    if scene.commands.iter().any(|cmd| mark(cmd).is_some()) {
        // For every open layer: `Some(start)` for a marker at the top
        // level, `None` for a marker below it, and nothing kept for others.
        enum Open {
            Other,
            Mark(Option<u32>, bool),
        }
        let mut stack: Vec<Open> = Vec::new();
        let mut keep = Vec::with_capacity(scene.commands.len());
        let mut kept = 0u32;
        let mut fixed: Vec<(u32, u32, bool)> = Vec::new();
        for cmd in &scene.commands {
            let keep_this = match cmd {
                RenderCommand::PushClipLayer(_) if mark(cmd).is_some() => {
                    let bar = mark(cmd) == Some(true);
                    stack.push(Open::Mark(stack.is_empty().then_some(kept), bar));
                    false
                }
                RenderCommand::PushLayer(_)
                | RenderCommand::PushClipLayer(_)
                | RenderCommand::PushMaskLayer(_) => {
                    stack.push(Open::Other);
                    true
                }
                RenderCommand::PopLayer => match stack.pop() {
                    Some(Open::Mark(start, bar)) => {
                        if let Some(start) = start.filter(|&start| start < kept) {
                            fixed.push((start, kept, bar));
                        }
                        false
                    }
                    _ => true,
                },
                _ => true,
            };
            keep.push(keep_this);
            kept += keep_this as u32;
        }
        let mut keep = keep.into_iter();
        scene.commands.retain(|_| keep.next().unwrap_or(true));
        let mut at = 0u32;
        for (start, end, bar) in fixed {
            if start > at {
                layers.push(Layer {
                    start: at,
                    end: start,
                    fixed: false,
                    backdrop: false,
                    bar: false,
                });
            }
            // Two fixed boxes in a row are one layer.
            match layers.last_mut() {
                Some(last) if !bar && !last.bar && last.fixed && last.end == start => last.end = end,
                _ => layers.push(Layer {
                    start,
                    end,
                    fixed: true,
                    backdrop: false,
                    bar,
                }),
            }
            at = end;
        }
        if (at as usize) < scene.commands.len() {
            layers.push(Layer {
                start: at,
                end: scene.commands.len() as u32,
                fixed: false,
                backdrop: false,
                bar: false,
            });
        }
    }
    if layers.is_empty() {
        layers.push(Layer {
            start: 0,
            end: scene.commands.len() as u32,
            fixed: false,
            backdrop: false,
            bar: false,
        });
    }
    layers
}

/// Cuts the layers of a frame that keep their place in the viewport where a
/// `backdrop-filter` starts and ends. What scrolls under such a box changes
/// what shows through it with every step, but not the box: its backdrop is
/// made of the tiles that are there already.
fn split_backdrops(layers: Vec<Layer>, scene: &Scene, items: &mut [Item]) -> Vec<Layer> {
    let mut out = Vec::with_capacity(layers.len());
    for layer in layers {
        let mut start = layer.start;
        let mut at = layer.start;
        while at < layer.end && layer.fixed {
            let command = &scene.commands[at as usize];
            let item = &mut items[at as usize];
            let opens = matches!(
                command,
                RenderCommand::PushLayer(_)
                    | RenderCommand::PushClipLayer(_)
                    | RenderCommand::PushMaskLayer(_)
            );
            if !opens || item.pair == u32::MAX {
                at += 1;
                continue;
            }
            let end = item.pair + 1;
            if item.backdrop.is_some() {
                item.composited = true;
                if start < at {
                    out.push(Layer {
                        start,
                        end: at,
                        ..layer
                    });
                }
                out.push(Layer {
                    start: at,
                    end,
                    fixed: true,
                    backdrop: true,
                    bar: false,
                });
                start = end;
            }
            at = end;
        }
        if start < layer.end {
            out.push(Layer { start, ..layer });
        }
    }
    out
}

/// Bounds, hash and anchor of every command.
fn describe(scene: &Scene, region: (u32, u32), scale: f64) -> Vec<Item> {
    let full = Rect::new(0.0, 0.0, region.0 as f64, region.1 as f64);
    let mut items: Vec<Item> = Vec::with_capacity(scene.commands.len());
    // Index of the push and the clip in force inside it.
    let mut stack: Vec<(u32, Rect)> = Vec::new();
    for (i, cmd) in scene.commands.iter().enumerate() {
        let clip = stack.last().map_or(full, |s| s.1);
        let mut h = DefaultHasher::new();
        let mut anchor = Point::ZERO;
        let mut pair = u32::MAX;
        let mut flood = None;
        let mut layer_filter = None;
        let mut layer_backdrop = None;
        let bounds = match cmd {
            RenderCommand::PushLayer(c) => {
                0u8.hash(&mut h);
                format!("{:?}{:?}", c.fill, c.blend).hash(&mut h);
                c.alpha.to_bits().hash(&mut h);
                anchor = hash_path(&mut h, c.transform, &c.clip, true);
                let filtered = c.filter.is_some() || c.backdrop_filter.is_some();
                if filtered {
                    format!("{:?}{:?}", c.filter, c.backdrop_filter).hash(&mut h);
                }
                let of = |f: &Option<Arc<anyrender::Filter>>| {
                    f.as_deref()
                        .map(|f| filter::steps(f, scale as f32))
                        .filter(|steps| !steps.is_empty())
                        .map(Arc::<[Step]>::from)
                };
                layer_filter = of(&c.filter);
                layer_backdrop = of(&c.backdrop_filter);
                // A filter draws outside the clip of its layer as far as
                // it reaches (a blurred edge, a shadow).
                let grow = layer_filter.as_deref().map_or(0, filter::reach) as f64;
                let b = c
                    .transform
                    .transform_rect_bbox(c.clip.bounding_box())
                    .inflate(grow, grow)
                    .intersect(clip);
                stack.push((i as u32, b));
                b
            }
            RenderCommand::PushClipLayer(c) => {
                1u8.hash(&mut h);
                discriminant(&c.fill).hash(&mut h);
                anchor = hash_path(&mut h, c.transform, &c.clip, true);
                let b = c
                    .transform
                    .transform_rect_bbox(c.clip.bounding_box())
                    .intersect(clip);
                stack.push((i as u32, b));
                b
            }
            RenderCommand::PushMaskLayer(c) => {
                2u8.hash(&mut h);
                format!("{:?}{:?}", c.fill, c.mode).hash(&mut h);
                anchor = hash_path(&mut h, c.transform, &c.clip, true);
                // A mask removes what was drawn before it outside its clip.
                stack.push((i as u32, clip));
                clip
            }
            RenderCommand::PopLayer => {
                3u8.hash(&mut h);
                match stack.pop() {
                    Some((push, b)) => {
                        pair = push;
                        items[push as usize].pair = i as u32;
                        b
                    }
                    None => Rect::ZERO,
                }
            }
            RenderCommand::Fill(c) => {
                4u8.hash(&mut h);
                (discriminant(&c.fill), discriminant(&c.anti_aliasing)).hash(&mut h);
                let relative = hash_paint(&mut h, &c.brush) && c.brush_transform.is_none();
                hash_affine_opt(&mut h, c.brush_transform);
                anchor = hash_path(&mut h, c.transform, &c.shape, relative);
                if let Paint::Solid(color) = &c.brush {
                    let [a, b, cc, d, ..] = c.transform.as_coeffs();
                    if b == 0.0 && cc == 0.0 && a > 0.0 && d > 0.0 && is_rect(&c.shape) {
                        let mut f = DefaultHasher::new();
                        8u8.hash(&mut f);
                        for component in color.components {
                            component.to_bits().hash(&mut f);
                        }
                        flood = Some(f.finish());
                    }
                }
                c.transform
                    .transform_rect_bbox(c.shape.bounding_box())
                    .intersect(clip)
            }
            RenderCommand::Stroke(c) => {
                5u8.hash(&mut h);
                format!("{:?}{:?}", c.style, c.anti_aliasing).hash(&mut h);
                let relative = hash_paint(&mut h, &c.brush) && c.brush_transform.is_none();
                hash_affine_opt(&mut h, c.brush_transform);
                anchor = hash_path(&mut h, c.transform, &c.shape, relative);
                let grow = c.style.width * c.style.miter_limit.max(1.0) + 1.0;
                c.transform
                    .transform_rect_bbox(c.shape.bounding_box().inflate(grow, grow))
                    .intersect(clip)
            }
            RenderCommand::GlyphRun(c) => {
                6u8.hash(&mut h);
                c.font_data.data.id().hash(&mut h);
                c.font_data.index.hash(&mut h);
                c.font_size.to_bits().hash(&mut h);
                c.hint.hash(&mut h);
                glyphs::text_rendering().hash(&mut h);
                c.normalized_coords.hash(&mut h);
                hash_f64(&mut h, c.embolden.x);
                hash_f64(&mut h, c.embolden.y);
                discriminant(&c.anti_aliasing).hash(&mut h);
                match &c.style {
                    peniko::Style::Fill(fill) => discriminant(fill).hash(&mut h),
                    peniko::Style::Stroke(stroke) => format!("{stroke:?}").hash(&mut h),
                }
                hash_paint(&mut h, &c.brush);
                c.brush_alpha.to_bits().hash(&mut h);
                hash_affine_opt(&mut h, c.glyph_transform);
                hash_linear(&mut h, c.transform);
                let first = c.glyphs.first().map_or((0.0, 0.0), |g| (g.x, g.y));
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for g in &c.glyphs {
                    g.id.hash(&mut h);
                    (g.x - first.0).to_bits().hash(&mut h);
                    (g.y - first.1).to_bits().hash(&mut h);
                    x0 = x0.min(g.x);
                    y0 = y0.min(g.y);
                    x1 = x1.max(g.x);
                    y1 = y1.max(g.y);
                }
                anchor = c.transform * Point::new(first.0 as f64, first.1 as f64);
                if c.glyphs.is_empty() {
                    Rect::ZERO
                } else {
                    // Generous: a glyph can reach past its em box.
                    let grow = c.font_size as f64 * 2.0 + 2.0;
                    c.transform
                        .transform_rect_bbox(
                            Rect::new(x0 as f64, y0 as f64, x1 as f64, y1 as f64)
                                .inflate(grow, grow),
                        )
                        .intersect(clip)
                }
            }
            RenderCommand::BoxShadow(c) => {
                7u8.hash(&mut h);
                let rect = c.box_shape.rect;
                hash_f64(&mut h, rect.width());
                hash_f64(&mut h, rect.height());
                format!("{:?}{:?}{:?}", c.box_shape.radii, c.color, c.kind).hash(&mut h);
                hash_f64(&mut h, c.offset.x);
                hash_f64(&mut h, c.offset.y);
                hash_f64(&mut h, c.spread);
                hash_f64(&mut h, c.std_dev);
                hash_linear(&mut h, c.transform);
                anchor = c.transform * rect.origin();
                let grow = c.spread.abs() + c.std_dev * 3.0 + 1.0;
                let reach = (rect + c.offset).inflate(grow, grow).union(rect);
                c.transform.transform_rect_bbox(reach).intersect(clip)
            }
        };
        let bounds = if bounds.width() > 0.0 && bounds.height() > 0.0 {
            bounds
        } else {
            Rect::ZERO
        };
        items.push(Item {
            bounds,
            hash: h.finish(),
            anchor,
            pair,
            flood,
            filter: layer_filter,
            backdrop: layer_backdrop,
            composited: false,
        });
    }
    items
}

/// Whether a path is one rectangle with sides along the axes.
fn is_rect(path: &BezPath) -> bool {
    let els = path.elements();
    let [PathEl::MoveTo(a), PathEl::LineTo(b), PathEl::LineTo(c), PathEl::LineTo(d), PathEl::ClosePath] =
        els
    else {
        return false;
    };
    let along = |p: &Point, q: &Point| p.x == q.x || p.y == q.y;
    along(a, b) && along(b, c) && along(c, d) && along(d, a) && a != c && b != d
}

fn hash_f64(h: &mut DefaultHasher, v: f64) {
    // One representation for zero.
    (v + 0.0).to_bits().hash(h);
}

fn hash_linear(h: &mut DefaultHasher, t: Affine) {
    let c = t.as_coeffs();
    for v in &c[..4] {
        hash_f64(h, *v);
    }
}

fn hash_affine_opt(h: &mut DefaultHasher, t: Option<Affine>) {
    match t {
        None => 0u8.hash(h),
        Some(t) => {
            1u8.hash(h);
            for v in t.as_coeffs() {
                hash_f64(h, v);
            }
        }
    }
}

/// Hashes a path. With `relative` the points are taken from the first one,
/// which is returned as the anchor in device space; otherwise the path is
/// hashed where it is and the anchor is the transform's translation.
fn hash_path(h: &mut DefaultHasher, transform: Affine, path: &BezPath, relative: bool) -> Point {
    hash_linear(h, transform);
    let base = if relative {
        match path.elements().first() {
            Some(PathEl::MoveTo(p)) => p.to_vec2(),
            _ => Vec2::ZERO,
        }
    } else {
        Vec2::ZERO
    };
    let point = |h: &mut DefaultHasher, p: &Point| {
        hash_f64(h, p.x - base.x);
        hash_f64(h, p.y - base.y);
    };
    for el in path.elements() {
        match el {
            PathEl::MoveTo(p) => {
                0u8.hash(h);
                point(h, p);
            }
            PathEl::LineTo(p) => {
                1u8.hash(h);
                point(h, p);
            }
            PathEl::QuadTo(a, b) => {
                2u8.hash(h);
                point(h, a);
                point(h, b);
            }
            PathEl::CurveTo(a, b, c) => {
                3u8.hash(h);
                point(h, a);
                point(h, b);
                point(h, c);
            }
            PathEl::ClosePath => 4u8.hash(h),
        }
    }
    transform * base.to_point()
}

/// Hashes a brush. Returns whether it looks the same wherever the shape is
/// (a solid colour), so that the shape may be hashed by its outline alone.
fn hash_paint(h: &mut DefaultHasher, paint: &Paint) -> bool {
    match paint {
        Paint::Solid(color) => {
            0u8.hash(h);
            for c in color.components {
                c.to_bits().hash(h);
            }
            true
        }
        Paint::Gradient(g) => {
            1u8.hash(h);
            format!("{g:?}").hash(h);
            false
        }
        Paint::Image(image) => {
            2u8.hash(h);
            image.image.data.id().hash(h);
            (image.image.width, image.image.height).hash(h);
            format!(
                "{:?}{:?}{:?}",
                image.image.format, image.image.alpha_type, image.sampler
            )
            .hash(h);
            false
        }
        Paint::Resource(_) => {
            3u8.hash(h);
            false
        }
        Paint::Custom(_) => {
            4u8.hash(h);
            false
        }
        Paint::Pattern(p) => {
            5u8.hash(h);
            format!("{p:?}").hash(h);
            false
        }
    }
}

/// Draws one recorded command, moved by `transform`.
pub fn replay(painter: &mut impl PaintScene, cmd: &RenderCommand, transform: Affine) {
    match cmd {
        RenderCommand::PushLayer(c) => painter.push_layer(
            c.fill,
            c.blend,
            c.alpha,
            transform * c.transform,
            &c.clip,
            c.filter.clone(),
            c.backdrop_filter.clone(),
        ),
        RenderCommand::PushClipLayer(c) => {
            painter.push_clip_layer(c.fill, transform * c.transform, &c.clip)
        }
        RenderCommand::PushMaskLayer(c) => {
            painter.push_mask_layer(c.fill, c.mode, transform * c.transform, &c.clip)
        }
        RenderCommand::PopLayer => painter.pop_layer(),
        RenderCommand::Stroke(c) => painter.stroke(
            &c.style,
            transform * c.transform,
            c.brush.as_ref(),
            c.brush_transform,
            &c.shape,
            c.anti_aliasing,
        ),
        RenderCommand::Fill(c) => painter.fill(
            c.fill,
            transform * c.transform,
            c.brush.as_ref(),
            c.brush_transform,
            &c.shape,
            c.anti_aliasing,
        ),
        RenderCommand::GlyphRun(c) => painter.draw_glyphs(
            &c.font_data,
            c.font_size,
            c.hint,
            &c.normalized_coords,
            c.embolden,
            &c.style,
            c.brush.as_ref(),
            c.brush_alpha,
            transform * c.transform,
            c.glyph_transform,
            c.glyphs.iter().copied(),
            c.anti_aliasing,
        ),
        RenderCommand::BoxShadow(c) => painter.draw_box_shadow(
            transform * c.transform,
            &c.box_shape,
            c.offset,
            c.spread,
            c.std_dev,
            c.color,
            c.kind,
        ),
    }
}

/// A rasterized rectangle.
pub struct Tile {
    pub key: u64,
    pub width: u32,
    pub height: u32,
    pixels: RefCell<Pixels>,
    coverage: Coverage,
    /// The commands it was made from, for the tile that comes after it.
    marks: Option<Box<[patch::Mark]>>,
    /// The tile it is a changed copy of.
    since: Option<Since>,
}

/// What a tile with alpha covers of what is under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    /// Every pixel is opaque: the tile can be copied.
    Opaque,
    /// Every pixel is transparent: the tile changes nothing.
    Clear,
    Mixed,
}

impl Tile {
    /// `rgba` is premultiplied. A `whole` tile is opaque: it is put over the white
    /// canvas a browser shows. `memory` is that of a tile that is gone.
    fn new(
        key: u64,
        width: u32,
        height: u32,
        rgba: &[u8],
        whole: bool,
        mut memory: Vec<u32>,
    ) -> Self {
        let rgba = rgba.as_chunks::<4>().0;
        if whole {
            memory.resize(rgba.len(), 0);
            dispatch!(Level::new(), simd => window_pixels(simd, &mut memory, rgba, whole));
            return Self::with(key, (width, height), Pixels::Fresh(memory));
        }
        PIXELS.with_borrow_mut(|pixels| {
            pixels.resize(rgba.len(), 0);
            dispatch!(Level::new(), simd => window_pixels(simd, pixels, rgba, whole));
            let rows = Rows::new(pixels, width as usize);
            Self::with(key, (width, height), Pixels::Rows(rows))
        })
    }

    fn with(key: u64, (width, height): (u32, u32), pixels: Pixels) -> Self {
        Self {
            key,
            width,
            height,
            coverage: pixels.coverage(),
            pixels: RefCell::new(pixels),
            marks: None,
            since: None,
        }
    }

    /// A tile made from parts shows what one raster shows. The rasterizer works
    /// in 32-bit floats, so that an edge may round otherwise from another corner.
    fn verify(&self, whole: &Tile) {
        for (i, (a, b)) in self.pixels().iter().zip(&whole.pixels()).enumerate() {
            let mut channels = a.to_le_bytes().into_iter().zip(b.to_le_bytes());
            let near = channels.all(|(a, b)| a.abs_diff(b) <= 2);
            assert!(
                near,
                "KRATE_DOC_VERIFY_RESOLVE: a patched tile has {a:08x} at {},{} and not {b:08x}; {:?}",
                i as u32 % TILE,
                i as u32 / TILE,
                self.since
            );
        }
    }

    /// Where it differs from another tile, when it was made from that one.
    pub fn since(&self, key: u64) -> Option<[u32; 4]> {
        self.since.filter(|s| s.key == key).map(|s| s.area)
    }

    pub fn coverage(&self) -> Coverage {
        self.coverage
    }

    /// `0xAARRGGBB`, premultiplied.
    pub fn pixels(&self) -> Vec<u32> {
        self.pixels.borrow().all()
    }
}

/// Premultiplied RGBA as `0xAARRGGBB`, over white when it is to be opaque.
/// `S` says which instructions the compiler may use for the loops.
#[inline(always)]
fn window_pixels<S: Simd>(_: S, pixels: &mut [u32], rgba: &[[u8; 4]], whole: bool) {
    if whole {
        for (px, rgba) in pixels.iter_mut().zip(rgba) {
            let v = u32::from_le_bytes(*rgba);
            let white = 255 - (v >> 24);
            let over = |shift: u32| (((v >> shift) & 0xff) + white).min(255);
            *px = 0xff00_0000 | over(0) << 16 | over(8) << 8 | over(16);
        }
    } else {
        for (px, rgba) in pixels.iter_mut().zip(rgba) {
            let v = u32::from_le_bytes(*rgba);
            *px = (v & 0xff00_ff00) | (v & 0xff) << 16 | (v >> 16) & 0xff;
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TileStats {
    /// Tiles looked up since the cache was made.
    pub lookups: u64,
    /// Of those, rasterized because no tile had the key.
    pub rasterized: u64,
    /// Of those, made from the tile before by drawing a part of it.
    pub patched: u64,
    /// Tiles held now, and their bytes.
    pub held: usize,
    pub bytes: usize,
    /// Time spent rasterizing, in total.
    pub raster_ms: f64,
}

/// A tile and where it goes in the viewport, in device pixels.
#[derive(Clone)]
pub struct Placed {
    pub x: i32,
    pub y: i32,
    pub tile: Rc<Tile>,
    /// The tile has premultiplied alpha and goes over what was placed
    /// before it; otherwise it is opaque.
    pub alpha: bool,
}

struct Slot {
    tile: Rc<Tile>,
    /// The frames that showed it last and first.
    used: u64,
    made: u64,
}

struct Job {
    key: u64,
    commands: Vec<u32>,
    origin: (i32, i32),
    opaque: bool,
}

pub struct TileCache {
    tiles: HashMap<u64, Slot>,
    generation: u64,
    /// Tiles unused for this many frames are dropped once the cache holds
    /// more than `budget` bytes, or the pixels of the window, which is
    /// several windows of text.
    pub keep_frames: u64,
    pub budget: Option<usize>,
    stats: TileStats,
    /// How many threads rasterize the tiles of a frame that are missing.
    pub threads: usize,
    /// Whether a thin strip can stay on the caller despite available workers.
    local_strips: bool,
    scratch: Vec<u32>,
    /// Keys dropped since they were last taken; the window frees what it
    /// holds for them.
    evicted: Vec<u64>,
    /// Where the page tiles of the last frame were, in the page.
    shown: std::collections::HashSet<(i64, i64)>,
    /// The filtered backdrops of the last frame.
    backdrops: Vec<Rc<Tile>>,
    /// The shapes they were cut to, by hash.
    masks: Vec<(u64, Vec<u8>)>,
    /// The memory of fresh tiles that are gone, for new ones: a page that moves
    /// makes some with every frame.
    spare: Vec<Vec<u32>>,
    /// What is under a backdrop, as the window has it and as filters want it.
    under: (Vec<u32>, Vec<u8>),
    /// The keys of the tiles of the last frame by their places, and of this one.
    places: HashMap<Place, u64>,
    placing: HashMap<Place, u64>,
}

impl Default for TileCache {
    fn default() -> Self {
        Self::new()
    }
}

impl TileCache {
    pub fn new() -> Self {
        let (threads, automatic) = raster_threads();
        Self {
            tiles: HashMap::new(),
            generation: 0,
            keep_frames: 2,
            budget: None,
            stats: TileStats::default(),
            threads,
            local_strips: automatic && cfg!(all(target_os = "macos", target_arch = "x86_64")),
            scratch: Vec::new(),
            evicted: Vec::new(),
            shown: Default::default(),
            backdrops: Vec::new(),
            masks: Vec::new(),
            spare: Vec::new(),
            under: Default::default(),
            places: HashMap::new(),
            placing: HashMap::new(),
        }
    }

    pub fn stats(&self) -> TileStats {
        TileStats {
            held: self.tiles.len(),
            bytes: self
                .tiles
                .values()
                .map(|s| s.tile.pixels.borrow().bytes())
                .sum(),
            ..self.stats
        }
    }

    pub fn take_evicted(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.evicted)
    }

    /// Starts a frame: tiles used from now on count as in use.
    pub fn begin(&mut self) {
        self.generation += 1;
    }

    /// Keeps what the last frame showed and nothing else.
    pub fn rest(&mut self) {
        let now = self.generation;
        let old = self.tiles.extract_if(|_, slot| slot.used < now);
        self.evicted.extend(old.map(|(key, _)| key));
        self.pack(self.generation, usize::MAX);
        self.spare = Vec::new();
        self.under = Default::default();
        RENDERER.take();
        if let Some(Some(pool)) = POOL.get() {
            pool.spawn_broadcast(|_| drop(RENDERER.take()));
        }
    }

    /// Finds the runs of at most `most` opaque tiles that show and were made
    /// before a frame.
    fn pack(&mut self, before: u64, most: usize) {
        let now = self.generation;
        let old = (self.tiles.values()).filter(|slot| slot.used == now && slot.made <= before);
        let memory = old.filter_map(|slot| {
            let width = slot.tile.width as usize;
            slot.tile.pixels.borrow_mut().pack(width)
        });
        for memory in memory.take(most) {
            if self.spare.len() < SPARE {
                self.spare.push(memory);
            }
        }
    }

    /// Ends a frame: drops tiles that were not used lately when the cache
    /// is over its budget.
    fn end(&mut self, budget: usize) {
        let bytes: usize = self
            .tiles
            .values()
            .map(|s| s.tile.pixels.borrow().bytes())
            .sum();
        if bytes <= self.budget.unwrap_or(budget) {
            return;
        }
        let limit = self.generation.saturating_sub(self.keep_frames);
        let old = |slot: &mut Slot| slot.used < limit;
        for (key, slot) in self.tiles.extract_if(|_, slot| old(slot)) {
            self.evicted.push(key);
            keep(&mut self.spare, slot.tile);
        }
    }

    pub fn clear(&mut self) {
        self.evicted.extend(self.tiles.keys().copied());
        self.tiles.clear();
    }

    /// The whole viewport: opaque page tiles first, then, where the page
    /// has boxes fixed to the viewport, tiles with alpha for them and for
    /// what the page paints over them, in paint order.
    ///
    /// Page tiles are aligned to the page and fixed tiles to the viewport,
    /// so a scroll changes the key of neither: only the page tiles that
    /// come into view are rasterized.
    pub fn page(&mut self, frame: &Frame) -> Vec<Placed> {
        self.begin();
        self.placing.clear();
        self.fill(frame);
        self.count_exposed(frame);
        let (cols, rows) = frame.grid();
        let mut out = Vec::with_capacity((cols * rows) as usize);
        let mut commands = std::mem::take(&mut self.scratch);
        let backdrops = std::mem::take(&mut self.backdrops);
        for (n, layer) in frame.layers.iter().enumerate() {
            let under = layer
                .backdrop
                .then(|| self.backdrop(frame, layer.start, &out, &backdrops));
            if let Some(placed) = under.flatten() {
                self.backdrops.push(placed.tile.clone());
                out.push(placed);
            }
            let range = layer.start..layer.end;
            if layer.bar {
                self.place_bar(frame, range, &mut commands, &mut out);
                continue;
            }
            // The first layer is the canvas: opaque, and whole.
            let base = n == 0 && !layer.fixed && !frame.clear;
            if n == 0 && !base && !frame.clear {
                self.place_grid(
                    frame,
                    0..0,
                    (0, 0),
                    true,
                    (0, false),
                    &mut commands,
                    &mut out,
                );
            }
            // A fixed layer starts at the viewport's corner.
            let start = if layer.fixed { frame.origin } else { (0, 0) };
            let at = (n as u32, layer.fixed);
            self.place_grid(frame, range, start, base, at, &mut commands, &mut out);
        }
        std::mem::swap(&mut self.places, &mut self.placing);
        self.scratch = commands;
        for tile in backdrops {
            keep(&mut self.spare, tile);
        }
        // Those that are still there after a few frames stay, and one frame does
        // not do it for all.
        self.pack(self.generation.saturating_sub(self.keep_frames), 2);
        self.end(4 * frame.width as usize * frame.height as usize);
        out
    }

    /// Counts the page tiles of a frame that the last one did not show.
    fn count_exposed(&mut self, frame: &Frame) {
        let (cols, rows) = frame.grid();
        let mut now = std::collections::HashSet::with_capacity((cols * rows) as usize);
        for row in 0..rows as i64 {
            for col in 0..cols as i64 {
                now.insert((
                    frame.page_origin.0 + col * TILE as i64,
                    frame.page_origin.1 + row * TILE as i64,
                ));
            }
        }
        let exposed = now.difference(&self.shown).count() as u64;
        crate::profile::count(|c| c.exposed += exposed);
        self.shown = now;
    }

    /// On Intel Macs waking the pool for one new row or column can cost
    /// more than drawing it. Leave at most two tiles per thread to get().
    fn simple_strip(&self, frame: &Frame, jobs: &[Job]) -> bool {
        if self.shown.is_empty() || jobs.len() > self.threads.saturating_mul(2) {
            return false;
        }
        let (x, y) = jobs[0].origin;
        if !jobs.iter().all(|j| j.origin.1 == y) && !jobs.iter().all(|j| j.origin.0 == x) {
            return false;
        }
        // At most one glyph or small solid fill per scanline on average.
        let mut budget = jobs.len() * TILE as usize;
        for job in jobs {
            let position = (
                frame.page_origin.0 + i64::from(job.origin.0),
                frame.page_origin.1 + i64::from(job.origin.1),
            );
            if !job.opaque || self.shown.contains(&position) {
                return false;
            }
            for &i in &job.commands {
                let cost = match &frame.scene.commands[i as usize] {
                    RenderCommand::GlyphRun(c) if matches!(c.brush, Paint::Solid(_)) => {
                        c.glyphs.len().max(1)
                    }
                    // Four corners and an optional close.
                    RenderCommand::Fill(c)
                        if matches!(c.brush, Paint::Solid(_)) && c.shape.elements().len() <= 5 =>
                    {
                        1
                    }
                    _ => return false,
                };
                let Some(left) = budget.checked_sub(cost) else {
                    return false;
                };
                budget = left;
            }
        }
        true
    }

    /// Fills the cache in parallel unless the batch is small enough for
    /// get() to rasterize while placing the tiles.
    fn fill(&mut self, frame: &Frame) {
        if self.threads < 2 {
            return;
        }
        let keying = crate::profile::span(crate::profile::Phase::Key);
        let mut jobs: Vec<Job> = Vec::new();
        let mut commands = std::mem::take(&mut self.scratch);
        let mut want = |cache: &Self,
                        range: std::ops::Range<u32>,
                        start: (u32, u32),
                        opaque: bool,
                        layer: (u32, bool)| {
            let mut y = start.1;
            while y < frame.region.1 {
                let mut x = start.0;
                while x < frame.region.0 {
                    let rect = Rect::new(x as f64, y as f64, (x + TILE) as f64, (y + TILE) as f64);
                    let draws = frame.layer_commands_in(range.clone(), rect, &mut commands);
                    if opaque || draws {
                        let key =
                            frame.key(&commands, (x as f64, y as f64), (TILE, TILE), opaque as u64);
                        let origin = (x as i32, y as i32);
                        let place = frame.place(layer, origin, opaque);
                        if !cache.tiles.contains_key(&key)
                            && !jobs.iter().any(|j| j.key == key)
                            // Little work, which `get` does.
                            && cache.patch(frame, place, &commands, origin).is_none()
                        {
                            jobs.push(Job {
                                key,
                                commands: commands.clone(),
                                origin,
                                opaque,
                            });
                        }
                    }
                    x += TILE;
                }
                y += TILE;
            }
        };
        for (n, layer) in frame.layers.iter().enumerate() {
            let base = n == 0 && !layer.fixed && !frame.clear;
            if n == 0 && !base && !frame.clear {
                want(self, 0..0, (0, 0), true, (0, false));
            }
            if layer.bar {
                continue;
            }
            let start = if layer.fixed { frame.origin } else { (0, 0) };
            let at = (n as u32, layer.fixed);
            want(self, layer.start..layer.end, start, base, at);
        }
        self.scratch = commands;
        drop(keying);
        if jobs.len() < 2 || (self.local_strips && self.simple_strip(frame, &jobs)) {
            return;
        }
        let pool = pool(self.threads);
        let _span = crate::profile::span(crate::profile::Phase::Raster);
        crate::profile::count(|c| {
            c.rasters += jobs.len() as u64;
            c.page_rasters += jobs.iter().filter(|j| j.opaque).count() as u64;
        });
        let started = std::time::Instant::now();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let done = std::sync::Mutex::new(Vec::with_capacity(jobs.len()));
        let spare = std::sync::Mutex::new(std::mem::take(&mut self.spare));
        let work = || {
            RENDERER.with_borrow_mut(|renderer| {
                let (renderer, rgba) = renderer.get_or_insert_with(tile_renderer);
                loop {
                    let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(job) = jobs.get(at) else { break };
                    let size = (TILE, TILE);
                    let commands = &job.commands;
                    raster(
                        renderer, frame, commands, job.origin, size, 0, job.opaque, rgba,
                    );
                    let memory = lock(&spare).pop().unwrap_or_default();
                    let mut tile = Tile::new(job.key, TILE, TILE, rgba, job.opaque, memory);
                    let origin = (job.origin.0.into(), job.origin.1.into());
                    tile.marks = patch::marks(frame, commands, origin);
                    lock(&done).push(tile);
                }
            });
        };
        match &pool {
            // This thread takes its share.
            Some(pool) => pool.in_place_scope(|scope| {
                for _ in 1..self.threads.min(jobs.len()) {
                    scope.spawn(|_| work());
                }
                work();
            }),
            None => work(),
        }
        let done = done.into_inner().unwrap_or_else(|e| e.into_inner());
        self.spare = spare.into_inner().unwrap_or_else(|e| e.into_inner());
        self.stats.raster_ms += started.elapsed().as_secs_f64() * 1000.0;
        for tile in done {
            self.stats.rasterized += 1;
            self.tiles.insert(
                tile.key,
                Slot {
                    tile: Rc::new(tile),
                    used: self.generation,
                    made: self.generation,
                },
            );
        }
    }

    /// The pieces of a track or a thumb: its own bounds, cut to tiles. Their
    /// keys do not say where they are, so one that moved is not drawn again.
    fn place_bar(
        &mut self,
        frame: &Frame,
        range: std::ops::Range<u32>,
        commands: &mut Vec<u32>,
        out: &mut Vec<Placed>,
    ) {
        let region = Rect::new(0.0, 0.0, frame.region.0 as f64, frame.region.1 as f64);
        let bounds = frame.items[range.start as usize..range.end as usize]
            .iter()
            .map(|item| item.bounds)
            .filter(|b| b.width() > 0.0 && b.height() > 0.0)
            .reduce(|a, b| a.union(b));
        let Some(bounds) = bounds.map(|b| b.intersect(region).expand()) else {
            return;
        };
        let (right, bottom) = (bounds.x1 as u32, bounds.y1 as u32);
        for y in (bounds.y0 as u32..bottom).step_by(TILE as usize) {
            for x in (bounds.x0 as u32..right).step_by(TILE as usize) {
                let size = (TILE.min(right - x), TILE.min(bottom - y));
                let rect = Rect::new(
                    x as f64,
                    y as f64,
                    (x + size.0) as f64,
                    (y + size.1) as f64,
                );
                if frame.layer_commands_in(range.clone(), rect, commands) {
                    let tile = self.get(frame, commands, (x as i32, y as i32), size, false, None);
                    out.push(Placed {
                        x: x as i32 - frame.origin.0 as i32,
                        y: y as i32 - frame.origin.1 as i32,
                        tile,
                        alpha: true,
                    });
                }
            }
        }
    }

    /// Tiles for the commands of `range` over the region, the first one at
    /// `start` (region coordinates). An opaque grid has every tile; one
    /// with alpha only those in which something is drawn.
    fn place_grid(
        &mut self,
        frame: &Frame,
        range: std::ops::Range<u32>,
        start: (u32, u32),
        opaque: bool,
        layer: (u32, bool),
        commands: &mut Vec<u32>,
        out: &mut Vec<Placed>,
    ) {
        let mut y = start.1;
        while y < frame.region.1 {
            let mut x = start.0;
            while x < frame.region.0 {
                let rect = Rect::new(x as f64, y as f64, (x + TILE) as f64, (y + TILE) as f64);
                let keying = crate::profile::span(crate::profile::Phase::Key);
                let draws = frame.layer_commands_in(range.clone(), rect, commands);
                drop(keying);
                if opaque || draws {
                    let origin = (x as i32, y as i32);
                    let place = Some(frame.place(layer, origin, opaque));
                    let tile = self.get(frame, commands, origin, (TILE, TILE), opaque, place);
                    out.push(Placed {
                        x: x as i32 - frame.origin.0 as i32,
                        y: y as i32 - frame.origin.1 as i32,
                        tile,
                        alpha: !opaque,
                    });
                }
                x += TILE;
            }
            y += TILE;
        }
    }

    /// How to make the tile at a place out of the one the last frame had there,
    /// when only a small part of it changed.
    fn patch(
        &self,
        frame: &Frame,
        place: Place,
        commands: &[u32],
        origin: (i32, i32),
    ) -> Option<Patch> {
        let before = self.tiles.get(self.places.get(&place)?)?;
        Patch::new(&before.tile, frame, commands, origin)
    }

    /// The raster of `commands` in the rectangle at `origin` (region
    /// coordinates) of `size`, at most a tile, from the cache or made now. `opaque` puts it
    /// over white; otherwise it keeps premultiplied alpha.
    fn get(
        &mut self,
        frame: &Frame,
        commands: &[u32],
        origin: (i32, i32),
        size: (u32, u32),
        opaque: bool,
        place: Option<Place>,
    ) -> Rc<Tile> {
        let keying = crate::profile::span(crate::profile::Phase::Key);
        let key = frame.key(
            commands,
            (origin.0 as f64, origin.1 as f64),
            size,
            opaque as u64,
        );
        drop(keying);
        self.stats.lookups += 1;
        if let Some(place) = place {
            self.placing.insert(place, key);
        }
        if let Some(slot) = self.tiles.get_mut(&key) {
            slot.used = self.generation;
            return slot.tile.clone();
        }
        let _span = crate::profile::span(crate::profile::Phase::Raster);
        crate::profile::count(|c| {
            c.rasters += 1;
            c.page_rasters += opaque as u64;
        });
        let started = std::time::Instant::now();
        let patch = place.and_then(|place| self.patch(frame, place, commands, origin));
        let patched = patch.is_some();
        let raster_whole = |memory: Vec<u32>| {
            RENDERER.with_borrow_mut(|renderer| {
                let (renderer, rgba) = renderer.get_or_insert_with(tile_renderer);
                raster(
                    renderer,
                    frame,
                    commands,
                    origin,
                    (TILE, TILE),
                    0,
                    opaque,
                    rgba,
                );
                if size == (TILE, TILE) {
                    return Tile::new(key, TILE, TILE, rgba, opaque, memory);
                }
                // A layer piece: the part of a tile it covers.
                let (w, h) = (size.0.min(TILE), size.1.min(TILE));
                let rows = rgba.chunks_exact(TILE as usize * 4).take(h as usize);
                let cropped: Vec<u8> = rows
                    .flat_map(|row| &row[..w as usize * 4])
                    .copied()
                    .collect();
                Tile::new(key, w, h, &cropped, opaque, memory)
            })
        };
        let mut tile = match patch {
            Some(patch) => {
                let from = self.tiles[&patch.key].tile.clone();
                let memory = self.spare.pop().unwrap_or_default();
                patch.make(key, &from, memory, frame, commands, origin, opaque)
            }
            None => raster_whole(self.spare.pop().unwrap_or_default()),
        };
        if patched {
            self.stats.patched += 1;
            crate::profile::count(|c| c.patches += 1);
            if blitz_dom::verifying() {
                tile.verify(&raster_whole(Vec::new()));
            }
        } else if place.is_some() {
            let origin = (origin.0.into(), origin.1.into());
            tile.marks = patch::marks(frame, commands, origin);
        }
        self.stats.rasterized += 1;
        self.stats.raster_ms += started.elapsed().as_secs_f64() * 1000.0;
        let tile = Rc::new(tile);
        self.tiles.insert(
            key,
            Slot {
                tile: tile.clone(),
                used: self.generation,
                made: self.generation,
            },
        );
        tile
    }
}

thread_local! {
    /// Pixels of a tile on their way to its rows.
    static PIXELS: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The renderer of tiles of this thread, with the images it converted.
    static RENDERER: std::cell::RefCell<Option<(VelloCpuImageRenderer, Vec<u8>)>> =
        const { std::cell::RefCell::new(None) };
}

/// A renderer of tiles and the pixels it draws into.
fn tile_renderer() -> (VelloCpuImageRenderer, Vec<u8>) {
    (VelloCpuImageRenderer::new(TILE, TILE), Vec::new())
}

/// Keeps the memory of a fresh tile nobody else has.
fn keep(spare: &mut Vec<Vec<u32>>, tile: Rc<Tile>) {
    if spare.len() < SPARE
        && let Ok(tile) = Rc::try_unwrap(tile)
        && let Pixels::Fresh(memory) = tile.pixels.into_inner()
    {
        spare.push(memory);
    }
}

fn lock<T>(of: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

static POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();

/// The threads that help the one that draws, started the first time they are
/// needed. They sleep in between.
fn pool(threads: usize) -> Option<&'static rayon::ThreadPool> {
    if threads < 2 {
        return None;
    }
    let start = || {
        rayon::ThreadPoolBuilder::new()
            .num_threads(raster_threads().0.max(2) - 1)
            .thread_name(|n| format!("tiles {n}"))
            .build()
            .ok()
    };
    POOL.get_or_init(start).as_ref()
}

/// Thread count and whether it was automatic: `KRATE_RENDER_THREADS`, or the
/// machine's cores up to four (more gains little: a frame seldom misses
/// more tiles than that after the first one).
fn raster_threads() -> (usize, bool) {
    if let Ok(value) = std::env::var("KRATE_RENDER_THREADS")
        && let Ok(n) = value.parse::<usize>()
    {
        return (n.clamp(1, 32), false);
    }
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(4);
    (threads, true)
}

/// A picture drawn in place of commands: the filtered content of a layer,
/// or the filtered backdrop under one.
struct Picture {
    image: peniko::ImageBrush,
    /// Where its corner goes in the raster.
    at: (f64, f64),
}

fn picture(rgba: Vec<u8>, width: u32, height: u32, at: (f64, f64)) -> Picture {
    Picture {
        image: peniko::ImageBrush::new(peniko::ImageData {
            data: peniko::Blob::new(std::sync::Arc::new(rgba)),
            format: peniko::ImageFormat::Rgba8,
            alpha_type: peniko::ImageAlphaType::AlphaPremultiplied,
            width,
            height,
        }),
        at,
    }
}

/// Filters inside filters: how deep a raster follows them.
const FILTER_DEPTH: u32 = 3;

/// Premultiplied RGBA of `commands` in the rectangle at `origin` (region
/// coordinates) of `size`. Layers with a filter or a backdrop filter are
/// rendered apart first (see `filter.rs`) and drawn as pictures.
fn raster(
    renderer: &mut VelloCpuImageRenderer,
    frame: &Frame,
    commands: &[u32],
    origin: (i32, i32),
    size: (u32, u32),
    depth: u32,
    canvas: bool,
    rgba: &mut Vec<u8>,
) {
    // By the index of the push: the backdrop under it, its content.
    let mut pictures: HashMap<u32, (Option<Picture>, Option<Picture>)> = HashMap::new();
    if depth < FILTER_DEPTH {
        let mut skip_to = 0u32;
        for &i in commands {
            if i < skip_to {
                continue;
            }
            let item = &frame.items[i as usize];
            // The CPU backend treats luminance as alpha. Convert the
            // composited mask on this tile before applying it to the layer.
            if let RenderCommand::PushMaskLayer(mask) = &frame.scene.commands[i as usize]
                && mask.mode == MaskMode::Luminance
            {
                let list: Vec<_> = (i + 1..item.pair).collect();
                let mut pixels = Vec::new();
                raster(
                    renderer,
                    frame,
                    &list,
                    origin,
                    size,
                    depth + 1,
                    false,
                    &mut pixels,
                );
                // The channels are already multiplied by alpha.
                for pixel in pixels.chunks_exact_mut(4) {
                    let luma = (2126 * u32::from(pixel[0])
                        + 7152 * u32::from(pixel[1])
                        + 722 * u32::from(pixel[2])
                        + 5000)
                        / 10000;
                    pixel.fill(luma as u8);
                }
                let image = picture(pixels, size.0, size.1, (0.0, 0.0));
                pictures.insert(i, (None, Some(image)));
                skip_to = item.pair + 1;
                continue;
            }
            if item.filter.is_none() && (item.backdrop.is_none() || item.composited) {
                continue;
            }
            let mut under = None;
            if let Some(steps) = item.backdrop.as_ref().filter(|_| !item.composited) {
                let area = frame.backdrop_area(i, (origin.0 as f64, origin.1 as f64), size, steps);
                if let Some((x, y, w, h)) = area {
                    let mut list = Vec::new();
                    frame.layer_commands_in(
                        0..i,
                        Rect::new(
                            x as f64,
                            y as f64,
                            (x + w as i32) as f64,
                            (y + h as i32) as f64,
                        ),
                        &mut list,
                    );
                    let mut sub = VelloCpuImageRenderer::new(w, h);
                    let mut rgba = Vec::new();
                    raster(
                        &mut sub,
                        frame,
                        &list,
                        (x, y),
                        (w, h),
                        depth + 1,
                        false,
                        &mut rgba,
                    );
                    // The canvas is under everything.
                    over_white(&mut rgba);
                    // Only the part inside the layer shows.
                    let tile = Rect::new(
                        origin.0 as f64,
                        origin.1 as f64,
                        (origin.0 + size.0 as i32) as f64,
                        (origin.1 + size.1 as i32) as f64,
                    );
                    let shown = item.bounds.intersect(tile);
                    let within = |v: f64, start: i32, end: u32| {
                        (v - start as f64).clamp(0.0, end as f64) as usize
                    };
                    let shown = (
                        within(shown.x0.floor(), x, w),
                        within(shown.y0.floor(), y, h),
                        within(shown.x1.ceil(), x, w),
                        within(shown.y1.ceil(), y, h),
                    );
                    filter::apply_within(&mut rgba, w as usize, h as usize, steps, shown);
                    under = Some(picture(
                        rgba,
                        w,
                        h,
                        ((x - origin.0) as f64, (y - origin.1) as f64),
                    ));
                }
            }
            let mut content = None;
            if let Some(steps) = &item.filter {
                let reach = filter::reach(steps) as i32;
                let (x, y) = (origin.0 - reach, origin.1 - reach);
                let (w, h) = (size.0 + 2 * reach as u32, size.1 + 2 * reach as u32);
                let list: Vec<u32> = (i + 1..item.pair).collect();
                let mut sub = VelloCpuImageRenderer::new(w, h);
                let mut rgba = Vec::new();
                raster(
                    &mut sub,
                    frame,
                    &list,
                    (x, y),
                    (w, h),
                    depth + 1,
                    false,
                    &mut rgba,
                );
                // The tile shows; the margin around it is what the filter
                // reads.
                let shown = (
                    reach as usize,
                    reach as usize,
                    reach as usize + size.0 as usize,
                    reach as usize + size.1 as usize,
                );
                filter::apply_within(&mut rgba, w as usize, h as usize, steps, shown);
                content = Some(picture(rgba, w, h, (-reach as f64, -reach as f64)));
                skip_to = item.pair + 1;
            }
            pictures.insert(i, (under, content));
        }
    }
    let shift = Affine::translate((-origin.0 as f64, -origin.1 as f64));
    renderer.reset();
    let text = glyphs::text_rendering().map(|how| {
        let moved = Vec2::new(-origin.0 as f64, -origin.1 as f64);
        let list = commands.iter().map(move |&i| {
            let cmd = &frame.scene.commands[i as usize];
            (i, cmd, frame.items[i as usize].bounds + moved)
        });
        Text::new(how, list, shift, size, depth == 0)
    });
    renderer.render_to_vec(
        |painter| {
            let mut skip_to = 0u32;
            for &i in commands {
                if i < skip_to {
                    continue;
                }
                let cmd = &frame.scene.commands[i as usize];
                if let RenderCommand::Fill(fill) = cmd
                    && gradient::fill(painter, fill, frame, i, origin, size)
                {
                    continue;
                }
                if let RenderCommand::PushMaskLayer(mask) = cmd
                    && let Some((_, Some(image))) = pictures.get(&i)
                {
                    painter.push_mask_layer(
                        mask.fill,
                        MaskMode::Alpha,
                        shift * mask.transform,
                        &mask.clip,
                    );
                    painter.draw_image(image.image.as_ref(), Affine::IDENTITY);
                    painter.pop_layer();
                    skip_to = frame.items[i as usize].pair + 1;
                    continue;
                }
                let RenderCommand::PushLayer(c) = cmd else {
                    if !text.as_ref().is_some_and(|text| text.draw(painter, i)) {
                        replay(painter, cmd, shift);
                    }
                    continue;
                };
                // One without filters, or whose backdrop is there already.
                let (under, content) = pictures.get(&i).unwrap_or(&(None, None));
                if let Some(under) = under {
                    // The filtered backdrop shows inside the layer's shape.
                    painter.push_clip_layer(c.fill, shift * c.transform, &c.clip);
                    painter.draw_image(under.image.as_ref(), Affine::translate(under.at));
                    painter.pop_layer();
                }
                match content {
                    Some(content) => {
                        // The filtered picture takes the layer's place; its
                        // clip already has room for what the filter adds.
                        let everything = Rect::new(0.0, 0.0, size.0 as f64, size.1 as f64);
                        painter.push_layer(
                            c.fill,
                            c.blend,
                            c.alpha,
                            Affine::IDENTITY,
                            &everything,
                            None,
                            None,
                        );
                        painter.draw_image(content.image.as_ref(), Affine::translate(content.at));
                        painter.pop_layer();
                        skip_to = frame.items[i as usize].pair + 1;
                    }
                    None => painter.push_layer(
                        c.fill,
                        c.blend,
                        c.alpha,
                        shift * c.transform,
                        &c.clip,
                        None,
                        None,
                    ),
                }
            }
        },
        rgba,
    );
    if let Some(text) = text.filter(Text::waiting) {
        // Subpixel text needs the pixels it will be seen on.
        if canvas {
            over_white(rgba);
        }
        text.finish(rgba);
    }
}

/// Foreground only. The background under a projected element remains
/// visible through its transparent pixels and outside its corners.
pub(crate) fn raster_surface(scene: Scene, width: u32, height: u32, scale: f64) -> Vec<u8> {
    raster_scene(scene, width, height, scale, (0, 0), false)
}

/// A recorded scene in one raster, its text drawn as that of tiles is.
pub(crate) fn raster_scene(
    mut scene: Scene,
    width: u32,
    height: u32,
    scale: f64,
    page_origin: (i64, i64),
    canvas: bool,
) -> Vec<u8> {
    let layers = split_layers(&mut scene);
    let items = describe(&scene, (width, height), scale);
    let commands: Vec<u32> = (0..items.len() as u32).collect();
    let frame = Frame {
        scene,
        items,
        width,
        height,
        clear: !canvas,
        origin: (0, 0),
        region: (width, height),
        page_origin,
        scale,
        layers,
    };
    let mut renderer = VelloCpuImageRenderer::new(width, height);
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    let size = (width, height);
    raster(
        &mut renderer,
        &frame,
        &commands,
        (0, 0),
        size,
        0,
        canvas,
        &mut rgba,
    );
    if canvas {
        over_white(&mut rgba);
    }
    rgba
}

/// The viewport of a frame as opaque RGBA8, rasterized tile by tile without
/// a cache. This is the document's own picture: a pixel of the page comes
/// out the same wherever the viewport is, because every tile is rasterized
/// from its own corner of the page. (One raster of the whole viewport would
/// differ from it in the last bit of some edge pixels with every scroll
/// position, since the rasterizer works in 32-bit floats.)
pub fn raster_frame(frame: &Frame) -> Vec<u8> {
    let mut cache = TileCache::new();
    cache.budget = Some(usize::MAX);
    let placed = cache.page(frame);
    compose(&placed, frame.width, frame.height)
}

/// A premultiplied `0xAARRGGBB` pixel over another. Without `ALPHA` the one under
/// is opaque, and so is the result.
#[inline(always)]
fn over<const ALPHA: bool>(under: u32, px: u32) -> u32 {
    let keep = 255 - (px >> 24);
    let mix = |shift: u32| {
        let (c, u) = ((px >> shift) & 0xff, (under >> shift) & 0xff);
        (c + (u * keep + 127) / 255).min(255) << shift
    };
    let alpha = if ALPHA { mix(24) } else { 0xff00_0000 };
    alpha | mix(16) | mix(8) | mix(0)
}

/// A rectangle of pixels that tiles are copied into.
pub struct Target<'a> {
    /// `0xAARRGGBB`. [`blit`] leaves opaque ones where it draws.
    pub pixels: &'a mut [u32],
    pub width: u32,
    /// The part that is drawn into: left, top, right, bottom.
    pub clip: [i32; 4],
}

/// Puts placed tiles over what is in `to`, moved by `by`.
pub fn blit(to: &mut Target, placed: &[Placed], by: (i32, i32)) {
    dispatch!(Level::new(), simd => blit_with::<_, false>(simd, to, placed, by));
}

/// The same into premultiplied `0xAARRGGBB` pixels, for a window that shows what
/// is behind it.
pub fn blit_clear(to: &mut Target, placed: &[Placed], by: (i32, i32)) {
    dispatch!(Level::new(), simd => blit_with::<_, true>(simd, to, placed, by));
}

#[inline(always)]
fn blit_with<S: Simd, const ALPHA: bool>(_: S, to: &mut Target, placed: &[Placed], by: (i32, i32)) {
    let [left, top, right, bottom] = to.clip;
    for p in placed {
        let t = &*p.tile;
        let (px, py) = (p.x + by.0, p.y + by.1);
        let (w, h) = (t.width as i32, t.height as i32);
        let (x0, x1) = (px.max(left), (px + w).min(right));
        let (y0, y1) = (py.max(top), (py + h).min(bottom));
        if x0 >= x1 || t.coverage == Coverage::Clear {
            continue;
        }
        let pixels = t.pixels.borrow();
        for y in y0..y1 {
            let at = y as usize * to.width as usize;
            let out = &mut to.pixels[at + x0 as usize..at + x1 as usize];
            let (row, x) = ((y - py) as usize, (x0 - px) as usize);
            match &*pixels {
                Pixels::Fresh(pixels) => {
                    let from = row * w as usize + x;
                    out.copy_from_slice(&pixels[from..from + out.len()]);
                }
                Pixels::Rows(rows) => rows.draw(row, x, out, over::<ALPHA>),
            }
        }
    }
}

/// Premultiplied pixels over the white canvas a browser shows.
pub fn over_white(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a != 255 {
            for c in &mut px[..3] {
                *c = (*c as u32 + 255 - a).min(255) as u8;
            }
            px[3] = 255;
        }
    }
}

/// Copies placed tiles into a viewport-sized RGBA buffer.
pub fn compose(placed: &[Placed], width: u32, height: u32) -> Vec<u8> {
    let mut pixels = vec![0x00ff_ffff; (width * height) as usize];
    let clip = [0, 0, width as i32, height as i32];
    let mut to = Target {
        pixels: &mut pixels,
        width,
        clip,
    };
    blit(&mut to, placed, (0, 0));
    let mut rgba = Vec::new();
    opaque_rgba(&pixels, &mut rgba);
    rgba
}

fn opaque_rgba(pixels: &[u32], out: &mut Vec<u8>) {
    out.resize(pixels.len() * 4, 0);
    for (out, px) in out.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
        let v = 0xff00_0000 | (px & 0xff00) | (px & 0xff) << 16 | (px >> 16) & 0xff;
        *out = v.to_le_bytes();
    }
}

impl TileCache {
    /// The backdrop of the layer that command `push` opens: what is placed
    /// before it, filtered, in the shape of the layer.
    ///
    /// A filter looks no further than the viewport, where browsers have nothing
    /// either: the pixels at its edge go on.
    fn backdrop(
        &mut self,
        frame: &Frame,
        push: u32,
        under: &[Placed],
        known: &[Rc<Tile>],
    ) -> Option<Placed> {
        let item = &frame.items[push as usize];
        let steps = item.backdrop.as_deref()?;
        let RenderCommand::PushLayer(layer) = &frame.scene.commands[push as usize] else {
            return None;
        };
        let origin = Vec2::new(frame.origin.0.into(), frame.origin.1.into());
        let viewport = Rect::new(0.0, 0.0, frame.width.into(), frame.height.into());
        let shown = (item.bounds - origin).intersect(viewport).expand();
        if shown.width() <= 0.0 || shown.height() <= 0.0 {
            return None;
        }
        let reach = f64::from(filter::reach(steps));
        let area = shown.inflate(reach, reach).intersect(viewport);
        let (left, top) = (area.x0 as i32, area.y0 as i32);
        let (width, height) = (area.width() as u32, area.height() as u32);

        let mut h = DefaultHasher::new();
        (item.hash, left, top, width, height).hash(&mut h);
        quantize(item.anchor.x - origin.x).hash(&mut h);
        quantize(item.anchor.y - origin.y).hash(&mut h);
        let shape = h.finish();
        let near: Vec<Placed> = under
            .iter()
            .filter(|p| {
                let (w, h) = (f64::from(p.tile.width), f64::from(p.tile.height));
                let at = Point::new(p.x.into(), p.y.into());
                overlaps(area, Rect::from_origin_size(at, (w, h)))
            })
            .cloned()
            .collect();
        for p in &near {
            (p.tile.key, p.x, p.y).hash(&mut h);
        }
        let key = h.finish();
        let at = |tile: Rc<Tile>| Placed {
            x: shown.x0 as i32,
            y: shown.y0 as i32,
            tile,
            alpha: true,
        };
        if let Some(tile) = known.iter().find(|tile| tile.key == key) {
            return Some(at(tile.clone()));
        }

        let _span = crate::profile::span(crate::profile::Phase::Raster);
        crate::profile::count(|c| c.backdrops += 1);
        let (mut pixels, mut rgba) = std::mem::take(&mut self.under);
        pixels.clear();
        pixels.resize((width * height) as usize, 0x00ff_ffff);
        let mut to = Target {
            pixels: &mut pixels,
            width,
            clip: [0, 0, width as i32, height as i32],
        };
        blit(&mut to, &near, (-left, -top));
        opaque_rgba(&pixels, &mut rgba);
        let part = (
            (shown.x0 - area.x0) as usize,
            (shown.y0 - area.y0) as usize,
            (shown.x1 - area.x0) as usize,
            (shown.y1 - area.y0) as usize,
        );
        filter::apply_within(&mut rgba, width as usize, height as usize, steps, part);

        let mut cut = Vec::with_capacity((part.2 - part.0) * (part.3 - part.1) * 4);
        for row in rgba
            .chunks_exact(width as usize * 4)
            .take(part.3)
            .skip(part.1)
        {
            cut.extend_from_slice(&row[part.0 * 4..part.2 * 4]);
        }
        self.under = (pixels, rgba);
        let (width, height) = (shown.width() as u32, shown.height() as u32);
        let [a, b, c, d, e, f] = layer.transform.as_coeffs();
        let on_pixels = |r: Rect| r == r.round();
        let whole = b == 0.0
            && c == 0.0
            && is_rect(&layer.clip)
            && on_pixels(
                Affine::new([a, b, c, d, e, f]).transform_rect_bbox(layer.clip.bounding_box()),
            );
        if !whole {
            let place = Affine::translate(-(origin + shown.origin().to_vec2())) * layer.transform;
            let mask = self.mask(shape, layer, place, (width, height));
            for (px, alpha) in cut.as_chunks_mut::<4>().0.iter_mut().zip(mask) {
                for v in px {
                    *v = ((u32::from(*v) * u32::from(*alpha) + 127) / 255) as u8;
                }
            }
        }
        let memory = self.spare.pop().unwrap_or_default();
        Some(at(Rc::new(Tile::new(
            key, width, height, &cut, whole, memory,
        ))))
    }

    /// How much of each pixel the clip of a layer covers.
    fn mask(
        &mut self,
        shape: u64,
        layer: &anyrender::recording::LayerCommand,
        place: Affine,
        (width, height): (u32, u32),
    ) -> &[u8] {
        let found = self.masks.iter().position(|(key, _)| *key == shape);
        let at = found.unwrap_or_else(|| {
            let mut rgba = Vec::new();
            VelloCpuImageRenderer::new(width, height).render_to_vec(
                |painter| {
                    let white = peniko::Color::WHITE;
                    let aa = anyrender::AntiAliasing::Enabled;
                    painter.fill(layer.fill, place, white, None, &layer.clip, aa);
                },
                &mut rgba,
            );
            if self.masks.len() >= 8 {
                self.masks.remove(0);
            }
            let alpha = rgba.as_chunks::<4>().0.iter().map(|px| px[3]).collect();
            self.masks.push((shape, alpha));
            self.masks.len() - 1
        });
        &self.masks[at].1
    }
}

impl Frame {
    /// A number for everything the frame shows.
    pub fn fingerprint(&self) -> u64 {
        let mut h = DefaultHasher::new();
        (self.width, self.height, self.page_origin, self.origin).hash(&mut h);
        for item in &self.items {
            item.hash.hash(&mut h);
            quantize(item.anchor.x).hash(&mut h);
            quantize(item.anchor.y).hash(&mut h);
        }
        h.finish()
    }
}

#[test]
fn local_scroll_strip_matches_parallel_tiles() {
    let mut options = crate::Options::new("", "index.html");
    options.viewport = (TILE * 5, TILE * 3);
    options.fonts.system = true;
    let rows: String = (0..120).map(|i| format!("<p>Row {i}</p>")).collect();
    let html = format!(
        "<style>body {{margin:0}} p {{height:32px;margin:0;border-bottom:1px solid #ccc}}\
         p:nth-child(59) {{background:linear-gradient(to right, red, blue)}}</style>{rows}"
    );
    let mut doc = crate::Doc::load(&html, &options);
    let mut local = TileCache::new();
    if std::env::var("KRATE_RENDER_THREADS").is_ok_and(|s| s.parse::<usize>().is_ok()) {
        assert!(!local.local_strips);
    }
    local.local_strips = true;
    let mut parallel = TileCache::new();
    parallel.threads = 4;
    parallel.local_strips = false;
    // First paint, thin strip, two rows, too many jobs, gradient, clear.
    for step in [0, 1, 3, 4, 5, 6] {
        local.threads = if step == 4 { 2 } else { 4 };
        doc.scroll_viewport_to(0.0, f64::from(step * TILE));
        doc.resolve();
        let mut frame = doc.record();
        frame.clear = step == 6;
        let before = local.stats().rasterized;
        let other = parallel.stats().rasterized;
        local.fill(&frame);
        parallel.fill(&frame);
        assert!(parallel.stats().rasterized > other);
        assert_eq!(local.stats().rasterized == before, step == 1, "step {step}");
        let actual = compose(&local.page(&frame), frame.width, frame.height);
        let expected = compose(&parallel.page(&frame), frame.width, frame.height);
        assert!(actual == expected);
    }
}
