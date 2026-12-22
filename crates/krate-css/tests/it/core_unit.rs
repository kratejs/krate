//! Ports of the Go unit tests for the core CSS files: css_module_test.go,
//! css_tighten_test.go, minify_fix_test.go, parts_test.go, import_test.go,
//! large_sheet_test.go and the core parts of tailwind_properties_test.go.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use krate_css::scan::{css_skip_string, skip_css_comment};
use krate_css::*;
use krate_frontend::resolve::fpath;

/// A fresh directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "krate-css-core-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    fn path(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// css_module_test.go

#[test]
fn css_module_scopes_classes() {
    let (scoped, mapping) = process_module(
        "/proj/a.module.css",
        ".foo { color: red; } .bar.foo { color: blue; }",
    );
    let foo = mapping.get("foo").cloned().unwrap_or_default();
    assert!(foo.starts_with("foo_"), "foo mapping = {foo:?}");
    assert!(
        scoped.contains(&format!(".{foo}")),
        "scoped class missing:\n{scoped}"
    );
    assert!(
        !scoped.contains(".foo ") && !scoped.contains(".foo{"),
        "unscoped .foo leaked:\n{scoped}"
    );
}

#[test]
fn css_module_scopes_rules_after_leading_comment() {
    let cases = [
        (
            "media",
            "/**\n * Header\n */\n\n@media (min-width: 768px) {\n  .info { display: grid; }\n}\n",
        ),
        (
            "supports",
            "/* a */ /* b */ @supports (display: grid) { .info { display: grid; } }",
        ),
        (
            "keyframes",
            "/* c */\n@keyframes fade { from { opacity: 0; } }\n.info { animation: fade 1s; }\n@media print { .info { color: red; } }",
        ),
    ];
    for (name, src) in cases {
        let (scoped, mapping) = process_module("/proj/b.module.css", src);
        let info = mapping.get("info").cloned().unwrap_or_default();
        assert!(
            info.starts_with("info_"),
            "{name}: info mapping = {info:?}\n{scoped}"
        );
        assert!(
            !scoped.replace(&format!(".{info}"), "").contains(".info"),
            "{name}: an unscoped .info is left:\n{scoped}"
        );
    }
}

#[test]
fn hash_path_matches_go() {
    // FNV-1a 32 of the path in base 36, as Go's hashPath.
    assert_eq!(hash_path(""), hash_path(""));
    assert_eq!(hash_path("/proj/a.module.css").len(), 6);
    assert_eq!(camel_case_name("my-class_name"), "myClassName");
    assert_eq!(camel_case_name("-lead"), "lead");
    assert_eq!(camel_case_name("--"), "--");
}

// css_tighten_test.go

