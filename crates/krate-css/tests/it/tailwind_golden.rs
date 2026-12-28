//! Byte parity of the Tailwind engine against goldens dumped from Go
//! (scripts/regen-tailwind.sh): every class of the Go testdata, the
//! handwritten cases in tests/fixtures/tailwind/cases.json and the classes
//! scanned from the repository sources.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use krate_css::tailwind::config::{TailwindOptions, execute_tailwind_config};
use krate_css::tailwind::scanner::{candidate_tokens_names, collect_vars};
use krate_css::tailwind::util::{infer_data_type, normalize_arbitrary, unsafe_rule_reason};
use krate_css::tailwind::*;
use krate_css::tw_shared::absolutize_source_paths;
use krate_frontend::resolve::fpath;
use serde_json::Value;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tailwind")
}

fn repo_dir() -> String {
    fpath::clean(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .to_string_lossy(),
    )
}

fn golden() -> &'static Value {
    static G: OnceLock<Value> = OnceLock::new();
    G.get_or_init(|| {
        let raw = std::fs::read_to_string(fixtures().join("golden.json")).unwrap();
        serde_json::from_str(&raw).unwrap()
    })
}

fn cases() -> &'static Value {
    static C: OnceLock<Value> = OnceLock::new();
    C.get_or_init(|| {
        let raw = std::fs::read_to_string(fixtures().join("cases.json")).unwrap();
        serde_json::from_str(&raw).unwrap()
    })
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn strs(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().map(|x| s(x).to_string()).collect(),
        _ => Vec::new(),
    }
}

/// Drops null and empty containers so Go's nil maps/slices and omitempty
/// fields compare equal to Rust's empty ones.
fn norm(v: &Value) -> Value {
    match norm_inner(v) {
        Value::Object(m) if m.is_empty() => Value::Null,
        Value::Array(a) if a.is_empty() => Value::Null,
        other => other,
    }
}

