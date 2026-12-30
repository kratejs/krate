use super::*;
use krate_build::BuildReport;

fn build(root: &Path) -> BuildReport {
    let mut cfg = config(root);
    cfg.react.islands.push("react-select".into());
    Builder::for_project(root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics))
}

fn warm_build(
    setup: impl FnOnce(&Path),
    edit: impl FnOnce(&Path, &BuildReport),
    hits: usize,
    verify: impl FnOnce(&Path, BuildReport),
) {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    link_runtime(root);
    write(
        root,
        "src/pages/control.tsx",
        "export default function Control(){return <p>control</p>}",
    );
    setup(root);
    let first = build(root);
    assert_eq!(first.app.cache_hits, 0);
    edit(root, &first);
    let warm = build(root);
    assert_eq!(warm.app.cache_hits, hits);
    assert!(read(root, "dist/control/index.html").contains("<p>control</p>"));
    verify(root, warm);
}

#[test]
fn inserted_route_keeps_cached_island_markup_distinct() {
    fn page(root: &Path, label: &str) {
        write(
            root,
            &format!("src/pages/{label}.tsx"),
            &format!(
                r#"
import {{ Badge }} from 'ui-lib';
export default function Page() {{ return <Badge label="{label}" />; }}"#
            ),
        );
    }
    warm_build(
        |root| {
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
                "import { jsx } from 'react/jsx-runtime'; export function Badge({label}) { return jsx('i', { children: label }); }",
            );
            page(root, "alpha");
            page(root, "charlie");
        },
        |root, _| page(root, "bravo"),
        3,
        |root, _| {
            for label in ["alpha", "bravo", "charlie"] {
                let html = read(root, &format!("dist/{label}/index.html"));
                assert!(html.contains(&format!("<i>{label}</i>")), "{html}");
            }
        },
    );
}

#[test]
fn cached_stylesheet_publishes_its_font() {
    warm_build(
        |root| {
            write(
                root,
                "src/pages/index.tsx",
                "import '../style.css'; export default function Page(){return <div onClick={() => {}}>text</div>}",
            );
            write(
                root,
                "src/style.css",
                "@font-face { font-family: demo; src: url('./demo.woff2'); }",
            );
            write(root, "src/demo.woff2", "font bytes");
        },
        |_, _| {},
        2,
        |root, report| {
            assert!(report.cache.unwrap().bundle_hits > 0);
            let dist = root.join("dist");
            let urls = root_relative_urls(&dist);
            let (_, font) = urls
                .iter()
                .find(|(_, url)| url.ends_with(".woff2"))
                .expect("font URL");
            assert_eq!(read(&dist, font.trim_start_matches('/')), "font bytes");
        },
    );
}

#[test]
fn cached_dynamic_island_keeps_its_runtime_imports() {
    warm_build(
        |root| {
            write(
                root,
                "src/Counter.tsx",
                r#"import {createSignal} from '@krate/runtime';
export function Counter({children}) { const [n,set] = createSignal(0); return <button onClick={()=>set(n()+1)}>{children}{n()}</button>; }"#,
            );
            write(
                root,
                "src/pages/index.tsx",
                r#"import {Counter} from '../Counter';
import {createMemo} from '@krate/runtime';
export const dynamic = 'force-dynamic';
export default async function Page(){return <Counter>{createMemo(() => 'label')()}</Counter>}"#,
            );
        },
        |root, first| {
            assert!(
                first
                    .routes
                    .iter()
                    .any(|r| r.path == "/" && r.mode == "ssr")
            );
            assert!(
                snapshot(&root.join("dist/assets"))
                    .iter()
                    .any(|(f, _)| f.ends_with(".js"))
            );
        },
        2,
        |root, report| {
            assert!(report.cache.unwrap().bundle_hits > 0);
            let warm = snapshot(&root.join("dist/assets"));
            std::fs::remove_dir_all(root.join(".krate/cache/build")).unwrap();
            build(root);
            assert_eq!(warm, snapshot(&root.join("dist/assets")));
        },
    );
}

