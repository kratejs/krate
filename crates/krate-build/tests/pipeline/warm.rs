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

#[cfg(unix)]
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
            std::os::unix::fs::symlink(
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

#[cfg(unix)]
#[test]
fn transitive_tier_change_matches_clean_build() {
    warm_build(
        |root| {
            for name in ["react", "react-dom"] {
                std::os::unix::fs::symlink(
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
