//! Server components that call server actions: the function runs in the
//! render, on the server, with its arguments and result as they are, and
//! sees the page's request. The browser keeps calling the endpoint, also
//! from a client component of the same page.

use std::path::{Path, PathBuf};
use std::time::Duration;

use hyper::{Method, StatusCode};
use serde_json::json;

use crate::common::*;

fn project(name: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    let w = |rel: &str, text: &str| write(&root, rel, text);
    w(
        "package.json",
        r#"{"name":"server-calls","private":true,"type":"module"}"#,
    );
    w(
        "src/lib/money.ts",
        "export class Money { constructor(public n: number) {} }\n",
    );
    w(
        "src/actions/notes.ts",
        r#"'use server';
import { cookies, headers, notFound, redirect } from '@krate/runtime/server';
import { Money } from '../lib/money';

export async function total(list: Map<string, number>) {
  const who = (await cookies()).get('who')?.value ?? 'nobody';
  return { list, money: new Money(list.size), who, via: (await headers()).get('x-via') };
}

export async function gate(to: string) {
  if (to === 'gone') notFound();
  if (to === 'move') redirect('/fixed/');
  return 'open';
}

export async function add(n: number) {
  return 'added ' + n + ' for ' + ((await cookies()).get('who')?.value ?? 'nobody');
}

export const names = async () => ['ada', 'grace'];
"#,
    );
    w(
        "src/components/Caller.tsx",
        r#"'use client';
import { useState } from 'react';
import { add } from '../actions/notes';
export default function Caller() {
  const [text, setText] = useState('idle');
  return <p><button id="call" onClick={async () => setText(await add(2))}>call</button><i id="cli">{text}</i></p>;
}
"#,
    );
    w(
        "src/pages/_layout.tsx",
        r#"import { names } from '../actions/notes';
export default async function Layout({ children }: any) {
  return <div><header id="names">{(await names()).join(' ')}</header>{children}</div>;
}
"#,
    );
    w(
        "src/pages/notes/[to].tsx",
        r#"import { add, gate, total } from '../../actions/notes';
import Caller from '../../components/Caller';
import { Money } from '../../lib/money';
export const dynamic = 'force-dynamic';
export default async function Page({ params }: any) {
  const { to } = await params;
  const list = new Map([[to, 1]]);
  const r = await total(list);
  const state = await gate(to);
  // Not a value a form could carry.
  const loud = (s: string) => s.toUpperCase();
  async function shout(list: Map<string, number>) {
    'use server';
    return loud(to) + (list.has(to) ? '!' : '?');
  }
  async function rename(data: FormData) {
    'use server';
    return { was: to, name: String(data.get('name')) };
  }
  return <main>
    <b id="srv">{[r.list === list, r.money instanceof Money, r.who, r.via, state].join(' ')}</b>
    <b id="own">{await shout(list)}</b>
    <b id="bound">{await add.bind(null, 7)()}</b>
    <form id="add" action={add}><button>Add</button></form>
    <form id="rename" action={rename}><button>Rename</button></form>
    <Caller />
  </main>;
}
"#,
    );
    w(
        "src/pages/fixed.tsx",
        r#"import { add, names } from '../actions/notes';
export const dynamic = 'force-static';
export default async function Fixed() {
  return <main><b id="built">{(await names()).length}</b><form action={add}><button>Add</button></form></main>;
}
"#,
    );
    w(
        "src/pages/404.tsx",
        "export default function NotFound() { return <p>nothing here</p>; }\n",
    );
    let dst = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    krate_diag::paths::link_dir(repo().join("packages/runtime"), &dst).unwrap();
    krate_build::Builder::for_project(&root, config(&root))
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    root
}

/// What the pages say on a running server.
async fn check(base: &str) {
    let with = &[("cookie", "who=ada"), ("x-via", "test")];
    let page = get(&format!("{base}/notes/x/"), with).await;
    let t = page.text();
    assert_eq!(page.status, StatusCode::OK, "{t}");
    for want in [
        "<header id=\"names\">ada grace</header>",
        "<b id=\"srv\">true true ada test open</b>",
        "<b id=\"own\">X!</b>",
        "<b id=\"bound\">added 7 for ada</b>",
    ] {
        assert!(t.contains(want), "{want} is not in {t}");
    }
    // The forms still post to their endpoints.
    let id = krate_bundler::actions::action_id("src/actions/notes.ts", "add");
    assert!(
        t.contains(&format!("action=\"/__krate/action/{id}\"")),
        "{t}"
    );
    assert!(t.contains("?__krate_args="), "{t}");
    let gone = get(&format!("{base}/notes/gone/"), with).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    assert!(gone.text().contains("nothing here"), "{}", gone.text());
    let moved = get(&format!("{base}/notes/move/"), with).await;
    assert_eq!(moved.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(moved.header("location"), "/fixed/");
    // The endpoint runs the same function for the browser.
    let host = base.trim_start_matches("http://");
    let call = request(
        Method::POST,
        &format!("{base}/__krate/action/{id}"),
        &[
            ("content-type", "application/json"),
            ("x-krate-action", "fetch"),
            ("cookie", "who=ada"),
            ("host", host),
        ],
        r#"{"args":[2]}"#,
    )
    .await;
    assert!(call.text().contains("added 2 for ada"), "{}", call.text());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_component_runs_the_action_itself() {
    if !prerequisites() {
        return;
    }
    let root = project("krate-serve-server-calls");
    let s = Running::start(&root).await;
    let base = format!("http://{}", s.addr);
    let built = std::fs::read_to_string(root.join("dist/fixed/index.html")).unwrap();
    assert!(built.contains("<b id=\"built\">2</b>"), "{built}");
    assert!(built.contains("action=\"/__krate/action/"), "{built}");
    check(&base).await;
    // The browser's code calls the endpoint and holds nothing of the action.
    let mut scripts = String::new();
    for e in std::fs::read_dir(root.join("dist/assets"))
        .unwrap()
        .flatten()
    {
        scripts += &std::fs::read_to_string(e.path()).unwrap_or_default();
    }
    assert!(!scripts.contains("added "), "{scripts}");
    if let Ok(engines) = std::env::var("KRATE_BROWSER") {
        let cases = json!([[
            ["/notes/x/", {"#own": "X!", "#cli": "idle"}],
            ["#call", {"#own": "X!", "#cli": "added 2 for nobody"}],
        ]]);
        drive(s.addr, "", &engines, &cases).await;
    }
    s.stop().await;

    let files = krate_build::deploy::emit("node", &config(&root), &root, &root.join("dist"), false)
        .unwrap();
    let server = root.join("dist/.krate/server/server.mjs");
    assert!(files.contains(&server), "{files:?}");
    let (_child, base) = node_server(&server).await;
    check(&base).await;
}

/// Starts a deployed `server.mjs`; it ends with the returned value.
async fn node_server(server: &Path) -> (tokio::process::Child, String) {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let child = tokio::process::Command::new("node")
        .arg(server)
        .env("PORT", port.to_string())
        .env("HOST", "127.0.0.1")
        .env("KRATE_ACTION_SECRET", "a-test-secret-of-32-characters!!")
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("node");
    for _ in 0..600 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            return (child, format!("http://127.0.0.1:{port}"));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("server.mjs did not listen");
}
