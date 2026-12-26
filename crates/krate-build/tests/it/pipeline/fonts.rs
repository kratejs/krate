//! The `fonts` config: preload links and `font-display`.

use super::*;
use krate_build::BuildReport;

fn build_with(root: &Path, set: impl FnOnce(&mut krate_config::Config)) -> BuildReport {
    link_runtime(root);
    let mut cfg = config(root);
    set(&mut cfg);
    Builder::for_project(root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics))
}

fn preloads(root: &Path, page: &str) -> Vec<String> {
    let html = read(root, &format!("dist/{page}"));
    let head = &html[..html.find("</head>").unwrap()];
    head.split("<link ")
        .skip(1)
        .map(|tag| &tag[..tag.find('>').unwrap()])
        .filter(|tag| tag.contains("rel=\"preload\"") && tag.contains("as=\"font\""))
        .map(|tag| {
            assert!(tag.contains(" crossorigin"), "{tag}");
            let href = tag.split("href=\"").nth(1).unwrap();
            href[..href.find('"').unwrap()].to_owned()
        })
        .collect()
}

/// A theme package with a sans and a monospace font next to its stylesheet,
/// and a page with and one without code.
fn themed() -> Option<tempfile::TempDir> {
    if !runtime_built() {
        require_e2e();
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let theme = "node_modules/font-theme";
    write(
        root,
        &format!("{theme}/package.json"),
        r#"{"name":"font-theme","exports":{"./theme.css":"./src/theme.css"}}"#,
    );
    write(
        root,
        &format!("{theme}/src/theme.css"),
        ":root{--font-sans:'Theme Sans',sans-serif;--font-code:'Theme Fixed',monospace}
@font-face{font-family:'Theme Sans';src:url('./fonts/sans.woff2') format('woff2')}
@font-face{font-family:'Theme Fixed';src:url('./fonts/fixed.woff2') format('woff2');font-display:block}
body{font-family:var(--font-sans)}pre{font-family:var(--font-code)}",
    );
    write(root, &format!("{theme}/src/fonts/sans.woff2"), "sans bytes");
    write(
        root,
        &format!("{theme}/src/fonts/fixed.woff2"),
        "fixed bytes",
    );
    write(
        root,
        "src/pages/_layout.tsx",
        "import 'font-theme/theme.css';\nexport default function L(p) { return <div>{p.children}</div>; }\n",
    );
    write(
        root,
        "src/pages/index.tsx",
        "export default function P() { return <main><p>plain</p></main>; }\n",
    );
    write(
        root,
        "src/pages/code.tsx",
        "export default function P() { return <main><pre>x</pre></main>; }\n",
    );
    Some(dir)
}

#[test]
fn pages_preload_the_fonts_they_show() {
    let Some(dir) = themed() else { return };
    let root = dir.path();
    write(
        root,
        "src/pages/live.tsx",
        "export const dynamic = 'force-dynamic';\nexport default async function P() { return <main><p>{new Date().getTime()}</p></main>; }\n",
    );
    build_with(root, |cfg| cfg.base_path = "/docs".into());
    let plain = preloads(root, "index.html");
    assert_eq!(plain.len(), 1, "{plain:?}");
    assert!(plain[0].starts_with("/docs/assets/sans-"), "{plain:?}");
    let code = preloads(root, "code/index.html");
    assert_eq!(code.len(), 2, "{code:?}");
    assert!(code[1].starts_with("/docs/assets/fixed-"), "{code:?}");
    // The shell of a page rendered per request.
    assert_eq!(preloads(root, "live/index.html"), plain);
    // The links name the files the stylesheet does.
    let html = read(root, "dist/code/index.html");
    let sheet = html.split("href=\"/docs/").find(|s| s.contains(".css\""));
    let sheet = sheet.unwrap().split('"').next().unwrap();
    let css = read(root, &format!("dist/{sheet}"));
    for (url, bytes) in code.iter().zip(["sans bytes", "fixed bytes"]) {
        assert!(css.contains(url.as_str()), "{url}\n{css}");
        let file = url.strip_prefix("/docs/").unwrap();
        assert_eq!(read(root, &format!("dist/{file}")), bytes);
    }
    assert_eq!(css.matches("font-display:swap").count(), 1, "{css}");
    assert_eq!(css.matches("font-display:block").count(), 1, "{css}");
}

#[test]
fn the_config_limits_and_turns_off_preloads() {
    let Some(dir) = themed() else { return };
    let root = dir.path();
    build_with(root, |cfg| {
        cfg.fonts.preload_limit = 1;
        cfg.fonts.display = "off".into();
    });
    assert_eq!(preloads(root, "code/index.html").len(), 1);
    let css: String = snapshot(&root.join("dist"))
        .into_iter()
        .filter(|(f, _)| f.ends_with(".css"))
        .map(|(_, bytes)| String::from_utf8(bytes).unwrap())
        .collect();
    assert!(!css.contains("font-display:swap"), "{css}");
    build_with(root, |cfg| cfg.fonts.preload = Some(false));
    assert!(preloads(root, "code/index.html").is_empty());
}

#[test]
fn a_font_the_page_preloads_itself_or_nobody_serves_is_left_out() {
    let Some(dir) = themed() else { return };
    let root = dir.path();
    write(
        root,
        "src/pages/index.tsx",
        "import '../own.css';
export default function P() { return <><Head><link rel=\"preload\" href=\"/fonts/own.woff2\" as=\"font\" type=\"font/woff2\" crossorigin=\"anonymous\" /></Head><p>plain</p></>; }\n",
    );
    write(
        root,
        "src/own.css",
        "@font-face{font-family:Own;src:url(/fonts/own.woff2)}@font-face{font-family:Gone;src:url(/fonts/gone.woff2)}@font-face{font-family:Quiet;/* no-preload */src:url(/fonts/quiet.woff2)}",
    );
    write(root, "public/fonts/own.woff2", "own bytes");
    let report = build_with(root, |cfg| cfg.base_path = "/docs".into());
    let found = preloads(root, "index.html");
    let own = found.iter().filter(|u| *u == "/docs/fonts/own.woff2");
    assert_eq!(own.count(), 1, "{found:?}");
    assert_eq!(found.len(), 2, "{found:?}");
    let warnings: Vec<String> = (report.diagnostics.iter())
        .map(|d| d.message.clone())
        .filter(|m| m.contains("@font-face"))
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("/fonts/gone.woff2"), "{warnings:?}");
}

/// An island's server markup counts as the page's.
#[test]
fn code_an_island_renders_preloads_the_monospace_font() {
    let Some(dir) = themed() else { return };
    let root = dir.path();
    krate_diag::paths::link_dir(
        repo().join("examples/node_modules/preact"),
        root.join("node_modules/preact"),
    )
    .unwrap();
    write(
        root,
        "node_modules/ui-lib/package.json",
        r#"{"name":"ui-lib","main":"index.js","peerDependencies":{"react":"*"}}"#,
    );
    write(
        root,
        "node_modules/ui-lib/index.js",
        "import { jsx } from 'react/jsx-runtime'; export function Badge({label}) { return jsx('code', { children: label }); }",
    );
    write(
        root,
        "src/pages/index.tsx",
        "import { Badge } from 'ui-lib';\nexport default function P() { return <Badge label=\"x\" />; }\n",
    );
    build_with(root, |_| {});
    let html = read(root, "dist/index.html");
    assert!(html.contains("<code>x</code>"), "{html}");
    assert_eq!(preloads(root, "index.html").len(), 2, "{html}");
}
