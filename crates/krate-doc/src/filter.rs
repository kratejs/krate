//! CSS filters on a raster: `blur`, `drop-shadow` and the colour functions
//! (`brightness`, `contrast`, `grayscale`, `opacity`, `invert`, `saturate`,
//! `sepia`, `hue-rotate`), for `filter` and `backdrop-filter`.
//!
//! The CPU rasterizer draws neither (its own filters cover one blur or one
//! shadow per layer and no backdrop), so the tile raster renders the
//! content of a filtered layer, or what lies under a layer with a backdrop
//! filter, into a buffer of its own, runs the steps here over it and draws
//! the result as an image (`tiles.rs`).
//!
//! Pixels are RGBA8 with premultiplied alpha. Colours are filtered in sRGB
//! as they are stored, which is what browsers do for CSS filter functions.

use anyrender::filters::{Filter, FilterEffect};
use fearless_simd::{dispatch, Level, Simd};

mod reduced;

/// One function of a filter list, in device pixels.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Step {
    /// Standard deviations along x and y.
    Blur(f32, f32),
    Shadow {
        dx: f32,
        dy: f32,
        deviation: f32,
        /// Straight RGBA, 0 to 1.
        color: [f32; 4],
    },
    /// Rows for red, green, blue and alpha: four factors and an offset.
    Matrix([f32; 20]),
}

/// The functions of a filter in the order they apply. `scale` is device
/// pixels per CSS pixel. An effect that is not a CSS filter function is
/// left out.
pub(crate) fn steps(filter: &Filter, scale: f32) -> Vec<Step> {
    filter
        .nodes()
        .iter()
        .filter_map(|node| match &node.effect {
            FilterEffect::GaussianBlur(blur) => Some(Step::Blur(
                blur.std_deviation_x * scale,
                blur.std_deviation_y * scale,
            )),
            FilterEffect::DropShadow(shadow) => Some(Step::Shadow {
                dx: shadow.dx * scale,
                dy: shadow.dy * scale,
                deviation: shadow.std_deviation_x * scale,
                color: shadow.color.components,
            }),
            FilterEffect::ColorMatrix(matrix) => Some(Step::Matrix(matrix.0)),
            _ => None,
        })
        .collect()
}

/// The largest distance a filter looks. A tile cannot afford more.
const MAX_REACH: f32 = 192.0;

/// How far outside a pixel the steps read, in device pixels: what a
/// raster needs around the part that will be shown.
pub(crate) fn reach(steps: &[Step]) -> u32 {
    let mut total = 0.0f32;
    for step in steps {
        total += match step {
            Step::Blur(x, y) => 3.0 * x.max(*y),
            Step::Shadow {
                dx, dy, deviation, ..
            } => 3.0 * deviation + dx.abs().max(dy.abs()),
            Step::Matrix(_) => 0.0,
        };
    }
    total.clamp(0.0, MAX_REACH).ceil() as u32
}

/// Runs the steps over a picture of `width` by `height` pixels.
#[cfg(test)]
pub(crate) fn apply(rgba: &mut [u8], width: usize, height: usize, steps: &[Step]) {
    apply_within(rgba, width, height, steps, (0, 0, width, height));
}

/// Runs the steps over a picture of `width` by `height` pixels of which
/// only the rectangle `shown` (left, top, right, bottom) will be used.
/// Colour steps, which look at one pixel, leave alone the pixels that no
/// later step reads and nobody shows.
pub(crate) fn apply_within(
    rgba: &mut [u8],
    width: usize,
    height: usize,
    steps: &[Step],
    shown: (usize, usize, usize, usize),
) {
    if width == 0 || height == 0 || rgba.len() < width * height * 4 {
        return;
    }
    for (i, step) in steps.iter().enumerate() {
        match step {
            Step::Blur(x, y) => {
                let r = reach(&steps[i + 1..]) as usize;
                let rows = shown.1.saturating_sub(r)..(shown.3 + r).min(height);
                reduced::blur(rgba, width, height, (*x, *y), rows);
            }
            Step::Matrix(matrix) => {
                // What the steps after this one read around what is shown.
                let r = reach(&steps[i + 1..]) as usize;
                let (x0, y0) = (shown.0.saturating_sub(r), shown.1.saturating_sub(r));
                let (x1, y1) = ((shown.2 + r).min(width), (shown.3 + r).min(height));
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                for row in rgba.chunks_exact_mut(width * 4).take(y1).skip(y0) {
                    color_matrix(&mut row[x0 * 4..x1 * 4], matrix);
                }
            }
            Step::Shadow {
                dx,
                dy,
                deviation,
                color,
            } => shadow(rgba, width, height, (*dx, *dy), *deviation, *color),
        }
    }
}

