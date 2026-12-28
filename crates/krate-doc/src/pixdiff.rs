//! Pixel comparison of two page renders.

use crate::parse_flags;
use std::fs::File;
use std::io::{BufReader, BufWriter};

struct Rgba {
    width: usize,
    height: usize,
    data: Vec<u8>,
}

fn read(path: &str) -> Result<Rgba, String> {
    let file = File::open(path).map_err(|e| format!("{path}: {e}"))?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| format!("{path}: {e}"))?;
    let size = reader
        .output_buffer_size()
        .ok_or(format!("{path}: image too large"))?;
    let mut buf = vec![0; size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("{path}: {e}"))?;
    let (w, h) = (info.width as usize, info.height as usize);
    let channels = info.color_type.samples();
    let mut data = Vec::with_capacity(w * h * 4);
    for px in buf[..w * h * channels].chunks_exact(channels) {
        match channels {
            1 => data.extend_from_slice(&[px[0], px[0], px[0], 255]),
            2 => data.extend_from_slice(&[px[0], px[0], px[0], px[1]]),
            3 => data.extend_from_slice(&[px[0], px[1], px[2], 255]),
            _ => data.extend_from_slice(&px[..4]),
        }
    }
    Ok(Rgba {
        width: w,
        height: h,
        data,
    })
}

impl Rgba {
    fn px(&self, x: usize, y: usize) -> Option<[u8; 3]> {
        (x < self.width && y < self.height).then(|| {
            let i = (y * self.width + x) * 4;
            [self.data[i], self.data[i + 1], self.data[i + 2]]
        })
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let (flags, rest) = parse_flags(args)?;
    let [a_path, b_path] = rest.as_slice() else {
        return Err(
            "usage: krate-doc pixdiff <a.png> <b.png> [--tolerance N] [--side out.png]".into(),
        );
    };
    let tolerance: i32 = match flags.get("tolerance") {
        Some(t) => t.parse().map_err(|_| format!("bad --tolerance {t}"))?,
        None => 16,
    };
    let a = read(a_path)?;
    let b = read(b_path)?;
    let (w, h) = (a.width.max(b.width), a.height.max(b.height));
    let (cw, ch) = (a.width.min(b.width), a.height.min(b.height));

    // A pixel differs when any channel is further apart than the tolerance.
    // Pixels only one image has always differ.
    let mut differing = 0u64;
    let mut differing_common = 0u64;
    let mut mask = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let diff = match (a.px(x, y), b.px(x, y)) {
                (Some(p), Some(q)) => (0..3).any(|c| (p[c] as i32 - q[c] as i32).abs() > tolerance),
                _ => true,
            };
            if diff {
                differing += 1;
                if x < cw && y < ch {
                    differing_common += 1;
                }
                mask[y * w + x] = true;
            }
        }
    }
    println!(
        "{{\"a\":[{},{}],\"b\":[{},{}],\"tolerance\":{tolerance},\"differing\":{differing},\"share\":{:.6},\"share_common_area\":{:.6}}}",
        a.width,
        a.height,
        b.width,
        b.height,
        differing as f64 / (w * h).max(1) as f64,
        differing_common as f64 / (cw * ch).max(1) as f64,
    );

    if let Some(side) = flags.get("side") {
        // Left: a. Middle: b. Right: differing pixels in red over a faded a.
        let gap = 8;
        let sw = w * 3 + gap * 2;
        let mut out = vec![255u8; sw * h * 3];
        let mut put = |x: usize, y: usize, p: [u8; 3]| {
            let i = (y * sw + x) * 3;
            out[i..i + 3].copy_from_slice(&p);
        };
        let grey = [200, 200, 200];
        for y in 0..h {
            for x in 0..w {
                put(x, y, a.px(x, y).unwrap_or(grey));
                put(w + gap + x, y, b.px(x, y).unwrap_or(grey));
                let faded = a.px(x, y).unwrap_or(grey).map(|c| 255 - (255 - c) / 4);
                put(
                    2 * (w + gap) + x,
                    y,
                    if mask[y * w + x] { [230, 0, 40] } else { faded },
                );
            }
        }
        let file = File::create(side).map_err(|e| format!("{side}: {e}"))?;
        let mut enc = png::Encoder::new(BufWriter::new(file), sw as u32, h as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        enc.write_header()
            .and_then(|mut w| w.write_image_data(&out))
            .map_err(|e| format!("{side}: {e}"))?;
    }
    Ok(())
}
