//! The Go Tailwind tests (internal/css/tailwind*_test.go and tw_*_test.go)
//! ported one by one. The golden comparisons read Go's own testdata from
//! packages/compiler/internal/css/testdata.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use krate_css::minify;
use krate_css::tailwind::config::{TailwindOptions, assemble_tailwind_sheet};
use krate_css::tailwind::cssparse::{CssNode, match_paren, split_css_nodes};
use krate_css::tailwind::custom::utility_theme_var;
use krate_css::tailwind::keyframes::TW_PROPERTY_BY_NAME;
use krate_css::tailwind::scanner::{ScanSession, candidate_tokens, names_signature};
use krate_css::tailwind::util::{
    format_num, is_arbitrary, paren_to_bracket, top_level_split, tw_infer, unsafe_rule_reason,
};
use krate_css::tailwind::*;
use krate_css::tw_shared::{PROPERTIES_FALLBACK_SUPPORTS, with_properties_fallback};
use krate_frontend::resolve::fpath;
use regex::Regex;
use serde_json::Value;

fn testdata(name: &str) -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/compiler/internal/css/testdata")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn gen1(cls: &str) -> String {
    TailwindGenerator::new().generate([cls])
}

/// A temporary directory removed when dropped.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

fn temp_dir() -> TempDir {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("krate-tw-go-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    TempDir(d)
}

fn write_file(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn ps(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

// tailwind_test.go

#[test]
fn escape_selector() {
    for (input, want) in [
        ("w-1/2", "w-1\\/2"),
        ("w-[100px]", "w-\\[100px\\]"),
        ("bg-red-500/50", "bg-red-500\\/50"),
        ("text-[#fff]", "text-\\[\\#fff\\]"),
        ("p-1.5", "p-1\\.5"),
        ("hover:bg", "hover\\:bg"),
        ("2xl:flex", "\\32 xl\\:flex"),
        ("-mt-4", "-mt-4"),
    ] {
        assert_eq!(escape_class(input), want, "EscapeClass({input:?})");
    }
}

#[test]
fn rounded_arbitrary_is_normalized() {
    for (cls, want) in [
        (
            "rounded-[calc(var(--x)-2px)]",
            "{border-radius:calc(var(--x) - 2px)}",
        ),
        (
            "rounded-[calc(var(--x)_-_2px)]",
            "{border-radius:calc(var(--x) - 2px)}",
        ),
        ("rounded-[a_b]", "{border-radius:a b}"),
        (r"rounded-[a\_b]", "{border-radius:a_b}"),
        ("rounded-(--r)", "{border-radius:var(--r)}"),
    ] {
        let got = minify(&gen1(cls));
        assert!(got.ends_with(want), "{cls}: got {got}, want ...{want}");
    }
}

#[test]
fn arbitrary_value_type_inference() {
    for (cls, want) in [
        ("bg-[14px]", "{background-position:14px}"),
        (
            "bg-[calc(var(--x)-2px)]",
            "{background-position:calc(var(--x) - 2px)}",
        ),
        ("bg-[length:10px_20px]", "{background-size:10px 20px}"),
        ("bg-[cover]", "{background-size:cover}"),
        ("bg-[url(/a.png)]", "{background-image:url(/a.png)}"),
        ("bg-[#fff]", "{background-color:#fff}"),
        ("bg-[var(--x)]", "{background-color:var(--x)}"),
        ("text-[14px]", "{font-size:14px}"),
        ("text-[red]", "{color:red}"),
        ("text-[a_b]", "{color:a b}"),
        ("font-[450]", "font-weight:450}"),
        ("font-['Inter']", "{font-family:'Inter'}"),
        (
            "font-[calc(var(--x)-2px)]",
            "font-weight:calc(var(--x) - 2px)}",
        ),
        ("decoration-[3px]", "{text-decoration-thickness:3px}"),
        ("decoration-[a_b]", "{text-decoration-color:a b}"),
        ("border-t-[thin]", "border-top-width:thin}"),
        ("border-t-[a_b]", "{border-top-color:a b}"),
        ("ring-[3px]", "0 0 0 calc(3px + "),
        ("ring-[a_b]", "{--tw-ring-color:a b}"),
        ("from-[10%]", "{--tw-gradient-from-position:10%}"),
        ("mask-[50%]", "{mask-position:50%}"),
        (
            "blur-[calc(var(--x)-2px)]",
            "--tw-blur:blur(calc(var(--x) - 2px));",
        ),
        ("filter-[a_b]", "{filter:a b}"),
        ("-col-[a_b]", "{grid-column:calc(a b * -1)}"),
        ("@container-[size]", "{container-type:size}"),
    ] {
        let got = minify(&gen1(cls));
        assert!(got.contains(want), "{cls}: got {got}, want ...{want}");
    }
    for (v, want) in [
        ("calc(1px)", "line-width"),
        ("1px 2px 3px", "line-width"),
        ("#fff", "color"),
        ("var(--x)", ""),
        ("--spacing(4)", "line-width"),
        ("45deg", ""),
        ("thin", "line-width"),
        ("url(a), url(b)", "url"),
        ("cover, contain", "bg-size"),
        ("center top 1rem", "position"),
    ] {
        let got = tw_infer(
            v,
            &[
                "color",
                "line-width",
                "length",
                "bg-size",
                "position",
                "url",
            ],
        );
        assert_eq!(got, want, "twInfer({v:?})");
    }
}

#[test]
fn arbitrary_variant_selector_list_is_scoped() {
    for (cls, want) in [
        (
            "[&>a,b]:mt-px",
            r".\[\&\>a\,b\]\:mt-px>a,.\[\&\>a\,b\]\:mt-px b{margin-top:1px}",
        ),
        (
            "[a,&_b]:mt-px",
            r".\[a\,\&_b\]\:mt-px a,.\[a\,\&_b\]\:mt-px b{margin-top:1px}",
        ),
        ("[a,b]:mt-px", r".\[a\,b\]\:mt-px:is(a,b){margin-top:1px}"),
        (
            "[&>a,b]:hover:pt-1",
            r":is(.\[\&\>a\,b\]\:hover\:pt-1>a,.\[\&\>a\,b\]\:hover\:pt-1 b):hover{padding-top:.25rem}",
        ),
        (
            "has-[>[data-slot=x]]:[&>[role=checkbox],[role=radio]]:mt-px",
            r".has-\[\>\[data-slot\=x\]\]\:\[\&\>\[role\=checkbox\]\,\[role\=radio\]\]\:mt-px:has(>[data-slot=x])>[role=checkbox],.has-\[\>\[data-slot\=x\]\]\:\[\&\>\[role\=checkbox\]\,\[role\=radio\]\]\:mt-px:has(>[data-slot=x]) [role=radio]{margin-top:1px}",
        ),
    ] {
        let got = minify(&gen1(cls));
        assert!(got.contains(want), "{cls}:\n got  {got}\n want {want}");
    }
}

// tailwind_apply_test.go

#[test]
fn expand_apply_variants_become_nested_rules() {
    let theme = TailwindGenerator::new().theme;
    let (out, unresolved) = expand_apply(
        ".btn {\n  @apply px-4 hover:bg-red-500 md:flex;\n  color: red;\n}",
        theme,
    );
    assert!(unresolved.is_empty(), "{unresolved:?}");
    for want in [
        "padding-inline: 1rem",
        "@media (hover: hover){&:hover{background-color:",
        "@media (min-width: 48rem){&{display: flex;}}",
    ] {
        assert!(out.contains(want), "missing {want:?} in:\n{out}");
    }
    assert!(!out.contains("@apply"));
    assert!(out.find("color: red").unwrap() < out.find("@media").unwrap());
    assert_eq!(out.matches('{').count(), out.matches('}').count());
}

#[test]
fn expand_apply_keeps_supports_fallbacks_inline() {
    let theme = TailwindGenerator::new().theme;
    let (out, _) = expand_apply(
        ".card{@apply shadow-red-500 md:shadow-lg/20; color: red}",
        theme,
    );
    assert!(
        out.starts_with(".card{--tw-shadow-color: oklch(63.7% 0.237 25.331); @supports (color: color-mix(in lab, red, red)){"),
        "{out}"
    );
    assert!(
        out.contains("color: red; @media (min-width: 48rem){&{"),
        "{out}"
    );
}

// tailwind_scan_test.go

#[test]
fn scan_arbitrary_values() {
    let toks = [
        "data-[state=open]:p-4",
        "aria-[sort=ascending]:underline",
        "[&_p]:mt-2",
        "[&:nth-child(3)]:underline",
        "[&>svg]:size-4",
        "has-[>img]:p-2",
        "nth-[2n+1]:bg-red-500",
        "content-['x']",
        "bg-[url('/a.png')]",
        "bg-(--brand)",
        "hover:bg-(--brand)/50",
        "w-[calc(100%-2rem)]",
        "[mask-type:alpha]",
        "@[400px]:grid",
        "supports-[display:grid]:grid",
        "content-[')']",
        "-mt-2",
        "w-1/2",
        "p-0.5",
        "!font-bold",
        "font-bold!",
    ];
    let want_scanned = |src: &str, want: &[&str]| {
        let got: HashSet<String> = candidate_tokens(src).into_iter().collect();
        for w in want {
            assert!(got.contains(*w), "scanner lost {w:?} from {src:?}");
        }
    };
    want_scanned(&format!("<div class=\"{}\">", toks.join(" ")), &toks);
    for tok in toks {
        want_scanned(&format!("cn(\"{tok}\", cond && 'p-9')"), &[tok, "p-9"]);
    }
}

// tw_duration_test.go

#[test]
fn utility_value_duration_type() {
    let dir = temp_dir();
    let mut d = TailwindDirectives::new(&ps(&dir));
    d.add(
        r#"@utility animation-duration-* {
  --tw-anim-duration: --value(--anim-duration-*, [duration], "initial", [*]);
  animation-duration: --value(--anim-duration-*, [duration], "initial", [*]);
}
@utility wait-* {
  --tw-anim-wait: --value(--anim-wait-*, [duration], "initial", [*]);
  animation-delay: --value(--anim-wait-*, [duration], "initial", [*]);
}
@utility only-dur-* { animation-delay: --value([duration]); }"#,
        "",
    );
    assert!(d.warnings().is_empty());
    let mut g = TailwindGenerator::new();
    d.apply_to(&mut g.theme);
    for (class, want) in [
        ("animation-duration-[400ms]", "animation-duration: 400ms"),
        ("animation-duration-[0.3s]", "animation-duration: 0.3s"),
        ("wait-[150ms]", "animation-delay: 150ms"),
        ("wait-[duration:150ms]", "animation-delay: 150ms"),
        ("only-dur-[duration:2s]", "animation-delay: 2s"),
    ] {
        let got = g.generate([class]);
        assert!(got.contains(want), "{class}: want {want:?} in {got:?}");
    }
    assert!(!g.generate(["only-dur-[3s]"]).contains("animation-delay"));
}

// tw_guard_test.go

#[test]
fn unsafe_rule_reason_cases() {
    for css in [
        ".a{color: red;}",
        r".bg-\[\#d81f26\]\/\[\.16\]{background-color: rgb(216 31 38 / .16);}",
        ".a{background-image: url(data:image/svg+xml;base64,AAAA);}",
        ".a{background-image: url(\"a]b.png\");}",
        ".a{content: \"a}b;c(\";}",
        ".a{content: 'x[';}",
        ".a{width: calc(100% - var(--x, calc(1px + 2px)));}",
        ".a{font-family: \"A B\", var(--f, \"C D\"), sans-serif;}",
        "@media (min-width: 48rem){.a:hover{color: red;}}",
        ".a{color: red; @supports (color: color-mix(in lab, red, red)){color: blue;}}",
        ".a{color: red}",
        ".a{/* a ] b */color: red;}",
        ".a{--x: [1,2];}",
        r#".a\:b::after{content: "\"";}"#,
        "@layer properties;",
    ] {
        let why = unsafe_rule_reason(css);
        assert!(why.is_empty(), "rejected valid CSS ({why}): {css}");
    }
    for (css, want) in [
        (".a{background-color: #d81f26]/[.16;}", "unbalanced"),
        (".a{color: rgb(1 2 3;}", "unbalanced"),
        (".a{color: red)}", "unbalanced"),
        (".a{color: red;", "unbalanced"),
        (".a{color: red;}}", "unbalanced"),
        (".a{color: red;} .b{", "unbalanced"),
        (".a{content: \"abc;}", "unterminated string"),
        (".a{content: 'abc;}", "unterminated string"),
        ("a{content: \"ab\ncd\";}", "unterminated string"),
        (".a{color: red; junk;}", "stray ;"),
        (".a{color: red;;}", "stray ;"),
        (".a{color: red; junk}", "stray text"),
        (".a{width: [1;2];}", "stray ;"),
        (".a{color: red;} ; .b{color: blue;}", "stray ;"),
        (".a{color: red; /* open}", "unterminated comment"),
    ] {
        let why = unsafe_rule_reason(css);
        assert!(
            !why.is_empty() && why.contains(want),
            "{css:?}: reason {why:?}, want {want:?}"
        );
    }
}

#[test]
fn generate_drops_unsafe_rule() {
    let mut g = TailwindGenerator::new();
    let out = g.generate(["w-[calc(1px]", "px-3", "w-[a)]"]);
    assert!(!out.contains("calc(1px") && !out.contains("a)"), "{out}");
    assert!(out.contains(".px-3"), "{out}");
    let mut d = g.dropped.clone();
    d.sort();
    assert_eq!(d, ["w-[a)]: unbalanced )", "w-[calc(1px]: unbalanced }"]);
}

#[test]
fn generate_keeps_valid_arbitrary_values() {
    let mut g = TailwindGenerator::new();
    g.generate([
        "bg-[url(/a]b.png)]",
        "w-[calc(100%-var(--a,calc(1px+2px)))]",
        "font-['Open_Sans',var(--f,'Fira_Mono'),sans-serif]",
        "content-['a]b']",
        "bg-[url(data:image/svg+xml;base64,AAAA)]",
        "grid-cols-[repeat(2,minmax(0,1fr))]",
        "[mask-image:linear-gradient(#000,transparent)]",
        "bg-[#d81f26]/[.16]",
        "hover:bg-[var(--x)]/[var(--a,0.5)]",
        "before:content-['\"']",
    ]);
    assert!(g.dropped.is_empty(), "{:?}", g.dropped);
}

// tw_sort_test.go

fn index_of_rule(out: &str, cls: &str) -> Option<usize> {
    let needle = format!(".{}", escape_class(cls));
    let ob = out.as_bytes();
    let mut from = 0;
    loop {
        let i = out[from..].find(&needle)? + from;
        let end = i + needle.len();
        if end >= ob.len()
            || !b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-\\"
                .contains(&ob[end])
        {
            return Some(i);
        }
        from = end;
    }
}

#[test]
fn utility_order_matches_tailwind() {
    let golden = testdata("tw_util_order.json");
    let order: Vec<String> = golden["order"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let out = TailwindGenerator::new().generate(order.iter());
    let mut got: Vec<(usize, &String)> = order
        .iter()
        .filter_map(|c| index_of_rule(&out, c).map(|i| (i, c)))
        .collect();
    got.sort_by_key(|p| p.0);
    let rank: HashMap<&String, usize> = order.iter().enumerate().map(|(i, c)| (c, i)).collect();
    for w in got.windows(2) {
        assert!(
            rank[w[0].1] <= rank[w[1].1],
            "{:?} is emitted before {:?}; Tailwind emits it after",
            w[0].1,
            w[1].1
        );
    }
}

// tw_variant_order_test.go

fn is_mixed_unit_breakpoint(c: &str) -> bool {
    let v = c.split_once(":p-1").map_or(c, |(a, _)| a);
    ["min-[", "max-[", "@min-[", "@max-[", "@["]
        .iter()
        .any(|p| v.starts_with(p))
}

#[test]
fn variant_order_matches_tailwind() {
    let golden = testdata("tw_variant_order.json");
    let mut g = TailwindGenerator::new();
    g.theme.screens.insert("3xl".into(), "120rem".into());
    g.theme.screens.insert("tablet".into(), "40rem".into());
    let order: Vec<String> = golden["order"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .filter(|c| !is_mixed_unit_breakpoint(c))
        .collect();
    let out = g.generate(order.iter());
    let mut got: Vec<(usize, &String)> = Vec::new();
    for c in &order {
        let esc = format!(".{}", escape_class(c));
        let i = out.find(&format!("{esc}{{")).or_else(|| out.find(&esc));
        let i = i.unwrap_or_else(|| panic!("class {c:?} produced no rule"));
        got.push((i, c));
    }
    got.sort_by_key(|p| p.0);
    for (i, p) in got.iter().enumerate() {
        assert_eq!(p.1, &order[i], "order differs at {i}");
    }
}

// tw_variant_forms_test.go

fn squash(s: &str) -> String {
    let s = s.replace('\'', "\"");
    s.split_whitespace()
        .collect::<String>()
        .replace("*::", "::")
}

fn parse_flat_rules(css: &str) -> Vec<(Vec<String>, String)> {
    fn walk(s: &str, ats: Vec<String>, out: &mut Vec<(Vec<String>, String)>) {
        let mut s = s;
        loop {
            s = s.trim();
            if s.is_empty() {
                return;
            }
            let Some(open) = s.find('{') else { return };
            let head = s[..open].trim();
            let b = s.as_bytes();
            let mut depth = 0;
            let mut end = None;
            for (i, &c) in b.iter().enumerate().skip(open) {
                if c == b'{' {
                    depth += 1;
                } else if c == b'}' {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i);
                        break;
                    }
                }
            }
            let Some(end) = end else { return };
            let body = &s[open + 1..end];
            if head.starts_with('@') {
                let mut a = ats.clone();
                a.push(head.to_string());
                walk(body, a, out);
            } else {
                out.push((ats.clone(), head.to_string()));
            }
            s = &s[end + 1..];
        }
    }
    let mut out = Vec::new();
    walk(css, Vec::new(), &mut out);
    out
}

#[test]
fn variant_forms_match_tailwind() {
    let golden = testdata("tw_variant_forms.json");
    let mut fails = Vec::new();
    for (cls, want) in golden.as_object().unwrap() {
        let mut g = TailwindGenerator::new();
        g.theme.dark_mode = "media".into();
        let out = g.generate([cls]);
        let esc = format!(".{}", escape_class(cls));
        let mut got = Vec::new();
        for (ats, sel) in parse_flat_rules(&out) {
            for part in top_level_split(&sel, b',') {
                got.push((ats.clone(), part.trim().replace(&esc, "&")));
            }
        }
        let want = want.as_array().unwrap();
        if got.len() != want.len() {
            fails.push(format!(
                "{cls}: got {} rules, want {}:\n{out}",
                got.len(),
                want.len()
            ));
            continue;
        }
        for (i, w) in want.iter().enumerate() {
            let wa: Vec<String> = w["ats"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap().to_string())
                .collect();
            let (gs, ws) = (squash(&got[i].1), squash(w["sel"].as_str().unwrap()));
            let (ga, wa) = (squash(&got[i].0.join("|")), squash(&wa.join("|")));
            if gs != ws || ga != wa {
                fails.push(format!("{cls}: rule {i}\n got  {gs} {ga}\n want {ws} {wa}"));
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

// tw_color_modifier_test.go

#[test]
fn arbitrary_color_modifier_matrix() {
    let families = [
        ("bg", "background-color: "),
        ("text", "color: "),
        ("border", "border-color: "),
        ("border-t", "border-top-color: "),
        ("ring", "--tw-ring-color: "),
        ("ring-offset", "--tw-ring-offset-color: "),
        ("inset-ring", "--tw-inset-ring-color: "),
        ("outline", "outline-color: "),
        ("fill", "fill: "),
        ("stroke", "stroke: "),
        ("decoration", "text-decoration-color: "),
        ("divide", "border-color: "),
        ("placeholder", "color: "),
        ("accent", "accent-color: "),
        ("caret", "caret-color: "),
        ("from", "--tw-gradient-from: "),
        ("via", "--tw-gradient-via: "),
        ("to", "--tw-gradient-to: "),
        ("shadow", "--tw-shadow-color: "),
        ("inset-shadow", "--tw-inset-shadow-color: "),
    ];
    let colors = [
        ("[#d81f26]", "#d81f26", "216 31 38"),
        ("[rgb(1_2_3)]", "rgb(1 2 3)", ""),
        ("[var(--x)]", "var(--x)", ""),
        ("[color:var(--x)]", "var(--x)", ""),
    ];
    let mods = [
        ("/15", "0.15", "15%"),
        ("/[.16]", ".16", "16%"),
        ("/[16%]", "16%", "16%"),
        ("/[0.5]", "0.5", "50%"),
        ("/(--my-alpha)", "var(--my-alpha)", "var(--my-alpha)"),
        ("/[var(--a)]", "var(--a)", "var(--a)"),
    ];
    let mut fails = Vec::new();
    for (prefix, prop) in families {
        for (key, css, rgb) in colors {
            for (m, alpha, pct) in mods {
                let want = if rgb.is_empty() {
                    format!("color-mix(in oklab, {css} {pct}, transparent)")
                } else {
                    format!("rgb({rgb} / {alpha})")
                };
                for variant in ["", "hover:", "md:", "dark:hover:"] {
                    let cls = format!("{variant}{prefix}-{key}{m}");
                    let mut g = TailwindGenerator::new();
                    let out = g.generate([&cls]);
                    if out.is_empty() {
                        fails.push(format!("{cls}: no rule"));
                        continue;
                    }
                    if out.contains("]/[") || out.contains("rgb(1_") {
                        fails.push(format!("{cls}: raw modifier leaked: {out}"));
                    }
                    let why = unsafe_rule_reason(&out);
                    if !why.is_empty() {
                        fails.push(format!("{cls}: unsafe ({why}): {out}"));
                    }
                    if !out.contains(&format!("{prop}{want}")) {
                        fails.push(format!(
                            "{cls}: want {:?} in\n{out}",
                            format!("{prop}{want}")
                        ));
                    }
                    if !g.dropped.is_empty() {
                        fails.push(format!("{cls}: dropped {:?}", g.dropped));
                    }
                }
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

#[test]
fn arbitrary_color_without_modifier() {
    for (cls, want) in [
        ("bg-[color:var(--x)]", "background-color: var(--x);"),
        ("fill-[color:var(--x)]", "fill: var(--x);"),
        ("placeholder-[color:var(--x)]", "color: var(--x);"),
        ("caret-[rgb(1_2_3)]", "caret-color: rgb(1 2 3);"),
        (
            "bg-[#d81f26]/[.16]",
            "background-color: rgb(216 31 38 / .16);",
        ),
        (
            "bg-white/[.07]",
            "background-color: rgb(255 255 255 / .07);",
        ),
        (
            "bg-[#d81f26]/15",
            "background-color: rgb(216 31 38 / 0.15);",
        ),
    ] {
        let out = gen1(cls);
        assert!(out.contains(want), "{cls}: want {want:?} in {out:?}");
    }
}

#[test]
fn is_arbitrary_requires_matching_brackets() {
    for s in [
        "[#fff]",
        "[a[b]c]",
        "[content:'a]b']",
        r"[a\]b]",
        "[var(--x)]",
    ] {
        assert!(is_arbitrary(s), "isArbitrary({s:?}) = false");
    }
    for s in ["[#fff]/[.5]", "[a]b[c]", "[a", "a]", "[]]", "x", ""] {
        assert!(!is_arbitrary(s), "isArbitrary({s:?}) = true");
    }
}

#[test]
fn paren_alpha_after_bracketed_color() {
    assert_eq!(
        paren_to_bracket("border-[rgb(1_2_3)]/(--my-alpha)"),
        "border-[rgb(1_2_3)]/[var(--my-alpha)]"
    );
}

// tw_custom_variant_test.go

#[test]
fn top_level_variant_defines_custom_variant() {
    for (src, class, want) in [
        (
            "@variant dark (&:is(.dark *));",
            "dark:underline",
            r".dark\:underline:is(.dark *)",
        ),
        (
            "@variant hov { &:hover { @slot; } }",
            "hov:underline",
            r".hov\:underline:hover",
        ),
        (
            "@custom-variant dark { &:where(.dark, .dark *) { @slot; } }",
            "dark:underline",
            r".dark\:underline:where(.dark, .dark *)",
        ),
    ] {
        let src = format!("@import \"tailwindcss\";\n{src}\n.keep{{color:red}}");
        let dir = temp_dir();
        let mut d = TailwindDirectives::new(&ps(&dir));
        d.add(&src, "");
        assert!(d.warnings().is_empty());
        let mut g = TailwindGenerator::new();
        d.apply_to(&mut g.theme);
        let got = g.generate([class]);
        assert!(
            got.contains(&format!("{want}{{")) || got.contains(&format!("{want} {{")),
            "want {want:?} in:\n{got}"
        );
        assert!(!got.contains("prefers-color-scheme"), "{got}");
        assert_eq!(strip_tailwind_directives(&src).trim(), ".keep{color:red}");
    }
}

#[test]
fn custom_variant_nested_block() {
    let dir = temp_dir();
    let mut d = TailwindDirectives::new(&ps(&dir));
    d.add(
        "@custom-variant hovm { @media (hover: hover) { &:hover { @slot; } } }\n@custom-variant deep { &:hover { &:focus-visible { @slot; } } }",
        "",
    );
    assert!(d.warnings().is_empty());
    let mut g = TailwindGenerator::new();
    d.apply_to(&mut g.theme);
    let got = g.generate(["hovm:underline"]);
    assert!(
        got.contains("@media (hover: hover)") && got.contains(r".hovm\:underline:hover"),
        "{got}"
    );
    let got = g.generate(["deep:underline"]);
    assert!(
        got.contains(r".deep\:underline:hover:focus-visible"),
        "{got}"
    );
}

#[test]
fn top_level_variant_block_without_slot_is_kept() {
    let src = "@variant dark { .x { color: red; } }";
    let mut d = TailwindDirectives::new(&ps(&temp_dir()));
    d.add(src, "");
    assert!(d.variants.is_empty());
    assert_eq!(strip_tailwind_directives(src), src);
}

// tailwind_config_test.go

#[test]
fn execute_tailwind_config_in_process() {
    let dir = temp_dir();
    write_file(
        &dir.join("helper.ts"),
        "export const brand = { 500: '#123456' };\n",
    );
    write_file(
        &dir.join("tailwind.config.ts"),
        "import { brand } from './helper';\nexport default { darkMode: 'class', theme: { colors: { brand } } };\n",
    );
    let cfg = load_tailwind_config_with_options(
        &ps(&dir),
        &TailwindOptions {
            execute_config: true,
            ..Default::default()
        },
    );
    assert_eq!(cfg.theme.dark_mode, "class");
    assert_eq!(cfg.theme.colors["brand"]["500"], "#123456");
}

#[test]
fn preflight_without_classes() {
    let root = ps(&temp_dir());
    let res = generate_tailwind_directives(
        &root,
        None,
        &TailwindOptions {
            preflight: true,
            ..Default::default()
        },
        None,
    );
    assert!(
        res.css.contains("@layer base{") && res.css.contains("border:0 solid"),
        "{}",
        res.css
    );
    let res = generate_tailwind_directives(&root, None, &TailwindOptions::default(), None);
    assert_eq!(res.css, "");
}

#[test]
fn extend_colors_merges_default_palette() {
    let src = "export default { theme: { extend: { colors: { blue: { 400: '#2589FE', 550: '#0070F3' } } } } };\n";
    for exec in [false, true] {
        let dir = temp_dir();
        write_file(&dir.join("tailwind.config.ts"), src);
        let cfg = load_tailwind_config_with_options(
            &ps(&dir),
            &TailwindOptions {
                execute_config: exec,
                ..Default::default()
            },
        );
        let mut g = TailwindGenerator::new();
        g.merge_config(Some(&cfg));
        let blue = &g.theme.colors["blue"];
        assert_eq!(blue["550"], "#0070F3", "exec={exec}");
        assert_eq!(blue["400"], "#2589FE", "exec={exec}");
        assert!(
            !blue["300"].is_empty() && !blue["700"].is_empty(),
            "exec={exec}"
        );
        assert!(!default_tailwind_theme().colors["blue"].contains_key("550"));
    }
}

#[test]
fn installed_v3_colors_apply_before_project_overrides() {
    let dir = temp_dir();
    let package = dir.join("node_modules/tailwindcss");
    let manifest = package.join("package.json");
    write_file(&manifest, r#"{"name":"tailwindcss","version":"3.1.7"}"#);
    write_file(
        &package.join("src/public/colors.js"),
        r#"throw Error('must not be evaluated');
        export default {
            rose: { 500: '#f43f5e', 600: '#e11d48' },
            blue: { 500: '#3b82f6', 600: 'url(example)' },
            get alias() { throw new Error() }
        }"#,
    );
    let root = ps(&dir);
    let defaults = default_tailwind_theme();
    let cfg = load_tailwind_config(&root);
    assert_eq!(cfg.theme.colors["rose"]["500"], "#f43f5e");
    assert_eq!(
        cfg.theme.colors["blue"]["600"],
        defaults.colors["blue"]["600"]
    );
    write_file(
        &dir.join("tailwind.config.js"),
        "module.exports = { theme: { extend: { colors: { rose: { 600: '#deadbe' } } } } }",
    );
    for execute_config in [false, true] {
        let cfg = load_tailwind_config_with_options(
            &root,
            &TailwindOptions {
                execute_config,
                ..Default::default()
            },
        );
        let mut generator = TailwindGenerator::new();
        generator.merge_config(Some(&cfg));
        assert!(generator.generate(["bg-rose-500"]).contains("#f43f5e"));
        assert!(
            generator
                .expand_apply(".link { @apply text-blue-500; }")
                .0
                .contains("#3b82f6")
        );
        assert_eq!(generator.theme.colors["rose"]["600"], "#deadbe");
    }
    write_file(&manifest, r#"{"name":"tailwindcss","version":"4.1.0"}"#);
    let cfg = load_tailwind_config(&root);
    assert_eq!(
        cfg.theme.colors["rose"]["500"],
        defaults.colors["rose"]["500"]
    );
}

#[test]
fn static_tailwind_config_ignores_comments() {
    let dir = temp_dir();
    let src = "export default {\n  // darkMode: 'class',\n  theme: {\n    extend: {\n      colors: {\n        // The brand's palette differs from the default\n        brand: { 500: '#112233' },\n        /* a block comment, with a quote ' and a \"pair\" */\n        accent: { 500: '#445566' }, // trailing note: don't drop me\n        url: { 500: 'http://example.com/a//b' },\n      },\n    },\n  },\n};\n";
    let path = dir.join("tailwind.config.ts");
    write_file(&path, src);
    let cfg = parse_tailwind_config_static(&ps(&path)).expect("static parse failed");
    for (name, want) in [
        ("brand", "#112233"),
        ("accent", "#445566"),
        ("url", "http://example.com/a//b"),
    ] {
        assert_eq!(cfg.theme.colors[name]["500"], want, "colors.{name}.500");
    }
    assert_ne!(cfg.theme.dark_mode, "class");
}

// tailwind_detect_test.go

fn detect_css(root: &str, opts: &TailwindOptions) -> String {
    let mut d = scan_tailwind_directives(root, opts);
    let cfg = load_tailwind_config_with_options(root, opts);
    generate_tailwind_directives(root, Some(&cfg), opts, Some(&mut d)).css
}

#[test]
fn tailwind_source_files_outside_src() {
    let root = temp_dir();
    let r = ps(&root);
    write_file(&root.join("src/g.css"), "@import \"tailwindcss\";");
    write_file(&root.join("src/p.tsx"), "<div class=\"flex\">x</div>");
    let comp = root.join("components/nav.tsx");
    write_file(
        &comp,
        "<nav class=\"h-[1.3rem] uppercase md:grid-cols-3\">x</nav>",
    );
    let out = detect_css(&r, &TailwindOptions::default());
    assert!(!out.contains("uppercase"), "{out}");
    let out = detect_css(
        &r,
        &TailwindOptions {
            source_files: vec![ps(&comp), ps(&root.join("components/logo.png"))],
            ..Default::default()
        },
    );
    for want in ["uppercase", r".h-\[1\.3rem\]", r"md\:grid-cols-3"] {
        assert!(out.contains(want), "missing {want:?}:\n{out}");
    }
    let out = detect_css(
        &r,
        &TailwindOptions {
            scan_dirs: vec!["src".into()],
            source_files: vec![ps(&comp)],
            ..Default::default()
        },
    );
    assert!(!out.contains("uppercase"), "{out}");
}

#[test]
fn tailwind_source_directive_adds_to_default() {
    let root = temp_dir();
    write_file(
        &root.join("src/g.css"),
        "@import \"tailwindcss\";\n@source \"../components\";\n",
    );
    write_file(&root.join("src/p.tsx"), "<div class=\"flex\">x</div>");
    write_file(
        &root.join("components/a.tsx"),
        "<i class=\"uppercase\">x</i>",
    );
    let out = detect_css(&ps(&root), &TailwindOptions::default());
    for want in ["uppercase", "display: flex"] {
        assert!(out.contains(want), "missing {want:?}:\n{out}");
    }
}

#[test]
fn tailwind_source_globs() {
    for (name, src) in [
        ("recursive", "@source \"../components/**/*.tsx\";"),
        ("braces", "@source \"../components/*.{ts,tsx}\";"),
        (
            "import",
            "@import \"tailwindcss\" source(\"../components/**/*.tsx\");",
        ),
    ] {
        let root = temp_dir();
        let css = if name == "import" {
            format!("{src}\n")
        } else {
            format!("@import \"tailwindcss\";\n{src}\n")
        };
        write_file(&root.join("src/g.css"), &css);
        write_file(
            &root.join("components/deep/a.tsx"),
            "<i class=\"tracking-widest\">x</i>",
        );
        write_file(
            &root.join("components/b.tsx"),
            "<i class=\"uppercase\">x</i>",
        );
        let out = detect_css(&ps(&root), &TailwindOptions::default());
        assert!(
            out.contains("uppercase"),
            "{name}: glob source not scanned:\n{out}"
        );
    }
}

#[test]
fn tailwind_source_none_disables_detection() {
    let root = temp_dir();
    write_file(
        &root.join("src/g.css"),
        "@import \"tailwindcss\" source(none);",
    );
    write_file(&root.join("src/p.tsx"), "<div class=\"uppercase\">x</div>");
    let comp = root.join("components/a.tsx");
    write_file(&comp, "<i class=\"tracking-widest\">x</i>");
    let out = detect_css(
        &ps(&root),
        &TailwindOptions {
            source_files: vec![ps(&comp)],
            ..Default::default()
        },
    );
    assert!(
        !out.contains("uppercase") && !out.contains("tracking-widest"),
        "{out}"
    );
}

// tailwind_properties_test.go

#[test]
fn properties_fallback_layer() {
    let mut g = TailwindGenerator::new();
    let utilities = g.generate(["shadow-lg", "translate-x-4"]);
    let sheet = assemble_tailwind_sheet(
        &g.theme,
        &AtTheme::default(),
        &HashSet::new(),
        &utilities,
        &g.keyframes_css(),
        false,
    );
    assert!(
        sheet.starts_with("@layer properties, theme, base, components, utilities;"),
        "{sheet}"
    );
    assert_eq!(sheet.matches("@layer properties{").count(), 1, "{sheet}");
    let block = &sheet[sheet.find("@layer properties{").unwrap()..];
    for want in [
        PROPERTIES_FALLBACK_SUPPORTS,
        "*,::before,::after,::backdrop{",
        "--tw-shadow:0 0 #0000;",
        "--tw-shadow-color:initial;",
        "--tw-translate-x:0;",
    ] {
        assert!(
            block.contains(want),
            "properties block lacks {want:?}:\n{block}"
        );
    }
    let again = with_properties_fallback(&format!(
        "{sheet}@property --tw-blur{{syntax:\"*\";inherits:false}}\n"
    ));
    assert_eq!(again.matches("@layer properties{").count(), 1, "{again}");
    assert!(again.contains("--tw-blur:initial;"), "{again}");
    assert_eq!(
        again.matches("@layer properties, theme").count(),
        1,
        "{again}"
    );
    assert_eq!(with_properties_fallback(&again), again);
}

#[test]
fn properties_fallback_without_registrations() {
    let mut g = TailwindGenerator::new();
    let utilities = g.generate(["flex"]);
    let sheet = assemble_tailwind_sheet(
        &g.theme,
        &AtTheme::default(),
        &HashSet::new(),
        &utilities,
        &g.keyframes_css(),
        false,
    );
    assert!(!sheet.contains("properties"), "{sheet}");
    let got = with_properties_fallback("@property --tw-blur{syntax:\"*\";inherits:false}\n");
    assert!(got.starts_with("@layer properties;\n"), "{got}");
}

#[test]
fn typed_property_registrations() {
    let mut g = TailwindGenerator::new();
    g.generate(["from-red-500", "shadow-lg/20"]);
    let kf = g.keyframes_css();
    for want in [
        r#"@property --tw-gradient-from{syntax:"<color>";inherits:false;initial-value:#0000}"#,
        r#"@property --tw-gradient-from-position{syntax:"<length-percentage>";inherits:false;initial-value:0%}"#,
        r#"@property --tw-shadow-alpha{syntax:"<percentage>";inherits:false;initial-value:100%}"#,
        r#"@property --tw-shadow{syntax:"*";inherits:false;initial-value:0 0 #0000}"#,
    ] {
        assert!(kf.contains(want), "missing {want} in:\n{kf}");
    }
}

#[test]
fn preflight_placeholder_fallback() {
    let pf = tailwind_preflight(&default_tailwind_theme());
    assert!(pf.contains("::placeholder{color:currentcolor}@supports (color:color-mix(in lab,red,red)){::placeholder{color:color-mix(in oklab,currentcolor 50%,transparent)}}"), "{pf}");
}

// tailwind_scancache_test.go

#[test]
fn scan_classes_keeps_a_files_scan_until_the_file_changes() {
    use std::time::{Duration, SystemTime};
    let dir = temp_dir();
    let d = ps(&dir);
    let file = dir.join("a.tsx");
    let f = ps(&file);
    let write = |src: &str, mtime: SystemTime| {
        std::fs::write(&file, src).unwrap();
        let fh = std::fs::File::options().write(true).open(&file).unwrap();
        fh.set_modified(mtime).unwrap();
    };
    let now = SystemTime::now();
    write(
        r#"export const A = () => <div className="p-4 text-red-500" style={{ color: "var(--brand)" }} />"#,
        now - Duration::from_secs(3600),
    );
    let session = std::sync::Arc::new(ScanSession::default());
    let scan = || {
        let mut s = TailwindScanner::new(&d);
        s.session = session.clone();
        let c = s.scan_classes(std::slice::from_ref(&d), &[]);
        (c, s)
    };
    let (classes, s) = scan();
    assert!(
        classes.contains("p-4") && classes.contains("text-red-500") && s.var_refs.contains("brand")
    );
    assert!(session.scan_cached(&f, &names_signature(&HashSet::new())));
    let (classes, s) = scan();
    assert!(classes.contains("p-4") && s.var_refs.contains("brand"));
    write(
        r#"export const A = () => <div className="p-8 text-red-500" style={{ color: "var(--brand)" }} />"#,
        now - Duration::from_secs(3600),
    );
    let (classes, _) = scan();
    assert!(classes.contains("p-8") && !classes.contains("p-4"));
    session.invalidate(&f);
    assert!(!session.scan_cached(&f, ""));
    write(
        r#"export const A = () => <div className="m-2 text-blue-500" />"#,
        now - Duration::from_secs(3600),
    );
    let (classes, s) = scan();
    assert!(
        !classes.contains("p-4") && classes.contains("m-2") && classes.contains("text-blue-500")
    );
    assert!(!s.var_refs.contains("brand"));
    write(
        r#"export const A = () => <div className="m-3 text-blue-500" />"#,
        now - Duration::from_secs(60),
    );
    let (classes, _) = scan();
    assert!(!classes.contains("m-2") && classes.contains("m-3"));
    let mut s = TailwindScanner::new(&d);
    s.names.insert("card".into());
    write(
        r#"export const A = () => <div className="card m-3" />"#,
        now - Duration::from_secs(1),
    );
    assert!(
        s.scan_classes(std::slice::from_ref(&d), &[])
            .contains("card")
    );
    let (classes, _) = scan();
    assert!(!classes.contains("card"));
}

// tailwind_t3a_test.go

#[test]
fn generate_layered_and_theme_vars() {
    let root = temp_dir();
    let r = ps(&root);
    write_file(
        &root.join("src/p.tsx"),
        "<div class=\"bg-brand-500 p-4 flex\">Don't</div>",
    );
    write_file(
        &root.join("src/g.css"),
        "@import \"tailwindcss\";\n@theme { --color-brand-500: #f00; }\n.x { background: var(--color-red-500); }",
    );
    let opts = TailwindOptions {
        preflight: true,
        ..Default::default()
    };
    let out = detect_css(&r, &opts);
    let mut last = 0;
    for o in [
        "@layer theme, base, components, utilities;",
        "@layer theme{:root,:host{",
        "--color-brand-500:#f00",
        "--color-red-500:",
        "@layer base{",
        "@layer utilities{",
    ] {
        let i = out
            .find(o)
            .unwrap_or_else(|| panic!("{o:?} missing in:\n{out}"));
        assert!(i >= last, "{o:?} out of order in:\n{out}");
        last = i;
    }
    assert!(
        out.contains("background-color: var(--color-brand-500)"),
        "{out}"
    );
    assert!(out.find("box-sizing").unwrap() < out.find("@layer utilities{").unwrap());
    assert_eq!(detect_css(&r, &opts), out);
}

#[test]
fn directives_import_prefix_source_utility_variant() {
    let root = temp_dir();
    let r = ps(&root);
    let css = "@import \"tailwindcss\" prefix(tw) important;\n@import \"tailwindcss/preflight\";\n@source \"../other\";\n@source not \"../skip\";\n@source inline(\"p-{1,2} underline\");\n@config \"./x.js\";\n@plugin \"@tailwindcss/typography\";\n@utility tab-4 { tab-size: 4; }\n@utility tab-* { tab-size: --value(integer); }\n@custom-variant theme-mid (&:where([data-theme=mid] *));\n@custom-variant print2 (@media print);\n@custom-variant hov { &:hover { @slot; } }\n.keep{color:red}";
    let mut d = TailwindDirectives::new(&r);
    d.add(css, &fpath::join2(&r, "src"));
    assert!(d.prefix == "tw" && d.important && d.imported);
    assert_eq!(d.sources, [fpath::join2(&r, "other")]);
    assert_eq!(d.excludes.len(), 1);
    assert_eq!(d.inline.join(" "), "p-1 p-2 underline");
    assert_eq!(d.utilities.len(), 1);
    assert_eq!(d.utilities["tab-4"], "tab-size: 4;");
    assert_eq!(d.variants["theme-mid"], "&:where([data-theme=mid] *)");
    assert_eq!(d.variants["print2"], "@media print");
    assert_eq!(d.variants["hov"], "&:hover");
    let w = d.warnings().join("\n");
    assert_eq!(d.functional["tab"], "tab-size: --value(integer);");
    assert!(w.contains("@config") && w.contains("@plugin"), "{w}");
    assert_eq!(strip_tailwind_directives(css).trim(), ".keep{color:red}");
    let mut d2 = TailwindDirectives::new(&r);
    d2.add("@source \"../../etc\";", &r);
    assert!(d2.sources.is_empty() && !d2.warnings().is_empty());
}

// tailwind_builtin_golden_test.go and tailwind_utility_golden_test.go

const BUILTIN_KNOWN_DIFFERENCES: &[&str] = &[
    "blur-none",
    "backdrop-blur-none",
    "drop-shadow-none",
    "flex-auto",
    "flex-initial",
    "bg-clip-text",
    "shadow-[#f00]/50",
    "shadow-sm/[0.4]",
    "origin-left",
    "origin-right",
];

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap()
}

static GOLDEN_BARE_TW_VAR_RE: LazyLock<Regex> = LazyLock::new(|| re(r"var\((--tw-[a-z0-9-]+)\)"));
static CALC_PRODUCT_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"calc\((-?[0-9.]+)(rem|px|%|em|deg|ms|s|) \* (-?[0-9.]+)\)"));
static CALC_ZERO_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"calc\(0 \* [^()]*(\([^()]*(\([^()]*\))?[^()]*\))?[^()]*\)"));
static CALC_FRACTION_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"calc\(([0-9]+)/([0-9]+) \* (-?[0-9.]+)%\)"));
static DECIMAL_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(^|[ (,:/])(-?[0-9]*\.[0-9]+)(%|rem|px|em|deg|)"));
static ZERO_UNIT_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(^|[ (,:])-?0(px|rem|%|deg)([ ),;}]|$)"));
static OPACITY_PERCENT_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"((?:^|\{|; )(?:opacity|zoom): )([0-9.]+)%"));
static SELECTOR_SPACE_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"[\t\n\f\r ]*([>+~,])[\t\n\f\r ]*"));
static CANON_SPACE_RE: LazyLock<Regex> = LazyLock::new(|| re(r"[\t\n\f\r ]*([,/])[\t\n\f\r ]*"));
static CANON_VAR_RE: LazyLock<Regex> = LazyLock::new(|| re(r"var\(--([A-Za-z0-9_-]+)\)"));
static CANON_CALC_RE: LazyLock<Regex> = LazyLock::new(|| re(r"calc\(([0-9.]+)rem \* ([0-9.]+)\)"));
static CANON_MIN_WIDTH_RE: LazyLock<Regex> = LazyLock::new(|| re(r"\(width >= ([^)]+)\)"));

fn pf(s: &str) -> f64 {
    krate_css::tailwind::gostr::parse_float(s).unwrap_or(0.0)
}

fn drop_restated_fallbacks(tw: &str, kr: &str) -> String {
    let bare: HashSet<String> = GOLDEN_BARE_TW_VAR_RE
        .captures_iter(tw)
        .map(|m| m[1].to_string())
        .collect();
    let kb = kr.as_bytes();
    let mut b = String::new();
    let mut i = 0;
    while i < kb.len() {
        let Some(j) = kr[i..].find("var(--tw-") else {
            b.push_str(&kr[i..]);
            break;
        };
        let j = j + i;
        b.push_str(&kr[i..j]);
        let n = j + "var(".len();
        let mut end = n;
        while end < kb.len()
            && (kb[end] == b'-' || kb[end].is_ascii_lowercase() || kb[end].is_ascii_digit())
        {
            end += 1;
        }
        let name = &kr[n..end];
        if end < kb.len() && kb[end] == b',' && bare.contains(name) {
            let (mut depth, mut k) = (1, end);
            while k < kb.len() && depth > 0 {
                k += 1;
                if k >= kb.len() {
                    break;
                }
                match kb[k] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
            }
            b.push_str(&format!("var({name})"));
            i = k + 1;
            continue;
        }
        b.push_str(&kr[j..end]);
        i = end;
    }
    b
}

fn builtin_num(f: f64) -> String {
    krate_css::tailwind::gostr::format_float((f * 10000.0).round() / 10000.0)
}

fn builtin_norm(s: &str) -> String {
    let s = s
        .replace('\'', "\"")
        .replace("( ", "(")
        .replace("currentColor", "currentcolor")
        .replace("color-mix(in srgb,", "color-mix(in oklab,");
    let s = CALC_FRACTION_RE.replace_all(&s, |p: &regex::Captures<'_>| {
        format!("{}%", builtin_num(pf(&p[1]) / pf(&p[2]) * pf(&p[3])))
    });
    let s = CALC_PRODUCT_RE.replace_all(&s, |p: &regex::Captures<'_>| {
        format!("{}{}", builtin_num(pf(&p[1]) * pf(&p[3])), &p[2])
    });
    let s = CALC_ZERO_RE.replace_all(&s, "0");
    let s = DECIMAL_RE.replace_all(&s, |p: &regex::Captures<'_>| {
        format!("{}{}{}", &p[1], builtin_num(pf(&p[2])), &p[3])
    });
    let s = ZERO_UNIT_RE.replace_all(&s, "${1}0${3}");
    let s = OPACITY_PERCENT_RE.replace_all(&s, |p: &regex::Captures<'_>| {
        format!("{}{}", &p[1], builtin_num(pf(&p[2]) / 100.0))
    });
    let mut keys: Vec<String> = Vec::new();
    let mut decls: HashMap<String, Vec<String>> = HashMap::new();
    for line in s.split('\n') {
        let (ats, rule) = line.split_once(" :: ").unwrap_or(("", line));
        let (sel, body) = rule.split_once(" {").unwrap_or((rule, ""));
        let body = body.strip_suffix('}').unwrap_or(body);
        for one in top_level_split(sel, b',') {
            let key = format!("{ats} :: {}", builtin_selector(one.trim()));
            if !decls.contains_key(&key) {
                keys.push(key.clone());
            }
            decls.entry(key).or_default().push(body.to_string());
        }
    }
    let mut lines = Vec::new();
    let mut base: HashMap<String, String> = HashMap::new();
    for key in &keys {
        let body = decls[key].join("; ");
        let (ats, sel) = key.split_once(" :: ").unwrap();
        if ats.is_empty() {
            base.insert(sel.to_string(), body.clone());
        }
        lines.push(format!("{key} {{{body}}}"));
    }
    const MIX: &str = "@supports (color: color-mix(in lab, red, red))";
    let mut out = Vec::new();
    for line in lines {
        let (ats, rest) = line.split_once(" :: ").unwrap();
        if ats == MIX {
            let (sel, body) = rest.split_once(" {").unwrap_or((rest, ""));
            if let Some(b) = base.get(sel)
                && b.contains(body.strip_suffix('}').unwrap_or(body))
            {
                continue;
            }
        }
        out.push(line);
    }
    out.sort();
    out.join("\n")
}

