//! Server actions end to end on a built project (Go's actions_test.go,
//! action_security_test.go, action_redirect_e2e_test.go and the flash
//! cookie tests): discovery and ids, the build-time form URL, action code
//! kept out of the client, the fetch transport (results, errors, redirects,
//! cookies, revalidation), native form posts with flash state, the guards
//! and request isolation.

mod common;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use common::*;
use hyper::{Method, StatusCode};

const MARKER: &str = "SERVER_ONLY_ACTION_CODE";

fn write_project(root: &Path) {
    write(
        root,
        "package.json",
        r#"{"name":"actions-fixture","private":true,"type":"module"}"#,
    );
    write(
        root,
        "src/actions/todo.ts",
        &format!(
            r#""use server";

import {{ headers, cookies, redirect, notFound }} from "@krate/runtime/server";
import {{ revalidatePath }} from "@krate/runtime/cache";

const SECRET = "{MARKER}";

export async function save(input: FormData | {{ text: string }}) {{
  const text = input instanceof FormData ? String(input.get("text") || "") : String(input.text || "");
  return {{ text: text.trim(), via: headers().get("x-krate-action") === "fetch" ? "fetch" : "form", id: headers().get("x-test-id") || "", s: SECRET.length }};
}}

// A form action (FormData) or a useActionState one (prev, FormData).
export async function validate(prev: unknown, data?: FormData) {{
  const form = (data ?? prev) as FormData;
  const name = String(form.get("name") || "");
  if (!name) return {{ error: "Name is required", password: "hunter2", prev }};
  return {{ ok: name }};
}}

export async function fail() {{
  throw new Error("boom");
}}

export async function go() {{
  redirect("/about/");
}}

export async function remember() {{
  cookies().set("seen", "yes", {{ maxAge: 60 }});
  return "ok";
}}

export async function missing() {{
  notFound();
}}

export async function refresh() {{
  revalidatePath("/");
  return 1;
}}

export const slow = async (ms: number) => {{
  await new Promise((r) => setTimeout(r, ms));
  return headers().get("x-test-id");
}};
"#
        ),
    );
    write(
        root,
        "src/pages/index.tsx",
        r#"import { save, validate } from "../actions/todo";

export default function Home() {
  return (
    <main>
      <h1>Actions</h1>
      <form action={save} data-testid="save"><input name="text" /><button>Save</button></form>
      <form action={validate} data-testid="validate"><input name="name" /><button>Go</button></form>
    </main>
  );
}
"#,
    );
    write(
        root,
        "src/pages/about.tsx",
        "export default function About() {\n  return <p>about</p>;\n}\n",
    );
    // A Preact island (it renders a React package component) with a server
    // action form (Go's preactActionFormsJS).
    write(
        root,
        "node_modules/react-ui/package.json",
        r#"{"name":"react-ui","version":"1.0.0","main":"index.js","peerDependencies":{"react":"^19.0.0"}}"#,
    );
    write(
        root,
        "node_modules/react-ui/index.js",
        "import * as React from 'react';\nexport function Note(p) { return React.createElement('small', null, p.children); }\n",
    );
    write(
        root,
        "src/components/IslandForm.tsx",
        r#"'use client';
import { Note } from 'react-ui';
import { save } from '../actions/todo';
export default function IslandForm() {
  return <form data-testid="island-save" action={save}><Note>island</Note><input name="text" /><button>Save</button></form>;
}
"#,
    );
    write(
        root,
        "src/pages/island-form.tsx",
        "import IslandForm from '../components/IslandForm';\nexport default function Page() { return <main><IslandForm /></main>; }\n",
    );
    write(
        root,
        "src/pages/404.tsx",
        "export default function NotFound() {\n  return <p>custom missing page</p>;\n}\n",
    );
}

