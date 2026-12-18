//! In Chromium (`KRATE_BROWSER=chromium`): hydration keeps the `<picture>`
//! of an optimized `<Image>` and the inline `<svg>` of an `<Icon>`, and the
//! page stays interactive.

use std::path::{Path, PathBuf};

use krate_build::{BuildOptions, Builder};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

#[test]
fn hydration_keeps_built_images_and_icons() {
    if std::env::var("KRATE_BROWSER").ok().as_deref() != Some("chromium") {
        eprintln!("skipped: set KRATE_BROWSER=chromium");
        return;
    }
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-build-hydration");
    let _ = std::fs::remove_dir_all(&root);
    let runtime = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(repo().join("packages/runtime"), &runtime).unwrap();
    std::fs::create_dir_all(root.join("public")).unwrap();
    std::fs::copy(
        repo().join("examples/public/hero.png"),
        root.join("public/hero.png"),
    )
    .unwrap();
    write(
        &root,
        ".krate/cache/icons/lucide/home.svg",
        "<svg viewBox=\"0 0 24 24\"><path d=\"M3 9l9-7 9 7\"/></svg>",
    );
    write(
        &root,
        "icons/first.svg",
        r#"<svg><circle cx="10" cy="10" r="5"/></svg>"#,
    );
    write(
        &root,
        "icons/second.svg",
        r#"<svg><rect width="8" height="8"/></svg>"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createSignal } from '@krate/runtime';
export default function Page() {
  const [n, setN] = createSignal(0);
  return (
    <div>
      <Image src="/hero.png" width={400} alt="hero" />
      <Icon name="lucide:home" class="icon" />
      <aside><SyntaxHighlight lang="ts" highlight={n() ? "1" : ""}>{" const preserved = true; "}</SyntaxHighlight></aside>
      <section>
        <Image src={n() ? "/hero.png?v=2" : "/hero.png"} width={400} alt="live" />
        <Icon name={n() ? "second" : "first"} class="live" size={20+n()} />
        {n() > 0 && <Icon name="first" class="mounted" />}
        <SyntaxHighlight lang="ts">{'  const a = ' + n() + '  '}</SyntaxHighlight>
      </section>
      <button id="b" onClick={() => setN(n() + 1)}>{n()}</button>
    </div>
  );
}
"#,
    );
    let mut cfg = krate_config::Config::default_for(&root);
    cfg.minify = true;
    Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let out = std::process::Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/hydration.mjs"))
        .arg(root.join("dist"))
        .output()
        .expect("node");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("result");
    assert_eq!(v["button"], "2", "{v}");
    assert_eq!(
        v["initial"],
        serde_json::json!([true, "/hero.png", "const a = 0"]),
        "{v}"
    );
    assert_eq!(
        v["live"],
        serde_json::json!([
            true,
            true,
            "22",
            "/hero.png?v=2",
            "const a = 2",
            "language-ts"
        ]),
        "{v}"
    );
    assert_eq!(v["preserved"], true, "{v}");
    assert_eq!(v["highlight"], "1", "{v}");
    assert_eq!(v["picture"], true, "{v}");
    assert_eq!(v["svg"], true, "{v}");
    assert_eq!(v["errors"], serde_json::json!([]), "{v}");
}