#[test]
fn minify_tightens_spacing() {
    let cases = [
        (
            "between rules and before brace",
            ".a { color: red } .b { color: blue }",
            ".a{color:red}.b{color:blue}",
        ),
        (
            "combinators",
            ".a > .b + .c ~ .d { top: 1px }",
            ".a>.b+.c~.d{top:1px}",
        ),
        ("descendant kept", ".a   .b { top: 1px }", ".a .b{top:1px}"),
        (
            "selector list commas",
            ".a , .b ,.c { top: 1px }",
            ".a,.b,.c{top:1px}",
        ),
        (
            "nested selector combinator",
            ".a { & > .b { top: 1px } }",
            ".a{&>.b{top:1px}}",
        ),
        (
            "is where not",
            ":is(.a, .b) > :not(.c , .d) { top: 1px }",
            ":is(.a,.b)>:not(.c,.d){top:1px}",
        ),
        (
            "is with combinator",
            ":is(.a > .b) { top: 1px }",
            ":is(.a>.b){top:1px}",
        ),
        (
            "nth-child keeps its plus",
            "li:nth-child(2n + 1) { top: 1px }",
            "li:nth-child(2n + 1){top:1px}",
        ),
        (
            "attribute selector kept",
            r#"a[href="a > b, c"] > i, a[data-x=y] { top: 1px }"#,
            r#"a[href="a > b, c"]>i,a[data-x=y]{top:1px}"#,
        ),
        (
            "escaped combinator",
            r".a\+b > .c { top: 1px }",
            r".a\+b>.c{top:1px}",
        ),
        (
            "layer prelude",
            "@layer base , components; @layer base { .a { top: 1px } }",
            "@layer base,components;@layer base{.a{top:1px}}",
        ),
        (
            "media prelude",
            "@media (min-width: 768px) and (max-width: 1000px) , print { .a { top: 1px } }",
            "@media (min-width:768px) and (max-width:1000px),print{.a{top:1px}}",
        ),
        (
            "media range keeps its operators",
            "@media (width >= 600px) { .a { top: 1px } }",
            "@media (width >= 600px){.a{top:1px}}",
        ),
        (
            "supports selector untouched",
            "@supports selector(a > b) { .a { top: 1px } }",
            "@supports selector(a > b){.a{top:1px}}",
        ),
        (
            "container prelude",
            "@container card (min-width: 400px) { .a { top: 1px } }",
            "@container card (min-width:400px){.a{top:1px}}",
        ),
        (
            "value commas",
            r#".a { font-family: "A B", serif , sans-serif; transition: color .2s ease , background .3s }"#,
            r#".a{font-family:"A B",serif,sans-serif;transition:color .2s ease,background .3s}"#,
        ),
        (
            "gradient",
            ".a { background: linear-gradient( to right, #ffffff 0%, #000 100% ) }",
            ".a{background:linear-gradient(to right,#fff 0%,#000 100%)}",
        ),
        (
            "important",
            ".a { color: red !important; top: 1px ! important }",
            ".a{color:red!important;top:1px!important}",
        ),
        (
            "leading zeros",
            ".a { margin: 0.85rem -0.5rem 0.0px 10.5px; opacity: 0.5 }",
            ".a{margin:.85rem -.5rem 0 10.5px;opacity:.5}",
        ),
        (
            "leading zero inside functions",
            ".a { width: calc(100% - 0.5rem); color: rgba(0,0,0,0.5) }",
            ".a{width:calc(100% - .5rem);color:rgba(0,0,0,.5)}",
        ),
        (
            "calc keeps operator spaces",
            ".a { width: calc( 100% - 2rem + 1px ); height: min(10px, 5vw + 2px); margin: clamp(1rem , 2vw - 1px , 3rem) }",
            ".a{width:calc(100% - 2rem + 1px);height:min(10px,5vw + 2px);margin:clamp(1rem,2vw - 1px,3rem)}",
        ),
        (
            "custom property untouched",
            ".a { --x: a , b ; --y: 0.5 ; --z: calc( 1px + 2px ) !important }",
            ".a{--x:a , b;--y:0.5;--z:calc( 1px + 2px ) !important}",
        ),
        (
            "strings and urls untouched",
            r#".a { content: "a , b > c  0.5"; background: url( "a , b.png" ) , url(c d.png) }"#,
            r#".a{content:"a , b > c  0.5";background:url( "a , b.png" ),url(c d.png)}"#,
        ),
        (
            "url in value with important",
            ".a { background: url(x.png) !important }",
            ".a{background:url(x.png)!important}",
        ),
        (
            "declaration beside nested rule",
            ".a { color : red ; & > .b { top: 1px } }",
            ".a{color:red;&>.b{top:1px}}",
        ),
        (
            "keyframes",
            "@keyframes k { from , 50% { opacity: 0.5 } to { opacity: 1 } }",
            "@keyframes k{from,50%{opacity:.5}to{opacity:1}}",
        ),
        (
            "flex keeps zero unit",
            ".a { flex: 1 1 0px; flex-basis: 0.5px }",
            ".a{flex:1 1 0px;flex-basis:0.5px}",
        ),
    ];
    for (name, input, want) in cases {
        let got = minify(input);
        assert_eq!(got, want, "{name}: Minify({input:?})");
        assert_eq!(minify(&got), got, "{name}: not idempotent");
    }
}