/// The sizes of three box blurs that together come close to a Gaussian of
/// the given deviation (the construction the SVG specification names).
fn boxes(deviation: f32) -> [usize; 3] {
    let ideal = (12.0 * deviation * deviation / 3.0 + 1.0).sqrt();
    let mut lower = ideal.floor() as usize;
    if lower.is_multiple_of(2) {
        lower = lower.saturating_sub(1);
    }
    let lower = lower.max(1);
    let upper = lower + 2;
    let l = lower as f32;
    let m = ((12.0 * deviation * deviation - 3.0 * l * l - 12.0 * l - 9.0) / (-4.0 * l - 4.0))
        .round()
        .clamp(0.0, 3.0) as usize;
    [
        if m > 0 { lower } else { upper },
        if m > 1 { lower } else { upper },
        if m > 2 { lower } else { upper },
    ]
}

/// Rounded division of a sum of at most `MAX_BOX` bytes by their number, which
/// is most of the time of a blur. All of it is in 16 bits, so that a compiler
/// divides eight or sixteen sums at once. With `by = 65536 / d` rounded down,
/// `n * by / 65536` is less than one below `n / d` for every 16-bit `n`: the
/// quotient is right or one too small, and what is left over tells which.
#[derive(Clone, Copy)]
struct Divide {
    size: u16,
    by: u16,
}

/// The largest box whose sums fit in 16 bits with half of the box added.
const MAX_BOX: usize = 255;

impl Divide {
    fn new(size: usize) -> Self {
        let size = size.clamp(2, MAX_BOX);
        Self {
            size: size as u16,
            by: (65536 / size) as u16,
        }
    }

    #[inline(always)]
    fn apply(self, sum: u16) -> u8 {
        let n = sum + self.size / 2;
        let low = ((n as u32 * self.by as u32) >> 16) as u16;
        let left = n.wrapping_sub(low.wrapping_mul(self.size));
        low.wrapping_add((left >= self.size) as u16) as u8
    }
}

/// One box blur of every column of a picture of `width` by `height` pixels, a
/// row at a time: one running sum for each column and channel. Past the ends
/// the edge pixel repeats, so that a picture cut out of a larger one does not
/// darken at its border.
fn box_columns(src: &[u8], dst: &mut [u8], width: usize, height: usize, size: usize) {
    if size > MAX_BOX {
        return box_columns_wide(src, dst, width, height, size);
    }
    dispatch!(Level::new(), simd => box_columns_of(simd, src, dst, width, height, size));
}

/// `S` says which instructions the compiler may use for the loops.
#[inline(always)]
fn box_columns_of<S: Simd>(
    _: S,
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    size: usize,
) {
    let radius = size / 2;
    let last = height - 1;
    let stride = width * 4;
    let row = |y: usize| &src[y * stride..(y + 1) * stride];
    // The window of the first row: `radius` copies of it above, and the first
    // `radius + 1` rows.
    let mut sum: Vec<u16> = row(0).iter().map(|&v| v as u16 * radius as u16).collect();
    for y in 0..=radius {
        for (s, &v) in sum.iter_mut().zip(row(y.min(last))) {
            *s += v as u16;
        }
    }
    let div = Divide::new(size);
    for y in 0..height {
        let gone = row(y.saturating_sub(radius));
        let come = row((y + radius + 1).min(last));
        let out = &mut dst[y * stride..(y + 1) * stride];
        for (((d, s), &c), &g) in out.iter_mut().zip(&mut sum).zip(come).zip(gone) {
            *d = div.apply(*s);
            *s = s.wrapping_add(c as u16).wrapping_sub(g as u16);
        }
    }
}

