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
        "src/pages/index.tsx",
        r#"import { createSignal } from '@krate/runtime';
export default function Page() {
  const [n, setN] = createSignal(0);
  return (
    <div>
      <Image src="/hero.png" width={400} alt="hero" />
      <Icon name="lucide:home" class="icon" />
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
    assert_eq!(v["picture"], true, "{v}");
    assert_eq!(v["svg"], true, "{v}");
    assert_eq!(v["errors"], serde_json::json!([]), "{v}");
}