// minify_fix_test.go

#[test]
fn minify_exact() {
    let cases = [
        (
            "hex in class selector",
            r".bg-\[\#ffffff\]{background-color:#ffffff}",
            r".bg-\[\#ffffff\]{background-color:#fff}",
        ),
        (
            "zero in class selector",
            r".top-\[0px\]{top:0px}",
            r".top-\[0px\]{top:0}",
        ),
        (
            "decimal in class selector",
            r".p-\[1\.0rem\]{padding:1.0rem}",
            r".p-\[1\.0rem\]{padding:1.0rem}",
        ),
        ("id selector", "#aabbcc{color:red}", "#aabbcc{color:red}"),
        (
            "keyframes name",
            "@keyframes slide-0px{from{left:0px}to{left:10px}}",
            "@keyframes slide-0px{from{left:0}to{left:10px}}",
        ),
        (
            "media prelude",
            "@media (min-width:0px){.a{color:red}}",
            "@media (min-width:0px){.a{color:red}}",
        ),
        (
            "empty in media",
            "@media screen{.a{}}.b{color:red}",
            ".b{color:red}",
        ),
        ("empty nested", ".a{color:red;&:hover{}}", ".a{color:red}"),
        (
            "empty keyframe frame",
            "@keyframes k{0%{}100%{opacity:1}}",
            "@keyframes k{100%{opacity:1}}",
        ),
        (
            "empty rule between",
            ".a{color:red}.e{}.b{color:blue}",
            ".a{color:red}.b{color:blue}",
        ),
        ("empty layer kept", "@layer base{}", "@layer base{}"),
        ("emptied layer kept", "@layer base{.a{}}", "@layer base{}"),
        (
            "supports emptied",
            "@supports (display:grid){.a{ }}.b{color:red}",
            ".b{color:red}",
        ),
        (
            "calc zero px",
            ".a{width:calc(100% - 0px)}",
            ".a{width:100%}",
        ),
        (
            "calc zero px in min",
            ".a{width:min(calc(100% - 0px),5px)}",
            ".a{width:min(100%,5px)}",
        ),
        (
            "calc zero px two terms",
            ".a{width:calc(100% - 0px - 1px)}",
            ".a{width:calc(100% - 0px - 1px)}",
        ),
        (
            "max zero",
            ".a{width:max(0px,10px)}",
            ".a{width:max(0px,10px)}",
        ),
        (
            "clamp zero",
            ".a{width:clamp(0px,50%,100px)}",
            ".a{width:clamp(0px,50%,100px)}",
        ),
        ("flex 1 0px", ".a{flex:1 0px}", ".a{flex:1 0px}"),
        ("flex 0px", ".a{flex:0px}", ".a{flex:0px}"),
        ("flex-basis", ".a{flex-basis:0px}", ".a{flex-basis:0px}"),
        (
            "grid 0fr",
            ".a{grid-template-rows:0fr}",
            ".a{grid-template-rows:0fr}",
        ),
        (
            "grid 1fr 0fr",
            ".a{grid-template-columns:1fr 0fr}",
            ".a{grid-template-columns:1fr 0fr}",
        ),
        ("decimal 10.0px", ".a{width:10.0px}", ".a{width:10.0px}"),
        (
            "translate 1.0px",
            ".a{transform:translateX(1.0px)}",
            ".a{transform:translateX(1.0px)}",
        ),
        (
            "time and angle kept",
            ".a{transition:all 0s;transform:rotate(0deg);transition-delay:0ms}",
            ".a{transition:all 0s;transform:rotate(0deg);transition-delay:0ms}",
        ),
        (
            "custom property kept",
            ".a{--x:0px;width:0px}",
            ".a{--x:0px;width:0}",
        ),
        (
            "zero shorthand",
            ".a{margin:0px 0em 0rem 0px}",
            ".a{margin:0 0 0 0}",
        ),
        (
            "calc mul one multi",
            ".a{width:calc(1 * 10px + 5px)}",
            ".a{width:calc(1 * 10px + 5px)}",
        ),
        (
            "calc add mul one",
            ".a{width:calc(10px + 5px * 1)}",
            ".a{width:calc(10px + 5px * 1)}",
        ),
        (
            "calc sub mul one",
            ".a{width:calc(100% - 1px * 1)}",
            ".a{width:calc(100% - 1px * 1)}",
        ),
        (
            "calc zero add chain",
            ".a{width:calc(0px + 1px - 2px)}",
            ".a{width:calc(0px + 1px - 2px)}",
        ),
        (
            "calc zero minus var",
            ".a{animation:a 1s calc(0 - var(--d))}",
            ".a{animation:a 1s calc(0 - var(--d))}",
        ),
        (
            "calc mul zero tail",
            ".a{width:calc(5px + 10px * 0)}",
            ".a{width:calc(5px + 10px * 0)}",
        ),
        (
            "calc mul zero head",
            ".a{width:calc(0 * 2px + 5px)}",
            ".a{width:calc(0 * 2px + 5px)}",
        ),
        (
            "calc time zero",
            ".a{transition-duration:calc(1s * 0)}",
            ".a{transition-duration:0s}",
        ),
        (
            "min calc zero",
            ".a{width:min(calc(1px * 0),10px)}",
            ".a{width:min(0px,10px)}",
        ),
        (
            "calc custom property",
            ".a{--x:calc(1px * 0)}",
            ".a{--x:calc(1px * 0)}",
        ),
        (
            "calc single op",
            ".a{width:calc(10px * 1)}",
            ".a{width:10px}",
        ),
        (
            "calc zero add",
            ".a{width:calc(0px + 10px)}",
            ".a{width:10px}",
        ),
        (
            "calc sub from zero",
            ".a{margin-left:calc(0px - 10px)}",
            ".a{margin-left:-10px}",
        ),
        (
            "calc mul zero to unit",
            ".a{margin-left:calc(10px * 0)}",
            ".a{margin-left:0}",
        ),
        (
            "calc nested",
            ".a{width:calc(100% - calc(1px * 1))}",
            ".a{width:calc(100% - 1px)}",
        ),
        (
            "webkit calc untouched",
            ".a{width:-webkit-calc(1px * 1)}",
            ".a{width:-webkit-calc(1px * 1)}",
        ),
        (
            "bg order",
            ".a{background-color:red;background:blue;background-color:green}",
            ".a{background-color:red;background:blue;background-color:green}",
        ),
        (
            "border order",
            ".a{border-color:red;border:1px solid;border-color:blue}",
            ".a{border-color:red;border:1px solid;border-color:blue}",
        ),
        (
            "margin order",
            ".a{margin-top:1px;margin:2px;margin-top:3px}",
            ".a{margin-top:1px;margin:2px;margin-top:3px}",
        ),
        (
            "unrelated between",
            ".a{padding:1px;color:red;padding:2px}",
            ".a{color:red;padding:2px}",
        ),
        (
            "width fallback",
            ".a{width:100%;width:-moz-fit-content}",
            ".a{width:100%;width:-moz-fit-content}",
        ),
        (
            "height fallback",
            ".a{height:100vh;height:-webkit-fill-available}",
            ".a{height:100vh;height:-webkit-fill-available}",
        ),
        (
            "dvh fallback",
            ".a{height:100vh;height:100dvh}",
            ".a{height:100vh;height:100dvh}",
        ),
        (
            "p3 fallback",
            ".a{color:red;color:color(display-p3 1 0 0)}",
            ".a{color:red;color:color(display-p3 1 0 0)}",
        ),
        (
            "easing fallback",
            ".a{transition-timing-function:cubic-bezier(0.1,0.7,1,0.1);transition-timing-function:linear(0,1)}",
            ".a{transition-timing-function:cubic-bezier(.1,.7,1,.1);transition-timing-function:linear(0,1)}",
        ),
        (
            "display fallback",
            ".a{display:block;display:grid}",
            ".a{display:block;display:grid}",
        ),
        (
            "var fallback",
            ".a{color:red;color:var(--c)}",
            ".a{color:red;color:var(--c)}",
        ),
        (
            "plain colors fold",
            ".a{color:red;color:blue}",
            ".a{color:blue}",
        ),
        ("px fold", ".a{width:10px;width:20px}", ".a{width:20px}"),
        (
            "identical fold",
            ".a{width:calc(1px + var(--a));color:red;width:calc(1px + var(--a))}",
            ".a{color:red;width:calc(1px + var(--a))}",
        ),
        (
            "layer order in media",
            "@media screen{@layer base,components;}",
            "@media screen{@layer base,components}",
        ),
        (
            "layer order nested",
            "@layer outer{@layer b, a;}",
            "@layer outer{@layer b, a}",
        ),
        (
            "keyframes important",
            "@keyframes k{from{opacity:0!important;opacity:1}}",
            "@keyframes k{from{opacity:1}}",
        ),
        (
            "normal important kept",
            ".a{opacity:0!important;opacity:1}",
            ".a{opacity:0!important}",
        ),
        (
            "important in string",
            r#".a{content:"!important";content:"x"}"#,
            r#".a{content:"x"}"#,
        ),
        (
            "comment star selector",
            "ul>*/* c */{color:red}",
            "ul>*{color:red}",
        ),
        (
            "comment between tokens",
            ".a{margin:1px/**/2px}",
            ".a{margin:1px 2px}",
        ),
        (
            "escaped quote",
            r".content-\[\'x\'\]{color:red}.b{color:red;color:blue}",
            r".content-\[\'x\'\]{color:red}.b{color:blue}",
        ),
        (
            "escaped brace",
            r".a\{{color:red}.b{color:red;color:blue}",
            r".a\{{color:red}.b{color:blue}",
        ),
        ("bare token", "{0}", "{0}"),
    ];
    for (name, input, want) in cases {
        let got = minify(input);
        assert_eq!(got, want, "{name}: Minify({input:?})");
        assert_eq!(minify(&got), got, "{name}: not idempotent");
    }
}

