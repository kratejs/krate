//! The route size table printed after a build: gzip sizes of each page's
//! HTML and of the scripts and stylesheets it loads.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use crate::BuildReport;

fn gzip_len(path: &Path, cache: &mut BTreeMap<String, usize>) -> usize {
    let key = path.to_string_lossy().into_owned();
    if let Some(n) = cache.get(&key) {
        return *n;
    }
    let n = std::fs::read(path).ok().map_or(0, |b| gzip_bytes(&b));
    cache.insert(key, n);
    n
}

pub(crate) fn gzip_bytes(bytes: &[u8]) -> usize {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(bytes)
        .and_then(|_| e.finish())
        .map_or(0, |v| v.len())
}

fn kb(n: usize) -> String {
    format!("{:.1} kB", n as f64 / 1000.0)
}

/// The table, heaviest routes first (at most 25 rows).
pub fn table(out: &Path, report: &BuildReport) -> String {
    let mut cache = BTreeMap::new();
    let mut rows = Vec::new();
    let mut shipped = std::collections::BTreeSet::new();
    // A scan per route turns the summary into billions of comparisons
    // on large static sites. Preserve first-match behavior for aliases.
    let mut pages = BTreeMap::new();
    for page in &report.app.pages {
        pages.entry(&page.html_file).or_insert(page);
    }
    for r in &report.routes {
        let Some(p) = pages.get(&r.html_file) else {
            continue;
        };
        let html = report
            .html_gzip
            .get(&r.html_file)
            .copied()
            .unwrap_or_else(|| gzip_len(&out.join(&r.html_file), &mut cache));
        let js: usize = p
            .scripts
            .iter()
            .map(|s| {
                shipped.insert(s.clone());
                gzip_len(&out.join(s), &mut cache)
            })
            .sum();
        let css: usize = p
            .stylesheets
            .iter()
            .map(|s| {
                shipped.insert(s.clone());
                gzip_len(&out.join(s), &mut cache)
            })
            .sum();
        shipped.insert(r.html_file.clone());
        rows.push((
            html + js + css,
            r.path.clone(),
            r.mode.clone(),
            html,
            js,
            css,
        ));
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let total: usize = shipped
        .iter()
        .map(|f| {
            report
                .html_gzip
                .get(f)
                .copied()
                .unwrap_or_else(|| gzip_len(&out.join(f), &mut cache))
        })
        .sum();
    let mut s = String::new();
    let _ = writeln!(
        s,
        "\n\x1b[1m  {:<28} {:<10} {:>10} {:>10} {:>10} {:>11}\x1b[0m",
        "Route", "Mode", "HTML", "JS", "CSS", "Total gzip"
    );
    for (total, path, mode, html, js, css) in rows.iter().take(25) {
        let _ = writeln!(
            s,
            "  {path:<28} {mode:<10} {:>10} {:>10} {:>10} {:>11}",
            kb(*html),
            kb(*js),
            kb(*css),
            kb(*total)
        );
    }
    if rows.len() > 25 {
        let _ = writeln!(
            s,
            "  \x1b[90m... and {} more route(s); the 25 heaviest are shown\x1b[0m",
            rows.len() - 25
        );
    }
    let _ = writeln!(
        s,
        "  \x1b[90mgzip sizes of each page and the scripts and styles it loads; {} shipped in total (shared files counted once)\x1b[0m",
        kb(total)
    );
    s
}
