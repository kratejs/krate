//! Precompression: decompressed siblings equal their sources, small and
//! incompressible files get none, the cache makes rebuilds encode nothing,
//! and touched modification times never change the output.

use std::io::Read;
use std::path::{Path, PathBuf};

use krate_build::precompress::{self, Encoding, Options};

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("krate-build-precompress")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

fn site(root: &Path) {
    let page = "<!DOCTYPE html><html><body>".to_owned()
        + &"<p class=\"x\">Hello, precompressed world.</p>\n".repeat(200)
        + "</body></html>";
    write(root, "index.html", page.as_bytes());
    write(
        root,
        "about/index.html",
        page.replace("Hello", "About").as_bytes(),
    );
    write(
        root,
        "assets/app.js",
        "export const add = (a, b) => a + b;\n"
            .repeat(300)
            .as_bytes(),
    );
    write(
        root,
        "assets/app.css",
        ".a{color:red}\n".repeat(300).as_bytes(),
    );
    write(root, "small.css", b".a{color:red}");
    // Random bytes do not compress: no sibling.
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    let noise: Vec<u8> = (0..4096)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect();
    write(root, "noise.json", &noise);
    write(root, "image.png", &vec![0u8; 4096]);
    write(root, ".krate/manifest.json", &vec![b' '; 4096]);
}

fn decode(enc: Encoding, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    match enc {
        Encoding::Brotli => {
            brotli::Decompressor::new(bytes, 4096)
                .read_to_end(&mut out)
                .unwrap();
        }
        Encoding::Gzip => {
            flate2::read::GzDecoder::new(bytes)
                .read_to_end(&mut out)
                .unwrap();
        }
    }
    out
}

/// Every file under `dir` with its bytes, sorted.
fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn set_mtime(path: &Path, secs: u64) {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
    let f = std::fs::File::options().write(true).open(path).unwrap();
    f.set_times(std::fs::FileTimes::new().set_modified(t))
        .unwrap();
}

fn options(cache: &Path) -> Options {
    Options {
        brotli: true,
        gzip: true,
        cache_dir: Some(cache.to_path_buf()),
    }
}

#[test]
fn siblings_decode_to_their_sources() {
    let root = scratch("decode");
    let out = root.join("dist");
    site(&out);
    let report = precompress::precompress_dir(&out, &options(&root.join("cache"))).unwrap();
    assert_eq!(report.cache_hits, 0);
    let mut checked = 0;
    for (rel, bytes) in snapshot(&out) {
        for enc in [Encoding::Brotli, Encoding::Gzip] {
            let suffix = format!(".{}", enc.extension());
            if let Some(src) = rel.strip_suffix(&suffix) {
                let original = std::fs::read(out.join(src)).unwrap();
                assert_eq!(decode(enc, &bytes), original, "{rel}");
                assert!(bytes.len() < original.len(), "{rel} is not smaller");
                checked += 1;
            }
        }
    }
    // Four compressible files over 1 KiB, two encodings each.
    assert_eq!(checked, 8);
    for missing in [
        "small.css.br",
        "noise.json.br",
        "noise.json.gz",
        "image.png.gz",
        ".krate/manifest.json.br",
    ] {
        assert!(!out.join(missing).exists(), "{missing}");
    }
}

#[test]
fn rebuilds_hit_the_cache_and_ignore_mtimes() {
    let root = scratch("rebuild");
    let cache = root.join("cache");
    let a = root.join("a");
    site(&a);
    let first = precompress::precompress_dir(&a, &options(&cache)).unwrap();
    assert!(first.encoded > 0);
    let before = snapshot(&a);

    // The same content in a fresh tree with mtimes far in the past and the
    // future: everything comes from the cache, and the bytes are the same.
    let b = root.join("b");
    site(&b);
    for (i, (rel, _)) in snapshot(&b).iter().enumerate() {
        let t = if i % 2 == 0 { 1 } else { 4_000_000_000 };
        set_mtime(&b.join(rel), t);
    }
    let second = precompress::precompress_dir(&b, &options(&cache)).unwrap();
    assert_eq!(second.encoded, 0);
    assert_eq!(second.cache_hits, first.encoded + first.cache_hits);
    assert_eq!(snapshot(&b), before);
    // Cached encodings are hard-linked into the output, not copied.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let br = std::fs::metadata(b.join("index.html.br")).unwrap();
        assert!(br.nlink() > 1, "cached sibling is a link");
    }
    // Removing the cache leaves the output intact.
    std::fs::remove_dir_all(&cache).unwrap();
    assert_eq!(snapshot(&b), before);

    // A sibling left from an older build with newer mtime than its source
    // is still replaced when the source changes.
    write(&b, "index.html", "<p>changed</p>\n".repeat(200).as_bytes());
    let old = b.join("index.html.br");
    set_mtime(&old, 4_100_000_000);
    precompress::precompress_dir(&b, &options(&cache)).unwrap();
    assert_eq!(
        decode(Encoding::Brotli, &std::fs::read(&old).unwrap()),
        std::fs::read(b.join("index.html")).unwrap()
    );
}

#[test]
fn output_does_not_depend_on_threads() {
    let root = scratch("threads");
    let mut snaps = Vec::new();
    for threads in [1, 4] {
        let out = root.join(format!("t{threads}"));
        site(&out);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| {
            precompress::precompress_dir(
                &out,
                &Options {
                    brotli: true,
                    gzip: true,
                    cache_dir: None,
                },
            )
            .unwrap()
        });
        snaps.push(snapshot(&out));
    }
    assert_eq!(snaps[0], snaps[1]);
}

#[test]
fn damaged_linked_encodings_are_replaced() {
    let root = scratch("damaged");
    let opts = options(&root.join("cache"));
    let initial = root.join("first");
    site(&initial);
    precompress::precompress_dir(&initial, &opts).unwrap();
    // Every output links the cache's files, so the damage below is in
    // this one too: compare with what it was.
    let expected = snapshot(&initial);
    let linked = root.join("second");
    site(&linked);
    precompress::precompress_dir(&linked, &opts).unwrap();
    for enc in [Encoding::Brotli, Encoding::Gzip] {
        let path = precompress::sibling_path(&linked.join("index.html"), enc);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[1] ^= 1;
        std::fs::write(path, bytes).unwrap();
    }
    let fresh = root.join("third");
    site(&fresh);
    precompress::precompress_dir(&fresh, &opts).unwrap();
    assert_eq!(expected, snapshot(&fresh));
    for enc in [Encoding::Brotli, Encoding::Gzip] {
        let src = fresh.join("index.html");
        let path = precompress::sibling_path(&src, enc);
        assert_eq!(
            decode(enc, &std::fs::read(path).unwrap()),
            std::fs::read(src).unwrap()
        );
    }
}