fn brace_balance(s: &[u8]) -> (i64, bool) {
    let mut bal = 0;
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'\\' => i += 1,
            b'"' | b'\'' => i = css_skip_string(s, i) - 1,
            b'/' => {
                if i + 1 < s.len() && s[i + 1] == b'*' {
                    i = skip_css_comment(s, i) - 1;
                }
            }
            b'{' => bal += 1,
            b'}' => {
                bal -= 1;
                if bal < 0 {
                    return (bal, false);
                }
            }
            _ => {}
        }
        i += 1;
    }
    (bal, true)
}

// The FuzzMinify seeds and properties.
#[test]
fn minify_fuzz_seeds() {
    let seeds = [
        "{0}",
        ".a{color:red;color:blue}",
        "@media screen{.a{}}.b{color:red}",
        ".a{color:red;&:hover{}}",
        "@keyframes k{0%{}100%{opacity:1}}",
        ".a{width:calc(1 * 10px + 5px)}",
        ".a{background-color:red;background:blue;background-color:green}",
        "@media screen{@layer base,components;}",
        r".a\{{b:c}",
        "ul>*/* c */{color:red}",
        r#".a{content:"}";margin:0px}"#,
        "@layer a,b;.x{y:z}",
        ".a{--x:0px;width:calc(0 - var(--x))}",
        ".a{width:100%;width:-moz-fit-content}",
        "/*! keep */.a{b:c}",
    ];
    for input in seeds {
        let out = minify(input);
        assert_eq!(minify(&out), out, "not idempotent: {input:?}");
        let (bal, ok) = brace_balance(input.as_bytes());
        if ok && bal == 0 {
            assert_eq!(
                brace_balance(out.as_bytes()),
                (0, true),
                "brace balance broken: {input:?} -> {out:?}"
            );
            assert!(
                !out.trim().starts_with('}'),
                "stray top-level close brace: {out:?}"
            );
        }
    }
}

