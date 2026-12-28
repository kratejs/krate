//! API routes compiled with scriptc (`ssr.apiRuntime: "scriptc"`), served beside
//! the ones that stay on Node. A stand-in for scriptc makes programs that run
//! their source on Node; with `KRATE_TEST_SCRIPTC=1` the real one is used.

use std::path::{Path, PathBuf};

use crate::common::*;
use hyper::{Method, StatusCode};

const STAND_IN: &str = r#"#!/usr/bin/env node
const fs = process.getBuiltinModule('fs');
const [cmd, entry, ...rest] = process.argv.slice(2);
if (cmd === 'coverage') {
  console.log(JSON.stringify({ schema: 'scriptc-diagnostics', schemaVersion: 1, success: true, diagnostics: [] }));
} else {
  const out = rest[rest.indexOf('-o') + 1];
  fs.writeFileSync(out, '#!/bin/sh\nexec node --experimental-strip-types --no-warnings ' + JSON.stringify(entry) + '\n', { mode: 0o755 });
}
"#;

const USER: &str = r#"
import { pad } from '../../lib/pad.ts';
type Ctx = { params: Record<string, string> };
export async function GET(req: Request, ctx: Ctx): Promise<Response> {
  const url = new URL(req.url);
  const h = new Headers({ 'content-type': 'application/json', 'x-reply': 'yes' });
  h.append('set-cookie', 'a=1');
  h.append('set-cookie', 'b=2');
  return new Response(JSON.stringify({ id: pad(ctx.params.id), q: url.searchParams.get('q'), host: url.host, x: req.headers.get('x-test'), secret: req.headers.get('x-krate-host-secret') }), { headers: h });
}
export async function POST(req: Request, ctx: Ctx): Promise<Response> {
  return new Response(await req.text(), { status: 201 });
}
"#;

const STREAM: &str = r#"
export function GET(req: Request): Response {
  const enc = new TextEncoder();
  const s = new ReadableStream<Uint8Array>({ start(c) { c.enqueue(enc.encode('one ')); setTimeout(() => { c.enqueue(enc.encode('two')); c.close(); }, 50); } });
  return new Response(s);
}
"#;

fn site(name: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    for (file, text) in [
        ("package.json", "{\"private\":true,\"type\":\"module\"}"),
        (
            "src/pages/index.tsx",
            "export default function Home() { return <h1>Home</h1>; }\n",
        ),
        (
            "src/lib/pad.ts",
            "export function pad(s: string): string { return '<' + s + '>'; }\n",
        ),
        ("src/api/users/[id].ts", USER),
        ("src/api/stream.ts", STREAM),
        (
            "src/api/slow.ts",
            "export const maxDuration = 1;\nexport async function GET(req: Request): Promise<Response> {\n  await new Promise<void>((r) => { setTimeout(() => r(), 5000); });\n  return new Response('late');\n}\n",
        ),
        (
            "src/api/kept.ts",
            "import { cookies } from '@krate/runtime/server';\nexport async function GET() { return new Response('node ' + ((await cookies()).get('c')?.value ?? '')); }\n",
        ),
    ] {
        write(&root, file, text);
    }
    link_runtime(&root);
    root
}

fn tool(root: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os("KRATE_TEST_SCRIPTC").is_some() {
        return None;
    }
    let tool = root.join("scriptc-stand-in");
    std::fs::write(&tool, STAND_IN).unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    Some(tool)
}

#[tokio::test(flavor = "multi_thread")]
async fn compiled_routes_answer_like_the_ones_on_node() {
    if !prerequisites() {
        return;
    }
    let root = site("krate-serve-scriptc");
    let builder = krate_build::Builder::for_project(&root, config(&root));
    let report = builder
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);
    let tool = tool(&root);
    let built = krate_build::scriptcapi::build(&krate_build::scriptcapi::Options {
        root: &root,
        routes: &builder.server_routes().api,
        strict: false,
        resolver: &Default::default(),
        scriptc: tool.as_deref(),
    })
    .unwrap_or_else(|d| panic!("{d:?}"));
    assert_eq!(built.routes, 3, "{:?}", built.warnings);
    assert_eq!(built.warnings.len(), 1, "{:?}", built.warnings);
    assert!(built.warnings[0].message.contains("@krate/runtime/server"));

    let scriptc = |c: &mut krate_config::Config| c.ssr.api_runtime = "scriptc".into();
    let s = Running::start_with(&root, scriptc).await;
    let on_node = get(&s.url("/api/kept"), &[("cookie", "c=5")]).await;
    assert_eq!(on_node.text(), "node 5");
    let r = get(
        &s.url("/api/users/7%20a?q=x"),
        &[("x-test", "hi"), ("x-krate-host-secret", "mine")],
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(v["id"], "<7 a>");
    assert_eq!(v["q"], "x");
    assert_eq!(v["x"], "hi");
    assert_eq!(v["secret"], serde_json::Value::Null);
    assert!(s.url("/").contains(v["host"].as_str().unwrap()), "{v}");
    assert_eq!(r.header("x-reply"), "yes");
    assert_eq!(r.headers.get_all("set-cookie").iter().count(), 2);
    let r = request(Method::POST, &s.url("/api/users/7"), &[], "body").await;
    assert_eq!((r.status, r.text().as_str()), (StatusCode::CREATED, "body"));
    let r = request(Method::DELETE, &s.url("/api/users/7"), &[], "").await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(r.header("allow"), "GET, HEAD, POST, OPTIONS");
    let r = request(Method::HEAD, &s.url("/api/users/7"), &[], "").await;
    assert_eq!((r.status, r.body.len()), (StatusCode::OK, 0));
    assert_eq!(get(&s.url("/api/stream"), &[]).await.text(), "one two");
    assert_eq!(
        get(&s.url("/api/slow"), &[]).await.status,
        StatusCode::GATEWAY_TIMEOUT
    );
    s.stop().await;

    // Without the program every route runs on Node.
    std::fs::remove_file(built.program.unwrap()).unwrap();
    let s = Running::start_with(&root, scriptc).await;
    let r = request(Method::POST, &s.url("/api/users/7"), &[], "body").await;
    assert_eq!((r.status, r.text().as_str()), (StatusCode::CREATED, "body"));
    s.stop().await;
}
