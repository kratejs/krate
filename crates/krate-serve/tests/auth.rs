//! `@krate/auth` under `krate serve`: the real package in a built app, with
//! route protection, rate limits and post-quantum operations in the server.

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::*;
use hyper::{Method, StatusCode};
use krate_config::model::{AuthProtect, Config};

const SECRET: &str = "integration-secret-with-plenty-of-entropy-0123456789";
const COOKIE: &str = "krate-auth.session-token";

/// The app's instance: any email signs in with the password "pw", and
/// `admin@...` has the admin role. `extra` adds options.
fn auth_ts(extra: &str) -> String {
    format!(
        r#"import {{ defineAuth, credentials }} from "@krate/auth";
export const auth = defineAuth({{
  secret: "{SECRET}",
  trustHost: true,
  logger: {{ warn() {{}}, error() {{}} }},
  providers: [credentials({{
    authorize: async (c) => c.password === "pw"
      ? {{ id: "id-" + c.email, email: c.email, name: "Ada", role: String(c.email).startsWith("admin") ? "admin" : "member" }}
      : null,
  }})],
  {extra}
}});
"#
    )
}

/// The middleware as the documentation has it.
const DOCUMENTED: &str = r#"import { auth } from "./auth";

export function middleware(request: Request) {
  return auth.middleware(request);
}
"#;

fn auth_dist() -> bool {
    if repo().join("packages/auth/dist/index.js").is_file() {
        return true;
    }
    if std::env::var("KRATE_REQUIRE_E2E").is_ok_and(|v| v == "1") {
        panic!("KRATE_REQUIRE_E2E=1: @krate/auth is not built (pnpm build)");
    }
    eprintln!("skipped: @krate/auth is not built");
    false
}

fn configure(cfg: &mut Config) {
    let rule = |source: &str| AuthProtect {
        source: source.into(),
        ..Default::default()
    };
    cfg.auth.pages.sign_in = "/login".into();
    cfg.auth.rate_limit.max = 4;
    cfg.auth.protect = vec![
        AuthProtect {
            roles: vec!["admin".into()],
            ..rule("/admin")
        },
        rule("/dashboard"),
        rule("/live"),
        rule("/timed"),
        rule("/api/me"),
    ];
}

fn project(name: &str, auth: &str, middleware: &str) -> Option<PathBuf> {
    if !prerequisites() || !auth_dist() {
        return None;
    }
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("krate-serve-auth-{name}"));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "package.json",
        r#"{"name":"auth-fixture","private":true,"type":"module"}"#,
    );
    let modules = root.join("node_modules/@krate");
    std::fs::create_dir_all(&modules).unwrap();
    #[cfg(unix)]
    for p in ["runtime", "auth"] {
        std::os::unix::fs::symlink(repo().join("packages").join(p), modules.join(p)).unwrap();
    }
    write(&root, "src/auth.ts", auth);
    write(&root, "src/middleware.ts", middleware);
    for (page, text) in [
        ("index", "home"),
        ("login", "log in"),
        ("dashboard", "members only"),
        ("admin", "admins only"),
    ] {
        write(
            &root,
            &format!("src/pages/{page}.tsx"),
            &format!("export default function P() {{ return <main><h1>{text}</h1></main>; }}\n"),
        );
    }
    for (page, config) in [
        ("live", "export const dynamic = 'force-dynamic';"),
        ("timed", "export const revalidate = 60;"),
    ] {
        write(
            &root,
            &format!("src/pages/{page}.tsx"),
            &format!(
                "import {{ auth }} from '../auth';\n{config}\nexport default async function P() {{ const s = {}; return <main><p id=\"who\">{{s ? s.user.email : 'nobody'}}</p></main>; }}\n",
                if page == "live" {
                    "await auth.auth()"
                } else {
                    "null as any"
                }
            ),
        );
    }
    write(
        &root,
        "src/api/auth/[...all].ts",
        "import { auth } from '../../auth';\nexport const GET = auth.handlers.GET;\nexport const POST = auth.handlers.POST;\n",
    );
    let me = r#"import { auth } from '../auth';