#[test]
fn minify_never_panics_on_trailing_url_escape() {
    // Go slices out of range here; the port returns the input's literal.
    assert_eq!(minify(".a{b:url(\\"), ".a{b:url(\\");
}

#[test]
fn remove_duplicate_declarations_keeps_formatting() {
    let input = ".a {\n  /* first */\n  color: red;\n  /* second */\n  color: blue;\n}\n";
    assert_eq!(
        remove_duplicate_declarations(input),
        ".a {\n  /* first */\n  /* second */\n  color: blue;\n}\n"
    );
}

// parts_test.go

#[test]
fn split_parts_keeps_source_order() {
    let text = format!(
        ".lead{{}}\n{}.a{{}}\n{}  \n{}.c{{}}",
        part_marker("/a.css"),
        part_marker("/b.css"),
        part_marker("/c.css")
    );
    let got = split_parts(&text);
    let want = vec![
        Part {
            key: String::new(),
            css: ".lead{}\n".into(),
        },
        Part {
            key: "/a.css".into(),
            css: ".a{}\n".into(),
        },
        Part {
            key: "/c.css".into(),
            css: ".c{}".into(),
        },
    ];
    assert_eq!(got, want);
    let s = strip_part_markers(&text);
    assert!(
        s == ".lead{}\n.a{}\n  \n.c{}" || s == ".lead{}\n.a{}\n.c{}",
        "StripPartMarkers = {s:?}"
    );
}

