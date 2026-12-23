//! The viewport as a recorded list of drawing commands, and its CPU raster
//! in tiles that are aligned to the page and keyed by what they show, so
//! that scrolling and small changes rasterize only tiles whose content is
//! new.

use crate::filter::{self, Step};
use anyrender::recording::RenderCommand;
use anyrender::{ImageRenderer, Paint, PaintScene, Scene};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::BaseDocument;
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape, Vec2};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

/// Side of a tile in device pixels.
pub const TILE: u32 = 256;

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
}

/// The drawing commands for the viewport and the tiles around it.
pub struct Frame {
    pub scene: Scene,
    pub items: Vec<Item>,
    /// Viewport size in device pixels.
    pub width: u32,
    pub height: u32,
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
    /// Drawn by `position: fixed` boxes of the viewport: it stays where it
    /// is in the window whatever the scroll offset.
    pub fixed: bool,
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
        blitz_paint::paint_scene_overscan(
            &mut scene,
            doc,
            scale,
            region.0,
            region.1,
            origin.0 as f64,
            origin.1 as f64,
        );
        drop(recording);
        let _span = crate::profile::span(crate::profile::Phase::Describe);
        let layers = split_layers(&mut scene);
        let items = describe(&scene, region, scale);
        crate::profile::count(|c| c.commands += items.len() as u64);
        Self {
            scene,
            items,
            width,
            height,
            origin,
            region,
            page_origin: (sx as i64 - origin.0 as i64, sy as i64 - origin.1 as i64),
            scale,
            layers,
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
                        draws |= item.backdrop.is_some();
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
            if let Some(steps) = &item.backdrop {
                // What lies under the layer within the filter's reach
                // shows through it, also from other layers of the frame.
                if let Some((x, y, w, hh)) = self.backdrop_area(i, origin, size, steps) {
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
        let x0 = (shown.x0 - reach).floor() as i32;
        let y0 = (shown.y0 - reach).floor() as i32;
        let x1 = (shown.x1 + reach).ceil() as i32;
        let y1 = (shown.y1 + reach).ceil() as i32;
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
    let is_mark = |cmd: &RenderCommand| match cmd {
        RenderCommand::PushClipLayer(c) => {
            c.transform == Affine::IDENTITY && c.clip.bounding_box() == blitz_paint::FIXED_MARK
        }
        _ => false,
    };
    let mut layers = Vec::new();
    if scene.commands.iter().any(is_mark) {
        // For every open layer: `Some(start)` for a marker at the top
        // level, `None` for a marker below it, and nothing kept for others.
        enum Open {
            Other,
            Mark(Option<u32>),
        }
        let mut stack: Vec<Open> = Vec::new();
        let mut keep = Vec::with_capacity(scene.commands.len());
        let mut kept = 0u32;
        let mut fixed: Vec<(u32, u32)> = Vec::new();
        for cmd in &scene.commands {
            let keep_this = match cmd {
                _ if is_mark(cmd) => {
                    stack.push(Open::Mark(stack.is_empty().then_some(kept)));
                    false
                }
                RenderCommand::PushLayer(_)
                | RenderCommand::PushClipLayer(_)
                | RenderCommand::PushMaskLayer(_) => {
                    stack.push(Open::Other);
                    true
                }
                RenderCommand::PopLayer => match stack.pop() {
                    Some(Open::Mark(start)) => {
                        if let Some(start) = start.filter(|&start| start < kept) {
                            fixed.push((start, kept));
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
        for (start, end) in fixed {
            if start > at {
                layers.push(Layer {
                    start: at,
                    end: start,
                    fixed: false,
                });
            }
            // Two fixed boxes in a row are one layer.
            match layers.last_mut() {
                Some(last) if last.fixed && last.end == start => last.end = end,
                _ => layers.push(Layer {
                    start,
                    end,
                    fixed: true,
                }),
            }
            at = end;
        }
        if (at as usize) < scene.commands.len() {
            layers.push(Layer {
                start: at,
                end: scene.commands.len() as u32,
                fixed: false,
            });
        }
    }
    if layers.is_empty() {
        layers.push(Layer {
            start: 0,
            end: scene.commands.len() as u32,
            fixed: false,
        });
    }
    layers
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
                format!("{:?}", c.fill).hash(&mut h);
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
                format!("{:?}{:?}", c.fill, c.anti_aliasing).hash(&mut h);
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
                c.normalized_coords.hash(&mut h);
                hash_f64(&mut h, c.embolden.x);
                hash_f64(&mut h, c.embolden.y);
                format!("{:?}{:?}", c.style, c.anti_aliasing).hash(&mut h);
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
    pixels: std::cell::RefCell<Vec<u8>>,
    coverage: std::cell::OnceCell<Coverage>,
    runs: std::cell::OnceCell<Vec<Run>>,
}

/// Pixels `start..end` of row `row` of a tile, all of one coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub row: u16,
    pub start: u16,
    pub end: u16,
    pub coverage: Coverage,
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
    fn new(key: u64, width: u32, height: u32, rgba: Vec<u8>) -> Self {
        Self {
            key,
            width,
            height,
            pixels: std::cell::RefCell::new(rgba),
            coverage: std::cell::OnceCell::new(),
            runs: std::cell::OnceCell::new(),
        }
    }

    /// The rows as runs of opaque, clear and mixed pixels, found the first
    /// time they are asked for, while the tile has its pixels.
    pub fn runs(&self) -> &[Run] {
        self.runs.get_or_init(|| {
            let pixels = self.pixels.borrow();
            let kind = |a: u8| match a {
                255 => Coverage::Opaque,
                0 => Coverage::Clear,
                _ => Coverage::Mixed,
            };
            let mut runs = Vec::new();
            for (row, line) in pixels
                .chunks_exact(self.width as usize * 4)
                .take(self.height as usize)
                .enumerate()
            {
                let mut start = 0usize;
                let mut current = None;
                for (x, px) in line.as_chunks::<4>().0.iter().enumerate() {
                    let k = kind(px[3]);
                    if current != Some(k) {
                        if let Some(coverage) = current {
                            runs.push(Run {
                                row: row as u16,
                                start: start as u16,
                                end: x as u16,
                                coverage,
                            });
                        }
                        current = Some(k);
                        start = x;
                    }
                }
                if let Some(coverage) = current {
                    runs.push(Run {
                        row: row as u16,
                        start: start as u16,
                        end: self.width as u16,
                        coverage,
                    });
                }
            }
            runs
        })
    }

    /// Found from the pixels the first time it is asked, while the tile
    /// has them.
    pub fn coverage(&self) -> Coverage {
        *self.coverage.get_or_init(|| {
            let pixels = self.pixels.borrow();
            let alpha = pixels.as_chunks::<4>().0.iter().map(|px| px[3]);
            let (mut opaque, mut clear) = (true, true);
            for a in alpha {
                opaque &= a == 255;
                clear &= a == 0;
            }
            match (opaque, clear) {
                (true, _) => Coverage::Opaque,
                (_, true) => Coverage::Clear,
                _ => Coverage::Mixed,
            }
        })
    }

    /// RGBA8. Opaque over white for a page tile, premultiplied alpha for a
    /// layer. Empty after `release`.
    pub fn pixels(&self) -> std::cell::Ref<'_, Vec<u8>> {
        self.pixels.borrow()
    }

    /// Frees the pixels and returns them. For a window that keeps its own
    /// copy (a texture): the cache then only remembers that the content
    /// exists.
    pub fn release(&self) -> Vec<u8> {
        std::mem::take(&mut *self.pixels.borrow_mut())
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TileStats {
    /// Tiles looked up since the cache was made.
    pub lookups: u64,
    /// Of those, rasterized because no tile had the key.
    pub rasterized: u64,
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
    used: u64,
}

pub struct TileCache {
    tiles: HashMap<u64, Slot>,
    renderer: Option<VelloCpuImageRenderer>,
    generation: u64,
    /// Tiles unused for this many frames are dropped once the cache holds
    /// more than `budget` bytes.
    pub keep_frames: u64,
    pub budget: usize,
    stats: TileStats,
    /// How many threads rasterize the tiles of a frame that are missing.
    pub threads: usize,
    scratch: Vec<u32>,
    /// Keys dropped since they were last taken; the window frees what it
    /// holds for them.
    evicted: Vec<u64>,
    /// Where the page tiles of the last frame were, in the page.
    shown: std::collections::HashSet<(i64, i64)>,
}

impl Default for TileCache {
    fn default() -> Self {
        Self::new()
    }
}

impl TileCache {
    pub fn new() -> Self {
        Self {
            tiles: HashMap::new(),
            renderer: None,
            generation: 0,
            keep_frames: 2,
            // About three viewports of 1280 by 800.
            budget: 12 << 20,
            stats: TileStats::default(),
            threads: raster_threads(),
            scratch: Vec::new(),
            evicted: Vec::new(),
            shown: Default::default(),
        }
    }

    pub fn stats(&self) -> TileStats {
        TileStats {
            held: self.tiles.len(),
            bytes: self.tiles.values().map(|s| s.tile.pixels().len()).sum(),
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

    /// Ends a frame: drops tiles that were not used lately when the cache
    /// is over its budget.
    pub fn end(&mut self) {
        // Counted by area: a window may have taken the pixels over.
        let bytes: usize = self
            .tiles
            .values()
            .map(|s| (s.tile.width * s.tile.height * 4) as usize)
            .sum();
        if bytes <= self.budget {
            return;
        }
        let limit = self.generation.saturating_sub(self.keep_frames);
        let evicted = &mut self.evicted;
        self.tiles.retain(|key, slot| {
            let keep = slot.used >= limit;
            if !keep {
                evicted.push(*key);
            }
            keep
        });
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
        self.count_exposed(frame);
        self.fill(frame);
        let (cols, rows) = frame.grid();
        let mut out = Vec::with_capacity((cols * rows) as usize);
        let mut commands = std::mem::take(&mut self.scratch);
        for (n, layer) in frame.layers.iter().enumerate() {
            let range = layer.start..layer.end;
            // The first layer is the canvas: opaque, and whole.
            let base = n == 0 && !layer.fixed;
            if n == 0 && !base {
                self.place_grid(frame, 0..0, (0, 0), true, &mut commands, &mut out);
            }
            // A fixed layer starts at the viewport's corner.
            let start = if layer.fixed { frame.origin } else { (0, 0) };
            self.place_grid(frame, range, start, base, &mut commands, &mut out);
        }
        self.scratch = commands;
        self.end();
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

    /// Rasterizes the tiles of a frame that the cache lacks, on several
    /// threads when more than one is missing: a tile depends on nothing but
    /// its commands. `page` then finds every tile in the cache.
    fn fill(&mut self, frame: &Frame) {
        if self.threads < 2 {
            return;
        }
        struct Job {
            key: u64,
            commands: Vec<u32>,
            origin: (i32, i32),
            opaque: bool,
        }
        let keying = crate::profile::span(crate::profile::Phase::Key);
        let mut jobs: Vec<Job> = Vec::new();
        let mut commands = std::mem::take(&mut self.scratch);
        let mut want = |cache: &Self,
                        range: std::ops::Range<u32>,
                        start: (u32, u32),
                        opaque: bool| {
            let mut y = start.1;
            while y < frame.region.1 {
                let mut x = start.0;
                while x < frame.region.0 {
                    let rect = Rect::new(x as f64, y as f64, (x + TILE) as f64, (y + TILE) as f64);
                    let draws = frame.layer_commands_in(range.clone(), rect, &mut commands);
                    if opaque || draws {
                        let key =
                            frame.key(&commands, (x as f64, y as f64), (TILE, TILE), opaque as u64);
                        if !cache.tiles.contains_key(&key) && !jobs.iter().any(|j| j.key == key) {
                            jobs.push(Job {
                                key,
                                commands: commands.clone(),
                                origin: (x as i32, y as i32),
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
            let base = n == 0 && !layer.fixed;
            if n == 0 && !base {
                want(self, 0..0, (0, 0), true);
            }
            let start = if layer.fixed { frame.origin } else { (0, 0) };
            want(self, layer.start..layer.end, start, base);
        }
        self.scratch = commands;
        drop(keying);
        if jobs.len() < 2 {
            return;
        }
        let _span = crate::profile::span(crate::profile::Phase::Raster);
        crate::profile::count(|c| {
            c.rasters += jobs.len() as u64;
            c.page_rasters += jobs.iter().filter(|j| j.opaque).count() as u64;
        });
        let started = std::time::Instant::now();
        let workers = self.threads.min(jobs.len());
        let next = std::sync::atomic::AtomicUsize::new(0);
        let done: Vec<(usize, Vec<u8>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    let (jobs, next) = (&jobs, &next);
                    scope.spawn(move || {
                        let mut renderer = VelloCpuImageRenderer::new(TILE, TILE);
                        let mut out = Vec::new();
                        loop {
                            let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some(job) = jobs.get(at) else {
                                break;
                            };
                            let rgba = rasterize(
                                &mut renderer,
                                frame,
                                &job.commands,
                                job.origin,
                                (TILE, TILE),
                                job.opaque,
                            );
                            out.push((at, rgba));
                        }
                        out
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        });
        self.stats.raster_ms += started.elapsed().as_secs_f64() * 1000.0;
        for (at, rgba) in done {
            let key = jobs[at].key;
            self.stats.rasterized += 1;
            self.tiles.insert(
                key,
                Slot {
                    tile: Rc::new(Tile::new(key, TILE, TILE, rgba)),
                    used: self.generation,
                },
            );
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
                    let tile =
                        self.get(frame, commands, (x as i32, y as i32), (TILE, TILE), opaque);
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

    /// The raster of `commands` in the rectangle at `origin` (region
    /// coordinates) of `size`, at most a tile, from the cache or made now. `opaque` puts it
    /// over white; otherwise it keeps premultiplied alpha.
    pub fn get(
        &mut self,
        frame: &Frame,
        commands: &[u32],
        origin: (i32, i32),
        size: (u32, u32),
        opaque: bool,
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
        let renderer = self
            .renderer
            .get_or_insert_with(|| VelloCpuImageRenderer::new(TILE, TILE));
        let mut rgba = rasterize(renderer, frame, commands, origin, (TILE, TILE), opaque);
        if size != (TILE, TILE) {
            // A layer piece: the part of a tile it covers.
            let (w, h) = (size.0.min(TILE) as usize, size.1.min(TILE) as usize);
            let mut cropped = Vec::with_capacity(w * h * 4);
            for row in 0..h {
                let at = row * TILE as usize * 4;
                cropped.extend_from_slice(&rgba[at..at + w * 4]);
            }
            rgba = cropped;
        }
        self.stats.rasterized += 1;
        self.stats.raster_ms += started.elapsed().as_secs_f64() * 1000.0;
        let tile = Rc::new(Tile::new(key, size.0, size.1, rgba));
        self.tiles.insert(
            key,
            Slot {
                tile: tile.clone(),
                used: self.generation,
            },
        );
        tile
    }
}

/// How many threads rasterize tiles: `KRATE_RENDER_THREADS`, or the
/// machine's cores up to four (more gains little: a frame seldom misses
/// more tiles than that after the first one).
fn raster_threads() -> usize {
    std::env::var("KRATE_RENDER_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map_or(1, |n| n.get())
                .min(4)
        })
        .clamp(1, 32)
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
) -> Vec<u8> {
    // By the index of the push: the backdrop under it, its content.
    let mut pictures: HashMap<u32, (Option<Picture>, Option<Picture>)> = HashMap::new();
    if depth < FILTER_DEPTH {
        let mut skip_to = 0u32;
        for &i in commands {
            if i < skip_to {
                continue;
            }
            let item = &frame.items[i as usize];
            if item.filter.is_none() && item.backdrop.is_none() {
                continue;
            }
            let mut under = None;
            if let Some(steps) = &item.backdrop {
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
                    let mut rgba = raster(&mut sub, frame, &list, (x, y), (w, h), depth + 1);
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
                let mut rgba = raster(&mut sub, frame, &list, (x, y), (w, h), depth + 1);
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
    let mut rgba = Vec::with_capacity((size.0 * size.1 * 4) as usize);
    let shift = Affine::translate((-origin.0 as f64, -origin.1 as f64));
    renderer.reset();
    renderer.render_to_vec(
        |painter| {
            let mut skip_to = 0u32;
            for &i in commands {
                if i < skip_to {
                    continue;
                }
                let cmd = &frame.scene.commands[i as usize];
                let (Some((under, content)), RenderCommand::PushLayer(c)) = (pictures.get(&i), cmd)
                else {
                    replay(painter, cmd, shift);
                    continue;
                };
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
        &mut rgba,
    );
    rgba
}

fn rasterize(
    renderer: &mut VelloCpuImageRenderer,
    frame: &Frame,
    commands: &[u32],
    origin: (i32, i32),
    size: (u32, u32),
    opaque: bool,
) -> Vec<u8> {
    let mut rgba = raster(renderer, frame, commands, origin, size, 0);
    if opaque {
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
    cache.budget = usize::MAX;
    let placed = cache.page(frame);
    compose(&placed, frame.width, frame.height)
}

fn blit(
    out: &mut [u8],
    width: u32,
    height: u32,
    src: &[u8],
    (w, h): (u32, u32),
    (px, py): (i32, i32),
    alpha: bool,
) {
    for row in 0..h as i32 {
        let y = py + row;
        if y < 0 || y >= height as i32 {
            continue;
        }
        let x0 = px.max(0);
        let x1 = (px + w as i32).min(width as i32);
        if x1 <= x0 {
            continue;
        }
        let from = ((row as u32 * w + (x0 - px) as u32) * 4) as usize;
        let to = ((y as u32 * width + x0 as u32) * 4) as usize;
        let len = ((x1 - x0) * 4) as usize;
        if alpha {
            over(&mut out[to..to + len], &src[from..from + len]);
        } else {
            out[to..to + len].copy_from_slice(&src[from..from + len]);
        }
    }
}

/// Premultiplied RGBA pixels over opaque ones.
pub fn over(dst: &mut [u8], src: &[u8]) {
    for (d, s) in dst
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src.as_chunks::<4>().0)
    {
        match s[3] {
            0 => {}
            255 => *d = *s,
            a => {
                let keep = 255 - a as u32;
                for c in 0..3 {
                    d[c] = (s[c] as u32 + (d[c] as u32 * keep + 127) / 255).min(255) as u8;
                }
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
    let mut out = vec![255u8; (width * height * 4) as usize];
    for p in placed {
        let t = &p.tile;
        blit(
            &mut out,
            width,
            height,
            &t.pixels(),
            (t.width, t.height),
            (p.x, p.y),
            p.alpha,
        );
    }
    out
}