/// Go's React 19 server-action fixtures (the browser differential's
/// action_server_direct and action_server_form), with their action module
/// and log helper.
fn write_react_fixtures(root: &Path) {
    let go = repo().join("packages/compiler/internal/build/testdata/reactbrowser");
    let read = |rel: &str| std::fs::read_to_string(go.join(rel)).unwrap();
    write(
        root,
        "src/actions/guestbook.ts",
        &read("actions/guestbook.ts"),
    );
    write(root, "src/lib/log.ts", &read("lib/log.ts"));
    write(
        root,
        "src/pages/r19-direct.tsx",
        &read("r19/action_server_direct.tsx"),
    );
    write(
        root,
        "src/pages/r19-form.tsx",
        &read("r19/action_server_form.tsx"),
    );
}

fn fixture() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-actions");
        let _ = std::fs::remove_dir_all(&root);
        write_project(&root);
        write_react_fixtures(&root);
        let dst = root.join("node_modules/@krate/runtime");
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(repo().join("packages/runtime"), &dst).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            repo()
                .join("examples/node_modules/preact")
                .canonicalize()
                .unwrap(),
            root.join("node_modules/preact"),
        )
        .unwrap();
        let report = krate_build::Builder::for_project(&root, config(&root))
            .build(&krate_build::BuildOptions::default())
            .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
        assert!(report.succeeded(), "{:?}", report.diagnostics);
        root
    })
}

