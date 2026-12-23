//! compile <dist> <out dir> <krate-js-rt dir> <root module or script>...
//!
//! Writes one crate for each module the roots reach, `import()` included, and
//! `modules.txt` with their names in the order of the arguments first. A
//! root that is a path outside the site is compiled as a script of its own.

use krate_native_logic::compile::{Exports, compile_with, exports};
use krate_native_logic::direct::{Names, choose};
use krate_native_logic::{site, survey};
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

fn crate_name(url: &str) -> String {
    let base = url.rsplit('/').next().unwrap_or(url);
    let base = base.strip_suffix(".js").unwrap_or(base);
    format!(
        "js_{}",
        base.chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect::<String>()
    )
}

/// Writes only what changed, so that cargo leaves the rest alone.
fn write(path: &Path, text: &str) {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return;
    }
    std::fs::create_dir_all(path.parent().expect("a directory")).expect("writable");
    std::fs::write(path, text).expect("writable");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dist, out, rt, roots @ ..] = &args[..] else {
        eprintln!("usage: compile <dist> <out dir> <krate-js-rt dir> <root>...");
        std::process::exit(2);
    };
    let (dist, out) = (Path::new(dist), Path::new(out));
    let mut sources: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    let mut queue: Vec<String> = roots.to_vec();
    while let Some(url) = queue.pop() {
        if sources.contains_key(&url) {
            continue;
        }
        let inside = dist.join(&url);
        let path = if inside.exists() {
            inside.as_path()
        } else {
            Path::new(&url)
        };
        let Ok(source) = std::fs::read_to_string(path) else {
            eprintln!("missing: {url}");
            continue;
        };
        let u = survey::survey(&source, true);
        let deps: Vec<String> = u
            .imports
            .iter()
            .filter_map(|i| site::resolve(&url, i))
            .collect();
        queue.extend(deps.iter().cloned());
        queue.extend(u.dynamic.iter().filter_map(|i| site::resolve(&url, i)));
        sources.insert(url, (source, deps));
    }
    let allocator = Allocator::default();
    let kind = SourceType::mjs();
    let start = std::time::Instant::now();
    let parsed: Vec<_> = sources
        .iter()
        .map(|(url, (source, deps))| {
            (
                url,
                source.as_str(),
                deps,
                Parser::new(&allocator, source, kind).parse(),
            )
        })
        .collect();
    let semantics: Vec<_> = parsed
        .iter()
        .map(|p| {
            SemanticBuilder::new()
                .build(&p.3.program)
                .semantic
                .into_scoping()
        })
        .collect();
    let links: HashMap<String, Exports> = parsed
        .iter()
        .zip(&semantics)
        .map(|(p, s)| (p.0.clone(), exports(&p.3.program, s, crate_name(p.0))))
        .collect();
    let mut list = String::new();
    let (mut bytes, mut rust, mut functions) = (0, 0, 0);
    for (p, s) in parsed.iter().zip(&semantics) {
        // Names from the bundler make functions of the runtime direct.
        let names = std::env::var_os("KRATE_CHUNK_NAMES")
            .filter(|_| std::env::var("KRATE_LOGIC").as_deref() != Ok("plain"))
            .map(|d| Path::new(&d).join(format!("{}.names", p.0.rsplit('/').next().unwrap_or(p.0))))
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|t| Names::parse(&t));
        if let Some(n) = &names {
            let c = choose(n);
            eprintln!("{}: {} direct functions", p.0, c.ports.len());
            c.without.iter().for_each(|w| eprintln!("  without: {w}"));
        }
        let o = compile_with(&p.3.program, s, p.1, p.0, &links, names.as_ref());
        for u in &o.unsupported {
            eprintln!("{}: not compiled: {u}", p.0);
        }
        bytes += p.1.len();
        rust += o.code.len();
        functions += o.functions;
        let name = crate_name(p.0);
        let deps: String =
            p.2.iter()
                .map(|d| crate_name(d))
                .map(|d| format!("{d} = {{ path = \"../{d}\" }}\n"))
                .collect();
        write(
            &out.join(&name).join("Cargo.toml"),
            &format!(
                "[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[lib]\npath = \"lib.rs\"\n\n[dependencies]\nkrate-js-rt = {{ path = {rt:?} }}\n{deps}"
            ),
        );
        write(
            &out.join(&name).join("lib.rs"),
            &format!("#![allow(warnings)]\n#![forbid(unsafe_code)]\n{}", o.code),
        );
        list.push_str(&format!("{name}\n"));
    }
    write(&out.join("modules.txt"), &list);
    println!(
        "{} modules, {functions} functions, {bytes} bytes of JavaScript to {rust} bytes of Rust in {:.0} ms",
        parsed.len(),
        start.elapsed().as_secs_f64() * 1000.0
    );
}
