//! Inline server actions end to end (Go's TestInlineServerActionsE2E and
//! TestInlineServerActionStaticPage): a function whose body starts with
//! "use server" inside a component is hoisted into an action bundle. On a
//! page rendered per request the values it closes over are sealed into
//! its form's URL and never reach the HTML or the client; posting the
//! form runs the action with them. On a prerendered page an action that
//! captures nothing is an ordinary endpoint.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use hyper::{Method, StatusCode};

const SECRET: &str = "sk-live-INLINE-SECRET-9137";
const BODY_MARKER: &str = "INLINE_ACTION_BODY_ONLY";

fn project(root: &Path) {
    write(
        root,
        "package.json",
        r#"{"name":"inline-actions","private":true,"type":"module"}"#,
    );
    write(
        root,
        "src/lib/greet.ts",
        "export function greet(name: string) { return \"hello \" + name; }\n",
    );
    write(
        root,
        "src/components/Danger.tsx",
        r#"export async function Danger({ projectId }: { projectId: string }) {
  async function remove() {
    'use server';
    return { removed: projectId };
  }
  return <form action={remove}><button>Delete</button></form>;
}
"#,
    );
    write(
        root,
        "src/pages/projects/[id].tsx",
        &format!(
            r#"import {{ greet }} from '../../lib/greet';
import {{ Danger }} from '../../components/Danger';
export const dynamic = 'force-dynamic';
const PREFIX = "project:";
export default async function Project({{ params }}: any) {{
  const {{ id }} = await params;
  const apiToken = "{SECRET}";
  const owner = {{ name: "ada lovelace", since: new Date(0), nick: undefined as string | undefined }};
  async function rename(formData: FormData) {{
    'use server';
    return {{ key: PREFIX + id, apiToken, owner, nickKept: "nick" in owner, sinceIsDate: owner.since instanceof Date, name: String(formData.get("name")), hi: greet("x"), m: "{BODY_MARKER}".length }};
  }}
  async function archive() {{
    'use server';
    return {{ archived: id }};
  }}
  return <article>
    <form action={{rename}}><input name="name" /><button>Rename</button></form>
    <form action={{archive}}><button>Archive</button></form>
    <form action={{async () => {{ 'use server'; return {{ signedOut: true }}; }}}}><button>Sign out</button></form>
    <Danger projectId={{id}} />
  </article>;
}}
"#
        ),
    );
    write(
        root,
        "src/pages/account.tsx",
        r#"export default function Account() {
  return <main>
    <form action={async () => { 'use server'; return { out: true }; }}><button>Sign out</button></form>
    <form action={signOutAll}><button>All</button></form>
  </main>;
  async function signOutAll() { 'use server'; return { all: true }; }
}
"#,
    );
}

fn link_runtime(root: &Path) {
    let dst = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(repo().join("packages/runtime"), &dst).unwrap();
}

fn build(name: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    project(&root);
    link_runtime(&root);
    let report = krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);
    root
}

