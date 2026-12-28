//! Wide blurs on a smaller picture, as browsers make them: squares of `K` by `K`
//! pixels become one, that picture is blurred, and pixels between the middles
//! of its squares are mixed from the four around them.

use fearless_simd::{Level, Simd, dispatch};

/// How many pixels become one along each axis for a blur of these deviations.
/// What is blurred afterwards still has a deviation of 2.5 or more, so that
/// squares do not show.
pub(super) fn side(sx: f32, sy: f32) -> usize {
    match sx.min(sy) {
        s if s >= 40.0 => 8,
        s if s >= 10.0 => 4,
        s if s >= 5.0 => 2,
        _ => 1,
    }
}

/// The deviation left to do on the small picture. Making it and mixing its
/// pixels blur a little themselves: a square of `k` has the variance
/// `(k * k - 1) / 12`, a tent over it `k * k / 6`.
fn left(deviation: f32, k: f32) -> f32 {
    let own = (k * k - 1.0) / 12.0 + k * k / 6.0;
    (deviation * deviation - own).max(0.0).sqrt() / k
}

/// Blurs a picture of which only `rows` are used afterwards.
pub(super) fn blur(
    rgba: &mut [u8],
    width: usize,
    height: usize,
    (sx, sy): (f32, f32),
    rows: std::ops::Range<usize>,
) {
    // Of a small picture little is left, and it is quickly blurred as it is.
    let side = side(sx, sy);
    let side = if width.min(height) < 8 * side {
        1
    } else {
        side
    };
    match side {
        8 => blur_by::<8>(rgba, width, height, (sx, sy), rows),
        4 => blur_by::<4>(rgba, width, height, (sx, sy), rows),
        2 => blur_by::<2>(rgba, width, height, (sx, sy), rows),
        _ => super::blur(rgba, width, height, sx, sy, rows),
    }
}

fn blur_by<const K: usize>(
    rgba: &mut [u8],
    width: usize,
    height: usize,
    (sx, sy): (f32, f32),
    rows: std::ops::Range<usize>,
) {
    if rows.is_empty() {
        return;
    }
    let (w, h) = (width.div_ceil(K), height.div_ceil(K));
    let mut small = SMALL.take();
    small.resize(w * h * 4, 0);
    dispatch!(Level::new(), simd => shrink::<_, K>(simd, rgba, &mut small, width, height));
    let k = K as f32;
    // The rows of the small picture that the wanted ones are mixed from.
    let needed = (rows.start / K).saturating_sub(1)..(rows.end.div_ceil(K) + 1).min(h);
    super::blur(&mut small, w, h, left(sx, k), left(sy, k), needed);
    dispatch!(Level::new(), simd => grow::<_, K>(simd, &small, rgba, width, h, rows));
    SMALL.set(small);
}

thread_local! {
    static SMALL: std::cell::Cell<Vec<u8>> = const { std::cell::Cell::new(Vec::new()) };
}

/// The means of squares. Past the ends the edge pixel repeats.
#[inline(always)]
fn shrink<S: Simd, const K: usize>(_: S, src: &[u8], dst: &mut [u8], width: usize, height: usize) {
    let stride = width * 4;
    let small = width.div_ceil(K) * 4;
    let mut sum = vec![0u16; stride.next_multiple_of(K * 4)];
    let half = (K * K / 2) as u16;
    for (y, out) in dst.chunks_exact_mut(small).enumerate() {
        sum.fill(0);
        for row in y * K..(y + 1) * K {
            let row = &src[row.min(height - 1) * stride..][..stride];
            for (s, &v) in sum.iter_mut().zip(row) {
                *s += v as u16;
            }
        }
        let edge: [u16; 4] = std::array::from_fn(|c| sum[stride - 4 + c]);
        for px in sum[stride..].as_chunks_mut::<4>().0 {
            *px = edge;
        }
        for (out, group) in out
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(sum.chunks_exact(K * 4))
        {
            let mut all = [half; 4];
            for px in group.as_chunks::<4>().0 {
                for c in 0..4 {
                    all[c] += px[c];
                }
            }
            *out = all.map(|v| (v / (K * K) as u16) as u8);
        }
    }
}