/// The same for boxes whose sums need more bits.
fn box_columns_wide(src: &[u8], dst: &mut [u8], width: usize, height: usize, size: usize) {
    let (radius, last, stride) = (size / 2, height - 1, width * 4);
    let row = |y: usize| &src[y * stride..(y + 1) * stride];
    let mut sum: Vec<u32> = row(0).iter().map(|&v| v as u32 * radius as u32).collect();
    for y in 0..=radius {
        for (s, &v) in sum.iter_mut().zip(row(y.min(last))) {
            *s += v as u32;
        }
    }
    let size = size as u32;
    for y in 0..height {
        let gone = row(y.saturating_sub(radius));
        let come = row((y + radius + 1).min(last));
        let out = &mut dst[y * stride..(y + 1) * stride];
        for (((d, s), &c), &g) in out.iter_mut().zip(&mut sum).zip(come).zip(gone) {
            *d = ((*s + size / 2) / size) as u8;
            *s = *s + c as u32 - g as u32;
        }
    }
}

/// Rows as columns. In squares, so that neither side leaves the cache.
fn transpose(src: &[u8], dst: &mut [u8], width: usize, height: usize) {
    const SIDE: usize = 16;
    let (src, dst) = (src.as_chunks::<4>().0, dst.as_chunks_mut::<4>().0);
    for top in (0..height).step_by(SIDE) {
        for left in (0..width).step_by(SIDE) {
            for y in top..(top + SIDE).min(height) {
                let row = &src[y * width..(y + 1) * width];
                for x in left..(left + SIDE).min(width) {
                    dst[x * height + y] = row[x];
                }
            }
        }
    }
}

/// Blurs a picture, of which only `rows` are used afterwards: columns first, so
/// that only those rows are blurred along the other axis.
fn blur(
    rgba: &mut [u8],
    width: usize,
    height: usize,
    sx: f32,
    sy: f32,
    rows: std::ops::Range<usize>,
) {
    let passes = |deviation: f32| -> Vec<usize> {
        let wanted = |size: &usize| deviation > 0.05 && *size > 1;
        boxes(deviation).into_iter().filter(wanted).collect()
    };
    let (across, down) = (passes(sx), passes(sy));
    if across.is_empty() && down.is_empty() {
        return;
    }
    // Kept, because a bar over a page that scrolls is blurred with every frame.
    let mut other = OTHER.take();
    other.resize(rgba.len(), 0);
    if box_passes(rgba, &mut other, width, height, &down) {
        rgba.copy_from_slice(&other);
    }
    if !across.is_empty() && !rows.is_empty() {
        // The rows are blurred as columns, which goes many pixels at a time.
        let height = rows.len();
        let rgba = &mut rgba[rows.start * width * 4..rows.end * width * 4];
        let other = &mut other[..rgba.len()];
        transpose(rgba, other, width, height);
        if box_passes(other, rgba, height, width, &across) {
            other.copy_from_slice(rgba);
        }
        transpose(other, rgba, height, width);
    }
    if other.len() <= KEPT {
        OTHER.set(other);
    }
}

thread_local! {
    /// The second picture of a blur.
    static OTHER: std::cell::Cell<Vec<u8>> = const { std::cell::Cell::new(Vec::new()) };
}

/// The most bytes that are kept for the next blur.
const KEPT: usize = 4 << 20;

/// Runs box blurs down the columns, back and forth between two pictures.
/// Returns whether the last one ended in `b`.
fn box_passes(a: &mut [u8], b: &mut [u8], width: usize, height: usize, sizes: &[usize]) -> bool {
    let mut in_b = false;
    for &size in sizes {
        let (src, dst) = if in_b { (&*b, &mut *a) } else { (&*a, &mut *b) };
        box_columns(src, dst, width, height, size);
        in_b = !in_b;
    }
    in_b
}