fn form_actions(html: &str) -> Vec<String> {
    html.match_indices("<form")
        .filter_map(|(i, _)| {
            let tag = &html[i..i + html[i..].find('>')?];
            let at = tag.find("action=\"")? + "action=\"".len();
            let v = &tag[at..at + tag[at..].find('"')?];
            Some(
                v.replace("&amp;", "&")
                    .replace("&#34;", "\"")
                    .replace("&quot;", "\""),
            )
        })
        .collect()
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn inline_actions_seal_their_captures_and_run_on_the_server() {
    if !prerequisites() {
        return;
    }
    let root = build("krate-serve-inline-actions");
    let dist = root.join("dist");

    // The prerendered page: two plain endpoints, no token.
    let account = std::fs::read_to_string(dist.join("account/index.html")).unwrap();
    let static_forms = form_actions(&account);
    assert_eq!(static_forms.len(), 2, "{account}");
    for f in &static_forms {
        assert!(
            f.starts_with("/__krate/action/a") && !f.contains('?'),
            "{f}"
        );
    }
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dist.join(".krate/actions/manifest.json")).unwrap(),
    )
    .unwrap();
    let inline = manifest["actions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["inline"] == true)
        .count();
    assert_eq!(inline, 6, "{manifest}");

    // The action bodies stay on the server.
    let mut files = Vec::new();
    walk(&dist, &mut files);
    for f in files {
        let rel = f
            .strip_prefix(&dist)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if rel.starts_with(".krate") {
            continue;
        }
        let text = String::from_utf8_lossy(&std::fs::read(&f).unwrap()).into_owned();
        assert!(!text.contains(BODY_MARKER), "action body in {rel}");
    }

    let s = Running::start(&root).await;
    let page = get(&s.url("/projects/p1/"), &[]).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text());
    let html = page.text();
    for plain in [SECRET, "ada lovelace", "1970-01-01"] {
        assert!(!html.contains(plain), "{plain} leaked into the HTML");
    }
    let forms = form_actions(&html);
    assert_eq!(forms.len(), 4, "{html}");
    assert!(
        forms[0].contains("?__krate_args=") && forms[1].contains("?__krate_args="),
        "{forms:?}"
    );
    assert!(!forms[2].contains('?'), "{forms:?}");

    let host = s.addr.to_string();
    let post = |target: String, body: &'static str| {
        let url = s.url(&target);
        let host = host.clone();
        async move {
            request(
                Method::POST,
                &url,
                &[
                    ("content-type", "application/x-www-form-urlencoded"),
                    ("x-krate-action", "fetch"),
                    ("accept", "application/json"),
                    ("host", host.as_str()),
                ],
                body,
            )
            .await
        }
    };
    let r = post(forms[0].clone(), "name=New+name").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    let want = serde_json::json!({
        "apiToken": SECRET, "hi": "hello x", "key": "project:p1", "name": "New name",
        "nickKept": true, "owner": { "name": "ada lovelace", "since": "1970-01-01T00:00:00.000Z" },
        "sinceIsDate": true, "m": BODY_MARKER.len(),
    });
    assert_eq!(v["result"], want, "{v}");
    let r = post(forms[1].clone(), "").await;
    assert!(r.text().contains("\"archived\":\"p1\""), "{}", r.text());
    let r = post(forms[3].clone(), "").await;
    assert!(r.text().contains("\"removed\":\"p1\""), "{}", r.text());
    let r = post(forms[2].clone(), "").await;
    assert!(r.text().contains("\"signedOut\":true"), "{}", r.text());
    let r = post(static_forms[1].clone(), "").await;
    assert!(r.text().contains("\"all\":true"), "{}", r.text());

    // A token is bound to its action: another action's is refused, and so
    // is a capturing action without one.
    let token = forms[0].split("__krate_args=").nth(1).unwrap().to_owned();
    let archive = forms[1].split('?').next().unwrap();
    let r = post(format!("{archive}?__krate_args={token}"), "").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text());
    let r = post(forms[0].split('?').next().unwrap().to_owned(), "").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text());
    s.stop().await;
}

#[test]
fn captures_in_a_prerendered_component_are_kr7001() {
    if !prerequisites() {
        return;
    }
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-inline-kr7001");
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "package.json",
        r#"{"name":"x","private":true,"type":"module"}"#,
    );
    write(
        &root,
        "src/pages/p.tsx",
        "export default function P({ id }: { id: string }) {\n  return <form action={async () => { 'use server'; return id; }} />;\n}\n",
    );
    link_runtime(&root);
    let diags = match krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
    {
        Ok(r) => r.diagnostics,
        Err(f) => f.diagnostics,
    };
    assert!(
        diags.iter().any(|d| d.code.as_str() == "KR7001"),
        "{diags:?}"
    );
}

/// Go's hoistIslandInlineActions: a capturing inline action in a module a
/// Preact island bundles (it renders a React package component) is KR7001
/// at build time; it would post without its captures.
#[test]
fn captures_in_a_react_package_island_module_are_kr7001() {
    if !prerequisites() {
        return;
    }
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-inline-island-kr7001");
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "package.json",
        r#"{"name":"x","private":true,"type":"module"}"#,
    );
    write(
        &root,
        "node_modules/react-ui/package.json",
        r#"{"name":"react-ui","version":"1.0.0","main":"index.js","peerDependencies":{"react":"^19.0.0"}}"#,
    );
    write(
        &root,
        "node_modules/react-ui/index.js",
        "import * as React from 'react';\nexport function Note(p) { return React.createElement('small', null, p.children); }\n",
    );
    write(
        &root,
        "src/components/Card.tsx",
        r#"import { Note } from 'react-ui';
export async function Card({ id }: { id: string }) {
  return <form action={async () => { 'use server'; return id; }}><Note>{id}</Note><button>go</button></form>;
}
"#,
    );
    write(
        &root,
        "src/pages/index.tsx",
        "import { Card } from '../components/Card';\nexport default async function P() { return <main><Card id=\"a\" /></main>; }\n",
    );
    link_runtime(&root);
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        repo()
            .join("examples/node_modules/preact")
            .canonicalize()
            .unwrap(),
        root.join("node_modules/preact"),
    )
    .unwrap();
    let diags = match krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
    {
        Ok(r) => r.diagnostics,
        Err(f) => f.diagnostics,
    };
    assert!(
        diags
            .iter()
            .any(|d| d.code.as_str() == "KR7001" && d.message.contains("client island")),
        "{diags:?}"
    );
}