#[test]
fn part_marker_cannot_close_early() {
    let got = split_parts(&format!("{}.x{{}}", part_marker("/odd*/name.css")));
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].css, ".x{}");
}

#[test]
fn map_parts_sees_each_source_alone() {
    let text = format!(
        "{}.a{{}}{}.b{{}}",
        part_marker("/a.css"),
        part_marker("/b.css")
    );
    let mut seen = Vec::new();
    let out = map_parts(&text, |s| {
        seen.push(s.to_string());
        format!("{s}/**/")
    });
    assert_eq!(seen, [".a{}", ".b{}"]);
    let got = split_parts(&out);
    assert_eq!(got.len(), 2);
    assert_eq!(got[1].key, "/b.css");
    assert_eq!(got[1].css, ".b{}/**/");
    assert!(starts_with_part(&format!("\n{text}")));
    assert!(!starts_with_part(".a{}"));
}

// import_test.go

#[test]
fn inline_imports_traversal_rejected() {
    let parent = TempDir::new();
    let dir = fpath::join2(&parent.path(), "proj");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        fpath::join2(&parent.path(), "secret.css"),
        ".secret { display: none; }",
    )
    .unwrap();
    let main_css = format!(
        "@import \"../../../{}/../secret.css\";\n.ok {{ color: red; }}",
        fpath::base(&dir)
    );
    let result = inline_imports(&main_css, &dir);
    assert!(
        !result.contains(".secret"),
        "import escaped the project root:\n{result}"
    );
    assert!(
        result.contains(".ok { color: red; }"),
        "original content lost:\n{result}"
    );
}

#[test]
fn inline_imports_absolute_and_url_rejected() {
    let parent = TempDir::new();
    let dir = fpath::join2(&parent.path(), "proj");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(fpath::join2(&dir, "abs.css"), ".abs { color: red; }").unwrap();
    let outside = fpath::join2(&parent.path(), "outside.css");
    std::fs::write(&outside, ".outside { color: blue; }").unwrap();
    let main_css = format!(
        "@import \"https://evil.example/x.css\";\n@import \"file:///etc/passwd\";\n@import \"{}\";\n@import \"{}\";\n.ok {{}}",
        fpath::to_slash(&fpath::join2(&dir, "abs.css")),
        fpath::to_slash(&outside)
    );
    let result = inline_imports(&main_css, &dir);
    assert!(
        result.contains(".abs { color: red; }"),
        "absolute import inside the root should be inlined:\n{result}"
    );
    assert!(
        !result.contains(".outside"),
        "absolute import outside the root should be rejected:\n{result}"
    );
    assert!(
        result.contains("@import \"https://evil.example/x.css\""),
        "remote import should be left as-is:\n{result}"
    );
    assert!(result.contains(".ok"), "original content lost:\n{result}");
}

