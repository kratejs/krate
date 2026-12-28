//! The production server over HTTP on a built project: static files and
//! encodings, redirects and header rules, SSR, ISR and revalidation,
//! dynamic routes with notFound/redirect and request-time `<Head>`,
//! streaming order, API routes, middleware, the sidecar's authentication
//! and clean shutdown.

use std::io::Read as _;
use std::time::Duration;

use crate::common::*;
use hyper::{Method, StatusCode};

fn decode_br(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    brotli::Decompressor::new(b, 4096)
        .read_to_end(&mut out)
        .unwrap();
    out
}

fn decode_gzip(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(b)
        .read_to_end(&mut out)
        .unwrap();
    out
}

/// A hashed script the build precompressed (the largest one).
fn hashed_script(root: &std::path::Path) -> String {
    let dir = root.join("dist/assets");
    let mut best = (0, String::new());
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".js") && dir.join(format!("{name}.br")).is_file() {
            let len = e.metadata().unwrap().len();
            if len > best.0 {
                best = (len, format!("/assets/{name}"));
            }
        }
    }
    assert!(!best.1.is_empty(), "no precompressed script");
    best.1
}

#[tokio::test(flavor = "multi_thread")]
async fn static_files_encodings_and_validators() {
    if !prerequisites() {
        return;
    }
    let root = fixture();
    let s = Running::start(root).await;

    let home = get(&s.url("/"), &[]).await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(home.text().contains("<h1>Home</h1>"));
    assert_eq!(home.header("cache-control"), "no-cache");
    assert_eq!(home.header("content-type"), "text/html; charset=utf-8");
    for (h, v) in [
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "strict-origin-when-cross-origin"),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=()",
        ),
    ] {
        assert_eq!(home.header(h), v, "{h}");
    }
    assert!(home.header("x-request-id").starts_with("req-"));

    // A hashed script: immutable, with precompressed siblings by preference.
    let js = hashed_script(root);
    let file = std::fs::read(root.join("dist").join(js.trim_start_matches('/'))).unwrap();
    let plain = get(&s.url(&js), &[]).await;
    assert_eq!(plain.body, file);
    assert_eq!(
        plain.header("cache-control"),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(
        plain.header("content-type"),
        "text/javascript; charset=utf-8"
    );
    let br = get(&s.url(&js), &[("accept-encoding", "gzip, deflate, br")]).await;
    assert_eq!(br.header("content-encoding"), "br");
    assert_eq!(br.header("vary"), "Accept-Encoding");
    assert_eq!(decode_br(&br.body), file);
    let gz = get(&s.url(&js), &[("accept-encoding", "gzip")]).await;
    assert_eq!(gz.header("content-encoding"), "gzip");
    assert_eq!(decode_gzip(&gz.body), file);
    let refused = get(&s.url(&js), &[("accept-encoding", "br;q=0, gzip;q=0")]).await;
    assert_eq!(refused.header("content-encoding"), "");
    assert_eq!(refused.body, file);

    // Validators and ranges.
    let etag = plain.header("etag").to_owned();
    let not_modified = get(&s.url(&js), &[("if-none-match", &etag)]).await;
    assert_eq!(not_modified.status, StatusCode::NOT_MODIFIED);
    assert!(not_modified.body.is_empty());
    let lm = plain.header("last-modified").to_owned();
    let since = get(&s.url(&js), &[("if-modified-since", &lm)]).await;
    assert_eq!(since.status, StatusCode::NOT_MODIFIED);
    let part = get(&s.url(&js), &[("range", "bytes=0-9")]).await;
    assert_eq!(part.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(part.body, file[..10]);
    assert_eq!(
        part.header("content-range"),
        format!("bytes 0-9/{}", file.len())
    );
    let unsatisfiable = get(&s.url(&js), &[("range", "bytes=99999999-")]).await;
    assert_eq!(unsatisfiable.status, StatusCode::RANGE_NOT_SATISFIABLE);

    // A public file: precompressed by the build, not immutable.
    let big = std::fs::read(root.join("public/big.txt")).unwrap();
    let txt = get(&s.url("/big.txt"), &[("accept-encoding", "br")]).await;
    assert_eq!(txt.header("cache-control"), "no-cache");
    assert_eq!(txt.header("content-encoding"), "br");
    assert_eq!(decode_br(&txt.body), big);

    // HEAD and other methods.
    let head = request(Method::HEAD, &s.url("/"), &[], "").await;
    assert_eq!(head.status, StatusCode::OK);
    assert!(head.body.is_empty());
    let post = request(Method::POST, &s.url("/"), &[], "x").await;
    assert_eq!(post.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(post.header("allow"), "GET, HEAD");
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn routing_redirects_and_status_pages() {
    if !prerequisites() {
        return;
    }
    let s = Running::start(fixture()).await;
    let r = get(&s.url("/about?x=1"), &[]).await;
    assert_eq!(r.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(r.header("location"), "./about/?x=1");
    let r = get(&s.url("/old-about"), &[]).await;
    assert!(r.status.is_redirection());
    assert_eq!(r.header("location"), "/about/");
    // Header rules apply to their source.
    let about = get(&s.url("/about/"), &[]).await;
    assert_eq!(about.status, StatusCode::OK);
    assert_eq!(about.header("x-rule"), "about");
    assert_eq!(get(&s.url("/"), &[]).await.header("x-rule"), "");
    // Missing pages get the 404 page; build internals are never served.
    for p in [
        "/nope/",
        "/404/",
        "/.krate/manifest.json",
        "/.krate/server/middleware.mjs",
        "/a/../../etc/passwd",
    ] {
        let r = get(&s.url(p), &[]).await;
        assert!(
            r.status == StatusCode::NOT_FOUND || r.status == StatusCode::BAD_REQUEST,
            "{p}: {}",
            r.status
        );
        if r.status == StatusCode::NOT_FOUND {
            assert_eq!(r.header("cache-control"), "no-store", "{p}");
        }
    }
    let r = get(&s.url("/nope/"), &[]).await;
    assert!(r.text().contains("Nothing here"), "{}", r.text());
    let health = get(&s.url("/healthz"), &[]).await;
    assert_eq!(health.status, StatusCode::OK);
    s.stop().await;
}

async fn ssr_renders_per_request_with_the_request(way: Way) {
    if !prerequisites() {
        return;
    }
    let s = Running::start(fixture_for(way)).await;
    let a = get(&s.url("/ssr/"), &[("x-test", "first")]).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.text());
    assert_eq!(a.header("cache-control"), "no-store");
    assert!(a.text().contains("<p id=\"hdr\">first</p>"), "{}", a.text());
    let b = get(&s.url("/ssr/"), &[("x-test", "second")]).await;
    assert!(b.text().contains("<p id=\"hdr\">second</p>"));
    assert_ne!(a.text(), b.text());
    // The document around the page is the build's.
    assert!(a.text().starts_with("<!DOCTYPE html>"));
    assert!(!a.text().contains("krate:hole"));
    // Compressed on the fly when asked.
    let br = get(&s.url("/ssr/"), &[("accept-encoding", "br")]).await;
    assert_eq!(br.header("content-encoding"), "br");
    assert_eq!(br.header("vary"), "Accept-Encoding");
    let html = String::from_utf8(decode_br(&br.body)).unwrap();
    let gz = get(&s.url("/ssr/"), &[("accept-encoding", "gzip")]).await;
    assert_eq!(gz.header("content-encoding"), "gzip");
    assert!(
        String::from_utf8(decode_gzip(&gz.body))
            .unwrap()
            .contains("<li>item 79</li>")
    );
    assert!(html.contains("<h1>SSR</h1>"));
    s.stop().await;
}

/// A cached page that looked at the request is this visitor's alone: with
/// revalidate too, the next one gets a render of their own.
async fn isr_keeps_no_render_that_read_the_request(way: Way) {
    if !prerequisites() {
        return;
    }
    let s = Running::start(fixture_for(way)).await;
    for page in ["isr-query", "isr-hook", "isr-title", "isr-late"] {
        for who in ["ann", "bob"] {
            let url = s.url(&format!("/{page}/?q={who}"));
            let r = get(&url, &[("cookie", &format!("q={who}"))]).await;
            assert_eq!(r.status, StatusCode::OK, "{page}: {}", r.text());
            assert!(r.text().contains(who), "{page} for {who}: {}", r.text());
            assert_eq!(r.header("cache-control"), "private, no-store", "{page}");
        }
    }
    let url = s.url("/isr-unread/?q=ann");
    assert_eq!(get(&url, &[]).await.header("x-krate-cache"), "MISS");
    let hit = get(&url, &[]).await;
    assert_eq!(hit.header("x-krate-cache"), "HIT", "{}", hit.text());
    s.stop().await;
}

async fn isr_caches_refreshes_and_revalidates(way: Way) {
    if !prerequisites() {
        return;
    }
    let s = Running::start(fixture_for(way)).await;
    let n = |r: &Res| {
        let t = r.text();
        let at = t.find("<p id=\"n\">").unwrap() + "<p id=\"n\">".len();
        t[at..at + t[at..].find('<').unwrap()]
            .parse::<u32>()
            .unwrap()
    };
    let first = get(&s.url("/isr/"), &[]).await;
    assert_eq!(first.header("x-krate-cache"), "MISS");
    assert_eq!(
        first.header("cache-control"),
        "public, s-maxage=1, stale-while-revalidate=2"
    );
    // Stale: the old page at once, one refresh in the background.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let stale = get(&s.url("/isr/"), &[]).await;
    assert_eq!(stale.header("x-krate-cache"), "STALE");
    assert_eq!(n(&stale), n(&first));
    assert!(
        eventually(async || n(&get(&s.url("/isr/"), &[]).await) > n(&first)).await,
        "the page was not refreshed"
    );
    // Fresh: the cached page, also on a machine that takes long to ask.
    let first = get(&s.url("/kept/"), &[]).await;
    assert_eq!(first.header("x-krate-cache"), "MISS");
    let hit = get(&s.url("/kept/"), &[]).await;
    assert_eq!(hit.header("x-krate-cache"), "HIT");
    assert_eq!(n(&first), n(&hit));
    // revalidatePath from an API route: the next request renders again.
    let r = request(Method::POST, &s.url("/api/revalidate"), &[], "").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let after = get(&s.url("/kept/"), &[]).await;
    assert_eq!(after.header("x-krate-cache"), "MISS");
    assert!(n(&after) > n(&hit));

    // The internal endpoint needs the secret and is not on the public port.
    let public = request(
        Method::POST,
        &s.url("/__krate/internal/revalidate"),
        &[],
        "{}",
    )
    .await;
    assert_ne!(public.status, StatusCode::OK);
    s.stop().await;
}

async fn dynamic_routes_head_not_found_and_redirect(way: Way) {
    if !prerequisites() {
        return;
    }
    let s = Running::start(fixture_for(way)).await;
    let r = get(&s.url("/posts/7/"), &[]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let t = r.text();
    let head = &t[..t.find("</head>").unwrap()];
    assert!(head.contains("<title>Post 7</title>"), "{head}");
    assert!(head.contains("content=\"About post 7\""), "{head}");
    assert_eq!(head.matches("<title>").count(), 1, "{head}");
    assert!(t.contains("<h1>Post 7</h1>"));
    assert!(!t[t.find("<body").unwrap()..].contains("<title>"));

    let missing = get(&s.url("/posts/missing/"), &[]).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert!(missing.text().contains("Nothing here"));
    let moved = get(&s.url("/posts/old/"), &[]).await;
    assert_eq!(moved.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(moved.header("location"), "/about/");
    let slashless = get(&s.url("/posts/7"), &[]).await;
    assert_eq!(slashless.status, StatusCode::MOVED_PERMANENTLY);
    s.stop().await;
}

async fn streaming_flushes_the_shell_before_slow_holes(way: Way) {
    if !prerequisites() {
        return;
    }
    let root = fixture_for(way);
    let manifest = std::fs::read_to_string(root.join("dist/.krate/manifest.json")).unwrap();
    assert!(manifest.contains("\"mode\": \"streaming\""), "{manifest}");
    let s = Running::start(root).await;
    // The slow part waits until what comes before it is here.
    way.gate().close("Gated");
    let mut res = read(&s.url("/gated/")).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers["cache-control"], "no-store");
    res.until("<footer>end</footer>").await;
    let early = &res.text;
    assert!(early.contains("<h1>Stream</h1>"), "{early}");
    assert!(early.contains("<p id=\"fast\">fast at"), "{early}");
    assert!(early.contains("<p id=\"fallback\">loading</p>"), "{early}");
    assert!(!early.contains("slow done"), "{early}");
    way.gate().open("Gated");
    // Then the slow hole swaps in, and only then the page's scripts.
    let body = res.rest().await;
    let tpl = body.find("<template data-krate-hole=").unwrap();
    assert!(body[tpl..].contains("<p id=\"slow\">slow done</p>"));
    if let Some(script) = body.find("<script type=\"module\"") {
        assert!(script > tpl, "scripts come after the streamed holes");
    }
    assert!(body.trim_end().ends_with("</html>"));
    s.stop().await;
}

async fn middleware_redirect_has_one_location(way: Way) {
    if !prerequisites() {
        return;
    }
    let s = Running::start(fixture_for(way)).await;
    let r = get(&s.url("/mw-block/redirect/"), &[]).await;
    assert_eq!(r.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(r.headers.get_all("location").iter().count(), 1);
    assert_eq!(r.header("location"), "/about/");
    assert_eq!(r.headers.get_all("set-cookie").iter().count(), 2);
    s.stop().await;
}

async fn api_routes_and_middleware(way: Way) {
    if !prerequisites() {
        return;
    }
    let s = Running::start(fixture_for(way)).await;
    let r = get(&s.url("/api/hello?name=krate"), &[]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.text(), r#"{"hello":"krate"}"#);
    assert!(r.header("content-type").starts_with("application/json"));
    let r = get(&s.url("/api/users/5"), &[]).await;
    assert_eq!(r.text(), r#"{"id":"5"}"#);
    let r = request(
        Method::POST,
        &s.url("/api/users/9"),
        &[("content-type", "application/json")],
        r#"{"a":1}"#,
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(r.header("x-created"), "9");
    assert_eq!(r.text(), r#"{"id":"9","body":{"a":1}}"#);
    let r = request(Method::DELETE, &s.url("/api/users/9"), &[], "").await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(r.header("allow").contains("GET"), "{}", r.header("allow"));
    let r = get(&s.url("/api/missing"), &[]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.text().contains("API Route Not Found"));

    // A streamed API body arrives as it is produced.
    way.gate().close("api-stream");
    let mut res = read(&s.url("/api/stream")).await;
    res.until("first\n").await;
    assert_eq!(res.text, "first\n");
    way.gate().open("api-stream");
    assert_eq!(res.rest().await, "first\nsecond\n");

    // Middleware: matched paths only.
    let about = get(&s.url("/about/"), &[]).await;
    assert_eq!(about.header("x-mw"), "yes");
    assert_eq!(get(&s.url("/"), &[]).await.header("x-mw"), "");
    let blocked = get(&s.url("/mw-block/"), &[]).await;
    assert_eq!(blocked.status, StatusCode::FORBIDDEN);
    assert_eq!(blocked.text(), "blocked");
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sidecar_requires_its_secret_and_stops_with_the_server() {
    if !prerequisites() {
        return;
    }
    let s = Running::start(fixture()).await;
    // Warm the sidecar.
    assert_eq!(get(&s.url("/ssr/"), &[]).await.status, StatusCode::OK);
    let port = s.app.sidecar.get().unwrap().port().await.unwrap();
    let direct = request(
        Method::POST,
        &format!("http://127.0.0.1:{port}/render"),
        &[("content-type", "application/json")],
        "{}",
    )
    .await;
    assert_eq!(direct.status, StatusCode::FORBIDDEN);
    let wrong = request(
        Method::POST,
        &format!("http://127.0.0.1:{port}/render"),
        &[("x-krate-sidecar", "wrong")],
        "{}",
    )
    .await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);

    // An in-flight streamed page finishes during shutdown.
    gate().close("Leaving");
    let mut inflight = read(&s.url("/leaving/")).await;
    inflight.until("<footer>end</footer>").await;
    let addr = s.addr;
    let stopping = tokio::spawn(s.stop());
    let refused = async || tokio::net::TcpStream::connect(addr).await.is_err();
    assert!(eventually(refused).await, "the server still listens");
    gate().open("Leaving");
    let text = inflight.rest().await;
    assert!(text.contains("slow done"), "{text}");
    stopping.await.unwrap();
    // Nothing listens any more: neither the server nor the sidecar.
    assert!(tokio::net::TcpStream::connect(addr).await.is_err());
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err()
    );
}

async fn ppr_caches_runtime_holes(way: Way) {
    if !prerequisites() {
        return;
    }
    let s = Running::start_with(fixture_for(way), |c| {
        c.ppr = true;
        c.ppr_revalidate = 30;
    })
    .await;
    let fast = |b: &str| {
        let at = b.find("<p id=\"fast\">").unwrap();
        b[at..at + b[at..].find("</p>").unwrap()].to_owned()
    };
    let before = way.gate().asked("Cached");
    let first = get(&s.url("/cached/"), &[]).await.text();
    assert!(first.contains("slow done"));
    let second = get(&s.url("/cached/"), &[]).await.text();
    // Both holes come from the cache: the same render, without the wait.
    assert_eq!(fast(&first), fast(&second));
    assert_eq!(way.gate().asked("Cached"), before + 1);
    assert!(second.contains("<p id=\"slow\">slow done</p>"));
    s.stop().await;
}

/// A runtime component that fails keeps its build-time markup: the page
/// answers 200 with it (the portable server matches, see deploy.rs).
async fn a_failing_runtime_component_keeps_its_build_time_markup(way: Way) {
    if !prerequisites() {
        return;
    }
    let s = Running::start(fixture_for(way)).await;
    let r = get(&s.url("/flaky/"), &[("x-fail", "1")]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let t = r.text();
    assert!(
        t.contains("<h1>Flaky</h1>") && t.contains("<p id=\"flaky\">flaky ok</p>"),
        "{t}"
    );
    // An ISR page renders whole: a failure keeps the build-time page,
    // uncached (as Go and the portable server do).
    let r = get(&s.url("/flaky-isr/"), &[("x-fail", "1")]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert!(
        r.text().contains("<p id=\"flaky\">flaky ok</p>"),
        "{}",
        r.text()
    );
    assert!(r.header("cache-control").contains("no-store"));
    let again = get(&s.url("/flaky-isr/"), &[]).await;
    assert_eq!(
        again.header("x-krate-cache"),
        "MISS",
        "the failure was not cached"
    );
    s.stop().await;
}

async fn a_burst_keeps_each_render_bound_to_its_request(way: Way) {
    if !prerequisites() {
        return;
    }
    let s = Running::start(fixture_for(way)).await;
    let mut tasks = tokio::task::JoinSet::new();
    // Establish the sockets before releasing all 192 requests together.
    // The host's TCP accept backlog can be smaller than the render burst.
    use http_body_util::{BodyExt, Empty};
    use hyper::body::Bytes;
    use hyper_util::rt::TokioIo;
    let mut clients = Vec::new();
    for _ in 0..192 {
        let stream = tokio::time::timeout(WAIT, tokio::net::TcpStream::connect(s.addr))
            .await
            .expect("connect timed out")
            .expect("connect failed");
        let (client, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .unwrap();
        tokio::spawn(connection);
        clients.push(client);
    }
    let gate = std::sync::Arc::new(tokio::sync::Barrier::new(clients.len()));
    for (i, mut client) in clients.into_iter().enumerate() {
        let gate = gate.clone();
        let host = s.addr;
        tasks.spawn(async move {
            let id = format!("burst-{i}");
            let req = hyper::Request::get("/ssr/")
                .header("host", host.to_string())
                .header("x-test", &id)
                .body(Empty::<Bytes>::new())
                .unwrap();
            gate.wait().await;
            let response = client.send_request(req).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert!(String::from_utf8_lossy(&body).contains(&format!("<p id=\"hdr\">{id}</p>")));
        });
    }
    tokio::time::timeout(WAIT, async {
        while let Some(result) = tasks.join_next().await {
            result.unwrap();
        }
    })
    .await
    .expect("all renders should finish");
    s.stop().await;
}

both_ways!(
    ssr_renders_per_request_with_the_request,
    isr_caches_refreshes_and_revalidates,
    isr_keeps_no_render_that_read_the_request,
    dynamic_routes_head_not_found_and_redirect,
    streaming_flushes_the_shell_before_slow_holes,
    middleware_redirect_has_one_location,
    api_routes_and_middleware,
    ppr_caches_runtime_holes,
    a_failing_runtime_component_keeps_its_build_time_markup,
    a_burst_keeps_each_render_bound_to_its_request,
);
