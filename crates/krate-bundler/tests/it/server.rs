//! Server bundles: built for pages rendered per request, they load and
//! render in Node; they record the files they were built from and the CSS
//! module maps they use.

use std::process::Command;

use crate::common::*;

#[test]
fn server_bundles_load_and_render_in_node() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: node is not installed");
        return;
    }
    let root = project("server-bundles");
    write(
        &root,
        "src/pages/_layout.tsx",
        "export default function Layout({ children }) { return <div class=\"shell\">{children}</div>; }",
    );
    write(
        &root,
        "src/pages/live.tsx",
        r#"import styles from "./Live.module.css";
import { Greeting } from "../components/Greeting";
import { total } from "../lib/math";
export const dynamic = "force-dynamic";
async function load() { return [1, 2, 3]; }
export default async function Live() {
  const items = await load();
  return <section class={styles.box}><Greeting name="server" /><p>total {total(items)}</p></section>;
}"#,
    );
    write(&root, "src/pages/Live.module.css", ".box { padding: 1px; }");
    write(
        &root,
        "src/components/Greeting.tsx",
        "export function Greeting({ name }: { name: string }) { return <h1>hello {name}</h1>; }",
    );
    write(
        &root,
        "src/lib/math.ts",
        "export const total = (xs: number[]) => xs.reduce((a, b) => a + b, 0);",
    );
    write(
        &root,
        "src/pages/static.tsx",
        "export default function Static() { return <p>static</p>; }",
    );
    let cfg = config(&root);
    let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert_eq!(out.server_bundles.len(), 1, "only the request-time page");
    let b = &out.server_bundles[0];
    assert_eq!(b.route, "/live/");
    assert!(b.file.starts_with(".krate/server-bundles/") && b.file.ends_with(".server.mjs"));
    for f in [
        "src/pages/live.tsx",
        "src/components/Greeting.tsx",
        "src/lib/math.ts",
        "src/pages/Live.module.css",
        "src/pages/_layout.tsx",
    ] {
        let p = krate_diag::paths::native(root.join(f));
        let p = p.to_string_lossy().into_owned();
        assert!(
            b.watch_files.contains(&p),
            "{f} not watched: {:?}",
            b.watch_files
        );
    }
    let sheet = krate_diag::paths::native(root.join("src/pages/Live.module.css"));
    let css = &b.css_modules[&sheet.to_string_lossy().into_owned()];
    let class = css["box"].clone();
    // Neither list is published with the site.
    for f in std::fs::read_dir(root.join("dist/.krate/server-bundles")).unwrap() {
        let name = f.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.ends_with(".json"), "{name}");
    }

    // Load it in Node and render: as built, and minified for a deploy.
    let file = root.join("dist").join(&b.file);
    let script = format!(
        "const m = await import({:?}); process.stdout.write(await m.render({{}}));",
        krate_diag::paths::file_url(&file)
    );
    let render = || {
        let run = Command::new("node")
            .arg("--input-type=module")
            .arg("-e")
            .arg(&script)
            .current_dir(&root)
            .output()
            .expect("node");
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        String::from_utf8_lossy(&run.stdout).into_owned()
    };
    let html = format!(
        "<div class=\"shell\"><section class=\"{class}\"><h1>hello server</h1><p>total 6</p></section></div>"
    );
    assert_eq!(render(), html);
    let size = || std::fs::metadata(&file).unwrap().len();
    let readable = size();
    let cfg = krate_bundler::AppConfig {
        minify_server: true,
        ..cfg
    };
    build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
    assert_eq!(render(), html);
    assert!(size() * 3 < readable * 2, "{} of {readable}", size());
}