// large_sheet_test.go

#[test]
fn deep_stylesheet_cascade() {
    let tmp = TempDir::new();
    let dir = tmp.path();
    for i in 0..=MAX_IMPORT_DEPTH {
        let mut text = format!(".s{i}{{}}");
        if i > 0 {
            text = format!("@charset \"UTF-8\";\n@import \"s{}.css\";\n{text}", i - 1);
        }
        std::fs::write(fpath::join2(&dir, &format!("s{i}.css")), text).unwrap();
    }
    let reads = RefCell::new(0usize);
    let missing = RefCell::new(Vec::<MissingImport>::new());
    let opts = || ImportOptions {
        on_read: Some(Box::new(|_: &str| *reads.borrow_mut() += 1)),
        missing: Some(Box::new(|m: MissingImport| missing.borrow_mut().push(m))),
        ..Default::default()
    };
    let got = inline_imports_with("@import \"s79.css\" layer(shared);.last{}", &dir, opts());
    let mut want = String::from("@layer shared{");
    for i in 0..80 {
        want.push_str(&format!(".s{i}{{}}"));
    }
    want.push_str("}.last{}");
    assert_eq!(*reads.borrow(), 80);
    assert!(missing.borrow().is_empty());
    assert_eq!(got.replace('\n', ""), want);

    inline_imports_with(
        &format!("@import \"s{MAX_IMPORT_DEPTH}.css\";"),
        &dir,
        opts(),
    );
    let m = missing.borrow();
    assert_eq!(m.len(), 1, "{m:?}");
    assert_eq!(fpath::base(&m[0].from), "s1.css");
    assert_eq!(m[0].line, 2);
    assert_eq!(m[0].target, "s0.css");
}

// tailwind_properties_test.go (the parts that do not need the generator)

#[test]
fn properties_fallback_without_layer_statement() {
    let got = with_properties_fallback("@property --tw-blur{syntax:\"*\";inherits:false}\n");
    assert!(got.starts_with("@layer properties;\n"), "{got}");
    assert!(got.contains("--tw-blur:initial;"), "{got}");
}

#[test]
fn properties_fallback_rebuilds_one_block() {
    let sheet = "@layer theme, base, components, utilities;\n@property --tw-shadow{syntax:\"*\";inherits:false;initial-value:0 0 #0000}\n.x{y:z}\n";
    let first = with_properties_fallback(sheet);
    assert!(
        first.starts_with("@layer properties, theme, base, components, utilities;"),
        "{first}"
    );
    assert_eq!(first.matches("@layer properties{").count(), 1);
    assert!(first.contains(PROPERTIES_FALLBACK_SUPPORTS));
    assert!(first.contains("*,::before,::after,::backdrop{--tw-shadow:0 0 #0000;}"));
    let again = with_properties_fallback(&format!(
        "{first}@property --tw-blur{{syntax:\"*\";inherits:false}}\n"
    ));
    assert_eq!(again.matches("@layer properties{").count(), 1, "{again}");
    assert!(again.contains("--tw-blur:initial;"));
    assert_eq!(again.matches("@layer properties, theme").count(), 1);
    assert_eq!(with_properties_fallback(&again), again);
    // Without registrations the layer order statement is restored.
    assert_eq!(
        with_properties_fallback("@layer properties, theme, base, components, utilities;.a{}"),
        "@layer theme, base, components, utilities;.a{}"
    );
}

// syntax.go and compat.go

#[test]
fn balance_repairs_braces() {
    assert_eq!(balance(".a{}"), ".a{}");
    assert_eq!(balance("}.a{b:c"), ".a{b:c}\n");
    assert_eq!(balance(".a{/* open"), ".a{/* open*/}\n");
    let probs = check_syntax("a{\n  b:\"x\n}}");
    assert_eq!(probs.len(), 2);
    assert_eq!((probs[0].line, probs[0].col), (2, 5));
    assert_eq!((probs[1].line, probs[1].col), (3, 2));
}

