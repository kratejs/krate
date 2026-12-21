//! Painting: boxes (backgrounds, gradients, borders, shadows, rounded
//! corners), images and text onto a premultiplied RGBA canvas.

use super::color::Rgba;
use super::layout::Node;
use super::style::{Gradient, GradientKind, RadialSize, resolve_stops};

/// A premultiplied RGBA canvas.
pub(crate) struct Canvas {
    pub w: usize,
    pub h: usize,
    pub pix: Vec<u8>,
}

impl Canvas {
    pub fn transparent(w: usize, h: usize) -> Canvas {
        Canvas {
            w,
            h,
            pix: vec![0; w * h * 4],
        }
    }

    pub fn white(w: usize, h: usize) -> Canvas {
        Canvas {
            w,
            h,
            pix: vec![255; w * h * 4],
        }
    }

    fn index(&self, x: i64, y: i64) -> Option<usize> {
        (x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h)
            .then(|| (y as usize * self.w + x as usize) * 4)
    }

    /// Composites `c` (non-premultiplied) with coverage `cov` onto a pixel.
    pub fn over(&mut self, x: i64, y: i64, c: Rgba, cov: f64) {
        let Some(i) = self.index(x, y) else { return };
        let a = c.a * cov;
        if a <= 0.0 {
            return;
        }
        let inv = 1.0 - a;
        let p = &mut self.pix[i..i + 4];
        let mix = |src: f64, dst: u8| (src * a * 255.0 + dst as f64 * inv).round() as u8;
        p[0] = mix(c.r, p[0]);
        p[1] = mix(c.g, p[1]);
        p[2] = mix(c.b, p[2]);
        p[3] = (a * 255.0 + p[3] as f64 * inv).round() as u8;
    }

    /// The pixel as a non-premultiplied colour, or None when transparent.
    fn straight(&self, x: i64, y: i64) -> Option<Rgba> {
        let i = self.index(x, y)?;
        let p = &self.pix[i..i + 4];
        let a = p[3] as f64 / 255.0;
        (a > 0.0).then(|| {
            Rgba::new(
                p[0] as f64 / 255.0 / a,
                p[1] as f64 / 255.0 / a,
                p[2] as f64 / 255.0 / a,
                a,
            )
        })
    }

