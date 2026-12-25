//! Server code in the server's own process: what only that way has (routes
//! that keep to Node, what the build refuses), and code that has to do the same
//! both ways: Node's modules, web APIs, fetch and the async context.

use std::path::PathBuf;
use std::sync::OnceLock;

use crate::common::*;
use hyper::{Method, StatusCode};

fn project(way: Way, name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = way.dir(name);
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "package.json",
        r#"{"name":"embedded-fixture","private":true,"type":"module"}"#,
    );
    let home = "export default function P() { return <main>home</main>; }\n";
    write(&root, "src/pages/index.tsx", home);
    for (file, text) in files {
        write(&root, file, text);
    }
    let dst = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    krate_diag::paths::link_dir(repo().join("packages/runtime"), &dst).unwrap();
    root
}

fn build(root: &std::path::Path, cfg: krate_config::Config) -> Result<(), String> {
    krate_build::Builder::for_project(root, cfg)
        .build(&krate_build::BuildOptions::default())
        .map(drop)
        .map_err(|f| krate_diag::format_diagnostics(&f.diagnostics))
}

/// Each answers with what it found, which Node decides.
const SAME: &[(&str, &str)] = &[
    (
        "src/api/builtins.ts",
        r#"import { createHash, createHmac, createCipheriv, createDecipheriv, pbkdf2Sync, hkdfSync, timingSafeEqual, randomBytes, randomInt } from 'node:crypto';
import path from 'node:path';
import { fileURLToPath } from 'url';
import { promisify, format } from 'node:util';
import { EventEmitter, once } from 'events';
import { StringDecoder } from 'node:string_decoder';
import qs from 'node:querystring';
import assert from 'node:assert';
export async function GET() {
  const out: Record<string, unknown> = {};
  out.sha = createHash('sha256').update('a').update(Buffer.from('b')).digest('hex');
  out.sha512 = createHash('sha512').update('x').digest('base64url');
  out.mac = createHmac('sha256', 'key').update('data').digest('base64');
  const key = Buffer.alloc(32, 7), iv = Buffer.alloc(12, 1);
  const c = createCipheriv('aes-256-gcm', key, iv);
  c.setAAD(Buffer.from('aad'));
  const sealed = Buffer.concat([c.update('secret', 'utf8'), c.final()]);
  const tag = c.getAuthTag();
  out.sealed = sealed.toString('hex') + '.' + tag.toString('hex');
  const d = createDecipheriv('aes-256-gcm', key, iv);
  d.setAAD(Buffer.from('aad'));
  d.setAuthTag(tag);
  out.opened = Buffer.concat([d.update(sealed), d.final()]).toString();
  out.pbkdf2 = pbkdf2Sync('p', 's', 10, 16, 'sha256').toString('hex');
  out.hkdf = Buffer.from(hkdfSync('sha256', 'k', 's', 'i', 20)).toString('hex');
  out.equal = [timingSafeEqual(Buffer.from('a'), Buffer.from('a')), timingSafeEqual(Buffer.from('a'), Buffer.from('b'))];
  out.random = [randomBytes(8).length, randomInt(5) < 5];
  out.path = [path.posix.join('/a', '..', 'b/c.txt'), path.basename('/x/y.ts', '.ts'), path.extname('a.b.c'), path.posix.relative('/a/b', '/a/c/d')];
  out.url = fileURLToPath(process.platform === 'win32' ? 'file:///C:/a%20b/c' : 'file:///a%20b/c').replace(/\\/g, '/').replace(/^[A-Z]:/, '');
  out.promisify = await promisify((a: number, done: (e: unknown, v: number) => void) => done(null, a + 1))(1);
  out.format = format('%s is %d%% of %j', 'a', 5, { b: 1 });
  const e = new EventEmitter();
  setTimeout(() => e.emit('go', 1, 2), 1);
  out.once = await once(e, 'go');
  const s = new StringDecoder('utf8');
  out.decoder = s.write(Buffer.from([0xe2, 0x82])) + s.end(Buffer.from([0xac]));
  out.qs = [qs.parse('a=1&a=2&b=%20'), qs.stringify({ a: [1, 2], b: 'x y' })];
  try { assert.strictEqual(1, 2, 'not the same'); } catch (e) { out.assert = (e as Error).name; }
  const b = Buffer.from('h\u00e9llo');
  const n = Buffer.alloc(8);
  n.writeUInt32BE(0xdeadbeef, 0);
  n.writeInt16LE(-2, 4);
  out.buffer = [b.toString('hex'), b.toString('base64'), b.toString('latin1'), b.slice(0, 1).toString(), b.indexOf('llo'), Buffer.byteLength('\u20ac'), Buffer.from('zz', 'hex').length, Buffer.compare(Buffer.from('a'), Buffer.from('b')), n.toString('hex'), n.readUInt32BE(0), n.readInt16LE(4), JSON.stringify(Buffer.from('a')), Buffer.concat([Buffer.from('a'), new Uint8Array([98])]).toString(), Buffer.isBuffer(b), b.equals(Buffer.from(b))];
  return Response.json(out);
}
"#,
    ),
    (
        "src/api/locale.ts",
        r#"export function GET() {
  const day = new Date(Date.UTC(2026, 0, 31, 20));
  return Response.json([
    (1234.5).toLocaleString('de-DE'),
    new Intl.NumberFormat('de-DE', { style: 'currency', currency: 'EUR' }).format(1234.5),
    new Intl.NumberFormat('ja-JP', { style: 'currency', currency: 'JPY' }).format(1234),
    day.toLocaleDateString('fr-FR', { dateStyle: 'long', timeZone: 'Asia/Tokyo' }),
    day.toLocaleDateString('en-US', { weekday: 'long', month: 'short', day: 'numeric', timeZone: 'UTC' }),
    new Intl.PluralRules('pl').select(3),
    ['z', '\u00e4', 'a'].sort(new Intl.Collator('sv').compare),
    new Intl.ListFormat('en').format(['a', 'b', 'c']),
  ]);
}
"#,
    ),
    (
        "src/api/web.ts",
        r#"export async function POST(req: Request) {
  const out: Record<string, unknown> = {};
  const copy = req.clone();
  const form = await req.formData();
  const file = form.get('f') as File;
  out.form = [form.get('a'), file.name, file.type, await file.text()];
  out.copied = (await copy.text()).length > 0;
  const upper = new TransformStream<string, string>({ transform(c, to) { to.enqueue(c.toUpperCase()); }, flush(to) { to.enqueue('!'); } });
  const words = new ReadableStream<string>({ start(c) { c.enqueue('a'); c.enqueue('b'); c.close(); } });
  out.piped = await new Response(words.pipeThrough(upper).pipeThrough(new TextEncoderStream())).text();
  const [one, two] = new Response('tee').body!.tee();
  out.tee = [await new Response(one).text(), await new Response(two).text()];
  const sunk: string[] = [];
  await new Response('to sink').body!.pipeThrough(new TextDecoderStream()).pipeTo(new WritableStream({ write(c) { sunk.push(c); } }));
  out.sunk = sunk.join('');
  const k = await crypto.subtle.importKey('raw', new Uint8Array(32), 'AES-GCM', true, ['encrypt', 'decrypt']);
  const iv = new Uint8Array(12);
  const sealed = await crypto.subtle.encrypt({ name: 'AES-GCM', iv }, k, new TextEncoder().encode('text'));
  out.sealed = Buffer.from(sealed).toString('hex');
  out.opened = new TextDecoder().decode(await crypto.subtle.decrypt({ name: 'AES-GCM', iv }, k, sealed));
  out.wrong = await crypto.subtle.decrypt({ name: 'AES-GCM', iv }, k, new Uint8Array(20)).then(() => 'opened', (e) => e.name);
  const hk = await crypto.subtle.importKey('raw', new Uint8Array(8), 'HKDF', false, ['deriveBits']);
  out.hkdf = Buffer.from(await crypto.subtle.deriveBits({ name: 'HKDF', hash: 'SHA-256', salt: new Uint8Array(0), info: new Uint8Array(1) }, hk, 128)).toString('hex');
  const jwk = { kty: 'EC', crv: 'P-256', x: 'f83OJ3D2xF1Bg8vub9tLe1gHMzV76e8Tus9uPHvRVEU', y: 'x_FEzRu9m36HLN_tue659LNpXW6pCyStikYjKIWI5a0' };
  const es = await crypto.subtle.importKey('jwk', jwk, { name: 'ECDSA', namedCurve: 'P-256' }, true, ['verify']);
  // RFC 7515, appendix A.3.
  const text = 'eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ';
  const sig = Buffer.from('DtEhU3ljbEg8L38VWAfUAqOyKAM6-Xx-F4GawxaepmXFCgfTjDxw5djxLa8ISlSApmWQxfKTUJqPP3-Kg6NU1Q', 'base64url');
  const verify = (t: string) => crypto.subtle.verify({ name: 'ECDSA', hash: 'SHA-256' }, es, sig, new TextEncoder().encode(t));
  out.jws = [await verify(text), await verify(text + 'x')];
  const u = new URL('../b?x=1#h', 'https://a.test/c/d/');
  u.searchParams.append('y', '\u00e9 &');
  out.url = [u.href, u.pathname, [...u.searchParams.keys()]];
  out.clone = structuredClone(new Map([[1, { d: new Date(0) }]])).get(1);
  return Response.json(out, { status: 202, headers: [['set-cookie', 'a=1'], ['set-cookie', 'b=2'], ['x-one', 'yes']] });
}
"#,
    ),
    (
        "src/api/context.ts",
        r#"import { AsyncLocalStorage } from 'node:async_hooks';
const store = new AsyncLocalStorage<string>();
const seen = (n: string) => n + ':' + store.getStore();
export async function GET(req: Request) {
  const id = new URL(req.url).searchParams.get('id')!;
  const part = (n: string, ms: number) => store.run(id + n, async () => {
    await new Promise((r) => setTimeout(r, ms));
    const timer = await new Promise((r) => setTimeout(() => r(seen('t')), 1));
    await fetch('GATE', { cache: 'no-store' });
    return [seen(n), timer];
  });
  const parts = await Promise.all([part('a', 3), part('b', 1)]);
  return Response.json([parts, store.getStore() ?? null]);
}
"#,
    ),
    (
        "src/api/fetching.ts",
        r#"export async function GET(req: Request) {
  const base = new URL('/api/upstream', req.url).href;
  const out: Record<string, unknown> = {};
  const moved = await fetch(base + '?to=redirect', { method: 'POST', body: 'x', headers: { authorization: 'a' } });
  out.moved = [moved.status, moved.redirected, new URL(moved.url).search, await moved.json()];
  const manual = await fetch(base + '?to=redirect', { redirect: 'manual' });
  out.manual = [manual.status, new URL(manual.headers.get('location')!, base).search];
  const posted = await fetch(base, { method: 'PUT', body: JSON.stringify({ a: 1 }), headers: { 'content-type': 'application/json', 'x-a': 'b' } });
  out.posted = await posted.json();
  out.big = (await (await fetch(base + '?to=big', { headers: { 'accept-encoding': 'gzip' } })).text()).length;
  out.refused = await fetch('http://127.0.0.1:1/').then(() => 'answered', (e) => [e.name, e.message, e.cause instanceof Error]);
  const c = new AbortController();
  const hung = fetch('GATE', { signal: c.signal }).then(() => 'answered', (e) => e.name);
  c.abort();
  out.aborted = await hung;
  return Response.json(out);
}
"#,
    ),
    (
        "src/api/upstream.ts",
        r#"async function all(req: Request) {
  const to = new URL(req.url).searchParams.get('to');
  if (to === 'redirect') return new Response(null, { status: 302, headers: { location: '/api/upstream?to=here' } });
  if (to === 'big') return new Response('0123456789'.repeat(30000));
  return Response.json({ method: req.method, body: await req.text(), a: req.headers.get('x-a'), auth: req.headers.get('authorization') });
}
export { all as GET, all as POST, all as PUT };
"#,
    ),
    (
        "src/api/legacy.ts",
        r#"export default async function handler(req: any, res: any) {
  if (req.query.go) return res.redirect(303, '/there');
  const chunks: Buffer[] = [];
  for await (const c of req) chunks.push(c);
  res.setHeader('X-Seen', [req.cookies.who, 'b'].join());
  if (req.query.stream) { res.write('one,'); await new Promise((r) => setTimeout(r, 1)); return res.end('two'); }
  res.status(201).json({ body: Buffer.concat(chunks).toString(), query: req.query, method: req.method });
}
"#,
    ),
    (
        "src/api/fails.ts",
        "export function GET() { throw new Error('secret detail'); }\nexport async function POST() { return { plain: true }; }\nexport async function PUT() {}\n",
    ),
];