fn last_class_combinator(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut k = b.len() as isize - 2;
    while k >= 0 {
        let ku = k as usize;
        if b" ~+>".contains(&b[ku]) && b[ku + 1] == b'.' && (ku == 0 || b[ku - 1] != b'\\') {
            return Some(ku);
        }
        k -= 1;
    }
    None
}

fn builtin_selector(sel: &str) -> String {
    let mut sel = sel.replace(" *::", " ::");
    if sel.starts_with(":is(")
        && let Some(end) = match_paren(&sel, ":is(".len() - 1)
        && end > 0
    {
        let inner = sel[":is(".len()..end].to_string();
        let rest = sel[end + 1..].to_string();
        if let Some(k) = last_class_combinator(&inner) {
            let mut ctx = inner[..k + 1].trim_end_matches(' ').to_string();
            if inner.as_bytes()[k] == b' ' {
                ctx = format!("{} ", ctx.trim());
            }
            sel = format!("{}:is({ctx}*){rest}", &inner[k + 1..]);
        }
    }
    SELECTOR_SPACE_RE.replace_all(&sel, "$1").into_owned()
}

fn builtin_canon(tw: &str, kr: &str, theme: &TailwindTheme) -> (String, String) {
    let w = canon_css(tw, theme);
    let k = canon_css(kr, theme);
    let k = drop_restated_fallbacks(&w, &k);
    (builtin_norm(&w), builtin_norm(&k))
}

