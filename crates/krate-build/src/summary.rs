//! The route size table of `krate build --table`: gzip sizes of each page's
//! HTML and of the scripts and stylesheets it loads, and how they changed
//! since the last build. Every build keeps its sizes for that, in
//! `.krate/build-summary.json`, whether it prints them or not.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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

/// The gzip sizes of one page and what it loads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteSize<'a> {
    pub route: Cow<'a, str>,
    pub mode: Cow<'a, str>,
    pub gzip_html: usize,
    pub gzip_js: usize,
    pub gzip_css: usize,
}

impl RouteSize<'_> {
    fn total(&self) -> usize {
        self.gzip_html + self.gzip_js + self.gzip_css
    }

    /// The route as it is compared: "/about/" and "/about" are one.
    fn key(&self) -> &str {
        self.route.trim_end_matches('/')
    }
}

/// The sizes of one build.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary<'a> {
    pub routes: Vec<RouteSize<'a>>,
    /// Every file the pages load, shared ones counted once.
    pub unique_gzip: usize,
}

/// Rows the table shows.
const ROWS: usize = 25;
/// Larger sites are not compared with their last build: their summary would
/// take longer to read and write than the table is worth.
pub const COMPARED_ROUTES: usize = 20_000;

/// Measures the pages of a build.
pub fn measure<'a>(out: &Path, report: &'a BuildReport) -> Summary<'a> {
    let measured = measure_pages(out, report);
    let page_gzip = |file: &String| report.html_gzip.get(file).or_else(|| measured.get(file));
    let mut cache = BTreeMap::new();
    let mut routes = Vec::with_capacity(report.routes.len());
    let mut shipped = HashSet::with_capacity(report.routes.len());
    // A scan per route turns the summary into billions of comparisons
    // on large static sites. Preserve first-match behavior for aliases.
    let mut pages = HashMap::with_capacity(report.app.pages.len());
    for page in &report.app.pages {
        pages.entry(&page.html_file).or_insert(page);
    }
    for r in &report.routes {
        let Some(p) = pages.get(&r.html_file) else {
            continue;
        };
        let gzip_html = page_gzip(&r.html_file)
            .copied()
            .unwrap_or_else(|| gzip_len(&out.join(&r.html_file), &mut cache));
        let mut sum = |files: &'a [String]| -> usize {
            files
                .iter()
                .map(|f| {
                    shipped.insert(f);
                    gzip_len(&out.join(f), &mut cache)
                })
                .sum()
        };
        let (gzip_js, gzip_css) = (sum(&p.scripts), sum(&p.stylesheets));
        shipped.insert(&r.html_file);
        routes.push(RouteSize {
            route: Cow::Borrowed(&r.path),
            mode: Cow::Borrowed(&r.mode),
            gzip_html,
            gzip_js,
            gzip_css,
        });
    }
    let unique_gzip = shipped
        .iter()
        .map(|f| {
            page_gzip(f)
                .copied()
                .unwrap_or_else(|| gzip_len(&out.join(f), &mut cache))
        })
        .sum();
    Summary {
        routes,
        unique_gzip,
    }
}

/// Where a project keeps the summary of its last build.
pub fn path(root: &Path) -> PathBuf {
    root.join(".krate/build-summary.json")
}

/// The summary of the last build, if there is one to compare with.
pub fn load(root: &Path) -> Option<Summary<'static>> {
    serde_json::from_slice(&std::fs::read(path(root)).ok()?).ok()
}

/// Keeps the summary for the next build.
pub fn save(root: &Path, summary: &Summary<'_>) -> std::io::Result<()> {
    if summary.routes.len() > COMPARED_ROUTES {
        return forget(root);
    }
    crate::precompress::write_atomic(&path(root), &serde_json::to_vec(summary)?)
}

