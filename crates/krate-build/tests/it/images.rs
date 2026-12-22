//! `<Image>` processing: resized variants of the right size in each
//! format, the srcset and placeholder in the page, a cache hit on rebuild
//! and the same bytes on every thread count.

use std::path::{Path, PathBuf};

use image::{ImageFormat, Rgba, RgbaImage};
use krate_build::images::{Format, Images, Options};

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("krate-build-images")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("public")).unwrap();
    dir
}

/// A photo-like image: smooth gradients with noise (many colours).
fn photo(w: u32, h: u32, alpha: bool) -> RgbaImage {
    let mut seed: u32 = 12345;
    RgbaImage::from_fn(w, h, |x, y| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let n = (seed >> 16) as u8 % 24;
        let r = ((x * 255) / w) as u8;
        let g = ((y * 255) / h) as u8;
        let b = (((x + y) * 127) / (w + h)) as u8;
        let a = if alpha { ((x * 255) / w) as u8 } else { 255 };
        Rgba([
            r.saturating_add(n),
            g.saturating_add(n),
            b.saturating_add(n),
            a,
        ])
    })
}

fn save(img: &RgbaImage, path: &Path, format: ImageFormat) {
    match format {
        ImageFormat::Jpeg => image::DynamicImage::ImageRgba8(img.clone())
            .to_rgb8()
            .save_with_format(path, format)
            .unwrap(),
        _ => img.save_with_format(path, format).unwrap(),
    }
}

/// The width and height of an encoded variant (AVIF from its `ispe` box).
fn dims(bytes: &[u8], format: Format) -> (u32, u32) {
    if format == Format::Avif {
        let i = bytes
            .windows(4)
            .position(|w| w == b"ispe")
            .expect("ispe box");
        let be = |o: usize| u32::from_be_bytes(bytes[o..o + 4].try_into().unwrap());
        return (be(i + 8), be(i + 12));
    }
    let img = image::load_from_memory(bytes).unwrap();
    (img.width(), img.height())
}

fn options(avif: bool) -> Options {
    Options {
        avif,
        ..Options::default()
    }
}

#[test]
fn breakpoint_variants_in_every_format() {
    let root = scratch("formats");
    let src = root.join("public/photo.jpg");
    save(&photo(1600, 1000, false), &src, ImageFormat::Jpeg);
    let images = Images::with_options(&root, &root.join("public"), options(true));
    let p = images
        .process_file(&src, 0, 0, 80)
        .unwrap()
        .expect("processed");
    assert_eq!((p.width, p.height), (1600, 1000));
    let formats: Vec<Format> = p.sets.iter().map(|s| s.format).collect();
    assert_eq!(formats.last(), Some(&Format::Jpeg), "{formats:?}");
    assert!(formats.contains(&Format::Avif), "{formats:?}");
    assert!(formats.contains(&Format::Webp), "{formats:?}");
    for set in &p.sets {
        let widths: Vec<u32> = set.variants.iter().map(|v| v.width).collect();
        assert_eq!(
            widths,
            [640, 768, 1024, 1280, 1536, 1600],
            "{:?}",
            set.format
        );
        for v in &set.variants {
            assert!(
                v.file
                    .ends_with(&format!("_q80_{}.{}", v.width, set.format.extension()))
            );
            let bytes = std::fs::read(images.cache_dir().join(&v.file)).unwrap();
            assert_eq!(
                dims(&bytes, set.format),
                (v.width, v.width * 1000 / 1600),
                "{}",
                v.file
            );
            if set.format != Format::Avif {
                let guessed = image::guess_format(&bytes).unwrap();
                let want = match set.format {
                    Format::Webp => ImageFormat::WebP,
                    Format::Jpeg => ImageFormat::Jpeg,
                    _ => ImageFormat::Png,
                };
                assert_eq!(guessed, want);
            }
        }
    }
    // The resize keeps the picture: the variant's corners match the
    // source's colours.
    let small = &p.sets.last().unwrap().variants[0];
    let img = image::open(images.cache_dir().join(&small.file))
        .unwrap()
        .to_rgb8();
    let top_left = img.get_pixel(2, 2).0;
    let bottom_right = img.get_pixel(img.width() - 3, img.height() - 3).0;
    assert!(top_left[0] < 40 && top_left[1] < 40, "{top_left:?}");
    assert!(
        bottom_right[0] > 200 && bottom_right[1] > 200,
        "{bottom_right:?}"
    );
    let ph = p.placeholder.as_deref().expect("placeholder");
    assert!(ph.starts_with("data:image/"), "{ph}");
    use base64::Engine as _;
    let data = base64::engine::general_purpose::STANDARD
        .decode(ph.split(',').nth(1).unwrap())
        .unwrap();
    let tiny = image::load_from_memory(&data).unwrap();
    assert_eq!((tiny.width(), tiny.height()), (16, 10));
}