fn color_matrix(rgba: &mut [u8], m: &[f32; 20]) {
    // Most of what is filtered is opaque, as every backdrop, and stays it.
    // The numbers have to fit.
    if m[15..] == [0.0, 0.0, 0.0, 1.0, 0.0] && m.iter().all(|v| v.abs() <= 8.0) {
        let alpha = rgba.as_chunks::<4>().0.iter().map(|px| px[3]);
        if alpha.fold(255, |all, a| all & a) == 255 {
            return dispatch!(Level::new(), simd => color_matrix_opaque(simd, rgba, m));
        }
    }
    color_matrix_mixed(rgba, m);
}

/// For opaque pixels, in integers with 16 bits after the point: many pixels at
/// once. A colour that falls between two levels may come out as the other one.
#[inline(always)]
fn color_matrix_opaque<S: Simd>(_: S, rgba: &mut [u8], m: &[f32; 20]) {
    const ONE: f32 = 65536.0;
    let fixed = |v: f32| (v * ONE).round() as i32;
    let rows: [[i32; 4]; 3] = std::array::from_fn(|k| {
        let row = &m[k * 5..k * 5 + 5];
        // An opaque alpha is one more part that does not change.
        let rest = fixed((row[3] + row[4]) * 255.0) + (1 << 15);
        [fixed(row[0]), fixed(row[1]), fixed(row[2]), rest]
    });
    for px in rgba.as_chunks_mut::<4>().0 {
        let [r, g, b] = [px[0] as i32, px[1] as i32, px[2] as i32];
        let level = |k: usize| {
            let [x, y, z, w] = rows[k];
            ((x * r + y * g + z * b + w) >> 16).clamp(0, 255) as u8
        };
        *px = [level(0), level(1), level(2), 255];
    }
}

fn color_matrix_mixed(rgba: &mut [u8], m: &[f32; 20]) {
    // `v / 255` for every byte: the same floats as the division gives.
    let unit: [f32; 256] = std::array::from_fn(|v| v as f32 / 255.0);
    let columns: [[f32; 4]; 5] = std::array::from_fn(|c| std::array::from_fn(|k| m[k * 5 + c]));
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = unit[px[3] as usize];
        if a <= 0.0 {
            // Nothing to see, unless the matrix makes alpha out of nothing.
            if m[19] <= 0.0 {
                continue;
            }
        }
        let (r, g, b) = if a == 1.0 {
            (
                unit[px[0] as usize],
                unit[px[1] as usize],
                unit[px[2] as usize],
            )
        } else {
            let straight = |v: u8| if a > 0.0 { v as f32 / 255.0 / a } else { 0.0 };
            (straight(px[0]), straight(px[1]), straight(px[2]))
        };
        // All four rows at once, each as `m0 * r + m1 * g + m2 * b + m3 * a + m4`.
        let sum = std::array::from_fn::<f32, 4, _>(|k| {
            columns[0][k] * r + columns[1][k] * g + columns[2][k] * b + columns[3][k] * a + columns[4][k]
        });
        let [nr, ng, nb, na] = sum.map(|v| v.clamp(0.0, 1.0));
        *px = [nr * na, ng * na, nb * na, na].map(|v| (v * 255.0 + 0.5) as u8);
    }
}

