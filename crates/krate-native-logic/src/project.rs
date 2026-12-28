//! The crates of an app's logic: what the build step of `krate-native` calls.
//!
//! One crate for each script, named after its file, whose name has the hash of
//! its content: cargo compiles again only what the bundler wrote again. One
//! library crate, `krate_app_logic`, names the scripts of each page.

use crate::lacks;
use crate::compile::{Exports, Output, compile_with, exports};
use crate::plan::{Plan, Runs};
use crate::{site, survey, web};
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;
use std::panic::AssertUnwindSafe;
use std::path::Path;

/// How the generated crates find the runtime.
#[derive(Clone, Debug)]
pub enum Runtime<'p> {
    /// The crate in a checkout.
    Path(&'p Path),
    /// A version from the registry.
    Version(&'p str),
}

#[derive(Debug, Default)]
pub struct Written {
    /// Places that throw when they run, by script.
    pub unsupported: Vec<String>,
    pub crates: Vec<String>,
    /// The scripts with such places.
    pub throwing: BTreeSet<String>,
    /// The script or part of the platform of each crate.
    pub scripts: BTreeMap<String, String>,
    pub functions: usize,
    /// Functions of the runtime that are direct code, and why others are not.
    pub direct: usize,
    pub without: Vec<String>,
    pub javascript: usize,
}

/// The name of the crate of a script.
pub fn crate_name(url: &str) -> String {
    let base = url.rsplit('/').next().unwrap_or(url);
    let base = base.strip_suffix(".js").unwrap_or(base);
    let mut out = String::from("js_");
    out.extend(
        base.chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }),
    );
    if url.contains('#') {
        // An inline script: its page is part of the name.
        let _ = write!(
            out,
            "_{:08x}",
            url.bytes()
                .fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32)
        );
    }
    out
}

/// Writes a file only when it changes, so that cargo leaves the rest alone.
fn write_changed(path: &Path, text: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, text)
}