fn same(way: Way) -> &'static std::path::Path {
    static ROOTS: Roots = [const { OnceLock::new() }; 2];
    way.once(&ROOTS, || {
        let gate = gate().url("embedded");
        let files: Vec<(&str, String)> = SAME
            .iter()
            .map(|(f, t)| (*f, t.replace("GATE", &gate)))
            .collect();
        let files: Vec<(&str, &str)> = files.iter().map(|(f, t)| (*f, t.as_str())).collect();
        let root = project(way, "krate-serve-same", &files);
        build(&root, way.config(&root)).unwrap_or_else(|e| panic!("{e}"));
        root
    })
}

/// Every answer, as text to compare.
async fn answers(way: Way) -> Vec<String> {
    let s = Running::start(same(way)).await;
    let form = "--b\r\ncontent-disposition: form-data; name=\"a\"\r\n\r\n1\r\n--b\r\ncontent-disposition: form-data; name=\"f\"; filename=\"x.txt\"\r\ncontent-type: text/plain\r\n\r\nfile\r\n--b--\r\n";
    let json = [("content-type", "application/json"), ("cookie", "who=ann")];
    let multipart = [("content-type", "multipart/form-data; boundary=b")];
    // Method, path, headers and body.
    type Ask<'a> = (Method, &'a str, &'a [(&'a str, &'a str)], &'a str);
    let asks: &[Ask<'_>] = &[
        (Method::GET, "/api/builtins", &[], ""),
        (Method::POST, "/api/web", &multipart, form),
        (Method::GET, "/api/fetching", &[], ""),
        (Method::POST, "/api/legacy?a=1&a=2", &json, "{\"b\":1}"),
        (Method::GET, "/api/legacy?go=1", &[], ""),
        (Method::GET, "/api/legacy?stream=1", &json, ""),
        (Method::GET, "/api/fails", &[], ""),
        (Method::POST, "/api/fails", &[], ""),
        (Method::PUT, "/api/fails", &[], "x"),
        (Method::DELETE, "/api/fails", &[], ""),
        (Method::OPTIONS, "/api/fails", &[], ""),
        (Method::HEAD, "/api/builtins", &[], ""),
        (Method::GET, "/api/locale", &[], ""),
    ];
    let mut out = Vec::new();
    for (method, path, headers, body) in asks {
        let r = request(method.clone(), &s.url(path), headers, body).await;
        // What a connection says, that to the sidecar included.
        let own = [
            "date",
            "x-request-id",
            "content-length",
            "transfer-encoding",
            "connection",
            "keep-alive",
        ];
        let mut heads: Vec<String> = r
            .headers
            .iter()
            .filter(|(k, _)| !own.contains(&k.as_str()))
            .map(|(k, v)| format!("{k}: {}", v.to_str().unwrap()))
            .collect();
        heads.sort();
        out.push(format!(
            "{method} {path} {}\n{}\n{}",
            r.status,
            heads.join("\n"),
            r.text()
        ));
    }
    s.stop().await;
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_ways_answer_alike() {
    if !prerequisites() {
        return;
    }
    let (node, opon) = (answers(Way::Node).await, answers(Way::Opon).await);
    let pairs = node.iter().zip(&opon).filter(|(node, opon)| node != opon);
    let differ: Vec<String> = pairs
        .map(|(node, opon)| format!("Node: {node}\nOpon: {opon}"))
        .collect();
    assert!(differ.is_empty(), "{}", differ.join("\n\n"));
    assert!(node[0].contains("\"opened\":\"secret\""), "{}", node[0]);
    assert!(node[1].contains("\"jws\":[true,false]"), "{}", node[1]);
    let locale = node.last().unwrap();
    assert!(locale.contains("\"1.234,5\""), "{locale}");
}