export async function GET(req: Request) {
  const s = await auth.auth(req);
  return Response.json({ email: s?.user.email ?? null, role: s?.user.role ?? null, verified: req.headers.has('x-krate-auth-session'), forged: req.headers.get('x-krate-auth-session') === 'forged' });
}
"#;
    write(&root, "src/api/me.ts", me);
    write(&root, "src/api/open.ts", me);
    write(
        &root,
        "src/api/pqc.ts",
        r#"import { pqc } from '@krate/auth/pqc';
import { generateKemKey, openSealedString, sealTo } from '@krate/auth/seal';
export async function GET() {
  const host = (globalThis as any)[Symbol.for('krate.auth.host')];
  const out: Record<string, unknown> = {};
  const provider = pqc();
  const b64 = (b: Uint8Array) => Buffer.from(b).toString('base64url');
  for (const alg of ['ML-DSA-44', 'ML-DSA-65', 'ML-DSA-87'] as const) {
    const s = provider.signature!(alg)!;
    const key = await s.generateKey!();
    const message = new TextEncoder().encode('hello');
    const signature = await s.sign!(key.privateKey, message);
    const direct = await host.crypto({ op: 'verify', alg, publicKey: b64(key.publicKey), message: b64(message), signature: b64(signature) });
    out[alg] = direct.valid && (await s.verify(key.publicKey, message, signature)) && !(await s.verify(key.publicKey, new Uint8Array(1), signature));
  }
  const crypto = [provider];
  for (const alg of ['ML-KEM-768', 'ML-KEM-1024', 'X-Wing'] as const) {
    const key = await generateKemKey(alg, { crypto });
    const sealed = await sealTo(key, 'secret', { crypto, context: 'c' });
    const kem = provider.kem!(alg)!;
    const pub = new Uint8Array(Buffer.from(key.publicKey, 'base64url'));
    const priv = new Uint8Array(Buffer.from(key.privateKey, 'base64url'));
    const { sharedSecret, ciphertext } = await kem.encapsulate(pub);
    const same = b64(await kem.decapsulate(priv, ciphertext)) === b64(sharedSecret);
    out[alg] = same && (await openSealedString(key, sealed, { crypto, context: 'c' })) === 'secret' && (await openSealedString(key, sealed, { crypto, context: 'd' })) === null;
  }
  let refused = '';
  try { await host.crypto({ op: 'sign', alg: 'none' }); } catch (e) { refused = String((e as Error).message); }
  out.refused = refused;
  return Response.json(out);
}
"#,
    );
    let mut cfg = config(&root);
    configure(&mut cfg);
    let report = krate_build::Builder::for_project(&root, cfg)
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);
    Some(root)
}

async fn start(root: &Path, edit: impl FnOnce(&mut Config)) -> Running {
    Running::start_with(root, |cfg| {
        configure(cfg);
        edit(cfg);
    })
    .await
}

fn set_cookies(r: &Res) -> Vec<String> {
    r.headers
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned())
        .filter(|c| !c.ends_with('='))
        .collect()
}

/// Posts the credentials form; `ip` is what a trusted proxy reports.
async fn attempt(s: &Running, email: &str, password: &str, ip: &str) -> Res {
    let csrf = get(&s.url("/api/auth/csrf"), &[]).await;
    let token: serde_json::Value = serde_json::from_slice(&csrf.body).unwrap();
    let cookie = set_cookies(&csrf).join("; ");
    let body = serde_json::json!({ "email": email, "password": password, "csrfToken": token["csrfToken"] });
    request(
        Method::POST,
        &s.url("/api/auth/callback/credentials"),
        &[
            ("cookie", &cookie),
            ("content-type", "application/json"),
            ("x-forwarded-for", ip),
        ],
        &body.to_string(),
    )
    .await
}

