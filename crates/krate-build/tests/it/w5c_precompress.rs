use std::io::Read as _;

use krate_build::precompress::{Options, precompress_dir};

#[test]
fn w5c_cold_cache_hardlinks_and_roundtrips_br_and_gz() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out1 = dir.path().join("dist1");
    let out2 = dir.path().join("dist2");
    let cache = dir.path().join("cache");
    std::fs::create_dir_all(&out1).unwrap();
    std::fs::create_dir_all(&out2).unwrap();

    // Compressible HTML and JS payloads over MIN_SIZE (1024 bytes).
    let html = format!(
        "<!doctype html><html><body>{}</body></html>",
        "<p>hello krate precompress</p>".repeat(80)
    );
    let js = format!(
        "export function main(){{return [{}];}}",
        "\"alpha\",\"beta\",".repeat(120)
    );
    std::fs::write(out1.join("index.html"), &html).unwrap();
    std::fs::write(out1.join("app.js"), &js).unwrap();

    let opts = Options {
        brotli: true,
        gzip: true,
        cache_dir: Some(cache.clone()),
    };

    // Cold run: encodes 4 siblings (2 files * 2 encodings) and links from cache.
    let r1 = precompress_dir(&out1, &opts).expect("cold precompress");
    assert_eq!(r1.encoded, 4);
    assert_eq!(r1.cache_hits, 0);
    assert_eq!(r1.written, 4);

    // Verify decoded bytes match original for both .br and .gz.
    let br_bytes = std::fs::read(out1.join("index.html.br")).unwrap();
    let mut br_decoded = Vec::new();
    brotli::BrotliDecompress(&mut &br_bytes[..], &mut br_decoded).unwrap();
    assert_eq!(br_decoded, html.as_bytes());

    let gz_bytes = std::fs::read(out1.join("app.js.gz")).unwrap();
    let mut gz_decoded = Vec::new();
    flate2::read::GzDecoder::new(&gz_bytes[..])
        .read_to_end(&mut gz_decoded)
        .unwrap();
    assert_eq!(gz_decoded, js.as_bytes());

    // Warm run into a fresh staging dir: 100% cache hits via hard link.
    std::fs::write(out2.join("index.html"), &html).unwrap();
    std::fs::write(out2.join("app.js"), &js).unwrap();
    let r2 = precompress_dir(&out2, &opts).expect("warm precompress");
    assert_eq!(r2.encoded, 0);
    assert_eq!(r2.cache_hits, 4);
    assert_eq!(std::fs::read(out2.join("index.html.br")).unwrap(), br_bytes);
    assert_eq!(std::fs::read(out2.join("app.js.gz")).unwrap(), gz_bytes);
}