/// Writes the workspace of an app's logic into `out`. The library is
/// `libkrate_app_logic` of the `release` profile of a cargo build there.
/// `out` needs a target directory of its own: cargo tells crates of the same
/// name and place in two workspaces apart by time only.
pub fn write(plan: &Plan, out: &Path, runtime: &Runtime<'_>) -> std::io::Result<Written> {
    let allocator = Allocator::default();
    // Scripts of the pages that run compiled, with what they import.
    let mut wanted = BTreeSet::new();
    let mut queue: Vec<&String> = plan
        .pages
        .values()
        .filter(|p| !matches!(p.runs, Runs::Engine(_)))
        .flat_map(|p| &p.loads)
        .collect();
    let mut deps: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    // The same with what `import()` may load.
    let mut reaches: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    while let Some(k) = queue.pop() {
        let Some((k, source)) = plan.scripts.get_key_value(k) else {
            continue;
        };
        if !wanted.insert(k) {
            continue;
        }
        let u = survey::survey(source, true);
        let of = |l: &BTreeSet<String>| -> Vec<String> {
            l.iter().filter_map(|i| site::resolve(k, i)).collect()
        };
        let (now, later) = (of(&u.imports), of(&u.dynamic));
        queue.extend(
            now.iter()
                .chain(&later)
                .filter_map(|d| plan.scripts.get_key_value(d))
                .map(|d| d.0),
        );
        reaches.insert(k, now.iter().chain(&later).cloned().collect());
        deps.insert(k, now);
    }
    // The parts of the platform each page needs, before its own scripts.
    let mut parts: BTreeMap<&str, Vec<&web::Part>> = BTreeMap::new();
    let mut used: BTreeMap<String, String> = BTreeMap::new();
    for (name, p) in &plan.pages {
        let mut queue: Vec<&String> = p.order.iter().chain(&p.loads).collect();
        let mut seen = BTreeSet::new();
        while let Some(k) = queue.pop() {
            if seen.insert(k) {
                queue.extend(reaches.get(k.as_str()).into_iter().flatten());
            }
        }
        let sources: Vec<&str> = seen
            .iter()
            .filter_map(|k| plan.scripts.get(*k))
            .map(String::as_str)
            .collect();
        let markup = p.popovers.then_some("popover");
        // Ids are names of the window, which the part with its class gives.
        let by_name = !p.ids.is_empty()
            && sources
                .iter()
                .any(|s| !lacks::window_names(s).is_disjoint(&p.ids));
        let markup = markup.into_iter().chain(by_name.then_some("Window"));
        let needed = web::needed(sources.iter().copied().chain(markup));
        if !matches!(p.runs, Runs::Engine(_)) {
            used.extend(needed.iter().map(|p| (p.url(), p.source())));
            parts.insert(name, needed);
        }
    }
    let sources: Vec<(&String, &String)> = used
        .iter()
        .chain(wanted.iter().map(|k| (*k, &plan.scripts[*k])))
        .collect();
    let parsed: Vec<_> = sources
        .iter()
        .map(|(k, source)| {
            let program = Parser::new(&allocator, source, SourceType::mjs())
                .parse()
                .program;
            (*k, program)
        })
        .collect();
    let scoping: Vec<_> = parsed
        .iter()
        .map(|p| SemanticBuilder::new().build(&p.1).semantic.into_scoping())
        .collect();
    let links: HashMap<String, Exports> = parsed
        .iter()
        .zip(&scoping)
        .map(|((k, p), s)| (k.to_string(), exports(p, s, crate_name(k))))
        .collect();
    let rt = match runtime {
        Runtime::Path(p) => format!(
            "krate-js-rt = {{ path = {:?}, features = [\"dom\"] }}\n",
            p.display().to_string()
        ),
        Runtime::Version(v) => {
            format!("krate-js-rt = {{ version = \"={v}\", features = [\"dom\"] }}\n")
        }
    };
    let head = |name: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[lib]\npath = \"lib.rs\"\n"
        )
    };
    let mut written = Written::default();
    for (((k, program), s), (_, source)) in parsed.iter().zip(&scoping).zip(&sources) {
        // A fault of the compiler costs the compiled code of one script, not
        // the build.
        let o = std::panic::catch_unwind(AssertUnwindSafe(|| {
            compile_with(program, s, source, k, &links, plan.names.get(*k))
        }))
        .unwrap_or_else(|why| Output::failed(&why));
        written.direct += o.direct;
        let why = o.without.into_iter().map(|w| format!("{k}: {w}"));
        written.without.extend(why);
        let name = crate_name(k);
        let mut toml = format!("{}\n[dependencies]\n{rt}", head(&name));
        for d in deps
            .get(k.as_str())
            .into_iter()
            .flatten()
            .map(|d| crate_name(d))
        {
            let _ = writeln!(toml, "{d} = {{ path = \"../{d}\" }}");
        }
        write_changed(&out.join(&name).join("Cargo.toml"), &toml)?;
        let code = format!("#![allow(warnings)]\n#![forbid(unsafe_code)]\n{}", o.code);
        write_changed(&out.join(&name).join("lib.rs"), &code)?;
        if !o.unsupported.is_empty() {
            written.throwing.insert((*k).clone());
        }
        written
            .unsupported
            .extend(o.unsupported.iter().map(|u| format!("{k}: {u}")));
        written.functions += o.functions;
        written.javascript += source.len();
        written.scripts.insert(name.clone(), (*k).clone());
        written.crates.push(name);
    }
    let mut toml = format!(
        "{}crate-type = [\"cdylib\"]\n\n[dependencies]\n{rt}",
        head("krate_app_logic")
    );
    let mut code = String::from(
        "//! Written by `krate native build`.\nuse krate_js_rt::dom::Late;\nuse krate_js_rt::page::{Scripts, Site};\nuse krate_js_rt::rt::ModInfo;\n\nstatic MODULES: &[&ModInfo] = &[\n",
    );
    for c in &written.crates {
        let _ = writeln!(toml, "{c} = {{ path = \"../{c}\" }}");
        let _ = writeln!(code, "    &{c}::MOD,");
    }
    code.push_str("];\nstatic SITE: Site = Site {\n    modules: MODULES,\n    late: &[\n");
    let mut late: Vec<&web::Part> = parts.values().flatten().copied().collect();
    late.sort_by_key(|p| p.name);
    late.dedup_by_key(|p| p.name);
    for p in late.iter().filter(|p| !p.late.is_empty()) {
        let module = crate_name(&p.url());
        let _ = writeln!(
            code,
            "        Late {{ module: &{module}::MOD, names: &{:?} }},",
            p.late
        );
    }
    code.push_str("    ],\n    pages: &[\n");
    let list = |urls: &mut dyn Iterator<Item = String>| {
        let all: Vec<String> = urls.map(|k| format!("&{}::MOD", crate_name(&k))).collect();
        all.join(", ")
    };
    for (page, p) in &plan.pages {
        if matches!(p.runs, Runs::Engine(_)) {
            continue;
        }
        let needed = parts.get(page.as_str()).into_iter().flatten();
        let first = list(&mut needed.filter(|p| p.late.is_empty()).map(|p| p.url()));
        let scripts = list(&mut p.order.iter().cloned());
        let _ = writeln!(
            code,
            "        Scripts {{ page: {page:?}, parts: &[{first}], scripts: &[{scripts}], blocking: {} }},",
            p.blocking
        );
    }
    // Inline scripts by their text, for the router, which makes them again.
    code.push_str("    ],\n    inline: &[\n");
    for (name, key) in written.scripts.iter().filter(|s| s.1.contains('#')) {
        let hash = krate_logic_abi::script_hash(&plan.scripts[key]);
        let _ = writeln!(code, "        ({hash:#x}, &{name}::MOD),");
    }
    code.push_str("    ],\n};\nkrate_js_rt::logic_library!(SITE);\n");
    write_changed(&out.join("krate_app_logic/Cargo.toml"), &toml)?;
    write_changed(&out.join("krate_app_logic/lib.rs"), &code)?;
    let members: Vec<String> = written
        .crates
        .iter()
        .map(String::as_str)
        .chain(["krate_app_logic"])
        .map(|c| format!("{c:?}"))
        .collect();
    // Panics unwind: they are caught at the border of the library and end one
    // page. One that aborts would end the app.
    // Small over fast for the scripts, which are most of the size; the runtime,
    // which does the work, keeps the default.
    let mut workspace = format!(
        "[workspace]\nresolver = \"3\"\nmembers = [{}]\n\n[profile.release]\nlto = \"thin\"\nstrip = \"symbols\"\n",
        members.join(", ")
    );
    for c in &written.crates {
        let _ = write!(
            workspace,
            "\n[profile.release.package.{c}]\nopt-level = \"s\"\n"
        );
    }
    write_changed(&out.join("Cargo.toml"), &workspace)?;
    // Crates of chunks the site no longer has.
    for entry in std::fs::read_dir(out)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("js_") && !written.crates.contains(&name) {
            std::fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(written)
}