async fn sign_in(s: &Running, email: &str) -> String {
    let r = attempt(s, email, "pw", "192.0.2.1").await;
    let cookie = set_cookies(&r)
        .into_iter()
        .find(|c| c.starts_with(COOKIE))
        .unwrap_or_else(|| panic!("no session cookie: {} {}", r.status, r.text()));
    cookie
}

fn location(r: &Res) -> &str {
    r.header("location")
}

#[tokio::test(flavor = "multi_thread")]
async fn protect_rules_hold_and_pages_need_no_javascript() {
    let Some(root) = project("main", &auth_ts(""), DOCUMENTED) else {
        return;
    };
    let s = start(&root, |_| {}).await;
    assert!(
        s.app.auth.gate().is_some(),
        "the documented middleware is recognised"
    );
    let user = sign_in(&s, "user@example.test").await;
    let admin = sign_in(&s, "admin@example.test").await;

    // Anonymous: pages redirect, APIs and JSON clients get 401.
    let r = get(&s.url("/dashboard/?tab=1"), &[]).await;
    assert_eq!(r.status, StatusCode::FOUND);
    assert_eq!(
        location(&r),
        format!(
            "http://{}/login?callbackUrl=%2Fdashboard%2F%3Ftab%3D1",
            s.addr
        )
    );
    assert_eq!(r.header("cache-control"), "no-store");
    for (path, accept) in [("/api/me", "*/*"), ("/dashboard/", "application/json")] {
        let r = get(&s.url(path), &[("accept", accept)]).await;
        assert_eq!(
            (r.status, r.text().as_str()),
            (StatusCode::UNAUTHORIZED, r#"{"error":"unauthorized"}"#)
        );
    }
    assert_eq!(get(&s.url("/"), &[]).await.status, StatusCode::OK);
    assert_eq!(get(&s.url("/login/"), &[]).await.status, StatusCode::OK);

    // The sidecar sees who it is without decrypting the cookie, on
    // protected and open routes alike.
    let signed = [("cookie", user.as_str())];
    for path in ["/api/me", "/api/open"] {
        let r: serde_json::Value =
            serde_json::from_slice(&get(&s.url(path), &signed).await.body).unwrap();
        assert_eq!(r["email"], "user@example.test", "{path}");
        assert_eq!(
            (&r["role"], &r["verified"]),
            (&"member".into(), &true.into()),
            "{path}"
        );
    }
    let r = get(&s.url("/live/"), &signed).await;
    assert!(r.text().contains("user@example.test"), "{}", r.text());

    // Headers a client makes up are gone before anything reads them.
    let mut payload = serde_json::json!({ "email": null });
    for (k, v) in [
        ("x-krate-auth-session", "forged"),
        ("X-Krate-Auth-Session", "a.b"),
    ] {
        let r = get(&s.url("/api/open"), &[(k, v)]).await;
        payload = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(
            (&payload["email"], &payload["verified"], &payload["forged"]),
            (&serde_json::Value::Null, &false.into(), &false.into())
        );
        assert_eq!(
            get(&s.url("/dashboard/"), &[(k, v)]).await.status,
            StatusCode::FOUND
        );
    }
    assert!(payload["role"].is_null());

    // A session header taken from one visitor is worth nothing to another.
    let mut bad = user.clone().into_bytes();
    let at = COOKIE.len() + 100;
    bad[at] = if bad[at] == b'A' { b'B' } else { b'A' };
    let bad = String::from_utf8(bad).unwrap();
    assert_eq!(
        get(&s.url("/dashboard/"), &[("cookie", &bad)]).await.status,
        StatusCode::FOUND
    );

    // Neither spelling a path differently nor a Host with a path in it
    // reaches a page.
    for p in [
        "/dashboard/index.html",
        "/%64ashboard/",
        "/x/..%2fdashboard/",
        "//dashboard/",
        "/dashboard%2f",
    ] {
        let r = get(&s.url(p), &[]).await;
        assert!(!r.text().contains("members only"), "{p}: {}", r.status);
    }
    let r = get(&s.url("/dashboard/"), &[("host", "a.test/api/auth/x?")]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    // Protected ISR pages are cached here, not in shared caches.
    for _ in 0..2 {
        let r = get(&s.url("/timed/"), &signed).await;
        assert_eq!(
            (r.status, r.header("cache-control")),
            (StatusCode::OK, "private, no-cache")
        );
    }

    // Without the sidecar the rules hold and static and cached pages serve.
    s.app
        .sidecar
        .get()
        .unwrap()
        .stop(Duration::from_secs(3))
        .await;
    let r = get(&s.url("/dashboard/"), &signed).await;
    assert_eq!(
        (r.status, r.header("cache-control")),
        (StatusCode::OK, "private, no-cache")
    );
    assert!(r.text().contains("members only"));
    assert_eq!(get(&s.url("/timed/"), &signed).await.status, StatusCode::OK);
    assert_eq!(
        get(&s.url("/dashboard/"), &[]).await.status,
        StatusCode::FOUND
    );
    let r = get(&s.url("/admin/"), &signed).await;
    assert_eq!(
        (r.status, r.text().as_str()),
        (StatusCode::FORBIDDEN, "forbidden\n")
    );
    let r = get(&s.url("/admin/"), &[("cookie", &admin)]).await;
    assert!(r.text().contains("admins only"));
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_in_attempts_are_limited_before_the_sidecar() {
    let Some(root) = project("limit", &auth_ts(""), DOCUMENTED) else {
        return;
    };
    // Four attempts per window, three workers with a memory each.
    let s = start(&root, |c| {
        c.server.trust_proxy = true;
        c.ssr.api_workers = 3;
    })
    .await;

    // One address, many emails.
    for i in 0..4 {
        let r = attempt(
            &s,
            &format!("u{i}@example.test"),
            "no",
            "9.9.9.9, 192.0.2.10",
        )
        .await;
        assert_ne!(r.status, StatusCode::TOO_MANY_REQUESTS, "{i}");
    }
    // The address is the one the proxy saw, not the one the client claims.
    let r = attempt(&s, "u5@example.test", "pw", "8.8.8.8, 192.0.2.10").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(v["error"], "RateLimited");
    assert!((1..=60).contains(&r.header("retry-after").parse::<u32>().unwrap()));

    // A form post lands on the error page.
    let form = [
        ("content-type", "application/x-www-form-urlencoded"),
        ("x-forwarded-for", "192.0.2.10"),
    ];
    let url = s.url("/api/auth/callback/credentials");
    let r = request(Method::POST, &url, &form, "email=a").await;
    assert_eq!(r.status, StatusCode::FOUND);
    assert_eq!(
        location(&r),
        format!("http://{}/api/auth/error?error=RateLimited", s.addr)
    );

    // One email, many addresses: whichever worker answers, it is one count.
    for i in 0..4 {
        let r = attempt(&s, "Target@example.test", "no", &format!("198.51.100.{i}")).await;
        assert_ne!(r.status, StatusCode::TOO_MANY_REQUESTS, "{i}");
    }
    let r = attempt(&s, "target@example.test", "pw", "198.51.100.99").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.text());

    // Other addresses and endpoints are unaffected.
    assert!(!sign_in(&s, "free@example.test").await.is_empty());

    // The flood never needs the sidecar.
    s.app
        .sidecar
        .get()
        .unwrap()
        .stop(Duration::from_secs(3))
        .await;
    let json = [
        ("content-type", "application/json"),
        ("x-forwarded-for", "192.0.2.10"),
    ];
    for _ in 0..20 {
        let r = request(Method::POST, &url, &json, "{}").await;
        assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    }
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hooks_only_javascript_has_still_run() {
    // `authorized` decides, through an arrow function wrapper.
    let Some(root) = project(
        "authorized",
        &auth_ts(
            "callbacks: { authorized: ({ request, auth }) => new URL(request.url).pathname.startsWith('/login') || Boolean(auth && auth.user.role === 'admin') },",
        ),
        "import { auth } from \"./auth\";\nexport const middleware = (request: Request) => auth.middleware(request);\nexport const config = { matcher: [\"/((?!api/auth).*)\"] };\n",
    ) else {
        return;
    };
    let s = start(&root, |_| {}).await;
    assert!(s.app.auth.gate().is_some_and(|g| g.descriptor().authorized));
    let user = sign_in(&s, "user@example.test").await;
    let admin = sign_in(&s, "admin@example.test").await;
    // Not covered by a rule: the callback alone refuses it.
    assert_eq!(get(&s.url("/"), &[]).await.status, StatusCode::FOUND);
    assert_eq!(
        get(&s.url("/"), &[("cookie", &user)]).await.status,
        StatusCode::FOUND
    );
    assert_eq!(
        get(&s.url("/"), &[("cookie", &admin)]).await.status,
        StatusCode::OK
    );
    s.app
        .sidecar
        .get()
        .unwrap()
        .stop(Duration::from_secs(3))
        .await;
    // It cannot be asked: closed.
    let r = get(&s.url("/"), &[("cookie", &admin)]).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_middleware_that_does_more_is_not_replaced() {
    let Some(root) = project(
        "custom",
        &auth_ts(""),
        r#"import { auth } from "./auth";
export async function middleware(request: Request) {
  if (request.headers.get("x-block")) return new Response("blocked", { status: 418 });
  return auth.middleware(request);
}
"#,
    ) else {
        return;
    };
    let s = start(&root, |_| {}).await;
    assert!(s.app.auth.gate().is_none());
    let user = sign_in(&s, "user@example.test").await;
    let signed = [("cookie", user.as_str())];
    assert_eq!(
        get(&s.url("/"), &[("x-block", "1")]).await.status,
        StatusCode::IM_A_TEAPOT
    );
    assert_eq!(
        get(&s.url("/dashboard/"), &[]).await.status,
        StatusCode::FOUND
    );
    assert_eq!(
        get(&s.url("/dashboard/"), &signed).await.status,
        StatusCode::OK
    );
    // A double-encoded path is the path that is served, not another one.
    let r = get(&s.url("/dashboard/%252e%252e/api/auth/x"), &[]).await;
    assert_eq!(r.status, StatusCode::FOUND, "{}", r.text());
    let r = get(&s.url("/dashboard/"), &[("host", "a.test/api/auth/x?")]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_secret_and_native_cryptography() {
    let broken = auth_ts("").replace(SECRET, "");
    let Some(root) = project(
        "nosecret",
        &broken,
        "export { auth } from \"./auth\";\nimport { auth } from \"./auth\";\nexport default auth.middleware;\n",
    ) else {
        return;
    };
    let s = start(&root, |_| {}).await;
    assert!(s.app.auth.gate().is_some());
    for cookie in ["", "krate-auth.session-token=a..b.c.d"] {
        let r = get(&s.url("/dashboard/"), &[("cookie", cookie)]).await;
        assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(r.text(), "authentication is not configured\n");
    }
    assert_eq!(get(&s.url("/"), &[]).await.status, StatusCode::OK);

    let r = get(&s.url("/api/pqc"), &[]).await;
    let v: serde_json::Value =
        serde_json::from_slice(&r.body).unwrap_or_else(|_| panic!("{}", r.text()));
    for alg in [
        "ML-DSA-44",
        "ML-DSA-65",
        "ML-DSA-87",
        "ML-KEM-768",
        "ML-KEM-1024",
        "X-Wing",
    ] {
        assert_eq!(v[alg], true, "{alg}: {v}");
    }
    assert_eq!(v["refused"], "the Krate server answered 400");
    s.stop().await;
}
