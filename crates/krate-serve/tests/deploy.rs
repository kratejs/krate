//! The portable server (`krate deploy`): the node target's `server.mjs`
//! serves the fixture under Node with the runtime's createKrateHandler
//! (static pages, SSR with request headers, ISR, dynamic routes with
//! request-time head and notFound, runtime holes, API routes, middleware),
//! and the vercel function answers a request-time page.

mod common;

use std::time::Duration;

use common::*;
use hyper::{Method, StatusCode};

struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[tokio::test(flavor = "multi_thread")]
async fn node_target_serves_the_build_with_the_portable_handler() {
    if !prerequisites() {
        return;
    }
    let root = fixture_copy("krate-serve-deploy-node");
    let out = root.join("dist");
    let files = krate_build::deploy::emit("node", &config(&root), &root, &out, false).unwrap();
    let server = out.join(".krate/server/server.mjs");
    assert!(files.contains(&server), "{files:?}");

    let port = free_port();
    let _child = Child(
        std::process::Command::new("node")
            .arg(&server)
            .env("PORT", port.to_string())
            .env("HOST", "127.0.0.1")
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("node"),
    );
    let base = format!("http://127.0.0.1:{port}");
    let mut up = false;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            up = true;
            break;
        }
    }
    assert!(up, "server.mjs did not listen");

    let home = get(&format!("{base}/"), &[]).await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(home.text().contains("<h1>Home</h1>"));
    assert_eq!(home.header("x-frame-options"), "DENY");

    let ssr = get(&format!("{base}/ssr/"), &[("x-test", "deployed")]).await;
    assert_eq!(ssr.status, StatusCode::OK);
    let t = ssr.text();
    assert!(t.contains("<p id=\"hdr\">deployed</p>"), "{t}");
    assert!(!t.contains("krate:hole"), "{t}");
    assert_eq!(ssr.header("cache-control"), "no-store");

    let a = get(&format!("{base}/isr/"), &[]).await;
    assert_eq!(a.status, StatusCode::OK);
    assert_eq!(a.header("x-krate-cache"), "MISS");
    let b = get(&format!("{base}/isr/"), &[]).await;
    assert_eq!(b.header("x-krate-cache"), "HIT");
    assert!(b.header("cache-control").starts_with("public, s-maxage=1"));

    let post = get(&format!("{base}/posts/7/"), &[]).await;
    assert_eq!(post.status, StatusCode::OK);
    let t = post.text();
    assert!(t.contains("<title>Post 7</title>"), "{t}");
    assert!(t.contains("<h1>Post 7</h1>"), "{t}");
    let missing = get(&format!("{base}/posts/missing/"), &[]).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert!(missing.text().contains("Nothing here"));
    let old = get(&format!("{base}/posts/old/"), &[]).await;
    assert_eq!(old.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(old.header("location"), "/about/");

    // Runtime holes render per request, inside the markers the client
    // adopts: the shell (with the Suspense fallback) first, then each hole
    // as a swap script in completion order, before the page's scripts.
    let stream = get(&format!("{base}/stream/"), &[]).await;
    assert_eq!(stream.status, StatusCode::OK);
    let t = stream.text();
    assert!(t.contains("<!--region:rs0--><!--krate:h:rs0-->"), "{t}");
    assert!(t.contains("<p id=\"fallback\">loading</p>"), "{t}");
    let swap = t.find("var id=\"rs2\"").expect("slow hole swap");
    assert!(t[swap..].contains("slow done"), "{t}");
    let script = t.rfind("<script type=\"module\"").expect("page script");
    assert!(swap < script, "{t}");

    // A runtime component that fails keeps its build-time markup, as krate
    // start does, instead of failing the page.
    let ok = get(&format!("{base}/flaky/"), &[]).await;
    assert_eq!(ok.status, StatusCode::OK);
    assert!(
        ok.text().contains("<p id=\"flaky\">flaky ok</p>"),
        "{}",
        ok.text()
    );
    let failed = get(&format!("{base}/flaky/"), &[("x-fail", "1")]).await;
    assert_eq!(failed.status, StatusCode::OK, "{}", failed.text());
    let t = failed.text();
    assert!(
        t.contains("<h1>Flaky</h1>") && t.contains("<p id=\"flaky\">flaky ok</p>"),
        "{t}"
    );

    // The same on a page assembled in order (ISR): the failed render is
    // not cached.
    let isr = get(&format!("{base}/flaky-isr/"), &[("x-fail", "1")]).await;
    assert_eq!(isr.status, StatusCode::OK, "{}", isr.text());
    assert!(
        isr.text().contains("<p id=\"flaky\">flaky ok</p>"),
        "{}",
        isr.text()
    );
    assert!(
        isr.header("cache-control").contains("no-store"),
        "{:?}",
        isr.header("cache-control")
    );

    let api = get(&format!("{base}/api/hello?name=node"), &[]).await;
    assert_eq!(api.status, StatusCode::OK);
    assert_eq!(api.text(), r#"{"hello":"node"}"#);
    let created = request(
        Method::POST,
        &format!("{base}/api/users/9"),
        &[("content-type", "application/json")],
        r#"{"a":1}"#,
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    assert_eq!(created.header("x-created"), "9");

    let about = get(&format!("{base}/about/"), &[]).await;
    assert_eq!(about.header("x-mw"), "yes");
    assert_eq!(about.header("x-rule"), "about");
    let blocked = get(&format!("{base}/mw-block/x"), &[]).await;
    assert_eq!(blocked.status, StatusCode::FORBIDDEN);
    let moved = get(&format!("{base}/old-about"), &[]).await;
    // Go's Redirect.Status: permanent is 301.
    assert_eq!(moved.status, StatusCode::MOVED_PERMANENTLY);

    let nope = get(&format!("{base}/nope/"), &[]).await;
    assert_eq!(nope.status, StatusCode::NOT_FOUND);
    assert!(nope.text().contains("Nothing here"));

    // In a browser (KRATE_BROWSER): the streamed page hydrates over the
    // handler's region markers with the runtime components' markup kept.
    if let Ok(engines) = std::env::var("KRATE_BROWSER") {
        let script =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/deploy.mjs");
        for engine in engines.split(',').map(str::trim).filter(|e| !e.is_empty()) {
            let o = tokio::process::Command::new("node")
                .arg(&script)
                .arg(&base)
                .arg(engine)
                .output()
                .await
                .expect("node");
            assert!(
                o.status.success(),
                "{engine}: {}",
                String::from_utf8_lossy(&o.stderr)
            );
            let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
            assert_eq!(v["errors"], serde_json::json!([]), "{v}");
            assert_eq!(v["fallbackGone"], true, "{v}");
            assert_eq!(v["count"], "1", "{v}");
            assert_eq!(v["fastKept"], true, "{v}");
            assert_eq!(v["slowKept"], true, "{v}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn vercel_function_answers_request_time_pages() {
    if !prerequisites() {
        return;
    }
    let root = fixture_copy("krate-serve-deploy-vercel");
    let out = root.join("dist");
    krate_build::deploy::emit("vercel", &config(&root), &root, &out, false).unwrap();
    let func = root.join(".vercel/output/functions/__krate.func/index.mjs");
    assert!(func.is_file());
    let conf = std::fs::read_to_string(root.join(".vercel/output/config.json")).unwrap();
    assert!(conf.contains("\"handle\": \"filesystem\""), "{conf}");
    // The shells travel in the function, not as static files.
    assert!(!root.join(".vercel/output/static/ssr/index.html").exists());
    assert!(
        root.join(".vercel/output/static/about/index.html")
            .is_file()
    );

    let script = format!(
        "const m = await import({:?});\nconst r = await m.handleRequest(new Request('https://site.test/ssr/', {{ headers: {{ 'x-test': 'fn' }} }}));\nconsole.log(r.status, (await r.text()).includes('<p id=\"hdr\">fn</p>'));\n",
        url_of(&func)
    );
    let o = std::process::Command::new("node")
        .args(["--input-type=module", "-e", &script])
        .output()
        .expect("node");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "200 true");
}

fn url_of(p: &std::path::Path) -> String {
    format!("file://{}", p.display())
}
