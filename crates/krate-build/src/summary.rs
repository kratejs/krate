//! The route size table printed after a build: gzip sizes of each page's
//! HTML and of the scripts and stylesheets it loads.

use std::collections::{BTreeMap, HashMap};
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

/// The gzip sizes of the pages the build did not measure itself.
fn measure_pages(out: &Path, report: &BuildReport) -> HashMap<String, usize> {
    let files: Vec<&String> = report
        .routes
        .iter()
        .map(|r| &r.html_file)
        .filter(|f| !report.html_gzip.contains_key(*f))
        .collect();
    // A few files are measured as the table reaches them.
    if files.len() < 64 {
        return HashMap::new();
    }
    let workers = crate::static_threads("KRATE_BUILD_THREADS", files.len());
    let chunk = files.len().div_ceil(workers);
    std::thread::scope(|scope| {
        let running: Vec<_> = files
            .chunks(chunk)
            .map(|files| {
                scope.spawn(move || -> Vec<(String, usize)> {
                    files
                        .iter()
                        .filter_map(|f| {
                            let bytes = std::fs::read(out.join(f)).ok()?;
                            Some(((*f).clone(), gzip_bytes(&bytes)))
                        })
                        .collect()
                })
            })
            .collect();
        running
            .into_iter()
            .flat_map(|t| t.join().expect("measuring pages"))
            .collect()
    })
}

/// The table, heaviest routes first (at most 25 rows).
pub fn table(out: &Path, report: &BuildReport) -> String {
    let measured = measure_pages(out, report);
    let page_gzip = |file: &String| report.html_gzip.get(file).or_else(|| measured.get(file));
    let mut cache = BTreeMap::new();
    let mut rows = Vec::with_capacity(report.routes.len());
    let mut shipped = std::collections::HashSet::with_capacity(report.routes.len());
    // A scan per route turns the summary into billions of comparisons
    // on large static sites. Preserve first-match behavior for aliases.
    let mut pages = std::collections::HashMap::with_capacity(report.app.pages.len());
    for page in &report.app.pages {
        pages.entry(&page.html_file).or_insert(page);
    }
    for r in &report.routes {
        let Some(p) = pages.get(&r.html_file) else {
            continue;
        };
        let html = page_gzip(&r.html_file)
            .copied()
            .unwrap_or_else(|| gzip_len(&out.join(&r.html_file), &mut cache));
        let js: usize = p
            .scripts
            .iter()
            .map(|s| {
                shipped.insert(s);
                gzip_len(&out.join(s), &mut cache)
            })
            .sum();
        let css: usize = p
            .stylesheets
            .iter()
            .map(|s| {
                shipped.insert(s);
                gzip_len(&out.join(s), &mut cache)
            })
            .sum();
        shipped.insert(&r.html_file);
        rows.push((
            html + js + css,
            r.path.as_str(),
            r.mode.as_str(),
            html,
            js,
            css,
            rows.len(),
        ));
    }
    // Only 25 rows are printed. The ordinal preserves the original
    // order for ties even when partitioning the table in place.
    let count = rows.len();
    type Row<'a> = (usize, &'a str, &'a str, usize, usize, usize, usize);
    let order = |a: &Row, b: &Row| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(b.1))
            .then_with(|| a.6.cmp(&b.6))
    };
    if count > 25 {
        rows.select_nth_unstable_by(25, order);
        rows.truncate(25);
    }
    rows.sort_unstable_by(order);
    let total: usize = shipped
        .iter()
        .map(|f| {
            page_gzip(f)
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
    for (total, path, mode, html, js, css, _) in &rows {
        let _ = writeln!(
            s,
            "  {path:<28} {mode:<10} {:>10} {:>10} {:>10} {:>11}",
            kb(*html),
            kb(*js),
            kb(*css),
            kb(*total)
        );
    }
    if count > 25 {
        let _ = writeln!(
            s,
            "  \x1b[90m... and {} more route(s); the 25 heaviest are shown\x1b[0m",
            count - 25
        );
    }
    let _ = writeln!(
        s,
        "  \x1b[90mgzip sizes of each page and the scripts and styles it loads; {} shipped in total (shared files counted once)\x1b[0m",
        kb(total)
    );
    s
}
