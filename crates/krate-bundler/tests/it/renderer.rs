//! `@renderer` boundary components (Go's renderer_vendor fixture,
//! build/renderer_vendor_test.go and renderer/renderer_children_test.go):
//! the call-site children of a renderer component never render to HTML;
//! the component receives them as one `children` thunk the renderer
//! evaluates with its own `h`, in which function props are thunks, events
//! stay functions, reactive children are functions, `.map()` is a
//! krateList and `<Suspense>` is the renderer's `krate-suspense` element.

use crate::common::*;
use krate_bundler::AppConfig;

fn copy_fixture(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        let name = e
            .file_name()
            .to_string_lossy()
            .replace("_node_modules", "node_modules");
        let dst = to.join(name);
        if p.is_dir() {
            copy_fixture(&p, &dst);
        } else {
            std::fs::copy(&p, &dst).unwrap();
        }
    }
}

/// Go's renderer_vendor fixture, its package linked or installed. The
/// fake engine keeps the children thunk for the scene script.
fn renderer_vendor(name: &str, linked: bool) -> (std::path::PathBuf, AppConfig) {
    let root = project(name);
    let fixture = repo().join("packages/compiler/internal/build/testdata/renderer_vendor");
    copy_fixture(&fixture, &root);
    let engine = "fakethree/src/engine/index.ts";
    let src = read(&root, engine).replace(
        "render(children) {",
        "render(children) { (globalThis as any).__sceneChildren = children;",
    );
    write(&root, engine, &src);
    if linked {
        link_package(&root, "@krate/fakethree", &root.join("fakethree"));
    } else {
        copy_fixture(
            &root.join("fakethree"),
            &root.join("node_modules/@krate/fakethree"),
        );
        std::fs::remove_dir_all(root.join("fakethree")).unwrap();
    }
    link_package(&root, "@krate/runtime", &repo().join("packages/runtime"));
    // Providers around the renderer and inside its children (Go's
    // TestRendererContextProviders).
    write(
        &root,
        "src/pages/ctx.tsx",
        r#"import { createContext, useContext, useState } from "react";
import { Canvas } from "@krate/fakethree";
const Theme = createContext("default");
function Inner() { const c = useContext(Theme); return <group name={"ctx:" + c} />; }
export default function Page() {
  const [c, setC] = useState("red");
  const [d] = useState("green");
  let mesh;
  return <Theme.Provider value={c}>
    <button onClick={() => setC("blue")}>x</button>
    <Canvas>
      <Inner />
      <Theme.Provider value={d}><Inner /></Theme.Provider>
      <mesh ref={mesh} />
    </Canvas>
  </Theme.Provider>;
}
"#,
    );
    write(
        &root,
        "package.json",
        r#"{"name":"renderer-fixture","private":true,"type":"module"}"#,
    );
    let mut cfg = config(&root);
    cfg.minify = false;
    (root, cfg)
}

fn scene(out_dir: &std::path::Path, page: &str) -> serde_json::Value {
    let out = std::process::Command::new("node")
        .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/renderer_scene.mjs"))
        .arg(out_dir)
        .arg(page)
        .output()
        .expect("node");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)))
}

#[test]
fn renderer_children_skip_html_and_compile_to_a_scene_thunk() {
    if !runtime_built() {
        eprintln!("skipped: packages/runtime is not built");
        return;
    }
    for linked in [true, false] {
        let (_root, cfg) = renderer_vendor(
            if linked {
                "renderer-linked"
            } else {
                "renderer-installed"
            },
            linked,
        );
        let out = build(&cfg).unwrap_or_else(|e| panic!("{e:#?}"));
        let codes: Vec<String> = out
            .diagnostics
            .iter()
            .map(|d| format!("{} {}", d.code.as_str(), d.message))
            .collect();
        assert!(
            codes.is_empty(),
            "renderer children must not produce diagnostics: {codes:#?}"
        );
        let html = read(&cfg.out_dir, "index.html");
        let body = root_html(&html).to_ascii_lowercase();
        assert!(
            body.contains("id=\"title\"") && body.contains("<canvas"),
            "{body}"
        );
        for tag in [
            "<mesh",
            "<ambientlight",
            "<boxgeometry",
            "<pointlight",
            "<group",
        ] {
            assert!(!body.contains(tag), "{tag} in {body}");
        }
        // A Suspense inside renderer children belongs to the renderer: the
        // page stays static and ships no DOM Suspense.
        assert!(!html.contains("<!--k:"), "{html}");
        assert!(
            out.pages.iter().all(|p| !p.streaming),
            "a Suspense inside renderer children must not make the page stream"
        );
        let js = all_js(&cfg.out_dir);
        assert!(js.contains("sceneChildren(() => ["), "{js}");

        let v = scene(&cfg.out_dir, "index.html");
        assert_eq!(v["errors"], serde_json::json!([]), "{v}");
        assert_eq!(v["canvas"], true, "{v}");
        let fn_ = "fn";
        let thunk = "thunk";
        // A component the scene renders is compiled once, for both: its
        // function props stay functions (Go compiles a renderer copy that
        // thunks them; see MIGRATION_PLAN Wave 3B).
        let skin = serde_json::json!(["component:Skin", ["meshBasicMaterial", {"color": thunk, "attach": fn_}]]);
        let box_ = |_x: serde_json::Value| serde_json::json!(["component:Box", ["mesh", {"position-x": thunk}, ["sphereGeometry", {}], skin.clone()]]);
        assert_eq!(
            v["scene"],
            serde_json::json!([
                ["ambientLight", {"intensity": "0.5"}],
                ["mesh", {"position": thunk, "onClick": fn_, "onPointerMissed": fn_, "attach": thunk},
                    ["boxGeometry", {"args": "[1,1,1]"}],
                    ["meshStandardMaterial", {"color": thunk}]],
                ["group", {"position": "{\"x\":0,\"y\":0,\"z\":0}", "rotation-y": "3.141592653589793"}],
                {"region": null},
                {"list": [box_(serde_json::json!("getter")), box_(serde_json::json!("getter"))]},
                box_(serde_json::json!("9")),
                ["krate-suspense", {"fallback": "{\"type\":\"mesh\",\"props\":{\"name\":\"loading\"},\"children\":[]}"}, [box_(serde_json::json!("3"))]]
            ]),
            "linked={linked}\n{v}"
        );

        // The providers around the Canvas reach the scene (one entry, live);
        // a provider inside it is the context's provider element, and a
        // plain variable ref becomes a callback.
        let v = scene(&cfg.out_dir, "ctx/index.html");
        assert_eq!(v["errors"], serde_json::json!([]), "{v}");
        assert_eq!(v["kctx"], 1, "{v}");
        let inner = serde_json::json!(["component:Inner", ["group", {"name": thunk}]]);
        assert_eq!(
            v["scene"],
            serde_json::json!([
                inner,
                ["provider", "getter", inner],
                ["mesh", {"ref": fn_}]
            ]),
            "{v}"
        );
    }
}
