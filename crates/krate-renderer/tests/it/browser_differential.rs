//! Browser differential against React 19 (react-dom/client), in Chromium.
//!
//! Reuses the fixtures of the Go test
//! (packages/compiler/internal/build/testdata/reactbrowser: each
//! `<area>/<name>.tsx` with its `<name>.steps.json` interaction script)
//! and its driver, run.mjs, unchanged. The React side is bundled as the
//! Go test bundles it (scripts/bundle.mjs); the Krate side is krate-ir's
//! HTML for the page plus the client modules compiled here, bundled with
//! a runtime made of the ES modules the page uses. run.mjs records the
//! normalized DOM, portal content, form state, focus, event log, head and
//! errors after load and after every step; the snapshots are compared
//! channel by channel as the Go test compares them.
//!
//! Fixtures that declare `expectBuildDiagnostic` must make the compiler
//! report a matching code instead.
//!
//! Every fixture with server markup is probed for adoption, including Suspense.
//! The observer checks synchronous hydration and the DOM after effects settle.
//!
//! Known divergences are listed in tests/fixtures/browser_divergences.json
//! (fixture to {severity, reason}). Only two kinds may be listed: "P2"
//! with one of the Go list's P2 kinds as the reason prefix, and "server"
//! for fixtures that need a running server (deferred to the serving
//! stage). The test fails on an unlisted divergence and on a listed
//! fixture that now matches.
//!
//! Opt-in, like the Go browser tests:
//!
//! ```text
//! KRATE_BROWSER=chromium           run it
//! KRATE_RENDERER_RUN=<substring>   only fixtures whose name contains it
//! KRATE_RENDERER_WORK=<dir>        build into dir and keep it
//! KRATE_RENDERER_JOBS=<n>          fixtures run in parallel (default 4)
//! KRATE_RENDERER_REPORT=<file>     write every diff to file
//! KRATE_RENDERER_JSON=1            print them as browser_divergences.json has them
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use krate_ir::{FsLoader, IrContext, ModuleSet, compile_page_in};

use krate_renderer::client::{self, ClientModule};
use krate_renderer::client::{compact, direct, share};
use krate_renderer::html::{Hooks, HtmlOptions, render_document};
use krate_renderer::runtime::{RuntimeManifest, RuntimeUsage};
use oxc_allocator::Allocator;
use serde_json::{Value, json};

fn repo() -> PathBuf {
    krate_diag::paths::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .expect("repo root")
}

fn fixtures_dir(area: &str) -> PathBuf {
    krate_diag::paths::native(if area == "review" {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/review")
    } else {
        repo()
            .join("packages/compiler/internal/build/testdata/reactbrowser")
            .join(area)
    })
}

struct Fixture {
    name: String,
    path: PathBuf,
    spec: Value,
}