#[test]
fn transitive_tier_change_matches_clean_build() {
    warm_build(
        |root| {
            for name in ["react", "react-dom"] {
                krate_diag::paths::link_dir(
                    repo().join("packages/react-oracle/node_modules").join(name),
                    root.join("node_modules").join(name),
                )
                .unwrap();
            }
            write(
                root,
                "node_modules/react-select/package.json",
                r#"{"name":"react-select","main":"index.js"}"#,
            );
            write(
                root,
                "node_modules/react-select/index.js",
                "export const label = 'before';",
            );
            write(root, "src/helper.ts", "export {label} from 'react-select';");
            write(
                root,
                "src/Badge.tsx",
                "import {label} from './helper'; export function Badge(){return <i>{label}</i>}",
            );
            write(
                root,
                "src/pages/index.tsx",
                "import {Badge} from '../Badge'; export default function Page(){return <Badge/>}",
            );
        },
        |root, _| {
            assert!(read(root, "dist/index.html").contains("<krate-island"));
            write(root, "src/helper.ts", "export const label = 'after';");
        },
        1,
        |root, _| {
            let html = read(root, "dist/index.html");
            assert!(html.contains("<i>after</i>"), "{html}");
            std::fs::remove_dir_all(root.join(".krate/cache/build")).unwrap();
            build(root);
            assert_eq!(html, read(root, "dist/index.html"));
        },
    );
}

#[cfg(unix)]
#[test]
fn published_files_follow_normal_creation_permissions() {
    use std::os::unix::fs::PermissionsExt;
    fn check(root: &Path) {
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let expected = mode(&root.join("src/pages/index.tsx"));
        let mut checked = [false; 3];
        let dist = root.join("dist");
        for (f, _) in snapshot(&dist) {
            for (i, matches) in [
                f.ends_with(".br"),
                f == "sitemap.xml",
                f.starts_with("_krate/images/"),
            ]
            .into_iter()
            .enumerate()
            {
                if matches {
                    assert_eq!(mode(&dist.join(&f)), expected, "{f}");
                    checked[i] = true;
                }
            }
        }
        assert_eq!(checked, [true; 3]);
    }
    warm_build(
        |root| {
            write(root, "public/text.txt", &"text ".repeat(600));
            image::RgbImage::new(120, 60)
                .save(root.join("public/photo.png"))
                .unwrap();
            write(
                root,
                "src/pages/index.tsx",
                r#"export default function Page(){return <Image src="/photo.png" width={60} alt="photo"/>}"#,
            );
        },
        |root, _| check(root),
        2,
        |root, report| {
            assert!(report.precompress.unwrap().cache_hits > 0);
            check(root);
        },
    );
}

#[test]
fn local_icon_edit_invalidates_its_page() {
    fn icon(root: &Path, path: &str) {
        write(
            root,
            "icons/mark.svg",
            &format!(r#"<svg viewBox="0 0 24 24"><path d="{path}"/></svg>"#),
        );
    }
    warm_build(
        |root| {
            icon(root, "M1 2L3 4");
            write(
                root,
                "src/pages/index.tsx",
                r#"export default function Page(){return <Icon name="mark"/>}"#,
            );
        },
        |root, _| {
            assert!(read(root, "dist/index.html").contains("M1 2L3 4"));
            icon(root, "M5 6L7 8");
        },
        1,
        |root, _| assert!(read(root, "dist/index.html").contains("M5 6L7 8")),
    );
}

#[test]
fn cached_forwarded_icon_is_available_to_the_client() {
    fn check(root: &Path, report: &BuildReport) {
        assert!(report.app.client.files.iter().any(|file| {
            let text = if file.contents.is_empty() {
                read(root, &format!("dist/{}", file.path))
            } else {
                String::from_utf8_lossy(&file.contents).into_owned()
            };
            text.contains("M11 12L13 14")
        }));
    }
    warm_build(
        |root| {
            write(
                root,
                "icons/mark.svg",
                r#"<svg><path d="M11 12L13 14"/></svg>"#,
            );
            write(
                root,
                "src/pages/index.tsx",
                r#"
                function Badge({symbol}) { return <Icon name={symbol}/> }
                export default function Page(){return <div><Badge symbol="mark"/><button onClick={() => {}}>b</button></div>}"#,
            );
        },
        |root, first| check(root, first),
        2,
        |root, warm| check(root, &warm),
    );
}

#[test]
fn newly_available_markdown_image_invalidates_its_page() {
    const SVG: &str = "<svg><circle r='3'/></svg>";
    warm_build(
        |root| write(root, "src/pages/guide.md", "![diagram](../diagram.svg)"),
        |root, _| {
            assert!(read(root, "dist/guide/index.html").contains("../diagram.svg"));
            write(root, "src/diagram.svg", SVG);
        },
        1,
        |root, _| {
            let url =
                krate_build::markdown::asset_url(&root.join("src/diagram.svg"), SVG.as_bytes());
            assert!(read(root, "dist/guide/index.html").contains(&url));
            assert_eq!(read(&root.join("dist"), url.trim_start_matches('/')), SVG);
        },
    );
}

#[test]
fn a_symlinked_project_root_has_one_module_identity() {
    let dir = tempfile::tempdir().unwrap();
    let physical = dir.path().join("physical");
    let alias = dir.path().join("alias");
    std::fs::create_dir(&physical).unwrap();
    krate_diag::paths::link_dir(&physical, &alias).unwrap();
    assert_eq!(
        builder(&alias).root,
        krate_diag::paths::canonicalize(&physical).unwrap()
    );
}

#[test]
fn excessive_jsx_preserves_published_output() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    link_runtime(root);
    let source = "src/pages/index.tsx";
    write(
        root,
        source,
        "export default function Page(){return <p>original</p>}",
    );
    build(root);
    let before = snapshot(&root.join("dist"));
    write(
        root,
        source,
        &format!(
            "export default function Page(){{return {}test{}}}",
            "<div>".repeat(4000),
            "</div>".repeat(4000)
        ),
    );
    let failure = builder(root).build(&BuildOptions::default()).unwrap_err();
    assert!(
        failure
            .diagnostics
            .iter()
            .any(|d| d.message.contains("JSX nesting"))
    );
    assert_eq!(before, snapshot(&root.join("dist")));
}