async fn the_async_context_follows_each_request(way: Way) {
    if !prerequisites() {
        return;
    }
    let s = Running::start(same(way)).await;
    let mut tasks = Vec::new();
    for id in 0..12 {
        let url = s.url(&format!("/api/context?id={id}-"));
        tasks.push(tokio::spawn(async move { get(&url, &[]).await.text() }));
    }
    for (id, t) in tasks.into_iter().enumerate() {
        let want = format!(r#"[[["a:{id}-a","t:{id}-a"],["b:{id}-b","t:{id}-b"]],null]"#);
        assert_eq!(t.await.unwrap(), want);
    }
    s.stop().await;
}

/// A server without Node: no sidecar starts for a page, a route, middleware
/// and actions. One that asks for it gets it, and only then it is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn node_starts_only_for_what_asks_for_it() {
    if !prerequisites() {
        return;
    }
    let s = Running::start(fixture_for(Way::Opon)).await;
    for path in ["/ssr/", "/about/", "/api/hello", "/stream/"] {
        let r = get(&s.url(path), &[]).await;
        assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.text());
    }
    assert!(s.app.sidecar.get().is_none(), "a sidecar was started");
    s.stop().await;

    let which = "export const GET = () => Response.json(typeof process.versions.node);\n";
    let root = project(
        Way::Opon,
        "krate-serve-mixed",
        &[
            ("src/api/here.ts", which),
            (
                "src/api/node.ts",
                &format!(
                    "import fs from 'node:fs';\nexport const runtime = 'nodejs';\nexport const POST = () => Response.json(fs.existsSync('package.json'));\n{which}"
                ),
            ),
            (
                "src/pages/index.tsx",
                "import { save } from '../actions/a';\nexport const dynamic = 'force-dynamic';\nexport default async function P() { return <main><b id=\"at\">{typeof process.versions.node}</b><form action={save}><button>x</button></form></main>; }\n",
            ),
            (
                "src/pages/node.tsx",
                "export const runtime = 'nodejs';\nexport const dynamic = 'force-dynamic';\nexport default async function P() { return <main><b id=\"at\">{typeof process.versions.node}</b></main>; }\n",
            ),
            (
                "src/actions/a.ts",
                "'use server';\nexport const runtime = 'nodejs';\nexport async function save() { return typeof process.versions.node; }\n",
            ),
        ],
    );
    build(&root, Way::Opon.config(&root)).unwrap_or_else(|e| panic!("{e}"));
    let s = Running::start(&root).await;
    assert!(s.app.sidecar.get().is_some() && s.app.engines.get().is_some());
    for (path, want) in [("/api/here", "undefined"), ("/api/node", "string")] {
        assert_eq!(get(&s.url(path), &[]).await.text(), format!("\"{want}\""));
    }
    let r = request(Method::POST, &s.url("/api/node"), &[], "").await;
    assert_eq!(r.text(), "true");
    for (path, want) in [("/", "undefined"), ("/node/", "string")] {
        let html = get(&s.url(path), &[]).await.text();
        assert!(html.contains(&format!("<b id=\"at\">{want}</b>")), "{html}");
    }
    let id = krate_bundler::actions::action_id("src/actions/a.ts", "save");
    let host = s.addr.to_string();
    let headers = [
        ("content-type", "application/json"),
        ("x-krate-action", "fetch"),
        ("host", host.as_str()),
    ];
    let url = s.url(&format!("/__krate/action/{id}"));
    let r = request(Method::POST, &url, &headers, r#"{"args":[]}"#).await;
    assert!(r.text().contains("\"result\":\"string\""), "{}", r.text());
    s.stop().await;
}