/// The picture over its own shadow: its alpha, blurred, moved and tinted.
fn shadow(
    rgba: &mut [u8],
    width: usize,
    height: usize,
    (dx, dy): (f32, f32),
    deviation: f32,
    color: [f32; 4],
) {
    // The alpha alone, in all four channels so that the blur above serves.
    let mut mask: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|px| [px[3]; 4])
        .collect();
    reduced::blur(&mut mask, width, height, (deviation, deviation), 0..height);
    let (ox, oy) = (dx.round() as isize, dy.round() as isize);
    let tint = [
        color[0] * color[3],
        color[1] * color[3],
        color[2] * color[3],
        color[3],
    ];
    for y in 0..height as isize {
        for x in 0..width as isize {
            let (sx, sy) = (x - ox, y - oy);
            let cover = if sx < 0 || sy < 0 || sx >= width as isize || sy >= height as isize {
                0.0
            } else {
                mask[(sy as usize * width + sx as usize) * 4] as f32 / 255.0
            };
            if cover <= 0.0 {
                continue;
            }
            let p = (y as usize * width + x as usize) * 4;
            let keep = 1.0 - rgba[p + 3] as f32 / 255.0;
            if keep <= 0.0 {
                continue;
            }
            for c in 0..4 {
                let under = tint[c] * cover * 255.0;
                rgba[p + c] = (rgba[p + c] as f32 + under * keep + 0.5).min(255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: usize, height: usize, px: [u8; 4]) -> Vec<u8> {
        px.iter()
            .copied()
            .cycle()
            .take(width * height * 4)
            .collect()
    }

    #[test]
    fn a_blur_keeps_a_flat_colour_and_spreads_an_edge() {
        let mut flat = solid(32, 32, [10, 200, 30, 255]);
        apply(&mut flat, 32, 32, &[Step::Blur(4.0, 4.0)]);
        assert_eq!(flat, solid(32, 32, [10, 200, 30, 255]));
        // Left half black, right half white.
        let mut edge = Vec::new();
        for _ in 0..16 {
            for x in 0..64 {
                edge.extend_from_slice(if x < 32 {
                    &[0, 0, 0, 255]
                } else {
                    &[255, 255, 255, 255]
                });
            }
        }
        apply(&mut edge, 64, 16, &[Step::Blur(3.0, 0.0)]);
        let red = |x: usize| edge[(8 * 64 + x) * 4];
        assert_eq!(red(2), 0);
        assert_eq!(red(61), 255);
        assert!(
            (100..156).contains(&red(31)) && red(31) < red(32),
            "{} {}",
            red(31),
            red(32)
        );
        assert!(red(26) < red(29) && red(34) < red(37), "the edge is a ramp");
        // Nothing reaches further than three deviations.
        assert_eq!(red(32 - 10), 0);
        assert_eq!(red(32 + 10), 255);
        assert_eq!(reach(&[Step::Blur(3.0, 0.0)]), 9);
    }

    /// The blur as it was first written: one line at a time, with a copy
    /// after every pass. The faster one must give the same bytes.
    fn reference_blur(rgba: &mut [u8], width: usize, height: usize, sx: f32, sy: f32) {
        fn line(src: &[u8], dst: &mut [u8], start: usize, stride: usize, n: usize, size: usize) {
            let radius = (size / 2) as isize;
            let at = |i: isize| start + (i.clamp(0, n as isize - 1) as usize) * stride;
            let mut sum = [0u32; 4];
            for i in -radius..=radius {
                let p = at(i);
                for c in 0..4 {
                    sum[c] += src[p + c] as u32;
                }
            }
            let div = size as u32;
            for i in 0..n as isize {
                let p = start + i as usize * stride;
                for c in 0..4 {
                    dst[p + c] = ((sum[c] + div / 2) / div) as u8;
                }
                let gone = at(i - radius);
                let come = at(i + radius + 1);
                for c in 0..4 {
                    sum[c] = sum[c] + src[come + c] as u32 - src[gone + c] as u32;
                }
            }
        }
        let mut other = rgba.to_vec();
        for size in boxes(sy).into_iter().filter(|_| sy > 0.05) {
            if size > 1 {
                for column in 0..width {
                    line(rgba, &mut other, column * 4, width * 4, height, size);
                }
                rgba.copy_from_slice(&other);
            }
        }
        for size in boxes(sx).into_iter().filter(|_| sx > 0.05) {
            if size > 1 {
                for row in 0..height {
                    line(rgba, &mut other, row * width * 4, 4, width, size);
                }
                rgba.copy_from_slice(&other);
            }
        }
    }

    #[test]
    fn the_blur_gives_the_bytes_of_the_reference() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for (w, h, sx, sy) in [
            (1, 1, 3.0, 3.0),
            (7, 3, 12.0, 0.0),
            (3, 9, 0.0, 5.0),
            (64, 40, 12.0, 12.0),
            (328, 132, 12.0, 12.0),
            (50, 50, 0.7, 30.0),
            (40, 700, 3.0, 128.0),
            (300, 17, 127.0, 0.3),
        ] {
            let pixels: Vec<u8> = (0..w * h * 4).map(|_| next() as u8).collect();
            let mut want = pixels.clone();
            reference_blur(&mut want, w, h, sx, sy);
            let mut got = pixels;
            let part = h / 4..h - h / 3;
            let bytes = part.start * w * 4..part.end * w * 4;
            let mut some = got.clone();
            blur(&mut got, w, h, sx, sy, 0..h);
            assert!(got == want, "{w}x{h} blur({sx}, {sy})");
            blur(&mut some, w, h, sx, sy, part);
            assert!(some[bytes.clone()] == want[bytes], "{w}x{h} part");
        }
    }

    /// The colour matrix as it was first written.
    fn reference_color_matrix(rgba: &mut [u8], m: &[f32; 20]) {
        for px in rgba.as_chunks_mut::<4>().0 {
            let a = px[3] as f32 / 255.0;
            if a <= 0.0 {
                // Nothing to see, unless the matrix makes alpha out of nothing.
                if m[19] <= 0.0 {
                    continue;
                }
            }
            let straight = |v: u8| if a > 0.0 { v as f32 / 255.0 / a } else { 0.0 };
            let (r, g, b) = (straight(px[0]), straight(px[1]), straight(px[2]));
            let row = |k: usize| {
                (m[k] * r + m[k + 1] * g + m[k + 2] * b + m[k + 3] * a + m[k + 4]).clamp(0.0, 1.0)
            };
            let (nr, ng, nb, na) = (row(0), row(5), row(10), row(15));
            px[0] = (nr * na * 255.0 + 0.5) as u8;
            px[1] = (ng * na * 255.0 + 0.5) as u8;
            px[2] = (nb * na * 255.0 + 0.5) as u8;
            px[3] = (na * 255.0 + 0.5) as u8;
        }
    }

    #[test]
    fn the_colour_matrix_gives_the_bytes_of_the_reference() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut pixels = Vec::new();
        for _ in 0..200_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let [r, g, b, a, ..] = seed.to_le_bytes();
            // Premultiplied: no channel above alpha, and many opaque ones.
            let a = if seed & 0x100 != 0 { 255 } else { a };
            pixels.extend_from_slice(&[r.min(a), g.min(a), b.min(a), a]);
        }
        let saturate = [
            1.4, -0.3, -0.1, 0.0, 0.0, -0.1, 1.3, -0.1, 0.0, 0.0, -0.1, -0.3, 1.4, 0.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
        ];
        let mut fade = [0.0; 20];
        for (i, v) in [
            1.0, 0.0, 0.0, 0.0, 0.2, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0,
        ]
        .into_iter()
        .enumerate()
        {
            fade[i] = v;
        }
        fade[18] = 0.5;
        fade[19] = 0.1;
        for m in [saturate, fade] {
            let mut want = pixels.clone();
            reference_color_matrix(&mut want, &m);
            let mut got = pixels.clone();
            color_matrix(&mut got, &m);
            assert!(got == want, "{m:?}");
        }
        // Opaque pixels go another way, which may round a tie down or up.
        for px in pixels.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        let mut invert = [0.0; 20];
        for k in 0..3 {
            invert[k * 5 + k] = -1.0;
            invert[k * 5 + 4] = 1.0;
        }
        invert[18] = 1.0;
        let mut bright = saturate;
        bright[0] = 1000.0;
        for m in [saturate, invert, bright] {
            let mut want = pixels.clone();
            reference_color_matrix(&mut want, &m);
            let mut got = pixels.clone();
            color_matrix(&mut got, &m);
            assert!(got.iter().zip(&want).all(|(a, b)| a.abs_diff(*b) <= 1));
        }
    }

    #[test]
    fn the_division_by_multiplication_is_exact() {
        for size in 2..=MAX_BOX {
            let div = Divide::new(size);
            let d = size as u32;
            // Sums of a window of `size` bytes.
            for sum in 0..=255 * d {
                let want = ((sum + d / 2) / d) as u8;
                assert_eq!(div.apply(sum as u16), want, "{sum} / {size}");
            }
        }
    }

    #[test]
    fn the_sum_of_the_boxes_matches_the_deviation() {
        for deviation in [1.0f32, 2.0, 4.0, 8.0, 20.0] {
            // The variance of a box of size n is (n*n - 1) / 12.
            let variance: f32 = boxes(deviation)
                .iter()
                .map(|n| (*n * *n - 1) as f32 / 12.0)
                .sum();
            let got = variance.sqrt();
            assert!((got - deviation).abs() < 0.3, "{deviation}: {got}");
        }
    }

    #[test]
    fn colour_functions() {
        let run = |px: [u8; 4], effect: FilterEffect| {
            let filter = Filter::linear_list([effect], kurbo::Rect::ZERO);
            let mut buf = px.to_vec();
            apply(&mut buf, 1, 1, &steps(&filter, 1.0));
            buf
        };
        assert_eq!(
            run([100, 50, 200, 255], FilterEffect::brightness(0.5)),
            [50, 25, 100, 255]
        );
        assert_eq!(
            run([100, 50, 200, 255], FilterEffect::brightness(2.0)),
            [200, 100, 255, 255]
        );
        assert_eq!(
            run([100, 50, 200, 255], FilterEffect::invert(1.0)),
            [155, 205, 55, 255]
        );
        assert_eq!(
            run([100, 50, 200, 255], FilterEffect::opacity(0.5)),
            [50, 25, 100, 128]
        );
        let gray = run([255, 0, 0, 255], FilterEffect::grayscale(1.0));
        assert!(
            gray[0] == gray[1] && gray[1] == gray[2] && (50..60).contains(&gray[0]),
            "{gray:?}"
        );
        assert_eq!(
            run([128, 128, 128, 255], FilterEffect::contrast(2.0)),
            [129, 129, 129, 255]
        );
        assert_eq!(
            run([64, 64, 64, 255], FilterEffect::contrast(2.0)),
            [1, 1, 1, 255]
        );
        // Half transparent red stays premultiplied.
        assert_eq!(
            run([128, 0, 0, 128], FilterEffect::brightness(0.5)),
            [64, 0, 0, 128]
        );
    }

    #[test]
    fn a_shadow_falls_beside_the_shape() {
        // An opaque square in a transparent picture.
        let (w, h) = (40usize, 40usize);
        let mut buf = vec![0u8; w * h * 4];
        for y in 10..20 {
            for x in 10..20 {
                buf[(y * w + x) * 4..][..4].copy_from_slice(&[0, 0, 255, 255]);
            }
        }
        let step = Step::Shadow {
            dx: 8.0,
            dy: 8.0,
            deviation: 0.0,
            color: [1.0, 0.0, 0.0, 0.5],
        };
        assert_eq!(reach(std::slice::from_ref(&step)), 8);
        apply(&mut buf, w, h, &[step]);
        let px = |x: usize, y: usize| <[u8; 4]>::try_from(&buf[(y * w + x) * 4..][..4]).unwrap();
        assert_eq!(px(15, 15), [0, 0, 255, 255], "the shape is on top");
        assert_eq!(px(24, 24), [128, 0, 0, 128], "its shadow beside it");
        assert_eq!(px(5, 5), [0, 0, 0, 0]);
        assert_eq!(px(30, 30), [0, 0, 0, 0]);
    }
}