fn load_fixtures() -> Vec<Fixture> {
    let mut out = Vec::new();
    for area in ["r18", "r19", "review"] {
        let dir = fixtures_dir(area);
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
            .expect("fixture dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "tsx"))
            .collect();
        entries.sort();
        for path in entries {
            let base = path
                .file_stem()
                .expect("stem")
                .to_string_lossy()
                .into_owned();
            let spec_path = path.with_extension("steps.json");
            let spec: Value =
                serde_json::from_str(&std::fs::read_to_string(&spec_path).expect("steps.json"))
                    .expect("steps json");
            out.push(Fixture {
                name: format!("{area}/{base}"),
                path,
                spec,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Matches "KR2001" or a range like "KR2xxx".
fn diag_matches(pattern: &str, code: &str) -> bool {
    pattern.len() == code.len()
        && pattern
            .chars()
            .zip(code.chars())
            .all(|(p, c)| p == c || (p == 'x' && c.is_ascii_digit()))
}

#[derive(Debug, serde::Deserialize)]
struct Listed {
    severity: String,
    reason: String,
    #[serde(default)]
    differences: Vec<Value>,
    /// Those of the compact runtime, when they are others.
    #[serde(default)]
    compact: Option<Vec<Value>>,
    /// And those of direct code.
    #[serde(default)]
    direct: Option<Vec<Value>>,
}

/// The kinds of P2 divergence the Go list has.
const P2_KINDS: &[&str] = &[
    "[render-count]",
    "[order]",
    "[ref-callback]",
    "[entanglement]",
];

fn load_divergences() -> BTreeMap<String, Listed> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/browser_divergences.json");
    let text = std::fs::read_to_string(&p).expect("browser_divergences.json");
    let m: BTreeMap<String, Listed> = serde_json::from_str(&text).expect("divergences json");
    for (name, d) in &m {
        match d.severity.as_str() {
            "P2" => assert!(
                P2_KINDS.iter().any(|k| d.reason.starts_with(k)),
                "{name}: a P2 entry must name one of the Go list's kinds {P2_KINDS:?}"
            ),
            "server" => {}
            other => panic!("{name}: severity {other} cannot be listed (only P2 and server)"),
        }
    }
    m
}

/// The names of the fixtures on the compact runtime start with it.
const COMPACT: &str = "compact/";
/// The same for those compiled to code that works on the document.
const DIRECT: &str = "direct/";

/// The fixture tree for direct code.
struct Tree<'m>(
    &'m BTreeMap<PathBuf, (PathBuf, ClientModule)>,
    bool,
    &'m str,
);

impl direct::Sources for Tree<'_> {
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String> {
        let path = Path::new(importer).parent()?.join(specifier);
        ["tsx", "ts"].iter().find_map(|x| {
            let file = krate_diag::paths::canonicalize(path.with_extension(x)).ok()?;
            let file = krate_diag::paths::native(file);
            self.0
                .contains_key(&file)
                .then(|| file.to_string_lossy().into_owned())
        })
    }
    fn code(&self, path: &str) -> Result<Option<&str>, String> {
        Ok(self.0.get(Path::new(path)).map(|(_, m)| m.code.as_str()))
    }
    fn reads(&self, _: &str) -> bool {
        self.1
    }
    // The event log: `log()` in a render shows nothing.
    fn stable(&self, path: &str) -> bool {
        Path::new(path).ends_with("lib/log.ts")
    }
    fn api(&self, name: &str) -> Option<String> {
        (name == "createResource").then(|| format!("{}/resource.js", self.2))
    }
    fn specifier(&self, _: &str, path: &str, direct: bool) -> String {
        if direct {
            format!("krate:direct/{path}")
        } else {
            path.to_owned()
        }
    }
}

/// A fixture's module and the ones of the fixture tree it imports.
fn reached<'m>(
    fixture: &Path,
    modules: &'m BTreeMap<PathBuf, (PathBuf, ClientModule)>,
) -> Vec<&'m PathBuf> {
    let mut out: Vec<&PathBuf> = Vec::new();
    let mut queue = vec![fixture.to_path_buf()];
    while let Some(p) = queue.pop() {
        let Some((path, (_, m))) = modules.get_key_value(&p) else {
            continue;
        };
        if out.contains(&path) {
            continue;
        }
        out.push(path);
        for part in m
            .code
            .split("from \"./")
            .chain(m.code.split("from \"../"))
            .skip(1)
        {
            let name = part.split('"').next().unwrap_or_default();
            let stem = Path::new(name)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            queue.extend(
                modules
                    .keys()
                    .filter(|k| {
                        k.file_stem().is_some_and(|s| *s == *stem)
                            || k.file_name().is_some_and(|s| *s == *stem)
                    })
                    .cloned(),
            );
        }
    }
    out
}

/// Compiles every client module of the fixture tree once.
fn compile_modules(gen_dir: &Path) -> BTreeMap<PathBuf, (PathBuf, ClientModule)> {
    let mut out = BTreeMap::new();
    for area in ["r18", "r19", "lib", "review"] {
        let dir = fixtures_dir(area);
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .expect("dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "tsx" || x == "ts"))
            .collect();
        files.sort();
        for src in files {
            let text = std::fs::read_to_string(&src).expect("source");
            let path = src.to_string_lossy().into_owned();
            let module = match client::compile_module(&path, &text) {
                Ok(m) => m,
                Err(diags) => ClientModule {
                    code: format!(
                        "throw new Error({:?});\n",
                        diags
                            .iter()
                            .map(|d| d.message.clone())
                            .collect::<Vec<_>>()
                            .join("; ")
                    ),
                    diagnostics: diags,
                    ..Default::default()
                },
            };
            let out_file = gen_dir.join(area).join(format!(
                "{}.js",
                src.file_name().expect("name").to_string_lossy()
            ));
            std::fs::create_dir_all(out_file.parent().expect("parent")).expect("mkdir");
            // As a build has it.
            let fixed = compact::with_fixed(&module.code);
            let code = fixed.as_ref().unwrap_or(&module.code);
            std::fs::write(&out_file, code).expect("write module");
            out.insert(src, (out_file, module));
        }
    }
    out
}

/// The page's server HTML from krate-ir, and its server ids for hydration.
fn page_html(path: &Path, head: &mut String) -> (String, Option<Vec<String>>) {
    let ctx = IrContext::default();
    let alloc = Allocator::default();
    let src = std::fs::read_to_string(path).expect("source");
    // The page with the modules it imports (the fixtures' ../lib helpers).
    let mut set = ModuleSet::new();
    let Ok(page) = set.add_entry(&alloc, &path.to_string_lossy(), &src, &ctx.tiers) else {
        return (String::new(), None);
    };
    set.load_imports(&alloc, &ctx.tiers, &FsLoader::default());
    match compile_page_in(&ctx, &alloc, &set, page, &[]) {
        Ok(ir) => (
            render_document(ir.root, HtmlOptions::default(), Hooks::default(), head),
            ir.ids().map(<[String]>::to_vec),
        ),
        Err(_) => (String::new(), None),
    }
}

const SHELL_HEAD: &str = "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"UTF-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n<title>Krate App</title>\n</head>\n<body>\n";

fn shell(root: &str) -> String {
    format!(
        "{SHELL_HEAD}<div id=\"root\">{root}</div>\n<script src=\"./app.js\"></script>\n</body>\n</html>\n"
    )
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct Snap {
    step: String,
    #[serde(rename = "stepError")]
    step_error: String,
    dom: Vec<String>,
    extra: Vec<String>,
    forms: Vec<String>,
    focus: String,
    head: Vec<String>,
    log: Vec<String>,
    errors: Vec<String>,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct Side {
    snaps: Vec<Snap>,
    fatal: String,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct Outcome {
    react: Side,
    krate: Side,
}

fn line_diff(a: &[String], b: &[String]) -> String {
    let mut s = String::new();
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).map(String::as_str).unwrap_or("");
        let y = b.get(i).map(String::as_str).unwrap_or("");
        if x == y {
            s.push_str(&format!("      {x}\n"));
        } else {
            s.push_str(&format!("    - {x}\n    + {y}\n"));
        }
    }
    s
}

/// A readable diff of the two sides, or None when they match.
fn matches_expected(r: &Outcome, expected: &[Value]) -> bool {
    differences(r).is_some_and(|d| !d.is_empty() && d == expected)
}

/// The differences in the document and the log, when there are no others.
fn differences(r: &Outcome) -> Option<Vec<Value>> {
    if !r.krate.fatal.is_empty() || r.react.snaps.len() != r.krate.snaps.len() {
        return None;
    }
    let mut differences = Vec::new();
    for (step, (a, b)) in r.react.snaps.iter().zip(&r.krate.snaps).enumerate() {
        if a.errors != b.errors
            || a.extra != b.extra
            || a.forms != b.forms
            || a.focus != b.focus
            || a.head != b.head
            || a.step_error != b.step_error
        {
            return None;
        }
        for (channel, left, right) in [("dom", &a.dom, &b.dom), ("log", &a.log, &b.log)] {
            if left == right {
                continue;
            }
            let prefix = left.iter().zip(right).take_while(|(a, b)| a == b).count();
            let (left, right) = (&left[prefix..], &right[prefix..]);
            let suffix = left
                .iter()
                .rev()
                .zip(right.iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            differences.push(json!({"step":step,"channel":channel,"react":&left[..left.len()-suffix],"krate":&right[..right.len()-suffix]}));
        }
    }
    Some(differences)
}

fn compare(r: &Outcome) -> Option<String> {
    type Get = fn(&Snap) -> Vec<String>;
    let channels: [(&str, Get); 8] = [
        ("uncaught errors", |s| s.errors.clone()),
        ("DOM of #root", |s| s.dom.clone()),
        ("body-level (portal) DOM", |s| s.extra.clone()),
        ("form control state", |s| s.forms.clone()),
        ("event log", |s| s.log.clone()),
        ("focused element", |s| vec![s.focus.clone()]),
        ("step outcome", |s| {
            if s.step_error.is_empty() {
                vec![]
            } else {
                vec![s.step_error.clone()]
            }
        }),
        ("document head", |s| s.head.clone()),
    ];
    let mut out = String::new();
    if !r.krate.fatal.is_empty() {
        out.push_str(&format!("  krate page failed: {}\n", r.krate.fatal));
    }
    let n = r.react.snaps.len().min(r.krate.snaps.len());
    let mut shown = 0;
    let mut later = Vec::new();
    for i in 0..n {
        let (rs, ks) = (&r.react.snaps[i], &r.krate.snaps[i]);
        let mut parts = String::new();
        for (label, get) in channels {
            let (a, b) = (get(rs), get(ks));
            if a != b {
                parts.push_str(&format!("    {label}:\n{}", line_diff(&a, &b)));
            }
        }
        if parts.is_empty() {
            continue;
        }
        if shown < 2 {
            out.push_str(&format!("  after step {i} ({}):\n{parts}", rs.step));
            shown += 1;
        } else {
            later.push(format!("{i} ({})", rs.step));
        }
    }
    if !later.is_empty() {
        out.push_str(&format!(
            "  also differs after steps: {}\n",
            later.join(", ")
        ));
    }
    if r.krate.snaps.len() != r.react.snaps.len() && r.krate.fatal.is_empty() {
        out.push_str(&format!(
            "  snapshot count: react {}, krate {}\n",
            r.react.snaps.len(),
            r.krate.snaps.len()
        ));
    }
    (!out.is_empty()).then_some(out)
}

#[test]
fn react_browser_differential() {
    let browser = std::env::var("KRATE_BROWSER")
        .unwrap_or_default()
        .to_lowercase();
    if browser.is_empty() {
        eprintln!("skipped: set KRATE_BROWSER=chromium to run the browser differential");
        return;
    }
    let repo = repo();
    let manifest_path = repo.join("packages/runtime/dist/krate-features.json");
    let manifest = RuntimeManifest::parse(
        &std::fs::read_to_string(&manifest_path)
            .expect("runtime dist missing: run pnpm --filter @krate/runtime build"),
    )
    .expect("manifest");
    let dist = repo
        .join("packages/runtime/dist")
        .to_string_lossy()
        .into_owned();

    let work = match std::env::var("KRATE_RENDERER_WORK") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-renderer-browser"),
    };
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).expect("work dir");
    let www = work.join("www");

    let filter = std::env::var("KRATE_RENDERER_RUN").unwrap_or_default();
    let all = load_fixtures();
    let fixtures: Vec<&Fixture> = all.iter().filter(|f| f.name.contains(&filter)).collect();
    let listed = load_divergences();
    for name in listed.keys() {
        assert!(
            all.iter().any(|f| &f.name == name),
            "divergences list unknown fixture {name}"
        );
    }

    let prelude = work.join("prelude.js");
    std::fs::write(&prelude, client::PRELUDE).expect("prelude");
    let modules = compile_modules(&work.join("gen"));
    let mut compacted = 0;
    let mut directed = 0;
    let mut small = 0;

    let mut diverged: BTreeMap<String, String> = BTreeMap::new();
    let mut skipped: Vec<&str> = Vec::new();
    let mut react_jobs = Vec::new();
    let mut krate_jobs = Vec::new();
    let mut plan = Vec::new();
    for fx in &fixtures {
        let spec = &fx.spec;
        if let Some(code) = spec.get("expectBuildDiagnostic").and_then(Value::as_str) {
            let (_, m) = &modules[&fx.path];
            let found = m
                .diagnostics
                .iter()
                .any(|d| diag_matches(code, d.code.as_str()));
            if !found {
                let got: Vec<String> = m
                    .diagnostics
                    .iter()
                    .map(|d| format!("{} {}", d.code.as_str(), d.message))
                    .collect();
                diverged.insert(
                    fx.name.clone(),
                    format!("  expected a {code} diagnostic; got {got:?}\n"),
                );
            }
            continue;
        }
        if spec.get("server").and_then(Value::as_bool) == Some(true) {
            skipped.push(&fx.name);
            continue;
        }
        let module = &modules[&fx.path].1;
        assert!(
            !module.has_errors(),
            "{}: {:?}",
            fx.name,
            module.diagnostics
        );
        // React side.
        let rdir = www.join("r").join(&fx.name);
        std::fs::create_dir_all(&rdir).expect("mkdir");
        std::fs::write(rdir.join("index.html"), shell("")).expect("write");
        react_jobs.push(json!({ "name": fx.name, "fixture": fx.path, "out": rdir }));
        // Krate side.
        let kdir = www.join("k").join(&fx.name);
        let build = work.join("build").join(&fx.name);
        std::fs::create_dir_all(&kdir).expect("mkdir");
        std::fs::create_dir_all(&build).expect("mkdir");
        let mut head = String::new();
        let (html, ids) = page_html(&fx.path, &mut head);
        std::fs::write(
            kdir.join("index.html"),
            shell(&html).replacen("<title>", &format!("{head}<title>"), 1),
        )
        .expect("write");
        let entry = client::hydration_entry_with_ids(&fx.path.to_string_lossy(), ids.as_deref());
        std::fs::write(build.join("entry.js"), &entry.code).expect("write");
        let mut used = RuntimeUsage::of(
            modules
                .values()
                .map(|(_, m)| m)
                .chain(std::iter::once(&entry)),
        );
        used.names
            .extend(krate_renderer::runtime::prelude_imports());
        let rt = match used.esm_entry(&manifest, &dist) {
            Ok(rt) => rt,
            Err(missing) => panic!("runtime names without a module: {missing:?}"),
        };
        std::fs::write(build.join("runtime.js"), rt).expect("write");
        let map: BTreeMap<String, String> = modules
            .iter()
            .map(|(src, (out_file, _))| {
                (
                    src.to_string_lossy().into_owned(),
                    out_file.to_string_lossy().into_owned(),
                )
            })
            .collect();
        krate_jobs.push(json!({
            "name": fx.name,
            "entry": build.join("entry.js"),
            "runtime": build.join("runtime.js"),
            "modules": map,
            "out": kdir,
        }));
        let mut pf = json!({
            "name": fx.name,
            "react": format!("/r/{}/", fx.name),
            "krate": format!("/k/{}/", fx.name),
            "steps": spec.get("steps").cloned().unwrap_or(json!([])),
            "captureHead": spec.get("captureHead").and_then(Value::as_bool).unwrap_or(false),
        });
        for k in ["settleMs", "ready"] {
            if let Some(v) = spec.get(k) {
                pf[k] = v.clone();
            }
        }
        // The same page on the compact runtime, when that has all it uses,
        // with the markup that never changes left to the document.
        let reached = reached(&fx.path, &modules);
        if reached.iter().all(|m| compact::fits(&modules[*m].1)) && compact::fits_code(&entry.code)
        {
            let cdir = www.join("c").join(&fx.name);
            std::fs::create_dir_all(&cdir).expect("mkdir");
            std::fs::copy(kdir.join("index.html"), cdir.join("index.html")).expect("copy");
            let mut map = map.clone();
            if let Some(s) = compact::settle(&module.code)
                && s.shown.iter().all(|t| html.contains(t.as_str()))
            {
                let file = build.join("settled.js");
                std::fs::write(&file, s.code).expect("write");
                map.insert(
                    fx.path.to_string_lossy().into_owned(),
                    file.to_string_lossy().into_owned(),
                );
            }
            // Without the parts it does not use, as in a build.
            let has = |f: &dyn Fn(&str) -> bool| reached.iter().any(|m| f(&modules[*m].1.code));
            let parts = [
                ("LINKS", has(&compact::links)),
                ("SUSPENSE", has(&compact::suspends)),
                ("STYLES", has(&compact::styles)),
                (
                    "EFFECTS",
                    has(&|c| c.contains("createEffectDeps") || c.contains("imperativeHandle")),
                ),
            ];
            let mut ids: BTreeMap<String, String> = BTreeMap::new();
            let all = compact::compact_modules(&dist, &|file| format!("{dist}/{file}"));
            for (specifier, mut js) in all {
                for (part, _) in parts.iter().filter(|(_, used)| !used) {
                    js = compact::without(&js, part);
                }
                let file = build.join(format!("{}.js", specifier.replace(':', "-")));
                std::fs::write(&file, js).expect("compact");
                ids.insert(specifier, file.to_string_lossy().into_owned());
            }
            // With the imports that a build gives the modules of such a page.
            let mut map = map.clone();
            for (i, m) in reached.iter().enumerate() {
                let path = m.to_string_lossy().into_owned();
                let code = std::fs::read_to_string(&map[&path]).expect("module");
                let file = build.join(format!("compact-of-{i}.js"));
                let code = compact::with_fixed(&code).unwrap_or(code);
                std::fs::write(&file, compact::with_compact(&code, &|_| None)).expect("write");
                map.insert(path, file.to_string_lossy().into_owned());
            }
            let source = build.join("compact-entry.js");
            let code = compact::with_compact(&entry.code, &|_| None);
            std::fs::write(&source, code).expect("write");
            let file = ids[compact::COMPACT_SPECIFIER].clone();
            krate_jobs.push(json!({
                "name": format!("{COMPACT}{}", fx.name),
                "entry": source,
                "ids": ids,
                "compact": file,
                "modules": map,
                "out": cdir,
            }));
            let mut cf = pf.clone();
            cf["name"] = json!(format!("{COMPACT}{}", fx.name));
            cf["krate"] = json!(format!("/c/{}/", fx.name));
            plan.push(cf);
            compacted += 1;
        } else if std::env::var("KRATE_COMPACT_REPORT").is_ok() {
            for m in reached {
                let m = &modules[m].1;
                eprintln!(
                    "{}: {:?} {:?}",
                    fx.name,
                    compact::lacks(m),
                    compact::fits_code(&m.code)
                );
            }
        }
        // And as direct code.
        let path = fx.path.to_string_lossy().into_owned();
        let tree = Tree(&modules, true, &dist);
        let mut site = direct::write(
            &[vec![path.clone()]],
            &[],
            &tree,
            &share::shares([path.clone()], &tree),
            false,
            &|_, markup| html.contains(markup),
        );
        let written = &site.modules;
        match site.pages.remove(0) {
            Ok(()) => {
                let ddir = www.join("d").join(&fx.name);
                std::fs::create_dir_all(&ddir).expect("mkdir");
                std::fs::copy(kdir.join("index.html"), ddir.join("index.html")).expect("copy");
                let mut ids: BTreeMap<String, String> = BTreeMap::new();
                let mut put = |id: String, name: String, code: &str| {
                    let file = build.join(name);
                    std::fs::write(&file, code).expect("write");
                    ids.insert(id, file.to_string_lossy().into_owned());
                };
                for (i, (path, m)) in written.iter().enumerate() {
                    put(
                        format!("krate:direct/{path}"),
                        format!("direct-{i}.js"),
                        &m.code,
                    );
                }
                let js = direct::helpers(
                    written.values(),
                    direct::Options {
                        dist: &dist,
                        ..direct::Options::default()
                    },
                );
                small += usize::from(!js.contains("const TRACK"));
                put("krate:direct".into(), "direct.js".into(), &js);
                put(
                    direct::ACTION_SPECIFIER.into(),
                    "action.js".into(),
                    &direct::action_module(&format!("{dist}/actions.js")),
                );
                put(
                    "krate:direct/signals".into(),
                    "signals.js".into(),
                    direct::SIGNALS,
                );
                let file = build.join("direct-entry.js");
                let source = direct::entry(&entry.code, direct::DIRECT_SPECIFIER).replace(
                    &format!("from {path:?}"),
                    &format!("from {:?}", format!("krate:direct/{path}")),
                );
                std::fs::write(&file, source).expect("write");
                krate_jobs.push(json!({
                    "name": format!("{DIRECT}{}", fx.name),
                    "entry": file,
                    "ids": ids,
                    "modules": map,
                    "runtime": build.join("runtime.js"),
                    "out": ddir,
                }));
                let mut df = pf.clone();
                df["name"] = json!(format!("{DIRECT}{}", fx.name));
                df["krate"] = json!(format!("/d/{}/", fx.name));
                plan.push(df);
                directed += 1;
            }
            Err(why) => {
                if std::env::var("KRATE_DIRECT_REPORT").is_ok() {
                    eprintln!("not direct: {}: {why}", fx.name);
                }
            }
        }
        plan.push(pf);
    }
    // `KRATE_RENDERER_SIDE=direct/` runs only those.
    let side = std::env::var("KRATE_RENDERER_SIDE").unwrap_or_default();
    if !side.is_empty() {
        let of = |p: &Value| p["name"].as_str().is_some_and(|n| n.starts_with(&side));
        plan.retain(of);
        krate_jobs.retain(of);
        react_jobs.retain(|r| {
            plan.iter().any(|p| {
                let name = p["name"].as_str().unwrap_or_default();
                name.strip_prefix(&side) == r["name"].as_str()
            })
        });
    }
    eprintln!(
        "compact runtime: {compacted} fixtures, direct code: {directed}, {small} without tracking"
    );
    assert!(!filter.is_empty() || compacted > 0);

    // Bundle both sides.
    let bundle_plan = work.join("bundle.json");
    let bundle_result = work.join("bundle-result.json");
    std::fs::write(
        &bundle_plan,
        serde_json::to_string(&json!({
            "repo": repo,
            "oracle": repo.join("packages/react-oracle"),
            "prelude": prelude,
            "react": react_jobs,
            "krate": krate_jobs,
            "result": bundle_result,
        }))
        .expect("json"),
    )
    .expect("write");
    let status = Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/bundle.mjs"))
        .arg(&bundle_plan)
        .status()
        .expect("node");
    assert!(status.success(), "bundle.mjs failed");
    let bundle_errors: BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(&bundle_result).expect("bundle result"))
            .expect("json");
    assert!(
        bundle_errors.is_empty(),
        "bundling failed: {bundle_errors:?}"
    );

    // Drive the browser.
    let jobs: usize = std::env::var("KRATE_RENDERER_JOBS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4);
    let plan_path = work.join("plan.json");
    let out_path = work.join("out.json");
    std::fs::write(
        &plan_path,
        serde_json::to_string(
            &json!({ "browser": browser, "root": www, "concurrency": jobs, "fixtures": plan }),
        )
        .expect("json"),
    )
    .expect("write");
    let started = std::time::Instant::now();
    let out = Command::new("node")
        .arg(fixtures_dir("run.mjs"))
        .arg(&plan_path)
        .arg(&out_path)
        .output()
        .expect("node run.mjs");
    assert!(
        out.status.success(),
        "run.mjs failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    eprintln!(
        "browser run ({browser}): {} fixtures in {:?}",
        plan.len(),
        started.elapsed()
    );
    let results: BTreeMap<String, Outcome> =
        serde_json::from_str(&std::fs::read_to_string(&out_path).expect("out.json"))
            .expect("results");
    for p in &plan {
        let name = p["name"].as_str().expect("name");
        let r = results
            .get(name)
            .unwrap_or_else(|| panic!("{name}: no result from run.mjs"));
        assert!(
            r.react.fatal.is_empty(),
            "{name}: React side failed (fixture bug): {}",
            r.react.fatal
        );
        assert!(r.krate.fatal.is_empty(), "{name}: {}", r.krate.fatal);
        if name == "r18/hook_useid" {
            for side in [&r.react, &r.krate] {
                assert_eq!(side.snaps.len(), 2);
                for (i, snap) in side.snaps.iter().enumerate() {
                    assert!(snap.log.contains(&format!("unique ids true {}", i + 2)));
                    assert_eq!(
                        snap.log
                            .iter()
                            .filter(|l| l.ends_with("label linked true hint linked true"))
                            .count(),
                        if i == 0 { 2 } else { 1 }
                    );
                }
                assert!(
                    side.snaps[1]
                        .log
                        .iter()
                        .any(|l| l.starts_with("field Phone "))
                );
            }
        }
        if let Some(d) = compare(r) {
            diverged.insert(name.to_owned(), d);
        }
    }

    if std::env::var_os("KRATE_RENDERER_JSON").is_some() {
        for n in diverged.keys() {
            eprintln!(
                "JSON {n} {}",
                Value::from(differences(&results[n]).unwrap_or_default())
            );
        }
    }
    if let Ok(path) = std::env::var("KRATE_RENDERER_REPORT")
        && !path.is_empty()
    {
        let mut s = String::new();
        for (n, d) in &diverged {
            s.push_str(&format!(
                "=== {n} (listed: {})\n{d}\n",
                listed.get(n).map_or("no", |l| l.severity.as_str())
            ));
        }
        std::fs::write(path, s).expect("report");
    }

    let mut failures = adoption_failures(&work, &www, &fixtures, &plan);
    let mut matched = 0;
    let mut listed_p2 = 0;
    for p in &plan {
        let name = p["name"].as_str().expect("name");
        let Some(of) = name
            .strip_prefix(COMPACT)
            .or_else(|| name.strip_prefix(DIRECT))
        else {
            continue;
        };
        let direct = name.starts_with(DIRECT);
        if let Some(d) = diverged.get(name)
            && !listed.get(of).is_some_and(|l| {
                l.severity == "P2"
                    && results.get(name).is_some_and(|r| {
                        let own = l.direct.as_ref().filter(|_| direct);
                        let compact = l.compact.as_ref().unwrap_or(&l.differences);
                        matches_expected(r, own.unwrap_or(compact))
                            || (direct && matches_expected(r, &l.differences))
                    })
            })
        {
            failures.push(format!("{name} diverges from React:\n{d}"));
        }
    }
    for fx in fixtures.iter().filter(|_| side.is_empty()) {
        let bad = diverged.get(&fx.name);
        let entry = listed.get(&fx.name);
        if skipped.contains(&fx.name.as_str()) {
            match entry {
                Some(l) if l.severity == "server" => {}
                _ => failures.push(format!(
                    "{}: needs a server; list it with severity \"server\"",
                    fx.name
                )),
            }
            continue;
        }
        match (bad, entry) {
            (None, None) => matched += 1,
            // Only direct code differs.
            (None, Some(l)) if l.differences.is_empty() && l.direct.is_some() => matched += 1,
            (None, Some(_)) => failures.push(format!(
                "{} now matches React: remove it from browser_divergences.json",
                fx.name
            )),
            (Some(d), None) => failures.push(format!(
                "{} diverges from React and is not listed:\n{d}",
                fx.name
            )),
            (Some(_), Some(l))
                if l.severity == "P2"
                    && results
                        .get(&fx.name)
                        .is_some_and(|r| matches_expected(r, &l.differences)) =>
            {
                listed_p2 += 1
            }
            (Some(d), Some(_)) => {
                failures.push(format!("{} has an unexpected divergence:\n{d}", fx.name))
            }
        }
    }
    eprintln!(
        "react browser differential ({browser}): {} fixtures, {matched} match, {listed_p2} listed P2, {} need a server, {} failures",
        fixtures.len(),
        skipped.len(),
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct AdoptionSnapshot {
    created: Vec<String>,
    removed: Vec<String>,
    attrs: Vec<String>,
}

#[derive(Debug, Default, serde::Deserialize)]
struct Adoption {
    synchronous: Option<AdoptionSnapshot>,
    settled: Option<AdoptionSnapshot>,
    errors: Vec<String>,
    diagnostics: Vec<String>,
}

impl AdoptionSnapshot {
    fn expected(&self, page: &str, phase: &str) -> bool {
        // The whole runtime makes what waits for a promise again. The compact
        // one keeps the server's.
        if page == "k/review/suspense_transition" {
            let other = |n: &String| n != "<b>";
            return self.attrs.is_empty() && !self.created.iter().chain(&self.removed).any(other);
        }
        if !self.created.is_empty() || !self.attrs.is_empty() {
            return false;
        }
        // The deferred query changes from empty to "a" after hydration.
        if page == "k/r19/deferred_initial_value" && phase == "settled" {
            let mut rows = self.removed.clone();
            rows.sort();
            return rows == ["<li>banana", "<li>blueberry", "<li>cherry"];
        }
        self.removed.is_empty()
    }
}

#[test]
fn deferred_filter_preserves_inputs_in_both_snapshots() {
    let page = "k/r19/deferred_initial_value";
    let mut snapshot = AdoptionSnapshot::default();
    assert!(snapshot.expected(page, "synchronous"));
    snapshot.removed = ["<li>banana", "<li>blueberry", "<li>cherry"]
        .map(String::from)
        .to_vec();
    assert!(!snapshot.expected(page, "synchronous"));
    assert!(snapshot.expected(page, "settled"));
    snapshot.attrs.push("lost input identity or value".into());
    assert!(!snapshot.expected(page, "settled"));
}

/// Check server element identity independently of interaction snapshots.
fn adoption_failures(
    work: &Path,
    www: &Path,
    fixtures: &[&Fixture],
    plan: &[Value],
) -> Vec<String> {
    let pages: Vec<String> = fixtures
        .iter()
        .filter(|fx| plan.iter().any(|p| p["name"] == fx.name.as_str()))
        .filter(|fx| {
            let html = std::fs::read_to_string(www.join("k").join(&fx.name).join("index.html"))
                .expect("server HTML");
            let empty = html.contains("<div id=\"root\"></div>");
            // Both initialize window.__gates during render and require a browser.
            assert!(
                !empty
                    || matches!(
                        fx.name.as_str(),
                        "r19/optimistic_failure_rollback" | "r19/optimistic_overlapping_actions"
                    ),
                "{} lost its server markup",
                fx.name
            );
            !empty
        })
        .map(|fx| format!("k/{}", fx.name))
        .collect();
    if pages.is_empty() {
        return Vec::new();
    }
    let plan_path = work.join("adoption.json");
    let out_path = work.join("adoption-out.json");
    std::fs::write(
        &plan_path,
        serde_json::to_string(&json!({ "root": www, "pages": pages })).expect("json"),
    )
    .expect("write");
    let out = Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/adoption.mjs"))
        .arg(&plan_path)
        .arg(&out_path)
        .output()
        .expect("node adoption.mjs");
    assert!(
        out.status.success(),
        "adoption.mjs failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let mut results: BTreeMap<String, Adoption> =
        serde_json::from_str(&std::fs::read_to_string(&out_path).expect("adoption out"))
            .expect("json");
    let mut failures = Vec::new();
    for page in &pages {
        let a = results.remove(page).unwrap_or_default();
        // This negative fixture deliberately renders invalid duplicate keys.
        let expected = if page == "k/r18/key_duplicate" {
            vec![
                "Encountered two children with the same key, `red`. Keys should be unique so that components maintain their identity across updates. Krate keeps the first occurrence on its existing row and renders each duplicate as its own row.",
            ]
        } else {
            vec![]
        };
        if a.diagnostics != expected {
            failures.push(format!(
                "{page}: unexpected console diagnostics {:?}",
                a.diagnostics
            ));
        }
        if !a.errors.is_empty() {
            failures.push(format!("{page}: page errors {:?}", a.errors));
        }
        for (phase, snapshot) in [("synchronous", a.synchronous), ("settled", a.settled)] {
            let Some(snapshot) = snapshot else {
                failures.push(format!("{page}: missing {phase} adoption snapshot"));
                continue;
            };
            if !snapshot.expected(page, phase) {
                failures.push(format!("{page}: {phase} adoption changes {snapshot:?}"));
            }
        }
    }
    eprintln!(
        "adoption: {} pages probed, {} re-created server markup",
        pages.len(),
        failures.len()
    );
    failures
}

#[test]
fn listed_difference_cannot_hide_a_second_failure() {
    let entry = Listed {
        severity: "P2".into(),
        reason: "[render-count] counter".into(),
        differences: vec![json!({"step":0,"channel":"dom","react":["2"],"krate":["1"]})],
        compact: None,
        direct: None,
    };
    let mut result = Outcome::default();
    result.react.snaps.push(Snap {
        dom: vec!["2".into()],
        ..Default::default()
    });
    result.krate.snaps.push(Snap {
        dom: vec!["1".into()],
        ..Default::default()
    });
    assert!(matches_expected(&result, &entry.differences));
    result.krate.snaps[0].errors.push("uncaught".into());
    assert!(!matches_expected(&result, &entry.differences));
    result.krate.snaps[0].errors.clear();
    result.krate.snaps[0].dom.push("unexpected".into());
    assert!(!matches_expected(&result, &entry.differences));
    result.krate.snaps[0].dom.pop();
    result.krate.fatal = "navigation failed".into();
    assert!(!matches_expected(&result, &entry.differences));
}