fn id(export: &str) -> String {
    krate_bundler::actions::action_id("src/actions/todo.ts", export)
}

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            files_under(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn json(r: &Res) -> serde_json::Value {
    serde_json::from_slice(&r.body).unwrap_or_else(|_| panic!("not JSON: {}", r.text()))
}

async fn call(srv: &Running, export: &str, args: serde_json::Value, extra: &[(&str, &str)]) -> Res {
    let host = srv.addr.to_string();
    let mut h = vec![
        ("content-type", "application/json"),
        ("x-krate-action", "fetch"),
        ("accept", "application/json"),
        ("host", host.as_str()),
    ];
    h.extend_from_slice(extra);
    request(
        Method::POST,
        &srv.url(&format!("/__krate/action/{}", id(export))),
        &h,
        &serde_json::json!({ "args": args }).to_string(),
    )
    .await
}

#[test]
fn the_build_renders_action_forms_and_keeps_action_code_on_the_server() {
    if !prerequisites() {
        return;
    }
    let root = fixture();
    let html = std::fs::read_to_string(root.join("dist/index.html")).unwrap();
    let forms: Vec<&str> = html
        .match_indices("<form")
        .map(|(i, _)| &html[i..i + html[i..].find('>').unwrap()])
        .collect();
    let save = forms
        .iter()
        .find(|f| f.contains("data-testid=\"save\""))
        .unwrap();
    assert!(
        save.contains(&format!("action=\"/__krate/action/{}\"", id("save"))),
        "{save}"
    );
    assert!(
        save.contains("data-krate-action") && save.contains("method=\"post\""),
        "{save}"
    );
    // A form in a Preact island renders the same (its server render), so
    // it posts without JavaScript.
    let island = std::fs::read_to_string(root.join("dist/island-form/index.html")).unwrap();
    let form = island
        .match_indices("<form")
        .map(|(i, _)| &island[i..i + island[i..].find('>').unwrap()])
        .find(|f| f.contains("island-save"))
        .unwrap_or_else(|| panic!("{island}"));
    assert!(
        form.contains(&format!("action=\"/__krate/action/{}\"", id("save")))
            && form.contains("method=\"post\"")
            && form.contains("data-krate-action"),
        "{form}"
    );
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("dist/.krate/actions/manifest.json")).unwrap(),
    )
    .unwrap();
    let ids: Vec<&str> = manifest["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&id("save").as_str()) && ids.contains(&id("slow").as_str()));
    assert!(manifest["key"].as_str().is_some_and(|k| k.len() >= 16));
    // The action's code is only in the server bundles.
    let mut files = Vec::new();
    files_under(&root.join("dist"), &mut files);
    for f in files {
        let rel = f
            .strip_prefix(root.join("dist"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if rel.starts_with(".krate") {
            continue;
        }
        let text = String::from_utf8_lossy(&std::fs::read(&f).unwrap()).into_owned();
        assert!(!text.contains(MARKER), "action code in {rel}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fetch_calls_return_results_errors_redirects_and_cookies() {
    if !prerequisites() {
        return;
    }
    let srv = Running::start(fixture()).await;

    let r = call(&srv, "save", serde_json::json!([{ "text": " hi " }]), &[]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.header("cache-control"), "no-store");
    let v = json(&r);
    assert_eq!(v["ok"], true);
    assert_eq!(v["result"]["text"], "hi");
    assert_eq!(v["result"]["via"], "fetch");

    let r = call(&srv, "fail", serde_json::json!([]), &[]).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    let v = json(&r);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["message"], "Server action failed");
    assert_eq!(v["error"]["digest"].as_str().unwrap().len(), 12);

    let r = call(&srv, "go", serde_json::json!([]), &[]).await;
    assert_eq!(json(&r)["redirect"], "/about/", "{}", r.text());

    let r = call(&srv, "remember", serde_json::json!([]), &[]).await;
    assert_eq!(json(&r)["result"], "ok");
    let cookie = r.header("set-cookie");
    assert!(
        cookie.starts_with("seen=yes; Path=/; Max-Age=60; HttpOnly"),
        "{cookie}"
    );

    let r = call(&srv, "missing", serde_json::json!([]), &[]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(json(&r)["error"]["message"], "Not Found");

    let r = call(&srv, "refresh", serde_json::json!([]), &[]).await;
    let v = json(&r);
    assert_eq!(v["revalidated"], true, "{v}");
    assert_eq!(v["revalidation"]["paths"][0]["path"], "/");

    let r = request(
        Method::POST,
        &srv.url("/__krate/action/aunknown"),
        &[
            ("content-type", "application/json"),
            ("x-krate-action", "fetch"),
        ],
        "{\"args\":[]}",
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(json(&r)["error"]["message"], "Server action not found");
    srv.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_endpoint_rejects_other_methods_origins_and_large_bodies() {
    if !prerequisites() {
        return;
    }
    let srv = Running::start_with(fixture(), |c| c.server.max_body_size = 1024).await;
    let url = srv.url(&format!("/__krate/action/{}", id("save")));
    let r = get(&url, &[]).await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(r.header("allow"), "POST");
    let r = call(
        &srv,
        "save",
        serde_json::json!([{ "text": "x" }]),
        &[("origin", "http://evil.test")],
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(
        json(&r)["error"]["message"],
        "cross-site server action rejected"
    );
    let r = call(
        &srv,
        "save",
        serde_json::json!([{ "text": "x" }]),
        &[("sec-fetch-site", "cross-site")],
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let big = "x".repeat(4096);
    let r = call(&srv, "save", serde_json::json!([{ "text": big }]), &[]).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
    srv.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_form_posts_redirect_back_with_flash_state() {
    if !prerequisites() {
        return;
    }
    let srv = Running::start(fixture()).await;
    let host = srv.addr.to_string();
    let referer = srv.url("/?from=form");
    let form = [
        ("content-type", "application/x-www-form-urlencoded"),
        ("host", host.as_str()),
        ("referer", referer.as_str()),
    ];
    // A form post without returned text: 303 back to the page it came from.
    let r = request(
        Method::POST,
        &srv.url(&format!(
            "/__krate/action/{}?__krate_args=%5Bnull%5D",
            id("validate")
        )),
        &form,
        "name=",
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.text());
    assert_eq!(r.header("location"), "/?from=form");
    let flash = r.header("set-cookie").to_owned();
    assert!(flash.starts_with("krate_flash=f1."), "{flash}");
    assert!(flash.contains("HttpOnly") && flash.contains("Max-Age=60"));
    let cookie = flash.split(';').next().unwrap().to_owned();

    // The next page shows the returned state in the form that posted.
    let page = get(
        &srv.url("/"),
        &[("cookie", cookie.as_str()), ("accept-encoding", "br")],
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    // Rendered fresh (not the precompressed file), then compressed.
    assert_eq!(page.header("content-encoding"), "br");
    let mut plain = Vec::new();
    std::io::Read::read_to_end(
        &mut brotli::Decompressor::new(&page.body[..], 4096),
        &mut plain,
    )
    .unwrap();
    let text = String::from_utf8(plain).unwrap();
    assert!(
        text.contains("<div class=\"krate-flash\" role=\"alert\""),
        "{text}"
    );
    assert!(text.contains("<p>Name is required</p>"));
    assert!(!text.contains("hunter2"));
    assert_eq!(page.header("cache-control"), "no-store");
    assert!(
        page.header("set-cookie")
            .starts_with("krate_flash=; Path=/; Max-Age=0")
    );

    // A forged cookie is ignored.
    let page = get(&srv.url("/"), &[("cookie", "krate_flash=f1.AAAA")]).await;
    assert!(!page.text().contains("krate-flash"));

    // A redirect from the action wins over the return path.
    let r = request(
        Method::POST,
        &srv.url(&format!("/__krate/action/{}", id("go"))),
        &form,
        "",
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.header("location"), "/about/");

    // notFound() from a native post: the site's not-found page.
    let r = request(
        Method::POST,
        &srv.url(&format!("/__krate/action/{}", id("missing"))),
        &form,
        "",
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.text().contains("custom missing page"), "{}", r.text());
    assert!(r.header("x-krate-fallback").is_empty());

    // A failure: plain text with a digest.
    let r = request(
        Method::POST,
        &srv.url(&format!("/__krate/action/{}", id("fail"))),
        &form,
        "",
    )
    .await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(r.text().starts_with("Server action failed (digest "));

    // An absolute return path to another site is dropped.
    let evil = [
        ("content-type", "application/x-www-form-urlencoded"),
        ("host", host.as_str()),
        ("referer", "http://evil.test/x"),
    ];
    let r = request(
        Method::POST,
        &srv.url(&format!("/__krate/action/{}", id("remember"))),
        &evil,
        "",
    )
    .await;
    assert_eq!(r.header("location"), "/");
    srv.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_actions_see_their_own_request() {
    if !prerequisites() {
        return;
    }
    let srv = std::sync::Arc::new(Running::start(fixture()).await);
    let mut tasks = Vec::new();
    for i in 0..16 {
        let srv = srv.clone();
        tasks.push(tokio::spawn(async move {
            let tag = format!("req-{i}");
            let ms = (16 - i) * 10;
            let r = call(
                &srv,
                "slow",
                serde_json::json!([ms]),
                &[("x-test-id", tag.as_str())],
            )
            .await;
            (tag, json(&r)["result"].as_str().unwrap_or("").to_owned())
        }));
    }
    for t in tasks {
        let (want, got) = t.await.unwrap();
        assert_eq!(want, got);
    }
    std::sync::Arc::into_inner(srv).unwrap().stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn actions_in_browsers() {
    let Ok(engines) = std::env::var("KRATE_BROWSER") else {
        eprintln!("skipped: set KRATE_BROWSER=chromium (or firefox, webkit, or a list)");
        return;
    };
    if !prerequisites() {
        return;
    }
    let s = Running::start(fixture()).await;
    for engine in engines.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let script =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/actions.mjs");
        let out = tokio::process::Command::new("node")
            .arg(&script)
            .arg(format!("http://{}", s.addr))
            .arg(engine)
            .output()
            .await
            .expect("node");
        assert!(
            out.status.success(),
            "{engine}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{engine}: {e}: {}", String::from_utf8_lossy(&out.stdout)));
        assert!(v.get("failure").is_none(), "{v}");
        // What React shows for the same steps (Go's run.mjs oracle).
        assert_eq!(v["directPending"], "loading", "{v}");
        assert_eq!(v["direct"], "grace", "{v}");
        assert_eq!(
            v["directLog"],
            serde_json::json!(["looked up 2 grace"]),
            "{v}"
        );
        assert_eq!(v["formPending"], "signing", "{v}");
        assert_eq!(v["formError"], "name is required", "{v}");
        assert_eq!(v["formEntries"], serde_json::json!(["Ada"]), "{v}");
        assert_eq!(v["formErrorAfter"], false, "{v}");
        assert_eq!(v["formURL"], "/r19-form/", "{v}");
        assert_eq!(v["nojsURL"], "/", "{v}");
        assert_eq!(v["nojsNotice"], "Name is required", "{v}");
        assert_eq!(v["errors"], serde_json::json!([]), "{v}");
    }
    s.stop().await;
}