/// Node has no decorators yet, so there is nothing to compare with.
#[tokio::test(flavor = "multi_thread")]
async fn standard_decorators_run() {
    if !prerequisites() {
        return;
    }
    let route = r#"function twice(f: any, c: any) { return function (this: any) { return c.name + 2 * f.call(this); }; }
class A {
  @twice run() { return 21; }
}
export const GET = () => new Response(new A().run() as any);
"#;
    let root = project(
        Way::Opon,
        "krate-serve-decorators",
        &[("src/api/x.ts", route)],
    );
    build(&root, Way::Opon.config(&root)).unwrap_or_else(|e| panic!("{e}"));
    let s = Running::start(&root).await;
    assert_eq!(get(&s.url("/api/x"), &[]).await.text(), "run42");
    s.stop().await;
}

/// What the engine cannot run fails the build, at its place.
#[test]
fn the_build_refuses_what_needs_node() {
    if !prerequisites() {
        return;
    }
    let route = |text: &str, more: &[(&str, &str)]| {
        let mut files = vec![("src/api/x.ts", text)];
        files.extend_from_slice(more);
        let root = project(Way::Opon, "krate-serve-refused", &files);
        build(&root, Way::Opon.config(&root))
            .err()
            .unwrap_or_default()
            .replace('\\', "/")
    };
    let get = "export const GET = () => new Response('x');\n";
    let package = |code: &'static str| {
        [
            (
                "node_modules/dep/package.json",
                r#"{"name":"dep","version":"1.0.0","main":"index.js"}"#,
            ),
            ("node_modules/dep/index.js", code),
        ]
    };
    for (text, more, wants) in [
        (
            "import { db } from '../lib/db';\nexport const GET = () => new Response(db());\n",
            vec![(
                "src/lib/db.ts",
                "// first\nimport { readFileSync } from 'node:fs';\nexport const db = () => readFileSync('x', 'utf8');\n",
            )],
            vec!["src/lib/db.ts:2:", "\"node:fs\" needs Node", "src/api/x.ts"],
        ),
        (
            "import crypto from 'crypto';\nexport const GET = () => new Response(crypto.scryptSync('a', 'b', 8));\n",
            vec![],
            vec!["src/api/x.ts:2:", "scryptSync of \"crypto\" needs Node"],
        ),
        (
            "import dep from 'dep';\nexport const GET = () => new Response(dep());\n",
            package("const net = require('net');\nmodule.exports = () => String(net);\n").to_vec(),
            vec!["dep/index.js:1:", "\"net\" needs Node"],
        ),
        (
            "export const GET = () => new Response(String(new WebSocket('ws://localhost')));\n",
            vec![],
            vec!["src/api/x.ts:1:", "WebSocket is not there"],
        ),
    ] {
        let said = route(text, &more);
        for want in wants
            .iter()
            .chain(&["KR7160", "export const runtime = \"nodejs\""])
        {
            assert!(said.contains(want), "{want:?} is not in: {said}");
        }
        let node = format!("export const runtime = 'nodejs';\n{text}");
        assert_eq!(route(&node, &more), "");
    }
    // Packages are in the bundle; code that is not used does not count.
    let said = route(
        "import { ok } from 'dep';\nexport const GET = () => new Response(ok);\n",
        &[
            (
                "node_modules/dep/package.json",
                r#"{"name":"dep","version":"1.0.0","type":"module","sideEffects":false,"exports":{"node":"./node.js","default":"./index.js"}}"#,
            ),
            (
                "node_modules/dep/index.js",
                "export { ok } from './ok.js';\nexport { bad } from './bad.js';\n",
            ),
            ("node_modules/dep/ok.js", "export const ok = 'x';\n"),
            (
                "node_modules/dep/bad.js",
                "import fs from 'fs';\nexport const bad = fs;\n",
            ),
            (
                "node_modules/dep/node.js",
                "import fs from 'fs';\nexport const ok = fs;\n",
            ),
        ],
    );
    assert_eq!(said, "");
    // With the setting for something else, the route is Node's.
    let root = project(
        Way::Opon,
        "krate-serve-refused-pages",
        &[("src/api/x.ts", &format!("import 'node:fs';\n{get}"))],
    );
    let mut cfg = config(&root);
    cfg.ssr.ssr_runtime = "opon".into();
    build(&root, cfg).unwrap_or_else(|e| panic!("{e}"));
}

