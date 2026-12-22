//! Byte parity of the core CSS functions against goldens dumped from Go
//! (scripts/regen.sh). Inputs are the handwritten cases in
//! tests/fixtures/core/cases.json and every .css file of the repository.

use std::path::{Path, PathBuf};

use krate_css::goutil::go_quote;
use krate_css::*;
use krate_frontend::resolve::fpath;
use serde_json::{Value, json};

const MODERN: &str = "@supports selector(:has(*)){/*krate:modern*/";
const LEGACY: &str = "@supports not selector(:has(*)){/*krate:legacy*/";

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn repo_dir() -> String {
    let p = crate_dir().join("../..");
    fpath::clean(&p.to_string_lossy())
}

fn imports_dir() -> String {
    fpath::clean(
        &crate_dir()
            .join("tests/fixtures/core/imports")
            .to_string_lossy(),
    )
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// Expected bytes of an encoded output; None when Go panicked.
fn expected(v: &Value, input: &[u8]) -> Option<Vec<u8>> {
    match v {
        Value::String(s) => Some(s.as_bytes().to_vec()),
        Value::Object(o) if o.contains_key("same") => Some(input.to_vec()),
        Value::Object(o) if o.contains_key("hex") => Some(unhex(o["hex"].as_str().unwrap())),
        Value::Object(o) if o.contains_key("panic") => None,
        other => panic!("bad encoded value {other}"),
    }
}

fn url_fn(r: &[u8]) -> Option<Vec<u8>> {
    let r = krate_css::goutil::trim_space(r);
    let has = |n: &[u8]| r.windows(n.len()).any(|w| w == n);
    if r.is_empty() || r.starts_with(b"data:") || r.starts_with(b"#") || has(b"://") || has(b"keep")
    {
        return None;
    }
    if r.ends_with(b".svg") {
        let mut v = b"/assets/sp ace/".to_vec();
        v.extend_from_slice(r);
        return Some(v);
    }
    let mut v = b"/assets/".to_vec();
    v.extend_from_slice(r);
    v.extend_from_slice(b"?h=1");
    Some(v)
}

fn composed(spec: &str) -> Result<Mapping, String> {
    if spec.contains("missing") {
        return Err(format!("cannot resolve {}", go_quote(spec.as_bytes())));
    }
    if spec == "./shared.module.css" {
        return Ok(Mapping::from([
            ("base".to_string(), "base_sh1 extra_sh1".to_string()),
            ("btn".to_string(), "btn_sh1".to_string()),
        ]));
    }
    Ok(Mapping::from([(
        "q".to_string(),
        format!("q_{}", spec.strip_prefix("./").unwrap_or(spec)),
    )]))
}

struct Rel {
    imports: String,
    base: String,
}

impl Rel {
    fn fix(&self, s: &str) -> String {
        let s = s
            .replace(&self.imports, "<IMP>")
            .replace(&self.base, "<BASE>");
        slash_paths(&s)
    }
    fn fix_bytes(&self, s: &[u8]) -> Vec<u8> {
        let s = krate_css::goutil::replace(s, self.imports.as_bytes(), b"<IMP>", None);
        let s = krate_css::goutil::replace(&s, self.base.as_bytes(), b"<BASE>", None);
        // Paths written into CSS have "/" on every platform.
        let slashed = self.imports.replace('\\', "/");
        let s = krate_css::goutil::replace(&s, slashed.as_bytes(), b"<IMP>", None);
        match std::str::from_utf8(&s) {
            Ok(text) => slash_paths(text).into_bytes(),
            Err(_) => s,
        }
    }
}

/// On Windows the paths after a redacted directory have backslashes.
fn slash_paths(s: &str) -> String {
    if !cfg!(windows) {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut in_path = false;
    for (i, c) in s.char_indices() {
        if s[..i].ends_with("<IMP>") || s[..i].ends_with("<BASE>") {
            in_path = true;
        } else if c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ',') {
            in_path = false;
        }
        out.push(if in_path && c == '\\' { '/' } else { c });
    }
    out
}

fn inline(src: &[u8], base_dir: &str, root: &str, rel: &Rel, plain: bool) -> Value {
    use std::cell::RefCell;
    let reads = RefCell::new(Vec::<String>::new());
    let warns = RefCell::new(Vec::<String>::new());
    let missing = RefCell::new(Vec::<Value>::new());
    let imports = rel.imports.clone();
    let opts = if plain {
        ImportOptions {
            warn: Some(Box::new(|m| warns.borrow_mut().push(rel.fix(&m)))),
            ..Default::default()
        }
    } else {
        ImportOptions {
            root: root.to_string(),
            package_roots: vec![fpath::join2(&imports, "outside")],
            allow_roots: vec![fpath::join2(&imports, "allowed")],
            resolve: Some(Box::new(move |spec: &str, _from: &str| {
                let p = if spec.starts_with("pkg/") {
                    fpath::join(&[&imports, "root", "vendor", spec])
                } else {
                    fpath::join(&[&imports, "outside", spec.strip_prefix("ext/")?])
                };
                Path::new(&p).exists().then_some(p)
            })),
            rewrite_urls: Some(Box::new(|c: &[u8], d: &str| {
                balance_bytes(&rewrite_urls_bytes(
                    &absolutize_source_paths_bytes(c, d),
                    &mut url_fn,
                ))
            })),
            on_read: Some(Box::new(|p: &str| reads.borrow_mut().push(rel.fix(p)))),
            warn: Some(Box::new(|m| warns.borrow_mut().push(rel.fix(&m)))),
            missing: Some(Box::new(|m: MissingImport| {
                missing.borrow_mut().push(json!([
                    m.target,
                    rel.fix(&m.from),
                    m.line,
                    m.col,
                    rel.fix(&m.msg),
                    m.hint
                ]))
            })),
            tailwind: TailwindImportMode::Keep,
        }
    };
    let out = rel.fix_bytes(&inline_imports_with_bytes(src, base_dir, opts));
    json!({"out": out_value(src, &out), "reads": reads.take(), "warns": warns.take(), "missing": missing.take()})
}

/// Encodes an output the way the Go dump does, for structured comparison.
fn out_value(input: &[u8], out: &[u8]) -> Value {
    if out == input {
        return json!({"same": true});
    }
    match std::str::from_utf8(out) {
        Ok(s) => Value::String(s.to_string()),
        Err(_) => json!({"hex": out.iter().map(|b| format!("{b:02x}")).collect::<String>()}),
    }
}

fn module_value(key: &str, src: &str, want: &Value) -> Value {
    let res = process_module_with(
        &format!("/krate/{key}"),
        src,
        ModuleOptions {
            composed: Some(Box::new(composed)),
        },
    );
    let mut warns = res.warnings.clone();
    warns.sort();
    let mut v = json!({
        "css": out_value(src.as_bytes(), res.css.as_bytes()),
        "mapping": res.mapping,
        "warnings": warns,
        "composes_from": res.composes_from,
    });
    // Go builds the mapping in random map order for these; only the CSS is
    // deterministic.
    if want.get("nondet").is_some() {
        v["nondet"] = json!(true);
        v["mapping"] = want["mapping"].clone();
        v["warnings"] = want["warnings"].clone();
    }
    v
}

fn check_bytes(
    fails: &mut Vec<String>,
    key: &str,
    name: &str,
    want: &Value,
    input: &[u8],
    got: &[u8],
) {
    match expected(want, input) {
        Some(w) if w == got => {}
        Some(w) => fails.push(format!(
            "{key} {name}\n  want {:?}\n  got  {:?}",
            String::from_utf8_lossy(&w),
            String::from_utf8_lossy(got)
        )),
        None => {}
    }
}

fn check_value(fails: &mut Vec<String>, key: &str, name: &str, want: &Value, got: Value) {
    if *want != got {
        fails.push(format!("{key} {name}\n  want {want}\n  got  {got}"));
    }
}

fn run_record(
    key: &str,
    src: &[u8],
    rec: &Value,
    base_dir: &str,
    root: &str,
    rel: &Rel,
) -> Vec<String> {
    let mut f = Vec::new();
    let r = |name: &str| &rec[name];
    if r("minify").get("panic").is_none() {
        check_bytes(&mut f, key, "minify", r("minify"), src, &minify_bytes(src));
    } else {
        // Go panics on this input; the port must still return.
        let _ = minify_bytes(src);
    }
    check_bytes(
        &mut f,
        key,
        "dedupe",
        r("dedupe"),
        src,
        &remove_duplicate_declarations_bytes(src),
    );
    check_bytes(
        &mut f,
        key,
        "hoist",
        r("hoist"),
        src,
        &hoist_imports_bytes(src),
    );
    check_bytes(
        &mut f,
        key,
        "rewrite",
        r("rewrite"),
        src,
        &rewrite_urls_bytes(src, &mut url_fn),
    );
    check_bytes(
        &mut f,
        key,
        "balance",
        r("balance"),
        src,
        &balance_bytes(src),
    );
    let probs: Vec<Value> = check_syntax_bytes(src)
        .into_iter()
        .map(|p| json!([p.line, p.col, p.message]))
        .collect();
    check_value(
        &mut f,
        key,
        "check_syntax",
        r("check_syntax"),
        Value::Array(probs),
    );
    let rules: Vec<Value> = split_css_rules_bytes(src)
        .iter()
        .map(|s| out_value(b"\x00never", s))
        .collect();
    check_value(
        &mut f,
        key,
        "split_rules",
        r("split_rules"),
        Value::Array(rules),
    );
    let modern = unwrap_at_rule_block_bytes(
        &remove_at_rule_block_bytes(src, LEGACY.as_bytes()),
        MODERN.as_bytes(),
    );
    check_bytes(
        &mut f,
        key,
        "compat_modern",
        r("compat_modern"),
        src,
        &modern,
    );
    let legacy = unwrap_at_rule_block_bytes(
        &remove_at_rule_block_bytes(src, MODERN.as_bytes()),
        LEGACY.as_bytes(),
    );
    check_bytes(
        &mut f,
        key,
        "compat_legacy",
        r("compat_legacy"),
        src,
        &legacy,
    );
    check_bytes(
        &mut f,
        key,
        "props",
        r("props"),
        src,
        &with_properties_fallback_bytes(src),
    );
    check_bytes(
        &mut f,
        key,
        "absolutize",
        r("absolutize"),
        src,
        &absolutize_source_paths_bytes(src, "/abs/dir"),
    );
    check_value(
        &mut f,
        key,
        "inline",
        r("inline"),
        inline(src, base_dir, root, rel, false),
    );
    check_value(
        &mut f,
        key,
        "inline_plain",
        r("inline_plain"),
        inline(src, base_dir, root, rel, true),
    );
    if let Ok(s) = std::str::from_utf8(src) {
        check_value(
            &mut f,
            key,
            "module",
            r("module"),
            module_value(key, s, r("module")),
        );
        let parts: Vec<Value> = split_parts(s)
            .into_iter()
            .map(|p| json!([p.key, out_value(src, p.css.as_bytes())]))
            .collect();
        check_value(
            &mut f,
            key,
            "split_parts",
            r("split_parts"),
            Value::Array(parts),
        );
        check_bytes(
            &mut f,
            key,
            "strip_parts",
            r("strip_parts"),
            src,
            strip_part_markers(s).as_bytes(),
        );
        if let Some(want) = rec.get("map_parts") {
            let mapped = map_parts(s, |p| format!("[{p}]"));
            check_bytes(&mut f, key, "map_parts", want, src, mapped.as_bytes());
        }
    } else {
        assert!(
            rec.get("module").is_none(),
            "{key}: Go dumped a module for invalid UTF-8"
        );
    }
    f
}

fn load(path: &Path) -> serde_json::Map<String, Value> {
    let data = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    match serde_json::from_str(&data).unwrap() {
        Value::Object(m) => m,
        _ => panic!("golden is not an object"),
    }
}

fn report(fails: &[String], total: usize) {
    if !fails.is_empty() {
        let shown: Vec<&String> = fails.iter().take(25).collect();
        panic!(
            "{} of {total} records differ from Go:\n{}",
            fails.len(),
            shown
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

#[test]
fn core_functions_match_go() {
    let fix = crate_dir().join("tests/fixtures/core");
    let golden = load(&fix.join("golden.json"));
    let cases: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(fix.join("cases.json")).unwrap()).unwrap();
    let repo = repo_dir();
    let imports = imports_dir();
    let rel = Rel {
        imports: imports.clone(),
        base: repo.clone(),
    };
    let case_root = fpath::join2(&imports, "root");

    let mut fails = Vec::new();
    let (mut n_cases, mut n_files) = (0, 0);
    for c in &cases {
        let name = c["name"].as_str().unwrap();
        let src = match c.get("hex") {
            Some(h) => unhex(h.as_str().unwrap()),
            None => c["input"].as_str().unwrap().as_bytes().to_vec(),
        };
        let key = format!("case:{name}");
        let rec = golden
            .get(&key)
            .unwrap_or_else(|| panic!("{key} missing from golden.json; run scripts/regen.sh"));
        fails.extend(run_record(
            &format!("case/{name}"),
            &src,
            rec,
            &case_root,
            &case_root,
            &rel,
        ));
        n_cases += 1;
    }
    for (key, rec) in &golden {
        if key.starts_with("case:") || !crate::recorded::as_recorded(Path::new(&repo), key) {
            continue;
        }
        let abs = fpath::join2(&repo, key);
        let src = std::fs::read(&abs).unwrap_or_else(|e| panic!("{abs}: {e}"));
        fails.extend(run_record(key, &src, rec, &fpath::dir(&abs), &repo, &rel));
        n_files += 1;
    }
    assert!(n_cases >= 150, "only {n_cases} handwritten cases");
    assert!(n_files >= 60, "only {n_files} repository files");
    report(&fails, n_cases + n_files);
}

/// Compares an out-of-tree corpus dumped with KRATE_CSS_EXTRA_DIR. Set
/// KRATE_CSS_EXTRA_GOLDEN to the dump and KRATE_CSS_EXTRA_BASE to the dir.
#[test]
fn extra_corpus_matches_go() {
    let (Ok(golden), Ok(base)) = (
        std::env::var("KRATE_CSS_EXTRA_GOLDEN"),
        std::env::var("KRATE_CSS_EXTRA_BASE"),
    ) else {
        return;
    };
    let base = fpath::clean(&base);
    let golden = load(Path::new(&golden));
    let rel = Rel {
        imports: imports_dir(),
        base: base.clone(),
    };
    let mut fails = Vec::new();
    for (key, rec) in &golden {
        let abs = fpath::join2(&base, key);
        let src = std::fs::read(&abs).unwrap();
        fails.extend(run_record(key, &src, rec, &fpath::dir(&abs), &base, &rel));
    }
    eprintln!(
        "extra corpus: {} files, {} differences",
        golden.len(),
        fails.len()
    );
    report(&fails, golden.len());
}
