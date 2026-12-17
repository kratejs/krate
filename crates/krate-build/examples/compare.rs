//! Compares two build outputs of the same site semantically, for the Go
//! parity gate: `cargo run -p krate-build --example compare -- <go-dist>
//! <rust-dist>`.
//!
//! - Routes: the HTML files of each side.
//! - Pages: the `#root` content as DOM trees, with comments, scripts,
//!   whitespace-only text and each side's hydration attributes removed,
//!   island host elements unwrapped and attributes sorted.
//! - Heads: the title and every `<meta name|property>` and canonical link.
//! - Site files: sitemap locations, robots.txt lines.
//! - Images: the published variants by format and size.
//!
//! Hashed asset names differ by design and are not compared.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use scraper::{ElementRef, Html, Node, Selector};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [go, rs] = &args[..] else {
        eprintln!("usage: compare <go-dist> <rust-dist>");
        std::process::exit(2);
    };
    let (go, rs) = (PathBuf::from(go), PathBuf::from(rs));
    let go_pages = html_files(&go);
    let rs_pages = html_files(&rs);
    println!("## Routes");
    println!("Go {} pages, Rust {} pages", go_pages.len(), rs_pages.len());
    for p in go_pages.difference(&rs_pages) {
        println!("only Go:   {p}");
    }
    for p in rs_pages.difference(&go_pages) {
        println!("only Rust: {p}");
    }
    println!("\n## Pages (DOM of #root)");
    let mut same = 0;
    let mut differ = Vec::new();
    for p in go_pages.intersection(&rs_pages) {
        let a = read(&go.join(p));
        let b = read(&rs.join(p));
        let (ra, rb) = (root_tree(&a), root_tree(&b));
        if ra == rb {
            same += 1;
        } else {
            differ.push((p.clone(), first_difference(&ra, &rb)));
        }
    }
    println!("{same} equivalent, {} different", differ.len());
    for (p, d) in &differ {
        println!("- {p}: {d}");
    }
    println!("\n## Heads");
    let mut head_same = 0;
    for p in go_pages.intersection(&rs_pages) {
        let ha = head_tags(&read(&go.join(p)));
        let hb = head_tags(&read(&rs.join(p)));
        if ha == hb {
            head_same += 1;
            continue;
        }
        let only_a: Vec<_> = ha.difference(&hb).collect();
        let only_b: Vec<_> = hb.difference(&ha).collect();
        println!("- {p}: only Go {only_a:?}; only Rust {only_b:?}");
    }
    println!("{head_same} pages with the same head tags");
    println!("\n## Sitemap");
    let (sa, sb) = (locs(&go.join("sitemap.xml")), locs(&rs.join("sitemap.xml")));
    println!("Go {} URLs, Rust {} URLs", sa.len(), sb.len());
    for l in sa.difference(&sb) {
        println!("only Go:   {l}");
    }
    for l in sb.difference(&sa) {
        println!("only Rust: {l}");
    }
    println!("\n## robots.txt");
    let (ra, rb) = (read(&go.join("robots.txt")), read(&rs.join("robots.txt")));
    println!("{}", if ra == rb { "identical" } else { "different" });
    println!("\n## Images");
    for (side, dir) in [("Go", &go), ("Rust", &rs)] {
        let mut kinds: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for f in files(&dir.join("_krate/images")) {
            let path = dir.join("_krate/images").join(&f);
            let ext = f.rsplit('.').next().unwrap_or("").to_owned();
            let dims = image::open(&path)
                .map(|i| format!("{}x{}", i.width(), i.height()))
                .unwrap_or_else(|_| "(not decoded)".into());
            kinds.entry(ext).or_default().push(dims);
        }
        println!("{side}: {kinds:?}");
    }
    println!("\n## Other files");
    let fa: BTreeSet<String> = files(&go).into_iter().filter(|f| plain_file(f)).collect();
    let fb: BTreeSet<String> = files(&rs).into_iter().filter(|f| plain_file(f)).collect();
    for f in fa.difference(&fb) {
        println!("only Go:   {f}");
    }
    for f in fb.difference(&fa) {
        println!("only Rust: {f}");
    }
}