#[test]
fn requested_width_gives_density_variants_and_alpha_keeps_png() {
    let root = scratch("density");
    let src = root.join("public/logo.png");
    save(&photo(1000, 500, true), &src, ImageFormat::Png);
    let images = Images::with_options(&root, &root.join("public"), options(false));
    let p = images
        .process_file(&src, 400, 0, 82)
        .unwrap()
        .expect("processed");
    let fallback = p.sets.last().unwrap();
    assert_eq!(fallback.format, Format::Png);
    let widths: Vec<u32> = fallback.variants.iter().map(|v| v.width).collect();
    assert_eq!(widths, [400, 800]);
    for v in &fallback.variants {
        let img = image::open(images.cache_dir().join(&v.file)).unwrap();
        assert_eq!((img.width(), img.height()), (v.width, v.width / 2));
        assert!(img.color().has_alpha());
    }
    // A flat graphic: a lossy WebP set larger than the paletted PNG is
    // left out.
    let flat = root.join("public/flat.png");
    save(
        &RgbaImage::from_fn(300, 200, |x, _| {
            Rgba([if x < 150 { 255 } else { 0 }, 0, 0, 255])
        }),
        &flat,
        ImageFormat::Png,
    );
    let p = images.process_file(&flat, 0, 0, 82).unwrap().unwrap();
    for set in &p.sets {
        for (v, fb) in set.variants.iter().zip(&p.sets.last().unwrap().variants) {
            assert!(set.format == Format::Png || v.bytes < fb.bytes);
        }
    }
}

#[test]
fn rebuilds_hit_the_cache() {
    let root = scratch("cache");
    let src = root.join("public/photo.jpg");
    save(&photo(900, 600, false), &src, ImageFormat::Jpeg);
    let first = Images::with_options(&root, &root.join("public"), options(false));
    let a = first.process_file(&src, 0, 0, 80).unwrap().unwrap();
    let out = root.join("out1");
    let r1 = first.write_variants(&out).unwrap();
    assert_eq!(r1.cache_hits, 0);
    let second = Images::with_options(&root, &root.join("public"), options(false));
    let b = second.process_file(&src, 0, 0, 80).unwrap().unwrap();
    let r2 = second.write_variants(&root.join("out2")).unwrap();
    assert_eq!(r2.cache_hits, 1);
    assert_eq!(a, b);
    assert_eq!(r1.variants, r2.variants);
    // Changed bytes are a new source: no stale hit.
    save(&photo(900, 600, true), &src, ImageFormat::Png);
    let third = Images::with_options(&root, &root.join("public"), options(false));
    let c = third.process_file(&src, 0, 0, 80).unwrap().unwrap();
    assert_ne!(c, a);
    assert_eq!(
        third.write_variants(&root.join("out3")).unwrap().cache_hits,
        0
    );
}

#[test]
fn variants_are_the_same_on_every_thread_count() {
    let mut runs = Vec::new();
    for threads in [1, 4] {
        let root = scratch(&format!("threads-{threads}"));
        let src = root.join("public/photo.jpg");
        save(&photo(1300, 700, false), &src, ImageFormat::Jpeg);
        let images = Images::with_options(&root, &root.join("public"), options(true));
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        let p = pool
            .install(|| images.process_file(&src, 0, 0, 80))
            .unwrap()
            .unwrap();
        let files: Vec<(String, Vec<u8>)> = p
            .sets
            .iter()
            .flat_map(|s| &s.variants)
            .map(|v| {
                (
                    v.file.clone(),
                    std::fs::read(images.cache_dir().join(&v.file)).unwrap(),
                )
            })
            .collect();
        runs.push((p.placeholder.clone(), files));
    }
    assert_eq!(runs[0].0, runs[1].0, "placeholders differ");
    for (a, b) in runs[0].1.iter().zip(&runs[1].1) {
        assert_eq!(a.0, b.0);
        assert!(a.1 == b.1, "{} differs between thread counts", a.0);
    }
}