struct CanonEntry {
    ats: Vec<String>,
    sel: String,
    decls: Vec<String>,
}

fn canon_css(text: &str, theme: &TailwindTheme) -> String {
    let mut entries = Vec::new();
    canon_walk(&split_css_nodes(text), "", &[], theme, &mut entries);
    let mut merged: Vec<CanonEntry> = Vec::new();
    for e in entries {
        if let Some(last) = merged.last_mut()
            && last.sel == e.sel
            && last.ats.join(">") == e.ats.join(">")
        {
            last.decls.extend(e.decls);
            continue;
        }
        merged.push(e);
    }
    let lines: Vec<String> = merged
        .iter()
        .map(|e| {
            let mut line = e.ats.join(" > ");
            if !line.is_empty() {
                line.push_str(" :: ");
            }
            format!("{line}{} {{{}}}", e.sel, e.decls.join("; "))
        })
        .collect();
    lines.join("\n")
}

fn canon_walk(
    nodes: &[CssNode<'_>],
    parent: &str,
    ats: &[String],
    theme: &TailwindTheme,
    out: &mut Vec<CanonEntry>,
) {
    let mut decls: Vec<String> = Vec::new();
    let flush = |decls: &mut Vec<String>, out: &mut Vec<CanonEntry>| {
        if !decls.is_empty() && !parent.is_empty() {
            out.push(CanonEntry {
                ats: ats.to_vec(),
                sel: parent.to_string(),
                decls: std::mem::take(decls),
            });
        }
        decls.clear();
    };
    for n in nodes {
        if !n.block {
            if let Some((name, val)) = n.text.split_once(':') {
                decls.push(format!("{}: {}", name.trim(), canon_value(val, theme)));
            }
            continue;
        }
        flush(&mut decls, out);
        if n.prelude.starts_with('@') {
            let mut a = ats.to_vec();
            a.push(canon_at_rule(&n.prelude));
            canon_walk(&split_css_nodes(&n.body), parent, &a, theme, out);
            continue;
        }
        let mut sels = Vec::new();
        for s in top_level_split(&n.prelude, b',') {
            let s = s.trim();
            if parent.is_empty() {
                sels.push(s.to_string());
            } else if s.contains('&') {
                sels.push(s.replace('&', parent));
            } else {
                sels.push(format!("{parent} {s}"));
            }
        }
        canon_walk(&split_css_nodes(&n.body), &sels.join(", "), ats, theme, out);
    }
    flush(&mut decls, out);
}

fn canon_value(v: &str, theme: &TailwindTheme) -> String {
    let v = v.split_whitespace().collect::<Vec<_>>().join(" ");
    let v = CANON_VAR_RE.replace_all(&v, |m: &regex::Captures<'_>| {
        utility_theme_var(theme, &m[1]).unwrap_or_else(|| m[0].to_string())
    });
    let v = CANON_CALC_RE.replace_all(&v, |p: &regex::Captures<'_>| {
        format!("{}rem", format_num(pf(&p[1]) * pf(&p[2])))
    });
    let v = CANON_SPACE_RE.replace_all(&v, "$1").into_owned();
    if v == "0rem" { "0".into() } else { v }
}