fn norm_inner(v: &Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(
            o.iter()
                .filter_map(|(k, x)| {
                    let n = norm(x);
                    match &n {
                        Value::Null => None,
                        Value::Object(m) if m.is_empty() => None,
                        Value::Array(a) if a.is_empty() => None,
                        _ => Some((k.clone(), n)),
                    }
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(norm).collect()),
        other => other.clone(),
    }
}

struct Report {
    name: &'static str,
    checked: usize,
    fails: Vec<String>,
}

impl Report {
    fn new(name: &'static str) -> Self {
        Report {
            name,
            checked: 0,
            fails: Vec::new(),
        }
    }
    fn eq<T: PartialEq + std::fmt::Debug>(&mut self, what: &str, got: T, want: T) {
        self.checked += 1;
        if got != want {
            self.fails
                .push(format!("{what}\n  go:   {want:?}\n  rust: {got:?}"));
        }
    }
    fn finish(self) {
        eprintln!(
            "{}: {} checks, {} mismatches",
            self.name,
            self.checked,
            self.fails.len()
        );
        if !self.fails.is_empty() {
            let shown: Vec<&String> = self.fails.iter().take(25).collect();
            panic!(
                "{}: {} of {} differ from Go:\n{}",
                self.name,
                self.fails.len(),
                self.checked,
                shown
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
    }
}

fn gen_one(g: &mut TailwindGenerator, cls: &str) -> Value {
    g.strict = true;
    g.unknown.clear();
    g.dropped.clear();
    let o = g.generate([cls]);
    let k = g.keyframes_css();
    let mut m = serde_json::Map::new();
    if !o.is_empty() {
        m.insert("o".into(), Value::String(o));
    }
    if !k.is_empty() {
        m.insert("k".into(), Value::String(k));
    }
    if !g.unknown.is_empty() {
        m.insert("u".into(), Value::Bool(true));
    }
    if !g.dropped.is_empty() {
        m.insert(
            "d".into(),
            Value::Array(g.dropped.iter().map(|d| Value::String(d.clone())).collect()),
        );
    }
    Value::Object(m)
}

#[test]
fn classes_match_go() {
    let mut r = Report::new("classes");
    let mut g = TailwindGenerator::new();
    let want = golden()["classes"].as_object().unwrap();
    let mut keys: Vec<&String> = want.keys().collect();
    keys.sort();
    for cls in &keys {
        r.eq(
            &format!("class {cls}"),
            gen_one(&mut g, cls),
            want[*cls].clone(),
        );
    }
    let all: HashSet<&str> = keys.iter().map(|k| k.as_str()).collect();
    let mut g = TailwindGenerator::new();
    r.eq(
        "batch default",
        g.generate(all.iter()),
        s(&golden()["batch"]["default"]).to_string(),
    );
    r.eq(
        "batch default keyframes",
        g.keyframes_css(),
        s(&golden()["batch"]["default_kf"]).to_string(),
    );
    let mut g = TailwindGenerator::new();
    g.theme.screens.insert("3xl".into(), "120rem".into());
    g.theme.screens.insert("tablet".into(), "40rem".into());
    let vo: Value = serde_json::from_str(
        &std::fs::read_to_string(go_testdata("tw_variant_order.json")).unwrap(),
    )
    .unwrap();
    let set: HashSet<String> = strs(&vo["order"]).into_iter().collect();
    r.eq(
        "batch variant order",
        g.generate(set.iter()),
        s(&golden()["batch"]["variant_order"]).to_string(),
    );
    r.finish();
}

fn go_testdata(name: &str) -> PathBuf {
    PathBuf::from(repo_dir())
        .join("packages/compiler/internal/css/testdata")
        .join(name)
}

struct ThemeCase {
    css: String,
    config: String,
    file: String,
    execute: bool,
    dark_mode: String,
    live: bool,
    screens: Vec<(String, String)>,
}

fn theme_case(v: &Value) -> ThemeCase {
    ThemeCase {
        css: s(&v["css"]).into(),
        config: s(&v["config"]).into(),
        file: s(&v["file"]).into(),
        execute: v["execute"].as_bool().unwrap_or(false),
        dark_mode: s(&v["dark_mode"]).into(),
        live: v["live"].as_bool().unwrap_or(false),
        screens: v["screens"]
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(k, v)| (k.clone(), s(v).to_string()))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn scratch_dir(tag: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let base =
        std::env::var("TMPDIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into());
    let d = PathBuf::from(base).join(format!("krate-tw-test-{}-{tag}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn theme_gen(c: &ThemeCase) -> (TailwindGenerator, TailwindDirectives, Vec<String>, PathBuf) {
    let dir = scratch_dir("theme");
    let ds = dir.to_string_lossy().to_string();
    let mut g = TailwindGenerator::new();
    let mut cfg_warn = Vec::new();
    if !c.config.is_empty() {
        let name = if c.file.is_empty() {
            "tailwind.config.ts"
        } else {
            &c.file
        };
        std::fs::write(dir.join(name), &c.config).unwrap();
        let cfg = load_tailwind_config_with_options(
            &ds,
            &TailwindOptions {
                execute_config: c.execute,
                dark_mode: c.dark_mode.clone(),
                ..Default::default()
            },
        );
        cfg_warn = cfg.warnings.clone();
        g.merge_config(Some(&cfg));
    } else if !c.dark_mode.is_empty() {
        g.theme.dark_mode = c.dark_mode.clone();
    }
    for (k, v) in &c.screens {
        g.theme.screens.insert(k.clone(), v.clone());
    }
    let mut d = TailwindDirectives::new(&ds);
    d.add(&c.css, &ds);
    d.apply_to(&mut g.theme);
    if c.live {
        g.theme.live_vars = d.live_vars(&g.theme);
    }
    (g, d, cfg_warn, dir)
}

fn sorted(set: &HashSet<String>) -> Vec<String> {
    let mut v: Vec<String> = set.iter().cloned().collect();
    v.sort();
    v
}

#[test]
fn themes_match_go() {
    let mut r = Report::new("themes");
    let mut themes: Vec<(String, ThemeCase, Vec<String>)> = Vec::new();
    for t in cases()["themes"].as_array().unwrap() {
        themes.push((s(&t["name"]).into(), theme_case(t), strs(&t["classes"])));
    }
    let ug: Value = serde_json::from_str(
        &std::fs::read_to_string(go_testdata("tailwind_utility_golden.json")).unwrap(),
    )
    .unwrap();
    for c in ug["cases"].as_array().unwrap() {
        let mut classes: Vec<String> = c["classes"].as_object().unwrap().keys().cloned().collect();
        classes.sort();
        themes.push((
            format!("utility:{}", s(&c["name"])),
            ThemeCase {
                css: s(&c["css"]).into(),
                config: String::new(),
                file: String::new(),
                execute: false,
                dark_mode: String::new(),
                live: false,
                screens: Vec::new(),
            },
            classes,
        ));
    }
    let want = golden()["themes"].as_array().unwrap();
    assert_eq!(want.len(), themes.len());
    for ((name, c, classes), w) in themes.iter().zip(want) {
        assert_eq!(name, s(&w["name"]));
        let (mut g, mut d, cfg_warn, dir) = theme_gen(c);
        for cls in classes {
            r.eq(
                &format!("{name}: {cls}"),
                gen_one(&mut g, cls),
                w["classes"][cls.as_str()].clone(),
            );
        }
        g.strict = false;
        r.eq(
            &format!("{name}: batch"),
            g.generate(classes.iter()),
            s(&w["batch"]).to_string(),
        );
        r.eq(
            &format!("{name}: batch kf"),
            g.keyframes_css(),
            s(&w["batch_kf"]).to_string(),
        );
        r.eq(
            &format!("{name}: warnings"),
            d.warnings(),
            strs(&w["warnings"]),
        );
        r.eq(
            &format!("{name}: cfg warnings"),
            cfg_warn,
            strs(&w["cfg_warnings"]),
        );
        r.eq(
            &format!("{name}: live"),
            sorted(&g.theme.live_vars),
            strs(&w["live"]),
        );
        if !w["theme"].is_null() {
            r.eq(
                &format!("{name}: theme"),
                norm(&serde_json::to_value(&g.theme).unwrap()),
                norm(&w["theme"]),
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }
    r.finish();
}

#[test]
fn apply_matches_go() {
    let mut r = Report::new("apply");
    let want = golden()["apply"].as_array().unwrap();
    for (c, w) in cases()["apply"].as_array().unwrap().iter().zip(want) {
        let name = s(&c["name"]);
        let tc = ThemeCase {
            css: s(&c["theme_css"]).into(),
            config: String::new(),
            file: String::new(),
            execute: false,
            dark_mode: String::new(),
            live: c["live"].as_bool().unwrap_or(false),
            screens: Vec::new(),
        };
        let (mut g, _, _, dir) = theme_gen(&tc);
        let (out, unresolved) = g.expand_apply(s(&c["css"]));
        r.eq(&format!("{name}: out"), out, s(&w["out"]).to_string());
        r.eq(
            &format!("{name}: unresolved"),
            unresolved,
            strs(&w["unresolved"]),
        );
        r.eq(
            &format!("{name}: kf"),
            g.keyframes_css(),
            s(&w["kf"]).to_string(),
        );
        let (pkg, pu) = expand_apply(s(&c["css"]), g.theme.clone());
        r.eq(&format!("{name}: pkg"), pkg, s(&w["pkg"]).to_string());
        r.eq(
            &format!("{name}: pkg unresolved"),
            pu,
            strs(&w["pkg_unresolved"]),
        );
        let _ = std::fs::remove_dir_all(dir);
    }
    r.finish();
}

fn rel(base: &str, p: &str) -> String {
    match fpath::rel(base, p) {
        Ok(r) if !r.starts_with("..") => fpath::to_slash(&r),
        _ => p.to_string(),
    }
}

fn dirs_json(d: &mut TailwindDirectives, base: &str) -> Value {
    let rels = |ps: &[String]| -> Vec<String> { ps.iter().map(|p| rel(base, p)).collect() };
    let vars: Vec<Value> = d
        .theme
        .vars
        .iter()
        .map(|v| serde_json::json!([v.name, v.value, v.reference, v.inline]))
        .collect();
    let bt = |m: &std::collections::HashMap<String, String>| -> BTreeMap<String, String> {
        m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    };
    serde_json::json!({
        "vars": vars, "keyframes": bt(&d.theme.keyframes), "utilities": bt(&d.utilities),
        "functional": bt(&d.functional), "variants": bt(&d.variants), "sources": rels(&d.sources),
        "excludes": rels(&d.excludes), "inline": d.inline, "no_auto_source": d.no_auto_source,
        "prefix": d.prefix, "important": d.important, "imported": d.imported,
        "parts_selected": d.parts_selected, "preflight_part": d.preflight_part,
        "omits_preflight": d.omits_preflight(), "var_refs": sorted(&d.var_refs),
        "var_decls": sorted(&d.var_decls), "warnings": d.warnings(),
    })
}

#[test]
fn directives_match_go() {
    let mut r = Report::new("directives");
    let base = repo_dir();
    let mut texts: Vec<(String, String, String)> = Vec::new();
    let src_dir = fpath::join(&[&base, "src", "styles"]);
    for (i, c) in cases()["directives"].as_array().unwrap().iter().enumerate() {
        texts.push((
            format!("case{}", (b'a' + i as u8) as char),
            s(c).into(),
            src_dir.clone(),
        ));
    }
    let handwritten = texts.len();
    let want: Vec<&Value> = golden()["directives"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .filter(|(i, w)| {
            *i < handwritten || crate::recorded::as_recorded(Path::new(&base), s(&w["key"]))
        })
        .map(|(_, w)| w)
        .collect();
    for w in want.iter().skip(handwritten) {
        let key = s(&w["key"]);
        let path = fpath::join2(&base, key);
        let data = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        texts.push((
            key.into(),
            String::from_utf8_lossy(&data).into_owned(),
            fpath::dir(&path),
        ));
    }
    assert!(texts.len() >= 80, "only {} texts", texts.len());
    for ((key, text, dir), w) in texts.iter().zip(want) {
        assert_eq!(key, s(&w["key"]));
        let mut d = TailwindDirectives::new(&base);
        d.add(text, dir);
        let mut th = default_tailwind_theme();
        d.apply_to(&mut th);
        let live = d.live_vars(&th);
        r.eq(
            &format!("{key}: strip"),
            strip_tailwind_directives(text),
            s(&w["strip"]).to_string(),
        );
        r.eq(
            &format!("{key}: strip_at"),
            strip_at_tailwind(text),
            s(&w["strip_at"]).to_string(),
        );
        r.eq(
            &format!("{key}: use"),
            tailwind_directive_use(text),
            s(&w["use"]).to_string(),
        );
        r.eq(
            &format!("{key}: dirs"),
            norm(&dirs_json(&mut d, &base)),
            norm(&w["dirs"]),
        );
        if !w["theme"].is_null() {
            r.eq(
                &format!("{key}: theme"),
                norm(&serde_json::to_value(&th).unwrap()),
                norm(&w["theme"]),
            );
        }
        r.eq(&format!("{key}: live"), sorted(&live), strs(&w["live"]));
        let at = parse_at_theme(text);
        let atv: Vec<Value> = at
            .vars
            .iter()
            .map(|v| serde_json::json!([v.name, v.value, v.reference, v.inline]))
            .collect();
        r.eq(
            &format!("{key}: at vars"),
            norm(&Value::Array(atv)),
            norm(&w["at_vars"]),
        );
        r.eq(
            &format!("{key}: at kf"),
            norm(&serde_json::to_value(&at.keyframes).unwrap()),
            norm(&w["at_kf"]),
        );
        r.eq(
            &format!("{key}: at warn"),
            at.warnings.clone(),
            strs(&w["at_warn"]),
        );
        r.eq(
            &format!("{key}: extract"),
            norm(&serde_json::to_value(extract_at_theme(text)).unwrap()),
            norm(&w["extract"]),
        );
        r.eq(
            &format!("{key}: absolutize"),
            absolutize_source_paths(text, "/abs/dir"),
            s(&w["absolutize"]).to_string(),
        );
    }
    r.finish();
}

#[test]
fn configs_match_go() {
    let mut r = Report::new("configs");
    let want = golden()["configs"].as_array().unwrap();
    for (c, w) in cases()["configs"].as_array().unwrap().iter().zip(want) {
        let name = s(&c["name"]);
        let dir = scratch_dir("config");
        let ds = dir.to_string_lossy().to_string();
        let path = dir.join("tailwind.config.ts");
        std::fs::write(&path, s(&c["src"])).unwrap();
        let ps = path.to_string_lossy().to_string();
        let st = parse_tailwind_config_static(&ps).map(|c| serde_json::to_value(c).unwrap());
        r.eq(
            &format!("{name}: static"),
            norm(&st.unwrap_or(Value::Null)),
            norm(&w["static"]),
        );
        let execute = c["execute"].as_bool().unwrap_or(false);
        let load = load_tailwind_config_with_options(
            &ds,
            &TailwindOptions {
                execute_config: execute,
                ..Default::default()
            },
        );
        r.eq(
            &format!("{name}: load"),
            norm(&serde_json::to_value(&load).unwrap()),
            norm(&w["load"]),
        );
        if execute {
            let ex = execute_tailwind_config(&ds, &ps).map(|c| serde_json::to_value(c).unwrap());
            r.eq(
                &format!("{name}: exec"),
                norm(&ex.unwrap_or(Value::Null)),
                norm(&w["exec"]),
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }
    r.finish();
}

/// FNV-1a of a text, whatever its line ends.
fn text_hash(text: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (i, &b) in text.iter().enumerate() {
        if b == b'\r' && text.get(i + 1) == Some(&b'\n') {
            continue;
        }
        h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    format!("{h:016x}")
}

/// The corpus has the repository's own files. One edited since Go scanned it
/// (scan_sources.json has the hashes) has no expected result.
#[test]
fn scan_matches_go() {
    let mut r = Report::new("scan");
    let sources: std::collections::HashMap<String, String> =
        serde_json::from_slice(&std::fs::read(fixtures().join("scan_sources.json")).unwrap())
            .unwrap();
    let mut compared = 0;
    let base = repo_dir();
    let names: HashSet<String> = ["card", "btn"].iter().map(|s| s.to_string()).collect();
    for w in golden()["scan"].as_array().unwrap() {
        let key = s(&w["key"]);
        let text = if key.starts_with("case") {
            s(&w["src"]).as_bytes().to_vec()
        } else {
            match std::fs::read(fpath::join2(&base, key)) {
                Ok(d) if sources.get(key) == Some(&text_hash(&d)) => d,
                _ => continue,
            }
        };
        compared += 1;
        let (mut refs, mut decls) = (HashSet::new(), HashSet::new());
        collect_vars(&String::from_utf8_lossy(&text), &mut refs, &mut decls);
        r.eq(
            &format!("{key}: tokens"),
            candidate_tokens_names(&text, None),
            strs(&w["tokens"]),
        );
        r.eq(
            &format!("{key}: names"),
            candidate_tokens_names(&text, Some(&names)),
            strs(&w["names"]),
        );
        r.eq(&format!("{key}: refs"), sorted(&refs), strs(&w["refs"]));
        r.eq(&format!("{key}: decls"), sorted(&decls), strs(&w["decls"]));
    }
    assert!(compared >= 150, "only {compared} files are as Go saw them");
    r.finish();
}

#[test]
fn projects_match_go() {
    let mut r = Report::new("projects");
    let want = golden()["projects"].as_array().unwrap();
    for (p, w) in cases()["projects"].as_array().unwrap().iter().zip(want) {
        let name = s(&p["name"]);
        let root = scratch_dir("project");
        let rs = root.to_string_lossy().to_string();
        for (f, content) in p["files"].as_object().unwrap() {
            let full = root.join(f);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(&full, s(content)).unwrap();
        }
        let o = &p["opts"];
        let opts = TailwindOptions {
            preflight: o["preflight"].as_bool().unwrap_or(false),
            strict: o["strict"].as_bool().unwrap_or(false),
            dark_mode: s(&o["dark_mode"]).into(),
            content_overrides: strs(&o["content"]),
            scan_dirs: strs(&o["scan_dirs"]),
            execute_config: o["execute"].as_bool().unwrap_or(false),
            source_files: strs(&o["source_files"])
                .iter()
                .map(|f| fpath::join2(&rs, f))
                .collect(),
            ..Default::default()
        };
        let mut d = scan_tailwind_directives(&rs, &opts);
        let cfg = load_tailwind_config_with_options(&rs, &opts);
        let res = generate_tailwind_directives(&rs, Some(&cfg), &opts, Some(&mut d));
        r.eq(&format!("{name}: css"), res.css, s(&w["css"]).to_string());
        r.eq(
            &format!("{name}: unknown"),
            res.unknown,
            strs(&w["unknown"]),
        );
        r.eq(
            &format!("{name}: dropped"),
            res.dropped,
            strs(&w["dropped"]),
        );
        r.eq(
            &format!("{name}: warnings"),
            res.warnings,
            strs(&w["warnings"]),
        );
        let _ = std::fs::remove_dir_all(root);
    }
    r.finish();
}

#[test]
fn misc_matches_go() {
    let mut r = Report::new("misc");
    let m = &golden()["misc"];
    for (v, want) in m["infer"].as_object().unwrap() {
        let mut got = String::new();
        for typ in [
            "color",
            "length",
            "percentage",
            "ratio",
            "number",
            "integer",
            "url",
            "line-width",
            "image",
            "family-name",
            "generic-name",
            "absolute-size",
            "relative-size",
            "angle",
            "vector",
            "position",
            "bg-size",
        ] {
            if infer_data_type(v, typ) {
                got.push_str(typ);
                got.push(',');
            }
        }
        r.eq(&format!("infer {v}"), got, s(want).to_string());
    }
    for (v, want) in m["normalize"].as_object().unwrap() {
        r.eq(
            &format!("normalize {v}"),
            normalize_arbitrary(v),
            s(want).to_string(),
        );
    }
    for (v, want) in m["unsafe"].as_object().unwrap() {
        r.eq(
            &format!("unsafe {v}"),
            unsafe_rule_reason(v),
            s(want).to_string(),
        );
    }
    for (v, want) in m["escape"].as_object().unwrap() {
        r.eq(
            &format!("escape {v:?}"),
            escape_class(v),
            s(want).to_string(),
        );
    }
    r.eq(
        "preflight",
        tailwind_preflight(&default_tailwind_theme()),
        s(&m["preflight"]).to_string(),
    );
    for (v, want) in m["braces"].as_object().unwrap() {
        r.eq(
            &format!("braces {v}"),
            krate_css::tailwind::directives::expand_braces(v),
            strs(want),
        );
    }
    r.finish();
}

/// Compares a large synthetic corpus with its Go outputs:
///   scripts/gen_tailwind_corpus.py <repo> corpus.txt
///   KRATE_TW_CORPUS=corpus.txt KRATE_TW_CORPUS_OUT=corpus.go.json scripts/regen-tailwind.sh
///   KRATE_TW_CORPUS_OUT=corpus.go.json cargo test --test it tailwind_golden:: -- --ignored
#[test]
#[ignore]
fn corpus() {
    let path = std::env::var("KRATE_TW_CORPUS_OUT").expect("set KRATE_TW_CORPUS_OUT");
    let want: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let classes = want["classes"].as_object().unwrap();
    let mut r = Report::new("corpus");
    let mut g = TailwindGenerator::new();
    let mut keys: Vec<&String> = classes.keys().collect();
    keys.sort();
    for cls in &keys {
        r.eq(
            &format!("class {cls}"),
            gen_one(&mut g, cls),
            classes[*cls].clone(),
        );
    }
    let mut g = TailwindGenerator::new();
    r.eq(
        "batch",
        g.generate(keys.iter()),
        s(&want["batch"]).to_string(),
    );
    r.eq(
        "batch kf",
        g.keyframes_css(),
        s(&want["batch_kf"]).to_string(),
    );
    r.finish();
}