/// Under a base path the page hydrates, a link navigates on the client and
/// every request the pages make resolves under the prefix.
#[test]
fn hydrates_and_navigates_under_a_base_path() {
    if std::env::var("KRATE_BROWSER").ok().as_deref() != Some("chromium") {
        eprintln!("skipped: set KRATE_BROWSER=chromium");
        return;
    }
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-build-base-path");
    let _ = std::fs::remove_dir_all(&root);
    let runtime = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(repo().join("packages/runtime"), &runtime).unwrap();
    std::fs::create_dir_all(root.join("public")).unwrap();
    std::fs::copy(
        repo().join("examples/public/hero.png"),
        root.join("public/hero.png"),
    )
    .unwrap();
    write(
        &root,
        "src/pages/_layout.tsx",
        "export default function Layout({ children }) { return <main>{children}</main>; }\n",
    );
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createSignal } from '@krate/runtime';
export default function Page() {
  const [n, setN] = createSignal(0);
  return (
    <div>
      <Head><title>Home</title></Head>
      <Image src="/hero.png" width={200} alt="hero" />
      <button id="b" onClick={() => setN(n() + 1)}>{n()}</button>
      <a id="go" href="/base/about/">About</a>
      <a id="item" href="/base/items/b/">Item b</a>
    </div>
  );
}
"#,
    );
    write(
        &root,
        "src/pages/about.tsx",
        r#"import { createSignal } from '@krate/runtime';
export default function About() {
  const [n, setN] = createSignal(0);
  return <div><Head><title>About</title></Head><button id="c" onClick={() => setN(n() + 1)}>{n()}</button></div>;
}
"#,
    );
    write(
        &root,
        "src/pages/items/[id].tsx",
        r#"import { createSignal } from '@krate/runtime';
export function generateStaticParams() { return [{ id: 'a' }, { id: 'b' }]; }
export const dynamicParams = false;
export default function Item(props: { params: { id: string } }) {
  const [n, setN] = createSignal(0);
  return <button id="d" onClick={() => setN(n() + 1)}>{props.params.id}:{n()}</button>;
}
"#,
    );
    let mut cfg = krate_config::Config::default_for(&root);
    cfg.minify = true;
    cfg.base_path = "/base".into();
    Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let out = std::process::Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/base_path.mjs"))
        .arg(root.join("dist"))
        .arg("/base")
        .output()
        .expect("node");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("result");
    assert_eq!(v["home"], "2", "{v}");
    assert_eq!(v["about"], "1", "{v}");
    assert_eq!(v["path"], "/base/about/", "{v}");
    assert_eq!(v["client"], true, "{v}");
    assert_eq!(v["item"], "b:1", "{v}");
    assert_eq!(v["errors"], serde_json::json!([]), "{v}");
}

/// In Chromium: the boot module mounts the page and loads the router only
/// after the load event (on interaction or when idle); the router then
/// navigates on the client, prefetches a hovered link, syncs the head and
/// restores the scroll position on history traversal.
#[test]
fn router_loads_after_the_page_and_navigates() {
    if std::env::var("KRATE_BROWSER").ok().as_deref() != Some("chromium") {
        eprintln!("skipped: set KRATE_BROWSER=chromium");
        return;
    }
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-build-lazy-router");
    let _ = std::fs::remove_dir_all(&root);
    let runtime = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(repo().join("packages/runtime"), &runtime).unwrap();
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createSignal } from '@krate/runtime';
import './home.css';
export default function Page() {
  const [n, setN] = createSignal(0);
  return (
    <div>
      <Head><title>Home</title><meta name="description" content="home page" /></Head>
      <button id="b" onClick={() => setN(n() + 1)}>{n()}</button>
      <div style="height: 4000px">tall</div>
      <a id="about" href="/about/" data-prefetch>About</a>
    </div>
  );
}
"#,
    );
    // Only the home page's stylesheet: navigating back must not lay the
    // page out (and restore its scroll) before the sheet applies.
    write(
        &root,
        "src/pages/home.css",
        "#b { display: block; height: 300px; }\n",
    );
    write(
        &root,
        "src/pages/about.tsx",
        r#"import { createSignal } from '@krate/runtime';
export default function About() {
  const [n, setN] = createSignal(0);
  return <div><Head><title>About</title><meta name="description" content="about page" /></Head><button id="c" onClick={() => setN(n() + 1)}>{n()}</button></div>;
}
"#,
    );
    let mut cfg = krate_config::Config::default_for(&root);
    cfg.minify = true;
    Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    // The router is not on the page's critical path: no script, preload or
    // static import names it.
    let html = std::fs::read_to_string(root.join("dist/index.html")).unwrap();
    assert!(!html.contains("router"), "{html}");
    let out = std::process::Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/router.mjs"))
        .arg(root.join("dist"))
        .output()
        .expect("node");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("result");
    assert_eq!(v["home"], "1", "{v}");
    assert_eq!(v["routerAfterLoad"], true, "{v}");
    assert_eq!(v["prefetches"], serde_json::json!(["/about/"]), "{v}");
    assert_eq!(v["about"]["count"], "1", "{v}");
    assert_eq!(v["about"]["path"], "/about/", "{v}");
    assert_eq!(v["about"]["client"], true, "{v}");
    assert_eq!(v["about"]["title"], "About", "{v}");
    assert_eq!(v["about"]["description"], "about page", "{v}");
    assert_eq!(v["about"]["top"], 0, "{v}");
    assert_eq!(v["back"]["path"], "/", "{v}");
    assert_eq!(v["back"]["client"], true, "{v}");
    assert_eq!(v["back"]["title"], "Home", "{v}");
    assert_eq!(v["back"]["description"], "home page", "{v}");
    assert_eq!(v["back"]["scroll"], v["scrolled"], "{v}");
    assert_eq!(v["again"], "1", "{v}");
    assert_eq!(v["errors"], serde_json::json!([]), "{v}");
}