fn canon_at_rule(p: &str) -> String {
    let p = p.split_whitespace().collect::<Vec<_>>().join(" ");
    CANON_MIN_WIDTH_RE
        .replace_all(&p, "(min-width: $1)")
        .into_owned()
}

#[test]
fn builtin_utilities_match_tailwind() {
    let golden = testdata("tailwind_builtin_golden.json");
    let mut g = TailwindGenerator::new();
    let classes = golden["classes"].as_object().unwrap();
    let mut keys: Vec<&String> = classes.keys().collect();
    keys.sort();
    let mut checked = 0;
    let mut fails = Vec::new();
    for cls in keys {
        if BUILTIN_KNOWN_DIFFERENCES.contains(&cls.as_str()) {
            continue;
        }
        let want = classes[cls].as_str().unwrap();
        let got = g.generate([cls]);
        let (w, k) = builtin_canon(want, &got, &g.theme);
        checked += 1;
        if w != k {
            fails.push(format!("{cls}\n  tailwind: {w}\n  krate:    {k}"));
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
    assert!(checked >= 800, "only {checked} golden classes checked");
    for (name, want) in golden["properties"].as_object().unwrap() {
        let p = TW_PROPERTY_BY_NAME
            .get(name)
            .unwrap_or_else(|| panic!("@property {name}: Tailwind registers it, Krate does not"));
        let syntax = if p.syntax.is_empty() { "*" } else { &p.syntax };
        assert_eq!(
            syntax,
            want["syntax"].as_str().unwrap(),
            "@property {name} syntax"
        );
        match want["initial"].as_str() {
            None => assert!(!p.has_init, "@property {name}: Tailwind has no initial"),
            Some(i) => assert!(
                p.has_init && p.initial == i,
                "@property {name}: initial {:?}, want {i:?}",
                p.initial
            ),
        }
    }
}

#[test]
fn builtin_known_differences_still_differ() {
    let golden = testdata("tailwind_builtin_golden.json");
    let mut g = TailwindGenerator::new();
    for cls in BUILTIN_KNOWN_DIFFERENCES {
        let want = golden["classes"][*cls]
            .as_str()
            .unwrap_or_else(|| panic!("{cls} is not in the golden file"));
        let got = g.generate([*cls]);
        let (w, k) = builtin_canon(want, &got, &g.theme);
        assert_ne!(w, k, "{cls} now matches Tailwind");
    }
}

#[test]
fn custom_utility_matches_tailwind() {
    let golden = testdata("tailwind_utility_golden.json");
    let mut checked = 0;
    let mut fails = Vec::new();
    for c in golden["cases"].as_array().unwrap() {
        let mut d = TailwindDirectives::new(&ps(&temp_dir()));
        d.add(c["css"].as_str().unwrap(), "");
        let mut g = TailwindGenerator::new();
        d.apply_to(&mut g.theme);
        let classes = c["classes"].as_object().unwrap();
        let mut keys: Vec<&String> = classes.keys().collect();
        keys.sort();
        for cls in keys {
            let want = canon_css(classes[cls].as_str().unwrap(), &g.theme);
            let out = g.generate([cls]);
            let got = canon_css(&out, &g.theme);
            checked += 1;
            if want != got {
                fails.push(format!(
                    "{}: {cls}\n  tailwind: {want}\n  krate:    {got}",
                    c["name"].as_str().unwrap()
                ));
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
    assert!(checked >= 200, "only {checked} golden classes checked");
}

#[test]
fn shared_theme_has_independent_apply_stacks() {
    let mut theme = TailwindTheme::default();
    theme
        .custom_utilities
        .insert("outer".into(), "@apply inner; color:red;".into());
    theme
        .custom_utilities
        .insert("inner".into(), "@apply outer; display:block;".into());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let css = custom::custom_utility("outer", false, &theme).unwrap();
                assert!(css.contains("red") && css.contains("block"), "{css}");
            });
        }
    });
}