/// The rows `rows` of the large picture from a small one of `h` rows. Weights
/// are odd steps of half a pixel, so that a sum of four fits in 16 bits.
#[inline(always)]
fn grow<S: Simd, const K: usize>(
    _: S,
    small: &[u8],
    dst: &mut [u8],
    width: usize,
    h: usize,
    rows: std::ops::Range<usize>,
) {
    let w = width.div_ceil(K);
    let stride = w * 4;
    let full = 2 * K as u16;
    // One pixel more at each end, for what lies before the first middle and
    // after the last.
    let mut line = vec![[0u16; 4]; w + 2];
    let mut wide = vec![[0u8; 4]; (w + 1) * K];
    for y in rows {
        // From the middle of the row above to that of this pixel, in half pixels.
        let at = 2 * y + 1 + K;
        let (above, part) = (at / (2 * K), (at % (2 * K)) as u16);
        let row = |r: usize| &small[r.clamp(1, h) * stride - stride..][..stride];
        let (a, b) = (row(above), row(above + 1));
        for ((px, a), b) in line[1..=w]
            .iter_mut()
            .zip(a.as_chunks::<4>().0)
            .zip(b.as_chunks::<4>().0)
        {
            for c in 0..4 {
                px[c] = a[c] as u16 * (full - part) + b[c] as u16 * part;
            }
        }
        line[0] = line[1];
        line[w + 1] = line[w];
        for (out, pair) in wide.as_chunks_mut::<K>().0.iter_mut().zip(line.windows(2)) {
            for (i, px) in out.iter_mut().enumerate() {
                let part = 2 * i as u16 + 1;
                for c in 0..4 {
                    let mix = pair[0][c] * (full - part) + pair[1][c] * part;
                    px[c] = ((mix + full * full / 2) / (full * full)) as u8;
                }
            }
        }
        let out = dst[y * width * 4..][..width * 4].as_chunks_mut::<4>().0;
        out.copy_from_slice(&wide[K / 2..][..width]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_blur_looks_like_the_exact_one() {
        // Text-like stripes and blocks: hard edges at all distances.
        for (w, h, s) in [
            (328, 132, 12.0),
            (1281, 93, 12.0),
            (200, 190, 5.0),
            (331, 330, 24.0),
            (500, 490, 40.0),
            (5, 3, 12.0),
        ] {
            let mut pixels = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                for x in 0..w {
                    let ink = (x * 7 / 5 + y / 9) % 11 < 4 && y % 23 < 13 || x / 60 % 4 == 1;
                    pixels.extend(if ink {
                        [20, 40, 90, 255]
                    } else {
                        [250, 240, 255, 255]
                    });
                }
            }
            let rows = h / 4..h - h / 5;
            let (mut exact, mut fast) = (pixels.clone(), pixels);
            super::super::blur(&mut exact, w, h, s, s, rows.clone());
            blur(&mut fast, w, h, (s, s), rows.clone());
            // Past the border the exact one repeats a single pixel and this one the
            // mean of a square, which stripes make visible as far as it is read.
            let border = (2.0 * s) as usize;
            let (mut inside, mut most, mut sum, mut n) = (0, 0, 0u64, 0u64);
            for y in rows {
                for x in 0..w {
                    let at = (y * w + x) * 4;
                    let far = exact[at..at + 4].iter().zip(&fast[at..at + 4]);
                    let far = far.map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
                    if x.min(w - 1 - x).min(y).min(h - 1 - y) >= border {
                        inside = far.max(inside);
                    }
                    most = far.max(most);
                    sum += u64::from(far);
                    n += 1;
                }
            }
            let mean = sum as f64 / n as f64;
            assert!(
                inside <= 4 && most <= 24 && mean < 1.5,
                "{w}x{h} blur({s}): {inside} {most} {mean}"
            );
        }
    }

    #[test]
    fn a_flat_colour_stays_and_a_step_does_not_move() {
        let (w, h) = (240, 64);
        let mut flat = [7, 130, 255, 255].repeat(w * h);
        blur(&mut flat, w, h, (12.0, 12.0), 0..h);
        assert!(
            flat.as_chunks::<4>()
                .0
                .iter()
                .all(|px| *px == [7, 130, 255, 255])
        );
        let mut step: Vec<u8> = (0..w * h * 4)
            .map(|i| if i / 4 % w < w / 2 { 0 } else { 255 })
            .collect();
        blur(&mut step, w, h, (12.0, 12.0), 0..h);
        let row: Vec<u8> = step[30 * w * 4..31 * w * 4]
            .iter()
            .step_by(4)
            .copied()
            .collect();
        assert!(row.is_sorted());
        assert!(
            row[w / 2 - 1] < 128 && row[w / 2] > 126,
            "{:?}",
            &row[w / 2 - 2..w / 2 + 2]
        );
    }
}