    /// The canvas as a straight-alpha RGBA image.
    pub fn into_image(self) -> image::RgbaImage {
        let mut pix = self.pix;
        for p in pix.chunks_exact_mut(4) {
            let a = p[3];
            if a != 0 && a != 255 {
                for c in &mut p[..3] {
                    *c = ((*c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
                }
            }
        }
        image::RgbaImage::from_raw(self.w as u32, self.h as u32, pix).expect("canvas size")
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    /// The signed distance from (px, py) to the rounded rectangle
    /// (negative inside).
    fn sdf(&self, px: f64, py: f64, radii: &[f64; 4]) -> f64 {
        let (cx, cy) = (self.x + self.w / 2.0, self.y + self.h / 2.0);
        let (dx, dy) = (px - cx, py - cy);
        let rad = match (dx < 0.0, dy < 0.0) {
            (true, true) => radii[0],
            (false, true) => radii[1],
            (false, false) => radii[2],
            (true, false) => radii[3],
        }
        .min(self.w.min(self.h) / 2.0);
        let qx = dx.abs() - (self.w / 2.0 - rad);
        let qy = dy.abs() - (self.h / 2.0 - rad);
        let outside = qx.max(0.0).hypot(qy.max(0.0));
        let inside = qx.max(qy).min(0.0);
        outside + inside - rad
    }

    /// The pixels the rectangle touches, with a one pixel margin.
    fn pixels(&self, grow: f64) -> impl Iterator<Item = (i64, i64)> {
        let x0 = (self.x - grow).floor() as i64 - 1;
        let y0 = (self.y - grow).floor() as i64 - 1;
        let x1 = (self.x + self.w + grow).ceil() as i64 + 1;
        let y1 = (self.y + self.h + grow).ceil() as i64 + 1;
        (y0..y1).flat_map(move |y| (x0..x1).map(move |x| (x, y)))
    }
}

fn coverage(r: &Rect, x: i64, y: i64, radii: &[f64; 4]) -> f64 {
    (0.5 - r.sdf(x as f64 + 0.5, y as f64 + 0.5, radii)).clamp(0.0, 1.0)
}

/// Paints the rounded rectangle with `paint(x, y)`, anti-aliased.
fn fill(c: &mut Canvas, r: Rect, radii: &[f64; 4], paint: &dyn Fn(f64, f64) -> Rgba) {
    for (x, y) in r.pixels(0.0) {
        let cov = coverage(&r, x, y, radii);
        if cov > 0.0 {
            c.over(x, y, paint(x as f64 + 0.5, y as f64 + 0.5), cov);
        }
    }
}

fn gradient_paint(g: &Gradient, r: Rect) -> impl Fn(f64, f64) -> Rgba {
    let (cx, cy, dx, dy, length) = match g.kind {
        GradientKind::Linear(angle) => {
            let rad = angle.to_radians();
            let (dx, dy) = (rad.sin(), -rad.cos());
            let length = ((r.w * dx).abs() + (r.h * dy).abs()).max(1.0);
            (
                r.x + r.w / 2.0,
                r.y + r.h / 2.0,
                dx / length,
                dy / length,
                length,
            )
        }
        GradientKind::Radial { center, size } => {
            let x = center[0].resolve(r.w).unwrap_or_default();
            let y = center[1].resolve(r.h).unwrap_or_default();
            let (rx, ry) = match size {
                RadialSize::Radii(rx, ry) => (
                    rx.resolve(r.w).unwrap_or_default(),
                    ry.resolve(r.h).unwrap_or_default(),
                ),
                RadialSize::Extent {
                    circle,
                    closest,
                    corner,
                } => {
                    let pick = if closest { f64::min } else { f64::max };
                    let a = pick(x.abs(), (r.w - x).abs());
                    let b = pick(y.abs(), (r.h - y).abs());
                    if circle {
                        let radius = if corner { a.hypot(b) } else { pick(a, b) };
                        (radius, radius)
                    } else if corner {
                        // Scale the side-touching ellipse through the corner.
                        (a * std::f64::consts::SQRT_2, b * std::f64::consts::SQRT_2)
                    } else {
                        (a, b)
                    }
                }
            };
            // CSS places length stops along the positive horizontal radius.
            (
                r.x + x,
                r.y + y,
                1.0 / rx.max(f64::EPSILON),
                1.0 / ry.max(f64::EPSILON),
                rx,
            )
        }
    };
    let stops = resolve_stops(&g.stops, length);
    let radial = matches!(g.kind, GradientKind::Radial { .. });
    move |x, y| {
        let (u, v) = ((x - cx) * dx, (y - cy) * dy);
        let t = if radial {
            u.hypot(v)
        } else {
            (u + v + 0.5).clamp(0.0, 1.0)
        };
        if t <= stops[0].pos {
            return stops[0].c;
        }
        for w in stops.windows(2) {
            if t <= w[1].pos {
                let span = w[1].pos - w[0].pos;
                if span <= 0.0 {
                    return w[1].c;
                }
                return w[0].c.mix(w[1].c, (t - w[0].pos) / span);
            }
        }
        stops[stops.len() - 1].c
    }
}

/// Draws `src` over `dst` inside the rounded rectangle, scaled by `alpha`.
fn composite_through(dst: &mut Canvas, src: &Canvas, r: Rect, radii: &[f64; 4], alpha: f64) {
    for (x, y) in r.pixels(0.0) {
        let cov = coverage(&r, x, y, radii) * alpha;
        if cov <= 0.0 {
            continue;
        }
        if let Some(c) = src.straight(x, y) {
            dst.over(x, y, c, cov);
        }
    }
}

impl Node {
    fn paint_box(&self, c: &mut Canvas, ox: f64, oy: f64) {
        let st = &self.st;
        let r = Rect {
            x: ox + self.x,
            y: oy + self.y,
            w: self.w,
            h: self.h,
        };
        // Shadows sit under the box.
        for sh in &st.shadows {
            let sr = Rect {
                x: r.x + sh.x - sh.spread,
                y: r.y + sh.y - sh.spread,
                w: r.w + 2.0 * sh.spread,
                h: r.h + 2.0 * sh.spread,
            };
            let blur = sh.blur.max(0.0001);
            for (x, y) in sr.pixels(blur) {
                let d = sr.sdf(x as f64 + 0.5, y as f64 + 0.5, &st.radius);
                let cov = if sh.blur == 0.0 {
                    (0.5 - d).clamp(0.0, 1.0)
                } else {
                    (0.5 - d / blur).clamp(0.0, 1.0)
                };
                if cov > 0.0 {
                    c.over(x, y, sh.c, cov * cov * (3.0 - 2.0 * cov));
                }
            }
        }
        if st.bg.a > 0.0 {
            let bg = st.bg;
            fill(c, r, &st.radius, &|_, _| bg);
        }
        for g in st.bg_images.iter().rev() {
            fill(c, r, &st.radius, &gradient_paint(g, r));
        }
        let b = st.border;
        if b.iter().any(|w| *w > 0.0) {
            let inner = Rect {
                x: r.x + b[3],
                y: r.y + b[0],
                w: r.w - b[1] - b[3],
                h: r.h - b[0] - b[2],
            };
            let widest = b.iter().copied().fold(0.0, f64::max);
            let inner_rad = st.radius.map(|rad| (rad - widest).max(0.0));
            for (x, y) in r.pixels(0.0) {
                let outer = coverage(&r, x, y, &st.radius);
                if outer == 0.0 {
                    continue;
                }
                let inside = if inner.w <= 0.0 || inner.h <= 0.0 {
                    0.0
                } else {
                    coverage(&inner, x, y, &inner_rad)
                };
                let cov = outer * (1.0 - inside);
                if cov > 0.0 {
                    c.over(x, y, st.border_color, cov);
                }
            }
        }
        if let Some(img) = &self.img {
            self.paint_image(c, img, r);
        }
    }

    fn paint_image(&self, c: &mut Canvas, img: &image::RgbaImage, r: Rect) {
        let (iw, ih) = (img.width() as f64, img.height() as f64);
        let dst = match self.st.object_fit {
            "contain" | "cover" => {
                let s = if self.st.object_fit == "contain" {
                    (r.w / iw).min(r.h / ih)
                } else {
                    (r.w / iw).max(r.h / ih)
                };
                Rect {
                    x: r.x + (r.w - iw * s) / 2.0,
                    y: r.y + (r.h - ih * s) / 2.0,
                    w: iw * s,
                    h: ih * s,
                }
            }
            _ => r,
        };
        let (tx0, ty0) = (dst.x.round() as i64, dst.y.round() as i64);
        let (tx1, ty1) = (
            (dst.x + dst.w).round() as i64,
            (dst.y + dst.h).round() as i64,
        );
        if tx1 <= tx0 || ty1 <= ty0 {
            return;
        }
        // Scale onto a layer, then composite it through the rounded box so
        // the corners and the box edge clip it.
        let scaled = image::imageops::resize(
            img,
            (tx1 - tx0) as u32,
            (ty1 - ty0) as u32,
            image::imageops::FilterType::CatmullRom,
        );
        let mut layer = Canvas::transparent(c.w, c.h);
        for (sx, sy, p) in scaled.enumerate_pixels() {
            let px = Rgba::new(
                p[0] as f64 / 255.0,
                p[1] as f64 / 255.0,
                p[2] as f64 / 255.0,
                p[3] as f64 / 255.0,
            );
            layer.over(tx0 + sx as i64, ty0 + sy as i64, px, 1.0);
        }
        composite_through(c, &layer, r, &self.st.radius, 1.0);
    }

    /// Paints the node and its subtree; (ox, oy) is the absolute origin of
    /// its parent.
    pub fn paint_tree(&self, c: &mut Canvas, ox: f64, oy: f64) {
        if self.is_text() {
            self.paint_text(c, ox, oy);
            return;
        }
        let hidden = self.st.overflow == "hidden";
        if self.st.opacity >= 1.0 && !hidden {
            self.paint_box(c, ox, oy);
            for ch in &self.children {
                ch.paint_tree(c, ox + self.x, oy + self.y);
            }
            return;
        }
        let mut group = Canvas::transparent(c.w, c.h);
        self.paint_box(&mut group, ox, oy);
        for ch in &self.children {
            ch.paint_tree(&mut group, ox + self.x, oy + self.y);
        }
        let (r, radii) = if hidden {
            (
                Rect {
                    x: ox + self.x,
                    y: oy + self.y,
                    w: self.w,
                    h: self.h,
                },
                self.st.radius,
            )
        } else {
            // Opacity alone does not clip: the whole canvas.
            (
                Rect {
                    x: 0.0,
                    y: 0.0,
                    w: c.w as f64,
                    h: c.h as f64,
                },
                [0.0; 4],
            )
        };
        composite_through(c, &group, r, &radii, self.st.opacity);
    }

    fn paint_text(&self, c: &mut Canvas, ox: f64, oy: f64) {
        let Some(run) = &self.run else { return };
        let (x0, y0) = (ox + self.x, oy + self.y);
        for (i, line) in run.lines.iter().enumerate() {
            let x = match self.st.text_align {
                "center" => x0 + (self.w - run.widths[i]) / 2.0,
                "right" => x0 + self.w - run.widths[i],
                _ => x0,
            };
            let y = y0 + i as f64 * run.line_h + run.ascent;
            run.face
                .draw(c, line, x, y, self.st.color, self.st.letter_spacing);
        }
    }
}
