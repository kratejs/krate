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
            Step::Blur(x, y) => blur(rgba, width, height, *x, *y),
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

/// Rounded division by a box size as a multiplication, which is most of a
/// blur's time otherwise. With `by = ceil(2^40 / d) = (2^40 + r) / d` and
/// `r < d`, `n * by / 2^40 = n / d + n * r / (d * 2^40)`, and the floor is
/// exact while `n * r < 2^40`: for every sum of a box (`n < 256 * d`) of
/// at most `MAX_BOX` pixels. Larger boxes divide.
#[derive(Clone, Copy)]
struct Divide {
    size: u32,
    by: u64,
}

const MAX_BOX: usize = 1 << 16;

impl Divide {
    fn new(size: usize) -> Self {
        Self {
            size: size as u32,
            by: if size <= MAX_BOX {
                (1u64 << 40).div_ceil(size as u64)
            } else {
                0
            },
        }
    }

    #[inline(always)]
    fn apply(self, sum: u32) -> u8 {
        let n = sum + self.size / 2;
        if self.by == 0 {
            return (n / self.size) as u8;
        }
        ((n as u64 * self.by) >> 40) as u8
    }
}

/// One box blur of a row of `n` four-channel pixels. Past the ends the
/// edge pixel repeats, so that a picture cut out of a larger one does not
/// darken at its border.
fn box_row(src: &[u8], dst: &mut [u8], n: usize, size: usize) {
    let radius = size / 2;
    let last = n - 1;
    let px = |i: usize| -> [u32; 4] {
        let p = &src[i * 4..i * 4 + 4];
        [p[0] as u32, p[1] as u32, p[2] as u32, p[3] as u32]
    };
    // The window of pixel 0: `radius` copies of the first pixel on the
    // left, the first `radius + 1` on the right (repeating the last one).
    let first = px(0);
    let mut sum = [0u32; 4];
    for c in 0..4 {
        sum[c] = first[c] * radius as u32;
    }
    for i in 0..=radius {
        let p = px(i.min(last));
        for c in 0..4 {
            sum[c] += p[c];
        }
    }
    let div = Divide::new(size);
    for i in 0..n {
        let out = &mut dst[i * 4..i * 4 + 4];
        for c in 0..4 {
            out[c] = div.apply(sum[c]);
        }
        let gone = px(i.saturating_sub(radius));
        let come = px((i + radius + 1).min(last));
        for c in 0..4 {
            sum[c] = sum[c] + come[c] - gone[c];
        }
    }
}

/// One box blur of every column of a picture of `width` by `height`
/// pixels, a row at a time: one running sum per column and channel.
fn box_columns(src: &[u8], dst: &mut [u8], width: usize, height: usize, size: usize) {
    let radius = size / 2;
    let last = height - 1;
    let stride = width * 4;
    let row = |y: usize| &src[y * stride..(y + 1) * stride];
    let mut sum: Vec<u32> = row(0).iter().map(|&v| v as u32 * radius as u32).collect();
    for y in 0..=radius {
        for (s, &v) in sum.iter_mut().zip(row(y.min(last))) {
            *s += v as u32;
        }
    }
    let div = Divide::new(size);
    for y in 0..height {
        for (d, s) in dst[y * stride..(y + 1) * stride].iter_mut().zip(&sum) {
            *d = div.apply(*s);
        }
        let gone = row(y.saturating_sub(radius));
        let come = row((y + radius + 1).min(last));
        for ((s, &c), &g) in sum.iter_mut().zip(come).zip(gone) {
            *s = *s + c as u32 - g as u32;
        }
    }
}

fn blur(rgba: &mut [u8], width: usize, height: usize, sx: f32, sy: f32) {
    // The passes go back and forth between the picture and `other`.
    let mut other = vec![0u8; rgba.len()];
    let mut in_other = false;
    let mut pass = |f: &dyn Fn(&[u8], &mut [u8])| {
        if in_other {
            f(&other, rgba);
        } else {
            f(rgba, &mut other);
        }
        in_other = !in_other;
    };
    if sx > 0.05 {
        for size in boxes(sx) {
            if size <= 1 {
                continue;
            }
            pass(&|src, dst| {
                for (s, d) in src
                    .chunks_exact(width * 4)
                    .zip(dst.chunks_exact_mut(width * 4))
                {
                    box_row(s, d, width, size);
                }
            });
        }
    }
    if sy > 0.05 {
        for size in boxes(sy) {
            if size <= 1 {
                continue;
            }
            pass(&|src, dst| box_columns(src, dst, width, height, size));
        }
    }
    if in_other {
        rgba.copy_from_slice(&other);
    }
}

fn color_matrix(rgba: &mut [u8], m: &[f32; 20]) {
    // `v / 255` for every byte: the same floats as the division gives.
    let unit: [f32; 256] = std::array::from_fn(|v| v as f32 / 255.0);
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
    blur(&mut mask, width, height, deviation, deviation);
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
        for size in boxes(sx).into_iter().filter(|_| sx > 0.05) {
            if size > 1 {
                for row in 0..height {
                    line(rgba, &mut other, row * width * 4, 4, width, size);
                }
                rgba.copy_from_slice(&other);
            }
        }
        for size in boxes(sy).into_iter().filter(|_| sy > 0.05) {
            if size > 1 {
                for column in 0..width {
                    line(rgba, &mut other, column * 4, width * 4, height, size);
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
        ] {
            let pixels: Vec<u8> = (0..w * h * 4).map(|_| next() as u8).collect();
            let mut want = pixels.clone();
            reference_blur(&mut want, w, h, sx, sy);
            let mut got = pixels;
            blur(&mut got, w, h, sx, sy);
            assert!(got == want, "{w}x{h} blur({sx}, {sy})");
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
    }

    #[test]
    fn the_division_by_multiplication_is_exact() {
        let sizes = (1..=1024).chain([4095, 4096, 4097, 30001, MAX_BOX - 1, MAX_BOX, MAX_BOX + 1]);
        for size in sizes {
            let div = Divide::new(size);
            let d = size as u32;
            // Sums of a window of `size` bytes.
            for sum in 0..=255 * d {
                assert_eq!(div.apply(sum), ((sum + d / 2) / d) as u8, "{sum} / {size}");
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