/// In Chromium: a `createCSSRange` in spread form works with JavaScript
/// disabled, as in Go: its triggers are labels of radios, `current()` is
/// live text and the fill follows the checked radio.
#[test]
fn css_range_works_without_javascript() {
    if std::env::var("KRATE_BROWSER").ok().as_deref() != Some("chromium") {
        eprintln!("skipped: set KRATE_BROWSER=chromium");
        return;
    }
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-build-css-range");
    let _ = std::fs::remove_dir_all(&root);
    let runtime = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(repo().join("packages/runtime"), &runtime).unwrap();
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createCSSRange } from '@krate/runtime';
export default function Page() {
  const level = createCSSRange(1, { min: 0, max: 3, step: 1 });
  return (
    <section>
      <div style="width: 300px"><div class="krc-fill" style="height: 4px; background: red"></div></div>
      <p id="step">Level {level.current()} of 3</p>
      <div id="chips">
        <button type="button" {...level.trigger(0)}>0</button>
        <button type="button" {...level.trigger(1)}>1</button>
        <button type="button" {...level.trigger(2)}>2</button>
        <button type="button" {...level.trigger(3)}>3</button>
      </div>
    </section>
  );
}
"#,
    );
    let mut cfg = krate_config::Config::default_for(&root);
    cfg.minify = true;
    Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let out = std::process::Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/css_range.mjs"))
        .arg(root.join("dist"))
        .output()
        .expect("node");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("result");
    for mode in ["nojs", "js"] {
        let m = &v[mode];
        assert_eq!(m["before"]["live"], "\"1\"", "{v}");
        assert_eq!(m["after"]["live"], "\"2\"", "{v}");
        // 33.3% and 66.7% of the 300px bar.
        let px = |k: &str| m[k]["fill"].as_f64().unwrap_or_default().round();
        assert_eq!(px("before"), 100.0, "{v}");
        assert_eq!(px("after"), 200.0, "{v}");
        assert_eq!(m["errors"], serde_json::json!([]), "{v}");
    }
}

/// In Chromium: a `createCSSStack` in spread form works with JavaScript
/// disabled, as its push form does in Go: `trigger(node)` pushes from the
/// enclosing panel, `pop()` returns to that panel's parent, `close()` to the
/// root, and `current()` is live text.
#[test]
fn css_stack_spread_form_works_without_javascript() {
    if std::env::var("KRATE_BROWSER").ok().as_deref() != Some("chromium") {
        eprintln!("skipped: set KRATE_BROWSER=chromium");
        return;
    }
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-build-css-stack");
    let _ = std::fs::remove_dir_all(&root);
    let runtime = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(repo().join("packages/runtime"), &runtime).unwrap();
    write(
        &root,
        "src/pages/index.tsx",
        r#"import { createCSSStack } from '@krate/runtime';
export default function Page() {
  const [stack, { pop }] = createCSSStack(['home'], { label: 'Menu' });
  return (
    <main>
      <p id="now">At {stack.current()}</p>
      <button id="to-settings" {...stack.trigger('settings')}>Settings</button>
      <section id="p-settings" {...stack.panel('settings')}>
        <button id="to-sound" {...stack.trigger('sound')}>Sound</button>
        <button id="back1" onClick={() => pop()}>Back</button>
      </section>
      <section id="p-sound" {...stack.panel('sound')}>
        <button id="back2" onClick={() => pop()}>Back</button>
        <button id="home" {...stack.close()}>Home</button>
      </section>
    </main>
  );
}
"#,
    );
    let mut cfg = krate_config::Config::default_for(&root);
    cfg.minify = true;
    Builder::for_project(&root, cfg)
        .build(&BuildOptions::default())
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let html = std::fs::read_to_string(root.join("dist/index.html")).unwrap();
    assert!(
        !html.contains("data-krate-scope") && html.contains("krc-live"),
        "{html}"
    );
    let out = std::process::Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/css_stack.mjs"))
        .arg(root.join("dist"))
        .output()
        .expect("node");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("result");
    let want = serde_json::json!([
        "home - -",
        "settings settings -",
        "sound - sound",
        "settings settings -",
        "sound - sound",
        "home - -"
    ]);
    for mode in ["nojs", "js"] {
        assert_eq!(v[mode]["steps"], want, "{v}");
        assert_eq!(v[mode]["errors"], serde_json::json!([]), "{v}");
    }
}