#[test]
fn large_collection_sort_tracks_the_fields_it_reads() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    link_runtime(root);
    write(
        root,
        "krate.config.json",
        r#"{"content":{"items":{"dir":"src/content/items","schema":{"rank":"string"}}}}"#,
    );
    write(
        root,
        "src/pages/index.tsx",
        r#"import { getCollection } from 'krate/content';
export default function Page() {
  const rows = getCollection("items").sort((a,b) => a.data.rank < b.data.rank ? 1 : -1);
  return <main>{rows.map(r => <i>{r.slug}</i>)}</main>
}"#,
    );
    for i in 0..257 {
        write(
            root,
            &format!("src/content/items/row{i}.md"),
            &format!("---\nrank: 'r{i:03}'\n---\nBody\n"),
        );
    }
    for expected in ["row256", "row0"] {
        let (cfg, _) = krate_config::load_with(&root.to_string_lossy(), &Default::default());
        Builder::for_project(root, cfg.unwrap())
            .build(&BuildOptions::default())
            .unwrap();
        let page = read(root, "dist/index.html");
        assert_eq!(page.matches("<i>").count(), 257);
        assert!(page.contains(&format!("<main><i>{expected}</i>")));
        if expected == "row256" {
            write(
                root,
                "src/content/items/row0.md",
                "---\nrank: 'r999'\n---\nBody\n",
            );
        }
    }
}