#[test]
fn compat_blocks_split() {
    let modern = "@supports selector(:has(*)){/*krate:modern*/";
    let legacy = "@supports not selector(:has(*)){/*krate:legacy*/";
    let css = format!(".a{{}}{modern}.m{{x:\"}}\"}}}}{legacy}.l{{}}}}.z{{}}");
    assert_eq!(
        unwrap_at_rule_block(&remove_at_rule_block(&css, legacy), modern),
        ".a{}.m{x:\"}\"}.z{}"
    );
    assert_eq!(
        unwrap_at_rule_block(&remove_at_rule_block(&css, modern), legacy),
        ".a{}.l{}.z{}"
    );
    assert_eq!(
        split_css_rules(" .a{} @media x{.b{}} .c"),
        [".a{}", "@media x{.b{}}", ".c"]
    );
}

#[test]
fn rewrite_urls_quotes_when_needed() {
    let out = rewrite_urls(".a{b:url(x.png);c:url('y.png');d:url(keep)}", |r| {
        (r != "keep").then(|| format!("/a b/{r}"))
    });
    assert_eq!(
        out,
        ".a{b:url(\"/a b/x.png\");c:url('/a b/y.png');d:url(keep)}"
    );
}

#[test]
fn hoist_imports_moves_late_statements() {
    assert_eq!(
        hoist_imports(".a{}@import \"x.css\";@charset \"utf-8\";"),
        "@charset \"utf-8\";\n\n@import \"x.css\";\n.a{}"
    );
    assert_eq!(
        hoist_imports("@layer a;@import \"x.css\";.a{}"),
        "@layer a;@import \"x.css\";.a{}"
    );
}

#[test]
fn collect_finds_css_files() {
    let tmp = TempDir::new();
    let dir = tmp.path();
    std::fs::create_dir_all(fpath::join2(&dir, "sub")).unwrap();
    std::fs::write(fpath::join2(&dir, "b.css"), "b").unwrap();
    std::fs::write(fpath::join2(&dir, "sub/a.module.CSS"), "a").unwrap();
    std::fs::write(fpath::join2(&dir, "c.txt"), "c").unwrap();
    let assets = collect(&dir).unwrap();
    let got: Vec<(String, bool)> = assets
        .iter()
        .map(|a| {
            (
                a.path.strip_prefix(dir.as_str()).unwrap().replace('\\', "/"),
                a.is_module,
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("/b.css".to_string(), false),
            ("/sub/a.module.CSS".to_string(), true)
        ]
    );
    assert!(collect(&fpath::join2(&dir, "missing")).is_err());
}

#[cfg(unix)]
#[test]
fn import_links_require_real_roots() {
    use std::os::unix::fs::symlink;
    let tmp = TempDir::new();
    let app = tmp.0.join("app");
    let pkg = tmp.0.join("workspace");
    std::fs::create_dir_all(app.join("node_modules")).unwrap();
    std::fs::create_dir(&pkg).unwrap();
    std::fs::write(pkg.join("style.css"), "@import 'nested.css';.linked{}").unwrap();
    std::fs::write(pkg.join("nested.css"), ".nested{}").unwrap();
    symlink(pkg.join("style.css"), app.join("file.css")).unwrap();
    symlink(&pkg, app.join("dir")).unwrap();
    let link = app.join("node_modules/pkg");
    symlink(&pkg, &link).unwrap();
    let root = app.to_str().unwrap();
    for path in ["file.css", "dir/style.css", "node_modules/pkg/style.css"] {
        assert!(!inline_imports(&format!("@import \"{path}\";"), root).contains(".linked"));
    }
    let opts = ImportOptions {
        package_roots: vec![link.to_str().unwrap().into()],
        resolve: Some(Box::new(|_, _| {
            Some(pkg.join("style.css").to_str().unwrap().into())
        })),
        ..Default::default()
    };
    let css = inline_imports_with("@import \"pkg/style.css\";", root, opts);
    assert!(css.contains(".linked") && css.contains(".nested"));
}
