//! Processes one large image the way an `<Image>` without a width does
//! (every breakpoint, WebP and the fallback) and reports the wall time and,
//! on Linux, the peak resident set size (VmHWM):
//!
//! ```text
//! cargo run --release -p krate-build --example image_rss -- <dir> [width height]
//! ```

use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().expect("a scratch directory"));
    let w: u32 = args.next().and_then(|v| v.parse().ok()).unwrap_or(6000);
    let h: u32 = args.next().and_then(|v| v.parse().ok()).unwrap_or(4000);
    let public = dir.join("public");
    std::fs::create_dir_all(&public).unwrap();
    let src = public.join(format!("large-{w}x{h}.jpg"));
    if !src.is_file() {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([
                (x * 7 % 256) as u8,
                (y * 5 % 256) as u8,
                ((x ^ y) % 256) as u8,
            ])
        });
        img.save(&src).unwrap();
    }
    let _ = std::fs::remove_dir_all(dir.join(".krate"));
    let images = krate_build::images::Images::with_options(
        &dir,
        &public,
        krate_build::images::Options::default(),
    );
    let t = Instant::now();
    let p = images.process_file(&src, 0, 0, 82).unwrap().unwrap();
    println!(
        "{}x{} -> {} variants in {:.2}s",
        p.width,
        p.height,
        p.sets.iter().map(|s| s.variants.len()).sum::<usize>(),
        t.elapsed().as_secs_f64()
    );
    if let Some(hwm) = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM"))
                .map(str::to_owned)
        })
    {
        println!("peak RSS: {}", hwm.trim_start_matches("VmHWM:").trim());
    }
}