#[test]
fn null_params_exception_has_actionable_diagnostic() {
    if !runtime_built() {
        require_e2e();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    link_runtime(root);
    write(
        root,
        "src/pages/index.tsx",
        "export default function Home(){return <main>ok</main>}",
    );
    build(root);
    let before = snapshot(&root.join("dist"));
    write(
        root,
        "src/pages/r/[id].tsx",
        "export function generateStaticParams(){throw null} export default function Page(){return <main/>}",
    );
    let err = builder(root)
        .build(&BuildOptions::default())
        .expect_err("null exception");
    assert!(
        format!("{:?}", err.diagnostics).contains("KRATE_JS_MEMORY_MB"),
        "{:?}",
        err.diagnostics
    );
    assert_eq!(before, snapshot(&root.join("dist")));
}

#[test]
#[ignore = "large-site stress test, writes 250,000 Markdown files"]
fn quarter_million_entries_render_and_refresh() {
    assert!(runtime_built(), "build the runtime before this stress test");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    link_runtime(root);
    write(
        root,
        "krate.config.json",
        r#"{"content":{"items":{"dir":"src/content/items","schema":{"rank":"string"}}}}"#,
    );
    write(
        root,
        "src/pages/index.tsx",
        r#"import {getCollection} from 'krate/content';
export default function Page(){return <main>{getCollection('items').map(r=><i>{r.data.rank}</i>)}</main>}"#,
    );
    for i in 0..250_000 {
        write(
            root,
            &format!("src/content/items/row{i}.md"),
            &format!("---\nrank: 'r{i}'\n---\nBody\n"),
        );
    }
    for expected in ["r249999", "edited"] {
        if expected == "edited" {
            write(
                root,
                "src/content/items/row249999.md",
                "---\nrank: 'edited'\n---\nBody\n",
            );
        }
        let (cfg, _) = krate_config::load_with(&root.to_string_lossy(), &Default::default());
        Builder::for_project(root, cfg.unwrap())
            .build(&BuildOptions::default())
            .unwrap_or_else(|f| panic!("{:?}", f.diagnostics));
        let html = std::fs::read_to_string(root.join("dist/index.html")).unwrap();
        assert_eq!(html.matches("<i>").count(), 250_000);
        assert!(html.contains(&format!("<i>{expected}</i>")));
    }
}

/// Every file of the output but the change report, which describes the
/// build and not the site.
fn output(root: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let rel = p.strip_prefix(base).unwrap().to_string_lossy();
                let rel = rel.replace('\\', "/");
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = Default::default();
    let dist = root.join("dist");
    walk(&dist, &dist, &mut out);
    out.remove(".krate/changes.json");
    out
}

/// More pages than one compile window. The static page `early` is compiled
/// and released in the first window; `late` ships code that imports it and
/// is compiled in the last one.
#[test]
fn released_static_modules_still_reach_the_pages_that_import_them() {
    let cold = std::cell::RefCell::default();
    warm_build(
        |root| {
            write(
                root,
                "src/pages/early.tsx",
                "export function label(n) { return 'early-label-' + n; }\nexport default function Early() { return <p>early</p>; }\n",
            );
            write(
                root,
                "src/pages/styled.tsx",
                "import { createCSSToggle } from '@krate/runtime';\nexport default function Styled() { const [open, setOpen] = createCSSToggle(false); return <div><button onClick={() => setOpen(!open())}>toggle</button><p showIf={open()}>shown</p></div>; }\n",
            );
            write(root, "src/pages/notes/one.md", "# One\n\nBody one.\n");
            write(
                root,
                "src/pages/row/[id].tsx",
                "export function generateStaticParams() { return Array.from({ length: 1100 }, (_, i) => ({ id: 'r' + i })); }\nexport default function Row({ params }) { return <p>row {params.id}</p>; }\n",
            );
            write(
                root,
                "src/pages/zlate.tsx",
                "import { createSignal } from '@krate/runtime';\nimport { label } from './early';\nexport default function Late() { const [n, setN] = createSignal(1); return <button onClick={() => setN(n() + 1)}>{label(n())}</button>; }\n",
            );
        },
        |root, first| {
            let page = |route: &str| first.app.pages.iter().find(|p| p.route == route).unwrap();
            for route in [
                "/early/",
                "/styled/",
                "/row/r7/",
                "/row/r1099/",
                "/notes/one/",
            ] {
                assert!(page(route).scripts.is_empty(), "{route} is static");
            }
            let styles = &page("/styled/").stylesheets;
            assert!(
                styles
                    .iter()
                    .any(|s| read(root, &format!("dist/{s}")).contains(":has(")),
                "the signal styles of a released module still ship: {styles:?}"
            );
            assert!(read(root, "dist/row/r1099/index.html").contains("row r1099"));
            assert!(read(root, "dist/zlate/index.html").contains("early-label-1"));
            let scripts = &page("/zlate/").scripts;
            assert!(
                scripts
                    .iter()
                    .any(|s| read(root, &format!("dist/{s}")).contains("early-label-")),
                "the bundle has the imported function: {scripts:?}"
            );
            *cold.borrow_mut() = output(root);
        },
        1105,
        |root, _| {
            let warm = output(root);
            let cold = cold.borrow();
            assert!(warm.keys().eq(cold.keys()));
            for (file, bytes) in &warm {
                assert!(cold[file] == *bytes, "{file} differs in a cached build");
            }
        },
    );
}

#[test]
fn adding_an_optional_lazy_import_matches_a_clean_build() {
    let missing = |report: &BuildReport| {
        report
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "KR1002")
    };
    warm_build(
        |root| {
            write(
                root,
                "src/pages/index.tsx",
                r#"export default function Page(){
                return <button onClick={async () => {const mod = await import('../feature'); console.log(mod.read())}}>Read</button>
            }"#,
            );
            write(
                root,
                "src/feature.ts",
                r#"export async function read(){
                try { return (await import('./late')).default } catch { return 'unavailable' }
            }"#,
            );
        },
        |root, first| {
            assert!(missing(first));
            write(root, "src/late.ts", "export default 'added_module'");
        },
        1,
        |root, repaired| {
            assert!(!missing(&repaired));
            let assets = snapshot(&root.join("dist/assets"));
            assert!(assets.iter().any(|(path, bytes)| path.ends_with(".js")
                && String::from_utf8_lossy(bytes).contains("added_module")));
            assert!(build(root).cache.unwrap().bundle_hits > 0);
            std::fs::remove_dir_all(root.join(".krate/cache/build")).unwrap();
            build(root);
            assert_eq!(assets, snapshot(&root.join("dist/assets")));
        },
    );
}