/// Removes the last summary, which no longer describes the last build.
pub fn forget(root: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path(root)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// A size change ("+1.2 kB", "-0.3 kB"), or "=" for one too small to show.
fn delta(now: usize, before: usize) -> String {
    let diff = kb(now.abs_diff(before));
    if diff == kb(0) {
        "=".into()
    } else if now > before {
        format!("+{diff}")
    } else {
        format!("-{diff}")
    }
}

/// The table, heaviest routes first (at most 25 rows). With the last build's
/// summary it shows what each route gained or lost and the routes that went.
pub fn table(summary: &Summary<'_>, last: Option<&Summary<'_>>) -> String {
    const DIM: &str = "\x1b[90m";
    const RESET: &str = "\x1b[0m";
    // Only 25 rows are printed. The ordinal preserves the original
    // order for ties even when partitioning the table in place.
    let mut rows: Vec<(usize, &RouteSize)> = summary.routes.iter().enumerate().collect();
    let order = |a: &(usize, &RouteSize), b: &(usize, &RouteSize)| {
        b.1.total()
            .cmp(&a.1.total())
            .then_with(|| a.1.route.cmp(&b.1.route))
            .then_with(|| a.0.cmp(&b.0))
    };
    let count = rows.len();
    if count > ROWS {
        rows.select_nth_unstable_by(ROWS, order);
        rows.truncate(ROWS);
    }
    rows.sort_unstable_by(order);
    let before: Option<HashMap<&str, usize>> =
        last.map(|l| l.routes.iter().map(|r| (r.key(), r.total())).collect());
    // As wide as the longest route shown; one too long for that is cut.
    let wide = rows.iter().map(|(_, r)| r.route.chars().count()).max();
    let wide = wide.unwrap_or(0).clamp(27, 44) + 1;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "\n\x1b[1m  {:<wide$} {:<10} {:>10} {:>10} {:>10} {:>11}{}{RESET}",
        "Route",
        "Mode",
        "HTML",
        "JS",
        "CSS",
        "Total gzip",
        if before.is_some() { "  vs last" } else { "" }
    );
    for (_, r) in &rows {
        let _ = write!(
            s,
            "  {:<wide$} {:<10} {:>10} {:>10} {:>10} {:>11}",
            krate_diag::text::cut(&r.route, wide - 1),
            r.mode,
            kb(r.gzip_html),
            kb(r.gzip_js),
            kb(r.gzip_css),
            kb(r.total())
        );
        if let Some(before) = &before {
            let (color, text) = match before.get(r.key()) {
                None => ("\x1b[36m", "new".to_owned()),
                Some(was) => match delta(r.total(), *was) {
                    d if d.starts_with('+') => ("\x1b[33m", d),
                    d if d.starts_with('-') => ("\x1b[32m", d),
                    d => (DIM, d),
                },
            };
            let _ = write!(s, "  {color}{text}{RESET}");
        }
        s.push('\n');
    }
    if count > ROWS {
        let _ = writeln!(
            s,
            "  {DIM}... and {} more route(s); the {ROWS} heaviest are shown{RESET}",
            count - ROWS
        );
    }
    let Some(last) = last else {
        let _ = writeln!(s, "  {DIM}total shipped {}{RESET}", kb(summary.unique_gzip));
        return s;
    };
    let now: HashSet<&str> = summary.routes.iter().map(RouteSize::key).collect();
    let mut gone: Vec<&str> = last
        .routes
        .iter()
        .filter(|r| !now.contains(r.key()))
        .map(|r| r.route.as_ref())
        .collect();
    if !gone.is_empty() {
        gone.sort_unstable();
        let more = match gone.len() {
            0..=5 => String::new(),
            n => format!(", and {} more", n - 5),
        };
        gone.truncate(5);
        let _ = writeln!(
            s,
            "  {DIM}removed since last build: {}{more}{RESET}",
            gone.join(", ")
        );
    }
    let _ = writeln!(
        s,
        "  {DIM}total shipped {} (last build {}){RESET}",
        delta(summary.unique_gzip, last.unique_gzip),
        kb(last.unique_gzip)
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(route: &str, html: usize) -> RouteSize<'static> {
        RouteSize {
            route: Cow::Owned(route.into()),
            mode: "ssg".into(),
            gzip_html: html,
            gzip_js: 0,
            gzip_css: 0,
        }
    }

    #[test]
    fn a_build_is_compared_with_the_last_one() {
        let t = tempfile::tempdir().unwrap();
        assert!(load(t.path()).is_none());
        let first = Summary {
            routes: vec![size("/", 3000), size("/about/", 2000), size("/old/", 10)],
            unique_gzip: 5010,
        };
        let text = table(&first, None);
        assert!(!text.contains("vs last"), "{text}");
        assert!(text.contains("total shipped 5.0 kB"), "{text}");
        save(t.path(), &first).unwrap();
        let last = load(t.path()).unwrap();
        assert_eq!(last, first);
        // Same rounded size, smaller, and new; "/about" is "/about/".
        let now = Summary {
            routes: vec![size("/", 3010), size("/about", 1500), size("/new/", 4000)],
            unique_gzip: 8510,
        };
        let text = table(&now, Some(&last));
        let row = |r: &str| {
            text.lines()
                .find(|l| l.starts_with(&format!("  {r} ")))
                .unwrap()
        };
        assert!(row("/").contains("m=\x1b"), "{text}");
        assert!(row("/about").contains("-0.5 kB"), "{text}");
        assert!(row("/new/").contains("new"), "{text}");
        assert!(text.contains("removed since last build: /old/"), "{text}");
        assert!(
            text.contains("total shipped +3.5 kB (last build 5.0 kB)"),
            "{text}"
        );
    }

    #[test]
    fn go_summaries_are_read() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join(".krate")).unwrap();
        let go = r#"{"routes":[{"route":"/a","mode":"ssg","html":9,"js":0,"css":0,"gzipHtml":5,"gzipJs":1,"gzipCss":2}],"uniqueGzip":8,"time":"2026-12-22T10:00:00Z"}"#;
        std::fs::write(path(t.path()), go).unwrap();
        assert_eq!(load(t.path()).unwrap().routes[0].total(), 8);
    }

    #[test]
    fn very_large_sites_are_not_kept() {
        let t = tempfile::tempdir().unwrap();
        save(t.path(), &Summary::default()).unwrap();
        let big = Summary {
            routes: vec![size("/a", 1); COMPARED_ROUTES + 1],
            unique_gzip: 1,
        };
        save(t.path(), &big).unwrap();
        assert!(!path(t.path()).exists());
        save(t.path(), &big).unwrap();
    }
}