/// The build's list of built-in modules is what the engine has.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_build_knows_the_built_in_modules() {
    if !prerequisites() {
        return;
    }
    let mut code = String::from("const all: Record<string, string[]> = {};\n");
    for (name, _) in krate_bundler::embedded::BUILTINS {
        code.push_str(&format!(
            "import * as m_{0} from 'node:{name}';\nall['{name}'] = Object.keys(m_{0}).filter((n) => n !== 'default');\n",
            name.replace('/', "_")
        ));
    }
    code.push_str("export const GET = () => Response.json(all);\n");
    let root = project(
        Way::Opon,
        "krate-serve-builtins",
        &[("src/api/all.ts", &code)],
    );
    build(&root, Way::Opon.config(&root)).unwrap_or_else(|e| panic!("{e}"));
    let s = Running::start(&root).await;
    let r = get(&s.url("/api/all"), &[]).await;
    let all: std::collections::BTreeMap<String, Vec<String>> =
        serde_json::from_slice(&r.body).unwrap_or_else(|_| panic!("{}", r.text()));
    for (name, names) in krate_bundler::embedded::BUILTINS {
        let sorted = |mut v: Vec<String>| {
            v.sort();
            v
        };
        let want = sorted(names.iter().map(|n| (*n).to_owned()).collect());
        assert_eq!(sorted(all[*name].clone()), want, "{name}");
    }
    s.stop().await;
}

both_ways!(the_async_context_follows_each_request);