/// Many pages sharing one source on a small page pool: processing a
/// source runs its parallel resize on a pool of its own, entered from a
/// plain thread, so a page job stolen meanwhile cannot re-enter the
/// source's slot on the same thread. Bounded in time: a deadlock fails.
#[test]
fn many_pages_sharing_one_image_do_not_deadlock() {
    use rayon::prelude::*;
    let dir = scratch("shared-source");
    let src = dir.join("public/shared.png");
    save(&photo(1100, 500, false), &src, ImageFormat::Png);
    let (tx, rx) = std::sync::mpsc::channel();
    let d = dir.clone();
    std::thread::spawn(move || {
        let pages = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let mut done = Vec::new();
        // Fresh caches each round: every round processes the source.
        for round in 0..3 {
            let root = d.join(format!("round-{round}"));
            let images = Images::with_options(&root, &d.join("public"), Options::default());
            let sets: Vec<usize> = pages.install(|| {
                (0..48)
                    .into_par_iter()
                    .map(|i| {
                        // Pages of a few distinct sizes of the same source.
                        let p = images
                            .process_file(&src, [0, 300, 500, 700][i % 4], 0, 82)
                            .unwrap()
                            .unwrap();
                        p.sets.len()
                    })
                    .collect()
            });
            done.push(sets.len());
        }
        let _ = tx.send(done);
    });
    let got = rx
        .recv_timeout(std::time::Duration::from_secs(300))
        .expect("processing a shared source deadlocked");
    assert_eq!(got, vec![48; 3]);
}

/// A source over the limits is refused with a clear message before its
/// pixels are allocated.
#[test]
fn oversized_sources_are_refused() {
    let dir = scratch("oversized");
    let src = dir.join("public/wide.png");
    save(&photo(1200, 60, false), &src, ImageFormat::Png);
    let images = Images::with_options(&dir, &dir.join("public"), Options::default()).with_limits(
        krate_build::images::SourceLimits {
            max_side: 1000,
            max_alloc: 64 << 20,
        },
    );
    let err = images.process_file(&src, 0, 0, 82).unwrap_err();
    assert!(
        err.contains("1200x60") && err.contains("at most 1000 px per side"),
        "{err}"
    );
    let ok = Images::with_options(&dir, &dir.join("public"), Options::default())
        .process_file(&src, 0, 0, 82)
        .unwrap();
    assert!(ok.is_some());
}

/// The image cache drops entries no build used in the last five builds,
/// and the least recently used ones above its size cap.
#[test]
fn the_image_cache_is_pruned() {
    let dir = scratch("cache-prune");
    let (a, b) = (dir.join("public/a.png"), dir.join("public/b.png"));
    save(&photo(300, 200, false), &a, ImageFormat::Png);
    save(&photo(320, 200, false), &b, ImageFormat::Png);
    let out = dir.join("out");
    let build = |src: &Path, cap: Option<u64>| {
        let mut images = Images::with_options(&dir, &dir.join("public"), Options::default());
        if let Some(c) = cap {
            images = images.with_cache_cap(c);
        }
        images.process_file(src, 0, 0, 82).unwrap();
        images.write_variants(&out).unwrap();
        images
    };
    let cached = |images: &Images| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(images.cache_dir())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != "usage.json")
            .collect();
        v.sort();
        v
    };
    let first = build(&a, None);
    let a_files = cached(&first);
    assert!(!a_files.is_empty());
    let mut last = first;
    for _ in 0..4 {
        last = build(&b, None);
    }
    // Four builds without a: still kept.
    assert!(a_files.iter().all(|f| cached(&last).contains(f)));
    last = build(&b, None);
    let now = cached(&last);
    assert!(a_files.iter().all(|f| !now.contains(f)), "{now:?}");
    assert!(!now.is_empty());
    // Over the cap: what this build did not use goes, what it used stays.
    build(&a, None);
    let capped = build(&b, Some(1));
    let left = cached(&capped);
    assert!(a_files.iter().all(|f| !left.contains(f)), "{left:?}");
    assert_eq!(left, now);
}