/// Files that are not pages, hashed assets, precompressed siblings,
/// source maps, image variants or internal artifacts.
fn plain_file(f: &str) -> bool {
    let hashed = f.starts_with("assets/")
        || f.starts_with("chunks/")
        || f.starts_with("_krate/")
        || f.starts_with(".krate/")
        || f.starts_with("styles.")
        || f.ends_with(".js")
        || f.ends_with(".map");
    !(hashed || f.ends_with(".html") || f.ends_with(".br") || f.ends_with(".gz"))
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn files(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.push(
                    p.strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn html_files(dir: &Path) -> BTreeSet<String> {
    files(dir)
        .into_iter()
        .filter(|f| {
            f.ends_with(".html") && !f.starts_with(".krate/") && !f.starts_with("pagefind/")
        })
        .collect()
}

/// A normalized DOM node.
#[derive(Clone, Debug, PartialEq, Eq)]
enum N {
    El(String, Vec<(String, String)>, Vec<N>),
    Text(String),
}

/// Attributes that carry each implementation's hydration and navigation
/// protocol, not content.
fn protocol_attr(name: &str) -> bool {
    let ignored = std::env::var("COMPARE_IGNORE_ATTRS").unwrap_or_default();
    if ignored.split(',').any(|a| a == name) {
        return true;
    }
    name.starts_with("data-krate")
        || name.starts_with("data-k")
        || name == "data-prefetch"
        || name == "data-island"
        || name == "data-props"
        || name == "data-ssr"
        || name == "data-key"
}

fn root_tree(html: &str) -> Vec<N> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse("#root").unwrap();
    match doc.select(&sel).next() {
        Some(root) => children(root),
        None => Vec::new(),
    }
}

fn children(el: ElementRef<'_>) -> Vec<N> {
    let mut out: Vec<N> = Vec::new();
    for c in el.children() {
        match c.value() {
            Node::Text(t) => {
                // Adjacent text nodes are one run of text.
                if let Some(N::Text(prev)) = out.last_mut() {
                    prev.push_str(t);
                } else {
                    out.push(N::Text(t.to_string()));
                }
            }
            Node::Element(e) => {
                let child = ElementRef::wrap(c).unwrap();
                let name = e.name().to_owned();
                if matches!(name.as_str(), "script" | "template") {
                    continue;
                }
                if name == "krate-island" {
                    out.extend(children(child));
                    continue;
                }
                let mut attrs: Vec<(String, String)> = e
                    .attrs()
                    .filter(|(k, _)| !protocol_attr(k))
                    .map(|(k, v)| (k.to_owned(), v.trim().to_owned()))
                    .collect();
                attrs.sort();
                out.push(N::El(name, attrs, children(child)));
            }
            _ => {}
        }
    }
    // Whitespace is collapsed; whitespace-only text is dropped.
    out.into_iter()
        .filter_map(|n| match n {
            N::Text(t) => {
                let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
                (!t.is_empty()).then_some(N::Text(t))
            }
            el => Some(el),
        })
        .collect()
}

fn show(n: &N) -> String {
    match n {
        N::Text(t) => format!("text {:?}", t.chars().take(60).collect::<String>()),
        N::El(name, attrs, _) => {
            let a: Vec<String> = attrs
                .iter()
                .map(|(k, v)| format!("{k}={:?}", v.chars().take(40).collect::<String>()))
                .collect();
            format!("<{name} {}>", a.join(" "))
        }
    }
}

/// Where two trees first differ, as a path of element names.
fn first_difference(a: &[N], b: &[N]) -> String {
    fn go(a: &[N], b: &[N], path: &mut Vec<String>) -> Option<String> {
        for i in 0..a.len().max(b.len()) {
            match (a.get(i), b.get(i)) {
                (Some(x), Some(y)) if x == y => {}
                (Some(N::El(n1, a1, c1)), Some(N::El(n2, a2, c2))) if n1 == n2 && a1 == a2 => {
                    path.push(n1.clone());
                    let r = go(c1, c2, path);
                    path.pop();
                    if r.is_some() {
                        return r;
                    }
                    let _ = (c1, c2);
                }
                (x, y) => {
                    return Some(format!(
                        "at {} child {i}: Go {} / Rust {}",
                        if path.is_empty() {
                            "#root".to_owned()
                        } else {
                            path.join(" > ")
                        },
                        x.map_or("(none)".into(), show),
                        y.map_or("(none)".into(), show)
                    ));
                }
            }
        }
        None
    }
    go(a, b, &mut Vec::new()).unwrap_or_else(|| "same".into())
}

/// The title, meta name/property contents and the canonical link.
fn head_tags(html: &str) -> BTreeSet<String> {
    let doc = Html::parse_document(html);
    let mut out = BTreeSet::new();
    if let Some(t) = doc.select(&Selector::parse("head title").unwrap()).next() {
        out.insert(format!("title={}", t.text().collect::<String>().trim()));
    }
    for m in doc.select(&Selector::parse("head meta").unwrap()) {
        let e = m.value();
        let key = e
            .attr("name")
            .map(|n| format!("name:{n}"))
            .or_else(|| e.attr("property").map(|p| format!("property:{p}")));
        if let Some(k) = key {
            if k == "name:krate-build" || k == "name:generator" {
                continue;
            }
            out.insert(format!("{k}={}", e.attr("content").unwrap_or("")));
        }
    }
    for l in doc.select(&Selector::parse("head link[rel=canonical]").unwrap()) {
        out.insert(format!(
            "canonical={}",
            l.value().attr("href").unwrap_or("")
        ));
    }
    out
}

fn locs(p: &Path) -> BTreeSet<String> {
    read(p)
        .split("<loc>")
        .skip(1)
        .filter_map(|s| s.split("</loc>").next())
        .map(str::to_owned)
        .collect()
}
