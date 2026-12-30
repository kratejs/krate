//! The dev server over HTTP: pages build on demand, once for concurrent
//! requests; an edit rebuilds only the open pages that read the changed
//! file; a tab that missed a rebuild before subscribing reloads once; a
//! failed page shows its errors and recovers; request-time pages and API
//! routes run through the sidecar; `--eager` builds everything first.

use std::time::Duration;

use crate::common::*;

/// The longest wait for a compiler.
const LONG: Duration = Duration::from_secs(600);

/// A debounce of the watcher that no test lives to see end.
const NEVER: Duration = Duration::from_secs(24 * 3600);

const SHARED: &str = "export function Shared() { return <p class=\"shared\">shared-v1</p>; }\n";
const OTHER: &str = "export function Other() { return <p>other-v1</p>; }\n";

fn site() -> tempfile::TempDir {
    project(&[
        (
            "src/pages/index.tsx",
            "import { Shared } from '../components/Shared';\nexport default function Home() { return <main><h1>home</h1><Shared /></main>; }\n",
        ),
        (
            "src/pages/about.tsx",
            "import { Shared } from '../components/Shared';\nexport default function About() { return <main><h1>about</h1><Shared /></main>; }\n",
        ),
        (
            "src/pages/blog/[slug].tsx",
            "import { Other } from '../../components/Other';\nexport function generateStaticParams() { return [{ slug: 'a' }, { slug: 'b' }]; }\nexport default function Post({ params }: { params: { slug: string } }) { return <article><h1>post {params.slug}</h1><Other /></article>; }\n",
        ),
        ("src/components/Shared.tsx", SHARED),
        ("src/components/Other.tsx", OTHER),
        (
            "src/pages/404.tsx",
            "export default function NotFound() { return <main><h1>missing page</h1></main>; }\n",
        ),
    ])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pages_build_on_demand_once_and_only_open_pages_rebuild() {
    if !prerequisites() {
        return;
    }
    let dir = site();
    let dev = Dev::start(dir.path(), false).await;
    // No event of the files written above is outstanding, which could build
    // a page again.
    assert_eq!(dev.settle().await["builds"], 0);
    // Eight concurrent first requests share one build.
    let reqs = (0..8).map(|_| {
        let addr = dev.addr;
        tokio::spawn(async move { get(addr, "/", &[("accept", "text/html")]).await })
    });
    let mut bodies = Vec::new();
    for r in reqs {
        let r = r.await.unwrap();
        assert_eq!(r.status, 200);
        bodies.push(r.body);
    }
    assert!(bodies.iter().all(|b| b == &bodies[0]));
    assert!(bodies[0].contains("shared-v1"), "{}", bodies[0]);
    assert!(bodies[0].contains("window.__KRATE_DEV__"));
    assert_eq!(dev.builds().await, 1);

    let about = dev.get("/about/").await;
    assert!(about.body.contains("<h1>about</h1>"));
    assert!(dev.get("/blog/a/").await.body.contains("post a"));
    assert_eq!(dev.builds().await, 3);

    // An unlisted param renders (with a warning), dev does not 404 it.
    let z = dev.get("/blog/zzz/").await;
    assert_eq!(z.status, 200);
    assert!(z.body.contains("post zzz"));
    assert_eq!(dev.builds().await, 4);

    // /about is open in a tab; / is not.
    let mut tab = Stream::open(dev.addr, "/about/", &about.revision()).await;
    let (c, _) = tab.until("connected", WAIT).await.unwrap();
    assert_eq!(c.data["resume"], true);
    assert!(eventually(WAIT, async || { dev.state().await["subscribers"] == 1 }).await);

    // One save may reach the server as two changes, which may build a page
    // twice: what counts is which pages.
    let blog = ["/blog/a/", "/blog/zzz/"];
    let mut posts = Vec::new();
    for page in blog {
        posts.push(dev.built(page).await);
    }
    let (home, open) = (dev.built("/").await, dev.built("/about/").await);
    write(
        &dev.root,
        "src/components/Shared.tsx",
        &SHARED.replace("v1", "v2"),
    );
    let (reload, before) = tab.until("reload", WAIT).await.expect("a reload");
    assert!(before.iter().any(|e| e.name == "build-start"), "{before:?}");
    assert!(before.iter().any(|e| e.name == "build-end"), "{before:?}");
    let pages: Vec<String> = serde_json::from_value(reload.data["pages"].clone()).unwrap();
    assert!(pages.contains(&"/about".to_owned()), "{pages:?}");
    assert!(pages.contains(&"/".to_owned()), "{pages:?}");
    assert!(!pages.iter().any(|p| p.starts_with("/blog")), "{pages:?}");
    // The open page was built again before the reload; the page that
    // read the file but is not open builds in the background after it;
    // the blog pages kept their build.
    let st = dev.settle().await;
    assert!(dev.built("/").await > home && dev.built("/about/").await > open);
    for (page, before) in blog.iter().zip(&posts) {
        assert_eq!(dev.built(page).await, *before, "{page}");
    }
    let states: Vec<(String, String)> = st["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["key"].as_str().unwrap().to_owned(),
                p["state"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert!(
        states.contains(&("about/index.html".into(), "ready".into())),
        "{states:?}"
    );
    assert!(
        states.contains(&("blog/a/index.html".into(), "ready".into())),
        "{states:?}"
    );
    assert!(
        states.contains(&("index.html".into(), "ready".into())),
        "{states:?}"
    );
    // The last reload event names the new revision, and the page is fresh.
    let mut reloads = dev.events(&mut tab).await;
    reloads.retain(|e| e.name == "reload");
    let last = reloads.pop().unwrap_or(reload);
    let again = dev.get("/about/").await;
    assert!(again.body.contains("shared-v2"));
    assert_eq!(Some(again.revision()), last.id);
    // The page that was not open is fresh without another build.
    assert!(dev.get("/").await.body.contains("shared-v2"));
    assert_eq!(dev.idle().await["builds"], st["builds"]);

    // An edit no page read changes nothing.
    write(&dev.root, "src/unused.ts", "export const x = 1;\n");
    assert_eq!(dev.settle().await["builds"], st["builds"]);

    // Unknown URLs get the 404 page.
    let missing = dev.get("/nope/").await;
    assert_eq!(missing.status, 404);
    assert!(missing.body.contains("missing page"));
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tab_that_missed_a_rebuild_before_subscribing_reloads_once() {
    if !prerequisites() {
        return;
    }
    let dir = site();
    let dev = Dev::start(dir.path(), false).await;
    dev.settle().await;
    let first = dev.get("/").await;
    let r1 = first.revision();
    assert!(!r1.is_empty());
    // The edit lands before the tab subscribes: no tab is open, so the
    // page is only marked stale, and the revision moves on.
    write(
        &dev.root,
        "src/components/Shared.tsx",
        &SHARED.replace("v1", "late"),
    );
    assert!(
        eventually(WAIT, async || {
            dev.state().await["reloads"].as_u64() >= Some(1)
        })
        .await
    );
    // Also when the save came as two changes.
    dev.settle().await;
    let mut tab = Stream::open(dev.addr, "/", &r1).await;
    let (c, _) = tab.until("connected", WAIT).await.unwrap();
    assert!(c.id.is_none(), "a missed revision is not acknowledged");
    let next = tab.next(WAIT).await.unwrap();
    assert_eq!(next.name, "reload");
    assert_eq!(next.data, serde_json::json!({}));
    let reloaded = dev.get("/").await;
    assert!(reloaded.body.contains("shared-late"));
    // The reloaded document's revision is current: no second reload.
    let mut tab2 = Stream::open(dev.addr, "/", &reloaded.revision()).await;
    let (c, _) = tab2.until("connected", WAIT).await.unwrap();
    assert_eq!(c.id.as_deref(), Some(reloaded.revision().as_str()));
    let more = dev.events(&mut tab2).await;
    assert!(more.is_empty(), "{more:?}");
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_page_shows_its_errors_and_recovers() {
    if !prerequisites() {
        return;
    }
    let dir = site();
    write(
        dir.path(),
        "src/pages/about.tsx",
        "export default function About() { return <main><h1>about</h1></main>;\n",
    );
    let dev = Dev::start(dir.path(), false).await;
    dev.settle().await;
    let r = dev.get("/about/").await;
    assert_eq!(r.status, 500);
    assert!(r.body.contains("Build failed"), "{}", r.body);
    assert!(r.body.contains("about.tsx"), "{}", r.body);
    assert!(r.body.contains("krate-dev.js"));
    // Other pages are not affected.
    assert_eq!(dev.get("/").await.status, 200);
    // A tab opened on the failed page is told why at once.
    let mut tab = Stream::open(dev.addr, "/about/", &r.revision()).await;
    let (err, _) = tab.until("build-error", WAIT).await.expect("the errors");
    assert!(
        err.data["diagnostics"][0]["file"]
            .as_str()
            .unwrap()
            .contains("about.tsx")
    );
    // The state carries Go's DevSnapshot fields (the MCP tools read them).
    let st = dev.state().await;
    assert_eq!(st["pid"], std::process::id());
    assert_eq!(st["buildOk"], false);
    assert_eq!(st["built"], true);
    let d = &st["diagnostics"][0];
    assert!(d["file"].as_str().unwrap().ends_with("about.tsx"), "{st}");
    assert!(d["message"].as_str().is_some_and(|m| !m.is_empty()), "{st}");
    assert!(st["clientErrors"].is_array());
    // Both page builds so far count, as Go's rebuilds do.
    assert!(st["rebuilds"].as_u64().unwrap() >= 2, "{st}");
    assert!(st["lastEventAt"].as_str().unwrap().ends_with('Z'), "{st}");
    // And the discovery record names this process and the address.
    let rec: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dev.root.join(".krate/dev-server.json")).unwrap())
            .unwrap();
    assert_eq!(rec["pid"], std::process::id());
    assert_eq!(rec["host"], "localhost");
    assert_eq!(rec["port"], dev.addr.port());
    assert_eq!(rec["url"], format!("http://localhost:{}", dev.addr.port()));
    // A second request does not build again.
    let builds = dev.builds().await;
    assert_eq!(dev.get("/about/").await.status, 500);
    assert_eq!(dev.builds().await, builds);
    // The fix rebuilds the open page and reloads the tab.
    write(
        &dev.root,
        "src/pages/about.tsx",
        "export default function About() { return <main><h1>about fixed</h1></main>; }\n",
    );
    let (reload, _) = tab.until("reload", WAIT).await.expect("a reload");
    assert!(
        reload.data["pages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "/about")
    );
    let fixed = dev.get("/about/").await;
    assert_eq!(fixed.status, 200);
    assert!(fixed.body.contains("about fixed"));
    let st = dev.state().await;
    assert_eq!(st["buildOk"], true);
    assert_eq!(st["diagnostics"], serde_json::json!([]));
    assert!(st["rebuilds"].as_u64().unwrap() >= 1, "{st}");
    assert!(st["lastEventAt"].as_str().unwrap().ends_with('Z'), "{st}");
    let root = dev.root.clone();
    dev.stop().await;
    assert!(!root.join(".krate/dev-server.json").exists());
}

/// Fixed by an edit, a page no tab shows builds without a request, so the
/// terminal can say that it works again.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_page_without_a_tab_recovers_with_the_edit() {
    if !prerequisites() {
        return;
    }
    let page =
        |body: &str| format!("export default function P() {{ return <main>{body}</main>; }}\n");
    let dir = project(&[("src/pages/index.tsx", &page("<h1>x</h2>"))]);
    let dev = Dev::start(dir.path(), false).await;
    dev.settle().await;
    assert_eq!(dev.get("/").await.status, 500);
    dev.idle().await;
    // What the page's builds were, by the log.
    const FAILED: &str = "\"failed / (";
    let failed = dev.logged(FAILED).await;
    assert!(failed > 0);
    write(&dev.root, "src/pages/index.tsx", &page("<h1>y</h2>"));
    dev.settle().await;
    assert!(dev.logged(FAILED).await > failed);
    assert_eq!(dev.built("/").await, 0);
    write(&dev.root, "src/pages/index.tsx", &page("<h1>works</h1>"));
    dev.settle().await;
    assert!(dev.built("/").await > 0);
    assert!(dev.get("/").await.body.contains("works"));
    dev.stop().await;
}

/// A page is saved while another edit is handled: the build for that edit
/// finds the new file on the disk before the server is told of it. The save
/// counts, whatever the build read.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_page_saved_before_the_build_of_another_edit_is_not_missed() {
    if !prerequisites() {
        return;
    }
    let page = |body: &str| {
        format!(
            "import '../site.css';\nexport default function P() {{ return <main>{body}</main>; }}\n"
        )
    };
    let dir = project(&[
        ("src/site.css", "h1 { color: red }\n"),
        ("src/pages/index.tsx", &page("<h1>one</h1>")),
    ]);
    // The test tells of the changes, in its own order.
    let dev = Dev::start_with(dir.path(), |o| o.debounce = NEVER).await;
    assert!(dev.get("/").await.body.contains("one"));
    let _tab = Stream::open(dev.addr, "/", "").await;
    let told = |rel: &str| {
        let site = dev.site.inner().clone();
        let paths = [dev.root.join(rel)].into();
        async move { site.changed(paths, false).await }
    };
    for (color, body, status) in [
        ("blue", "<h1>two</h1>", 200),
        ("green", "<h1>two", 500),
        ("red", "<h1>three</h1>", 200),
    ] {
        write(
            &dev.root,
            "src/site.css",
            &format!("h1 {{ color: {color} }}\n"),
        );
        write(&dev.root, "src/pages/index.tsx", &page(body));
        told("src/site.css").await;
        told("src/pages/index.tsx").await;
        let r = dev.get("/").await;
        assert_eq!(r.status, status, "{body}: {}", r.body);
        assert!(status == 500 || r.body.contains(body), "{body}: {}", r.body);
    }
    dev.stop().await;
}

/// A stream hears of a failed build after a page was added (the routes were
/// read again), whether a tab opened it or a tool that shows several pages
/// and names none.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn streams_hear_of_failed_pages_after_the_routes_changed() {
    if !prerequisites() {
        return;
    }
    let page =
        |body: &str| format!("export default function P() {{ return <main>{body}</main>; }}\n");
    let dir = project(&[
        ("src/pages/index.tsx", &page("<h1>home</h1>")),
        ("src/pages/about.tsx", &page("<h1>about</h1>")),
    ]);
    let dev = Dev::start(dir.path(), false).await;
    dev.settle().await;
    for path in ["/", "/about/"] {
        assert_eq!(dev.get(path).await.status, 200);
    }
    let mut home = Stream::open(dev.addr, "/", "").await;
    let mut every = Stream::open(dev.addr, "", "").await;
    write(&dev.root, "src/pages/new.tsx", &page("<h1>new</h1>"));
    dev.settle().await;
    dev.events(&mut home).await;
    dev.events(&mut every).await;

    let names = |events: &[Event]| events.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
    // One save may arrive as two changes, and is built again then.
    let built = |events: &[Event]| {
        let names = names(events);
        !names.is_empty()
            && names
                .chunks(3)
                .all(|build| build == ["build-start", "build-end", "build-error"])
    };
    write(&dev.root, "src/pages/index.tsx", &page("<h1>home"));
    dev.settle().await;
    let events = dev.events(&mut home).await;
    assert!(built(&events), "{:?}", names(&events));
    let events = dev.events(&mut every).await;
    assert!(built(&events), "{:?}", names(&events));

    write(&dev.root, "src/pages/index.tsx", &page("<h1>home</h1>"));
    dev.settle().await;
    dev.events(&mut home).await;
    dev.events(&mut every).await;
    // The error of a page is for its own tabs, and for who follows them all.
    write(&dev.root, "src/pages/about.tsx", &page("<h1>about"));
    dev.settle().await;
    assert!(!names(&dev.events(&mut home).await).contains(&"build-error".to_owned()));
    let events = dev.events(&mut every).await;
    assert!(built(&events), "{:?}", names(&events));
    // One that connects now is told at once.
    let mut late = Stream::open(dev.addr, "", "").await;
    assert_eq!(
        names(&dev.events(&mut late).await),
        ["connected", "build-error"]
    );
    dev.stop().await;
}

/// A dev server whose server code runs in a sidecar, or in its own process.
async fn start_on(root: &std::path::Path, opon: bool) -> Dev {
    Dev::start_with(root, |o| {
        if opon {
            o.config.ssr.api_runtime = "opon".into();
            o.config.ssr.ssr_runtime = "opon".into();
        }
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn request_time_pages_and_api_routes_run_in_dev() {
    request_time_pages_and_api_routes_run_in_dev_with(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn request_time_pages_and_api_routes_run_in_dev_without_node() {
    request_time_pages_and_api_routes_run_in_dev_with(true).await;
}

async fn request_time_pages_and_api_routes_run_in_dev_with(opon: bool) {
    if !prerequisites() {
        return;
    }
    let dir = project(&[
        (
            "src/pages/index.tsx",
            "export default function Home() { return <main><h1>home</h1></main>; }\n",
        ),
        (
            "src/pages/now/[id].tsx",
            "export const config = { ssr: true };\nexport default function Now({ params }: { params: { id: string } }) { return <main><h1>ssr {params.id} v1</h1></main>; }\n",
        ),
        (
            "src/api/hello.ts",
            "export function GET() { return Response.json({ hello: 'v1' }); }\n",
        ),
    ]);
    let dev = start_on(dir.path(), opon).await;
    dev.settle().await;
    let a = dev.get("/now/7/").await;
    assert_eq!(a.status, 200, "{}", a.body);
    assert!(a.body.contains("ssr 7 v1"), "{}", a.body);
    // Every param renders from the one build of the route.
    assert!(dev.get("/now/8/").await.body.contains("ssr 8 v1"));
    assert_eq!(dev.builds().await, 1, "one build serves every param");
    let api = get(dev.addr, "/api/hello", &[]).await;
    assert_eq!(api.status, 200);
    assert!(api.body.contains("\"v1\""), "{}", api.body);
    // The overlay restarts the sidecar in place; requests then reach the new one.
    let json = [("content-type", "application/json")];
    let r = post(
        dev.addr,
        "/__krate/dev/action",
        &json,
        r#"{"action":"restart-sidecar","target":"ssr"}"#,
    )
    .await;
    assert_eq!(r.status, 202, "{}", r.body);
    assert!(dev.get("/now/7/").await.body.contains("ssr 7 v1"));

    // The server bundle and the API bundle are rebuilt on edit and the
    // sidecar loads the new code.
    let mut tab = Stream::open(dev.addr, "/now/7/", &a.revision()).await;
    tab.until("connected", WAIT).await.unwrap();
    assert!(eventually(WAIT, async || { dev.state().await["subscribers"] == 1 }).await);
    write(
        &dev.root,
        "src/pages/now/[id].tsx",
        "export const config = { ssr: true };\nexport default function Now({ params }: { params: { id: string } }) { return <main><h1>ssr {params.id} v2</h1></main>; }\n",
    );
    tab.until("reload", WAIT).await.expect("a reload");
    assert!(dev.get("/now/9/").await.body.contains("ssr 9 v2"));
    write(
        &dev.root,
        "src/api/hello.ts",
        "export function GET() { console.log('sidecar says hi'); return Response.json({ hello: 'v2' }); }\n",
    );
    assert!(
        eventually(WAIT, async || {
            get(dev.addr, "/api/hello", &[])
                .await
                .body
                .contains("\"v2\"")
        })
        .await
    );
    // The sidecar's console reaches the log panel as `ssr` (Go's source).
    assert!(
        eventually(WAIT, async || {
            let r = get(dev.addr, "/__krate/dev/logs", &[]).await;
            let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
            v["lines"]
                .as_array()
                .unwrap()
                .iter()
                .any(|l| l["src"] == "ssr" && l["text"] == "sidecar says hi")
        })
        .await
    );
    if opon {
        assert_eq!(dev.state().await["sidecar"], false);
        // A route that asks for Node has another bundle: the server starts
        // again with it.
        write(
            &dev.root,
            "src/api/hello.ts",
            "export const runtime = 'nodejs';\nexport function GET() { return Response.json({ hello: 'v3' }); }\n",
        );
        let task = dev.task.as_ref().unwrap();
        assert!(eventually(WAIT, async || task.is_finished()).await);
    }
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn eager_builds_every_page_before_serving() {
    if !prerequisites() {
        return;
    }
    let dir = site();
    let dev = Dev::start(dir.path(), true).await;
    let st = dev.state().await;
    let mut keys: Vec<&str> = st["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["key"].as_str().unwrap())
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "404.html",
            "about/index.html",
            "blog/a/index.html",
            "blog/b/index.html",
            "index.html"
        ]
    );
    assert!(
        st["pages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["state"] == "ready")
    );
    // Served without another build.
    let builds = dev.settle().await["builds"].clone();
    assert!(dev.get("/blog/b/").await.body.contains("post b"));
    assert_eq!(dev.idle().await["builds"], builds);
    dev.stop().await;
}

/// The system may tell of the files late that were written before the server
/// started: no page is dropped for one its build has read as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn late_news_of_unchanged_files_drops_no_page() {
    if !prerequisites() {
        return;
    }
    let dir = site();
    let dev = Dev::start(dir.path(), true).await;
    let files = ["index.tsx", "about.tsx", "404.tsx", "blog/[slug].tsx"];
    for file in files {
        let path = dev.root.join("src/pages").join(file);
        assert!(path.is_file(), "{file}");
        dev.site.inner().changed([path].into(), false).await;
        let st = dev.state().await;
        assert_eq!(st["pages"].as_array().unwrap().len(), 5, "{file}: {st}");
    }
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_initial_write_after_an_eager_build_is_not_an_edit() {
    if !prerequisites() {
        return;
    }
    let dir = site();
    let dev = Dev::start_with(dir.path(), |o| {
        o.eager = true;
        o.debounce = NEVER;
    })
    .await;
    // Replay the initial write that macOS can deliver after startup.
    let file = "src/pages/404.tsx";
    let site = dev.site.inner();
    let tell = || site.changed([dev.root.join(file)].into(), false);
    let before = dev.state().await;
    tell().await;
    let after = dev.idle().await;
    assert_eq!(after["reloads"], before["reloads"]);
    assert_eq!(after["builds"], before["builds"]);

    // A subsequent edit must still rebuild the page.
    write(
        &dev.root,
        file,
        "export default function NotFound() { return <main>updated 404</main>; }",
    );
    tell().await;
    let response = dev.get("/nope/").await;
    assert_eq!(response.status, 404);
    assert!(response.body.contains("updated 404"), "{}", response.body);
    dev.stop().await;
}

/// Alternating saves, as an editor's autosave makes them: after the last
/// one the next reads see it, and an open tab's last event names it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repeated_saves_end_fresh() {
    if !prerequisites() {
        return;
    }
    let dir = site();
    let dev = Dev::start(dir.path(), false).await;
    let doc = dev.get("/about/").await;
    let mut tab = Stream::open(dev.addr, "/about/", &doc.revision()).await;
    tab.until("connected", WAIT).await.unwrap();
    assert!(eventually(WAIT, async || { dev.state().await["subscribers"] == 1 }).await);
    let saves = 24;
    for i in 0..saves {
        write(
            &dev.root,
            "src/components/Shared.tsx",
            &SHARED.replace("v1", &format!("save{i}")),
        );
        tokio::time::sleep(Duration::from_millis(if i % 2 == 0 { 15 } else { 60 })).await;
    }
    let last = format!("save{}", saves - 1);
    let t0 = std::time::Instant::now();
    assert!(
        eventually(WAIT, async || {
            dev.get("/about/").await.body.contains(&last)
        })
        .await
    );
    let fresh = t0.elapsed();
    // Four readers in a row all see the last save.
    for _ in 0..4 {
        assert!(dev.get("/about/").await.body.contains(&last));
    }
    // Once the saves settle, the tab's last reload names the revision a
    // read carries.
    dev.settle().await;
    let mut events = dev.events(&mut tab).await;
    events.retain(|e| e.name == "reload");
    let rev = dev.get("/about/").await.revision();
    assert_eq!(events.pop().unwrap().id.as_deref(), Some(rev.as_str()));
    eprintln!("freshness: last of {saves} saves readable after {fresh:?}");
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ready_pages_stay_within_the_lru_limits() {
    if !prerequisites() {
        return;
    }
    let dir = site();
    let dev = Dev::start_with(dir.path(), |o| {
        o.limits = krate_dev::Limits {
            entries: 2,
            bytes: usize::MAX,
        }
    })
    .await;
    // An event of the files written above would count as a second miss.
    dev.settle().await;
    dev.get("/").await;
    dev.get("/about/").await;
    // "/" was used last: /about is the least recently used.
    dev.get("/").await;
    dev.get("/blog/a/").await;
    // The page is answered before the one it replaces is dropped.
    let st = dev.idle().await;
    assert_eq!(st["evictions"], 1, "{st}");
    let keys: Vec<&str> = st["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["key"].as_str().unwrap())
        .collect();
    assert!(
        keys.contains(&"index.html") && keys.contains(&"blog/a/index.html"),
        "{keys:?}"
    );
    // An evicted page builds again on its next request.
    let builds = dev.builds().await;
    assert!(dev.get("/about/").await.body.contains("<h1>about</h1>"));
    assert_eq!(dev.builds().await, builds + 1);
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_idle_warm_up_builds_unvisited_pages() {
    if !prerequisites() {
        return;
    }
    let dir = site();
    let dev = Dev::start_with(dir.path(), |o| o.warm = true).await;
    // Nothing asked for a page: the warm-up builds all five.
    assert!(
        eventually(WAIT, async || {
            let st = dev.state().await;
            st["pages"].as_array().unwrap().len() == 5
                && st["pages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|p| p["state"] == "ready")
        })
        .await,
        "{}",
        dev.state().await
    );
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn site_files_are_written_on_request() {
    if !prerequisites() {
        return;
    }
    let dir = site();
    let dev = Dev::start_with(dir.path(), |o| {
        o.config.seo.base_url = "https://example.com".into();
    })
    .await;
    let map = get(dev.addr, "/sitemap.xml", &[]).await;
    assert_eq!(map.status, 200, "{}", map.body);
    for loc in [
        "https://example.com/about/",
        "https://example.com/blog/a/",
        "https://example.com/blog/b/",
    ] {
        assert!(map.body.contains(loc), "{loc}: {}", map.body);
    }
    // No page was built for it.
    assert_eq!(dev.builds().await, 0);
    let robots = get(dev.addr, "/robots.txt", &[]).await;
    assert_eq!(robots.status, 200);
    assert!(
        robots
            .body
            .contains("Sitemap: https://example.com/sitemap.xml"),
        "{}",
        robots.body
    );
    // A new page shows in the next sitemap.
    write(
        &dev.root,
        "src/pages/contact.tsx",
        "export default function Contact() { return <main><h1>contact</h1></main>; }\n",
    );
    assert!(
        eventually(WAIT, async || {
            get(dev.addr, "/sitemap.xml", &[])
                .await
                .body
                .contains("https://example.com/contact/")
        })
        .await
    );
    dev.stop().await;
}

/// Events the OS dropped: a rescan compares the inputs' digests.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rescan_finds_edits_whose_events_were_lost() {
    if !prerequisites() {
        return;
    }
    let dir = site();
    // The watcher's own batch never comes.
    let dev = Dev::start_with(dir.path(), |o| o.debounce = NEVER).await;
    let doc = dev.get("/about/").await;
    dev.get("/blog/a/").await;
    let mut tab = Stream::open(dev.addr, "/about/", &doc.revision()).await;
    tab.until("connected", WAIT).await.unwrap();
    assert!(eventually(WAIT, async || { dev.state().await["subscribers"] == 1 }).await);
    write(
        &dev.root,
        "src/components/Shared.tsx",
        &SHARED.replace("v1", "lost"),
    );
    dev.site.inner().changed(Default::default(), true).await;
    let (reload, _) = tab.until("reload", WAIT).await.expect("a reload");
    assert!(
        reload.data["pages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "/about")
    );
    assert!(dev.get("/about/").await.body.contains("shared-lost"));
    // Only the page that read the file was dropped.
    let st = dev.state().await;
    assert!(
        st["pages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["key"] == "blog/a/index.html" && p["state"] == "ready"),
        "{st}"
    );
    dev.stop().await;
}

/// The linked stylesheets of a document, read over HTTP, whitespace dropped.
async fn sheets(dev: &Dev, html: &str) -> String {
    let mut css = String::new();
    for part in html.split("<link").skip(1) {
        let tag = part.split('>').next().unwrap_or("");
        if !tag.contains("stylesheet") {
            continue;
        }
        let Some(href) = tag
            .split("href=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
        else {
            continue;
        };
        let r = get(dev.addr, href, &[]).await;
        assert_eq!(r.status, 200, "{href}");
        css.push_str(&r.body);
    }
    css.split_whitespace().collect()
}

/// Dev generates Tailwind as the build does (the scan directories, plus
/// the sources of the pages built so far), and class and `@theme` edits
/// reach the sheet.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tailwind_in_dev_matches_the_build_and_follows_edits() {
    if !prerequisites() {
        return;
    }
    let css = "@import \"tailwindcss\";\n@theme { --color-brandy: #ff6600; }\n";
    let about = "import '../app.css';\nexport default function About() { return <main class=\"mt-7\">about</main>; }\n";
    let dir = project(&[
        ("src/app.css", css),
        (
            "src/pages/index.tsx",
            "import '../app.css';\nexport default function Home() { return <main class=\"max-w-5xl text-brandy\">home</main>; }\n",
        ),
        ("src/pages/about.tsx", about),
    ]);
    let dev = Dev::start(dir.path(), false).await;
    let home = dev.get("/").await;
    assert_eq!(home.status, 200, "{}", home.body);
    let first = sheets(&dev, &home.body).await;
    assert!(first.contains(".max-w-5xl{max-width:64rem;}"), "{first}");
    assert!(
        first.contains(".text-brandy{color:var(--color-brandy);}"),
        "{first}"
    );
    assert!(first.contains("--color-brandy:#ff6600"), "{first}");
    // Like the build, the sheet covers the whole source tree.
    assert!(first.contains(".mt-7{"), "{first}");

    // A class added to a page reaches that page's sheet.
    write(
        &dev.root,
        "src/pages/about.tsx",
        &about.replace("mt-7", "mt-7 mb-9"),
    );
    assert!(
        eventually(WAIT, async || {
            let doc = dev.get("/about/").await;
            sheets(&dev, &doc.body).await.contains(".mb-9{")
        })
        .await
    );

    // A theme edit: the page that imports the sheet builds with it.
    write(&dev.root, "src/app.css", &css.replace("#ff6600", "#0066ff"));
    assert!(
        eventually(WAIT, async || {
            let doc = dev.get("/").await;
            sheets(&dev, &doc.body)
                .await
                .contains("--color-brandy:#0066ff")
        })
        .await
    );
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mixed_notifications_preserve_css_swaps_only_for_unchanged_scripts() {
    if !prerequisites() {
        return;
    }
    let page = "import './page.css'; export default function About(){return <main>original</main>}";
    let dir = project(&[
        ("src/pages/page.css", "main { color: red }"),
        ("src/pages/about.tsx", page),
    ]);
    // Supply the exact notification batches directly.
    let dev = Dev::start_with(dir.path(), |opts| opts.debounce = NEVER).await;
    let doc = dev.get("/about/").await;
    assert_eq!(doc.status, 200);
    let mut tab = Stream::open(dev.addr, "/about/", &doc.revision()).await;
    tab.until("connected", WAIT).await.unwrap();
    // FSEvents can report the fixture creation as a separate notification
    // before the actual stylesheet save. It must not send a partial reload.
    let before = dev.builds().await;
    dev.site
        .inner()
        .changed(
            [dev.root.join("src/pages/about.tsx")].into_iter().collect(),
            false,
        )
        .await;
    assert_eq!(dev.builds().await, before);
    for (color, css_only) in [("blue", true), ("green", false)] {
        write(
            &dev.root,
            "src/pages/page.css",
            &format!("main {{ color: {color} }}"),
        );
        if !css_only {
            write(
                &dev.root,
                "src/pages/about.tsx",
                &page.replace("original", "modified"),
            );
        }
        dev.site
            .inner()
            .changed(
                [
                    dev.root.join("src/pages/page.css"),
                    dev.root.join("src/pages/about.tsx"),
                ]
                .into_iter()
                .collect(),
                false,
            )
            .await;
        let (reload, _) = tab.until("reload", WAIT).await.unwrap();
        assert_eq!(reload.data["cssOnly"], css_only);
        let html = dev.get("/about/").await.body;
        assert!(html.contains(if css_only { "original" } else { "modified" }));
    }
    dev.stop().await;
}

/// A stylesheet edit reloads open tabs as `cssOnly` (the dev client swaps
/// the sheets), and a text-only edit to a static page carries the text
/// edits (`textPatch`) the dev client applies in place, as Go does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn css_and_text_edits_reach_open_tabs_without_a_reload() {
    if !prerequisites() {
        return;
    }
    let page = "import './page.css';\nexport default function About() { return <main><h1>Title one</h1><p><strong>text</strong></p></main>; }\n";
    let dir = project(&[
        ("src/pages/page.css", "h1 { color: red; }\n"),
        ("src/pages/about.tsx", page),
    ]);
    let dev = Dev::start(dir.path(), false).await;
    dev.settle().await;
    let doc = dev.get("/about/").await;
    assert_eq!(doc.status, 200, "{}", doc.body);
    let mut tab = Stream::open(dev.addr, "/about/", &doc.revision()).await;
    tab.until("connected", WAIT).await.unwrap();
    assert!(eventually(WAIT, async || { dev.state().await["subscribers"] == 1 }).await);

    write(&dev.root, "src/pages/page.css", "h1 { color: blue; }\n");
    let (reload, before) = tab.until("reload", WAIT).await.expect("a reload");
    assert_eq!(reload.data["cssOnly"], true, "{reload:?} {before:?}");
    let end = before
        .iter()
        .find(|e| e.name == "build-end")
        .expect("build-end");
    assert_eq!(end.data["build"]["kind"], "css-only", "{end:?}");
    assert!(
        sheets(&dev, &dev.get("/about/").await.body)
            .await
            .contains("color:blue")
    );
    // A second reload for the same save is not the next one's.
    dev.settle().await;
    dev.events(&mut tab).await;

    write(
        &dev.root,
        "src/pages/about.tsx",
        &page
            .replace("Title one", "Title & two")
            .replace("<strong>text</strong>", "words"),
    );
    let (reload, _) = tab.until("reload", WAIT).await.expect("a reload");
    assert_eq!(reload.data["cssOnly"], false, "{reload:?}");
    let edits = reload.data["textPatch"]["/about"]
        .as_array()
        .unwrap_or_else(|| panic!("{reload:?}"))
        .clone();
    assert_eq!(edits.len(), 2, "{edits:?}");
    assert_eq!(edits[0]["tag"], "h1");
    assert_eq!(edits[0]["before"], "Title one");
    assert_eq!(edits[0]["after"], "Title & two");
    assert_eq!(edits[1]["oldWrap"], "strong");
    assert_eq!(edits[1]["after"], "words");

    // A structural edit reloads without patches.
    dev.settle().await;
    dev.events(&mut tab).await;
    write(
        &dev.root,
        "src/pages/about.tsx",
        &page.replace("<h1>", "<h1 class=\"x\">"),
    );
    let (reload, _) = tab.until("reload", WAIT).await.expect("a reload");
    assert!(reload.data.get("textPatch").is_none(), "{reload:?}");
    dev.stop().await;
}

/// The dev overlay's API (Go's `/__krate/dev/*`): routes, payloads and
/// methods as Go has them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_overlay_api_answers_like_go() {
    if !prerequisites() {
        return;
    }
    let dir = site();
    write(
        dir.path(),
        "src/api/hello.ts",
        "export function GET() { return new Response('hi'); }\n",
    );
    let dev = Dev::start(dir.path(), false).await;
    let api = |path: &str| {
        let addr = dev.addr;
        let path = format!("/__krate/dev/{path}");
        async move {
            let r = get(addr, &path, &[]).await;
            let v: serde_json::Value = serde_json::from_str(&r.body).unwrap_or_default();
            (r.status, v, r)
        }
    };
    // The document's bootstrap points the overlay at the API.
    let doc = dev.get("/about/").await;
    assert!(
        doc.body.contains("\"api\":\"/__krate/dev\""),
        "{}",
        doc.body
    );

    let (s, info, r) = api("info").await;
    assert_eq!(s, 200);
    assert!(
        info["version"].is_string() && info["startedAt"].is_u64(),
        "{info}"
    );
    assert!(info["editor"]["available"].is_array(), "{info}");
    assert_eq!(r.header("cache-control"), Some("no-store"));

    let (s, c, _) = api("code?code=kr7140").await;
    assert_eq!(s, 200, "{c}");
    assert_eq!(c["code"], "KR7140");
    assert!(c["docsURL"].as_str().unwrap().ends_with("#kr7140"));
    assert_eq!(api("code?code=nope").await.0, 404);

    let (s, route, _) = api("route?path=/about/").await;
    assert_eq!(s, 200, "{route}");
    assert_eq!(route["pattern"], "/about");
    assert_eq!(route["source"], "src/pages/about.tsx");
    assert_eq!(route["mode"], "ssg");
    assert_eq!(route["dynamic"], false);
    assert!(route["sizes"]["html"].as_u64().unwrap() > 0, "{route}");
    assert_eq!(api("route?path=/blog/a/").await.0, 404, "not built yet");
    dev.get("/blog/a/").await;
    let (_, blog, _) = api("route?path=/blog/a/").await;
    assert_eq!(blog["params"]["slug"], "a", "{blog}");
    assert_eq!(blog["staticPaths"], 1, "{blog}");

    let (_, routes, _) = api("routes").await;
    let list = routes.as_array().unwrap();
    let find = |p: &str| list.iter().find(|r| r["pattern"] == p).cloned();
    assert_eq!(find("/about").unwrap()["kind"], "page");
    assert_eq!(
        find("/blog/[slug]").unwrap()["paths"],
        serde_json::json!(["/blog/a"])
    );
    assert_eq!(find("/api/hello").unwrap()["kind"], "api", "{routes}");

    let (_, act, _) = api("activity").await;
    assert!(act["builds"].as_array().unwrap().len() >= 2, "{act}");
    assert!(act["lastGoodAt"].as_u64().is_some(), "{act}");
    let (_, logs, _) = api("logs?since=0").await;
    assert!(
        logs["lines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["src"] == "krate" && l["text"].as_str().unwrap().contains("built /about")),
        "{logs}"
    );
    dev.settle().await;
    let seq = api("logs?since=0").await.1["seq"].as_u64().unwrap();
    assert_eq!(
        api(&format!("logs?since={seq}")).await.1["lines"],
        serde_json::json!([])
    );

    let (s, src, _) = api("source?file=src/pages/about.tsx&line=2&context=1").await;
    assert_eq!(s, 200, "{src}");
    assert_eq!(src["lang"], "tsx");
    assert_eq!(src["start"], 1);
    assert_eq!(src["lines"].as_array().unwrap().len(), 2);
    assert_eq!(api("source?file=../etc/passwd").await.0, 404);

    let (s, _, html) = api("html?path=/about/").await;
    assert_eq!(s, 200);
    assert!(
        html.header("content-type")
            .unwrap()
            .starts_with("text/plain")
    );
    assert!(html.body.contains("<h1>about</h1>"));

    let (s, fix, _) = api("fix?file=src/pages/about.tsx").await;
    assert_eq!((s, fix["changes"].clone()), (200, serde_json::json!([])));
    assert_eq!(api("fix?file=../outside.tsx").await.0, 404);
    // Go's fix engine: a preview lists the safe rewrites, a POST applies them.
    write(
        &dev.root,
        "src/components/Btn.tsx",
        "export function Btn(p: { go: () => void }) {\n  return <button onclick={p.go}>go</button>;\n}\n",
    );
    let (s, fix, _) = api("fix?file=src/components/Btn.tsx").await;
    assert_eq!(s, 200, "{fix}");
    assert_eq!(
        fix["changes"],
        serde_json::json!([{ "file": "src/components/Btn.tsx", "line": 2, "col": 18,
            "code": "KR5002", "from": "onclick", "to": "onClick" }])
    );
    let (_, none, _) = api("fix?file=src/components/Btn.tsx&code=KR5005").await;
    assert_eq!(none["changes"], serde_json::json!([]));
    let jsonh = [("content-type", "application/json")];
    let r = post(
        dev.addr,
        "/__krate/dev/fix",
        &jsonh,
        r#"{"file":"src/components/Btn.tsx"}"#,
    )
    .await;
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        (r.status, v["applied"].clone()),
        (200, serde_json::json!(true))
    );
    assert!(
        std::fs::read_to_string(dev.root.join("src/components/Btn.tsx"))
            .unwrap()
            .contains("onClick={p.go}")
    );
    let r = post(dev.addr, "/__krate/dev/fix", &jsonh, r#"{"all":true}"#).await;
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        (r.status, v["applied"].clone(), v["changes"].clone()),
        (200, serde_json::json!(true), serde_json::json!([]))
    );

    // Methods and bodies.
    let r = get(dev.addr, "/__krate/dev/action", &[]).await;
    assert_eq!((r.status, r.header("allow")), (405, Some("POST")));
    let r = post(dev.addr, "/__krate/dev/routes", &[], "").await;
    assert_eq!((r.status, r.header("allow")), (405, Some("GET, HEAD")));
    let r = post(
        dev.addr,
        "/__krate/dev/action",
        &[("content-type", "text/plain")],
        "{}",
    )
    .await;
    assert_eq!(r.status, 415);
    let json = [("content-type", "application/json")];
    let r = post(dev.addr, "/__krate/dev/action", &json, "{").await;
    assert_eq!(r.status, 400);
    let r = post(
        dev.addr,
        "/__krate/dev/action",
        &json,
        r#"{"action":"nope"}"#,
    )
    .await;
    assert_eq!(r.status, 400);
    let r = post(
        dev.addr,
        "/__krate/dev/action",
        &json,
        r#"{"action":"restart-sidecar","target":"go"}"#,
    )
    .await;
    assert_eq!(r.status, 409);

    // rebuild-page builds the page again.
    dev.settle().await;
    let before = dev.built("/about/").await;
    let r = post(
        dev.addr,
        "/__krate/dev/action",
        &json,
        r#"{"action":"rebuild-page","route":"/about/"}"#,
    )
    .await;
    assert_eq!(r.status, 202, "{}", r.body);
    // The action answers before the build starts.
    assert!(
        eventually(WAIT, async || {
            dev.get("/about/").await.body.contains("<h1>about</h1>")
                && dev.built("/about/").await == before + 1
        })
        .await
    );

    // A foreign origin is refused.
    let r = get(
        dev.addr,
        "/__krate/dev/info",
        &[("origin", "http://evil.example")],
    )
    .await;
    assert_eq!(r.status, 403);
    dev.stop().await;
}

/// A collection entry edit drops only the pages that read what changed
/// (Stage 8's per-page reads), not every page.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn collection_edits_drop_only_the_pages_that_read_them() {
    if !prerequisites() {
        return;
    }
    let post = |title: &str, body: &str| format!("---\ntitle: {title}\n---\n\n{body}\n");
    let dir = project(&[
        (
            "krate.config.ts",
            r#"export default {content:{posts:{dir:"src/content/posts",schema:{title:{type:"string",required:true}}}}}"#,
        ),
        ("src/content/posts/a.md", &post("Alpha", "alpha body")),
        ("src/content/posts/b.md", &post("Beta", "beta body")),
        (
            "src/pages/index.tsx",
            "import { getCollection } from 'krate/content';\nexport default function Home() { return <ul>{getCollection('posts').map(p => <li>{p.data.title}</li>)}</ul>; }\n",
        ),
        (
            "src/pages/posts/[slug].tsx",
            "import { getCollection } from 'krate/content';\nexport function generateStaticParams() { return getCollection('posts').map(p => ({ slug: p.slug })); }\nexport default function Post({ params }: { params: { slug: string } }) { const p = getCollection('posts').find(x => x.slug === params.slug); return <article><p>{p ? p.body : 'none'}</p></article>; }\n",
        ),
        (
            "src/pages/about.tsx",
            "export default function About() { return <main>about</main>; }\n",
        ),
    ]);
    let root = krate_diag::paths::canonicalize(dir.path()).unwrap();
    let dev = Dev::start_with(&root, |o| {
        let opts = krate_config::LoadOptions {
            command: "dev".into(),
            mode: "development".into(),
            ..Default::default()
        };
        o.config = krate_config::load_with(&o.root.to_string_lossy(), &opts)
            .0
            .expect("config");
    })
    .await;
    assert!(dev.get("/").await.body.contains("Alpha"));
    assert!(dev.get("/posts/a/").await.body.contains("alpha body"));
    assert!(dev.get("/posts/b/").await.body.contains("beta body"));
    assert!(dev.get("/about/").await.body.contains("about"));
    let ready = async || {
        let st = dev.state().await;
        let mut keys: Vec<String> = st["pages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["state"] == "ready")
            .map(|p| p["key"].as_str().unwrap().to_owned())
            .collect();
        keys.sort();
        keys
    };
    dev.settle().await;
    assert_eq!(ready().await.len(), 4);
    // How often each page was built: only those named may be again.
    const PAGES: [&str; 4] = ["/", "/posts/a/", "/posts/b/", "/about/"];
    let counts = async || {
        let mut n = [0; 4];
        for (n, page) in n.iter_mut().zip(PAGES) {
            *n = dev.built(page).await;
        }
        n
    };
    let again = |before: [usize; 4], after: [usize; 4]| -> Vec<&str> {
        let pages = PAGES.iter().zip(before.iter().zip(after));
        pages
            .filter(|(_, (b, a))| *b < a)
            .map(|(p, _)| *p)
            .collect()
    };

    // One entry's body: only that post's page builds again.
    let before = counts().await;
    write(
        &dev.root,
        "src/content/posts/a.md",
        &post("Alpha", "alpha edited"),
    );
    let builds = dev.settle().await["builds"].clone();
    let after = counts().await;
    assert_eq!(again(before, after), ["/posts/a/"]);
    assert!(dev.get("/posts/a/").await.body.contains("alpha edited"));
    assert_eq!(dev.idle().await["builds"], builds);

    // A title: the list reads it; the post pages read bodies only.
    write(
        &dev.root,
        "src/content/posts/b.md",
        &post("Beta two", "beta body"),
    );
    dev.settle().await;
    assert_eq!(again(after, counts().await), ["/"]);
    assert!(dev.get("/").await.body.contains("Beta two"));

    // A new entry: the list and the params change; it renders.
    write(
        &dev.root,
        "src/content/posts/c.md",
        &post("Gamma", "gamma body"),
    );
    assert!(eventually(WAIT, async || { dev.get("/").await.body.contains("Gamma") }).await);
    assert!(dev.get("/posts/c/").await.body.contains("gamma body"));
    assert!(ready().await.contains(&"about/index.html".to_owned()));
    dev.stop().await;
}

/// The sidecar starts from the page analysis the build uses: a page that
/// only mentions a render-mode word does not start it, a request-time
/// page does, and needs no restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_sidecar_starts_from_the_page_analysis() {
    if !prerequisites() {
        return;
    }
    let dir = project(&[(
        "src/pages/index.tsx",
        "export default function Home() { return <main><p>dynamic runtime streaming revalidate</p></main>; }\n",
    )]);
    let dev = Dev::start(dir.path(), false).await;
    assert_eq!(dev.state().await["sidecar"], false);
    assert!(dev.get("/").await.body.contains("dynamic runtime"));
    dev.stop().await;

    let dir = project(&[
        (
            "src/pages/index.tsx",
            "export default function Home() { return <main><h1>home</h1></main>; }\n",
        ),
        (
            "src/pages/now.tsx",
            "export const config = { ssr: true };\nexport default function Now() { return <main><h1>per request</h1></main>; }\n",
        ),
    ]);
    let dev = Dev::start(dir.path(), false).await;
    assert_eq!(dev.state().await["sidecar"], true);
    let r = dev.get("/now/").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("per request"));
    // No restart was asked for.
    assert!(!*dev.site.inner().restart.borrow());
    dev.stop().await;
}

/// A `"use server"` file added while the dev server runs is served
/// without a restart: its action answers, and the page that imports it
/// renders the action's form.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn new_action_files_are_served_without_a_restart() {
    if !prerequisites() {
        return;
    }
    let dir = project(&[
        (
            "src/pages/index.tsx",
            "export default function Home() { return <main><h1>home</h1></main>; }\n",
        ),
        (
            "src/api/hello.ts",
            "export function GET() { return Response.json({ hello: 'v1' }); }\n",
        ),
    ]);
    let dev = Dev::start(dir.path(), false).await;
    assert_eq!(dev.get("/").await.status, 200);
    write(
        &dev.root,
        "src/actions/notes.ts",
        "\"use server\";\nexport async function addNote(input: { text: string }) { return { saved: input.text }; }\n",
    );
    write(
        &dev.root,
        "src/pages/notes.tsx",
        "import { addNote } from '../actions/notes';\nexport default function Notes() { return <form action={addNote}><button>Add</button></form>; }\n",
    );
    let id = krate_bundler::actions::action_id("src/actions/notes.ts", "addNote");
    let host = dev.addr.to_string();
    let call = async || {
        post(
            dev.addr,
            &format!("/__krate/action/{id}"),
            &[
                ("content-type", "application/json"),
                ("x-krate-action", "fetch"),
                ("accept", "application/json"),
                ("host", host.as_str()),
            ],
            r#"{"args":[{"text":"hi"}]}"#,
        )
        .await
    };
    assert!(
        eventually(WAIT, async || {
            call().await.body.contains("\"saved\":\"hi\"")
        })
        .await,
        "{}",
        call().await.body
    );
    let page = dev.get("/notes/").await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(
        page.body
            .contains(&format!("action=\"/__krate/action/{id}\"")),
        "{}",
        page.body
    );
    assert!(matches!(dev.stop().await, krate_dev::Exit::Stopped));
}

/// A project that was never built: the key that seals the values an inline
/// action captures, and the bound arguments of an imported one, is in the
/// dev server's own output.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actions_that_capture_values_work_before_the_first_build() {
    actions_that_capture_values_work_before_the_first_build_with(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actions_that_capture_values_work_before_the_first_build_without_node() {
    actions_that_capture_values_work_before_the_first_build_with(true).await;
}

async fn actions_that_capture_values_work_before_the_first_build_with(opon: bool) {
    if !prerequisites() {
        return;
    }
    let dir = project(&[
        (
            "src/actions/notes.ts",
            "\"use server\";\nexport async function removeNote(id: string) { return { removed: id }; }\n",
        ),
        (
            "src/components/Remove.tsx",
            "'use client';\nimport { useState } from 'react';\nexport function Remove({ run }: { run: () => Promise<unknown> }) {\n  const [n, setN] = useState(0);\n  return <button id=\"remove\" onClick={() => { setN(n + 1); run(); }}>remove {n}</button>;\n}\n",
        ),
        (
            "src/pages/index.tsx",
            r#"import { removeNote } from '../actions/notes';
import { Remove } from '../components/Remove';
export const dynamic = 'force-dynamic';
export default async function Home() {
  const id = await Promise.resolve('note-7');
  async function archive() {
    'use server';
    return { archived: id };
  }
  return <main><form action={archive}><button>Archive</button></form><Remove run={removeNote.bind(null, id)} /></main>;
}
"#,
        ),
    ]);
    assert!(!dir.path().join("dist").exists());
    let dev = start_on(dir.path(), opon).await;
    let page = dev.get("/").await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert!(!page.body.contains("archived"), "{}", page.body);
    let at = page.body.find("action=\"").expect("the form's action") + 8;
    let url = page.body[at..].split('"').next().unwrap();
    let host = dev.addr.to_string();
    let r = post(
        dev.addr,
        &url.replace("&amp;", "&"),
        &[
            ("content-type", "application/json"),
            ("x-krate-action", "fetch"),
            ("accept", "application/json"),
            ("host", host.as_str()),
        ],
        r#"{"args":[]}"#,
    )
    .await;
    assert!(
        r.body.contains("\"archived\":\"note-7\""),
        "{} {}\n{url}\n{}",
        r.status,
        r.body,
        page.body
    );
    dev.stop().await;
}

/// Without a renderer running, the first server action starts the sidecar
/// in place without restarting the dev server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_first_action_starts_the_renderer_without_restarting() {
    if !prerequisites() {
        return;
    }
    let dir = project(&[(
        "src/pages/index.tsx",
        "export default function Home() { return <main><h1>home</h1></main>; }\n",
    )]);
    let dev = Dev::start(dir.path(), false).await;
    assert_eq!(dev.state().await["sidecar"], false);
    assert_eq!(dev.get("/").await.status, 200);
    write(
        &dev.root,
        "src/actions/notes.ts",
        "\"use server\";\nexport async function addNote() { return 1; }\n",
    );
    assert!(eventually(WAIT, async || { dev.state().await["sidecar"] == true }).await);
    assert!(!dev.task.as_ref().unwrap().is_finished());
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_route_panel_lists_islands_and_budgets() {
    if !prerequisites() {
        return;
    }
    let dir = project(&[
        (
            "node_modules/fake-lib/package.json",
            r#"{"name":"fake-lib","version":"1.0.0","main":"index.js"}"#,
        ),
        (
            "node_modules/fake-lib/index.js",
            "import { jsx } from 'react/jsx-runtime';\nimport { useState } from 'react';\nexport function Counter() { const [n] = useState(7); return jsx('b', { className: 'counter', children: n }); }\n",
        ),
        (
            "src/pages/index.tsx",
            "import { Counter } from 'fake-lib';\nexport default function Home() { return <main><h1>home</h1><Counter /></main>; }\n",
        ),
        (
            "src/pages/plain.tsx",
            "export default function Plain() { return <main><h1>plain</h1></main>; }\n",
        ),
    ]);
    let preact =
        krate_diag::paths::canonicalize(repo().join("examples/node_modules/preact")).unwrap();
    krate_diag::paths::link_dir(&preact, dir.path().join("node_modules/preact")).unwrap();
    // The harness config is built in code; give it the budget.
    let n = krate_config::gotype::Any::Number;
    let budget: std::collections::BTreeMap<String, krate_config::gotype::Any> = [
        ("js".to_owned(), n(50000.0)),
        ("islandJS".to_owned(), n(10.0)),
        ("route".to_owned(), n(900000.0)),
    ]
    .into();
    let checks = krate_config::gotype::GoMap(Some(
        [(
            "budget".to_owned(),
            krate_config::gotype::Any::Object(budget),
        )]
        .into(),
    ));
    let dev = Dev::start_with(dir.path(), |o| o.config.checks = checks).await;
    let cold = get(dev.addr, "/__krate/dev/route?path=/", &[]).await;
    assert_eq!(cold.status, 404);
    assert_eq!(dev.builds().await, 0);
    let r = dev.get("/").await;
    assert_eq!(r.status, 200, "{}", r.body);
    let info = get(dev.addr, "/__krate/dev/route?path=/", &[]).await;
    assert_eq!(info.status, 200, "{}", info.body);
    // Reproduce the window between invalidating the page and the background
    // refresh finishing. A route-panel request must join the refresh.
    dev.site
        .inner()
        .invalidate_keys(vec!["index.html".into()], Vec::new())
        .await;
    let info = get(dev.addr, "/__krate/dev/route?path=/", &[]).await;
    assert_eq!(info.status, 200, "{}", info.body);
    let v: serde_json::Value = serde_json::from_str(&info.body).unwrap();
    let islands = v["islands"].as_array().unwrap();
    assert_eq!(islands.len(), 1, "{v}");
    assert!(islands[0]["id"].as_str().is_some_and(|id| !id.is_empty()));
    assert!(islands[0]["chunk"].as_str().unwrap().ends_with(".js"));
    assert!(islands[0]["gzip"].as_u64().unwrap() > 0);
    // Bare numbers are KB, as in Go.
    assert_eq!(
        v["budget"],
        serde_json::json!({ "js": 50000 * 1024, "islandJS": 10 * 1024, "route": 900000 * 1024 })
    );
    let u = &v["budgetUsage"];
    assert!(u["islandJS"].as_i64().unwrap() > 0, "{v}");
    assert!(u["route"].as_i64().unwrap() > u["js"].as_i64().unwrap_or(0));
    // A page without islands has none, and the same budget.
    dev.get("/plain/").await;
    let info = get(dev.addr, "/__krate/dev/route?path=/plain/", &[]).await;
    let v: serde_json::Value = serde_json::from_str(&info.body).unwrap();
    assert_eq!(v["islands"], serde_json::json!([]));
    assert!(v["budgetUsage"].get("islandJS").is_none(), "{v}");
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn community_plugins_run_in_dev() {
    if !prerequisites() {
        return;
    }
    let plugin = |tag: &str| {
        format!(
            r#"export default {{ hooks: {{
  BeforeBuild(ctx, o, krate) {{ return {{ files: [{{ path: "plugin-note.txt", content: "dev=" + ctx.devMode + " " + krate.dev }}] }}; }},
  GenerateRoutes() {{ return {{ routes: [{{ path: "generated/hello", title: "Gen", content: "<h1>generated</h1>" }}] }}; }},
  AfterRender(ctx) {{ return {{ html: ctx.html.replace("<h1>home</h1>", "<h1>home {tag}</h1>") }}; }},
}} }};
"#
        )
    };
    let dir = project(&[
        ("plugins/demo/index.js", &plugin("v1")),
        (
            "src/pages/index.tsx",
            "export default function Home() { return <main><h1>home</h1></main>; }\n",
        ),
    ]);
    let dev = Dev::start_with(dir.path(), |o| {
        o.config.plugins = vec![krate_config::PluginConfig {
            name: "demo".into(),
            module: "plugins/demo".into(),
            ..Default::default()
        }];
    })
    .await;
    // The reload below has to be that of the edit.
    dev.settle().await;
    // AfterRender changes the page, BeforeBuild's file is served, and
    // GenerateRoutes' page exists, all with devMode set.
    let r = dev.get("/").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("<h1>home v1</h1>"), "{}", r.body);
    let note = get(dev.addr, "/plugin-note.txt", &[]).await;
    assert_eq!(note.body, "dev=true true");
    let g = dev.get("/generated/hello/").await;
    assert_eq!(g.status, 200, "{}", g.body);
    assert!(g.body.contains("<h1>generated</h1>"));
    // An edit to the plugin loads it again and the open page rebuilds.
    let mut tab = Stream::open(dev.addr, "/", &r.revision()).await;
    tab.until("connected", WAIT).await.unwrap();
    write(&dev.root, "plugins/demo/index.js", &plugin("v2"));
    tab.until("reload", WAIT).await.expect("a reload");
    assert!(dev.get("/").await.body.contains("<h1>home v2</h1>"));
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_page_turning_request_time_needs_no_restart() {
    if !prerequisites() {
        return;
    }
    let dir = project(&[(
        "src/pages/index.tsx",
        "export default function Home() { return <main><h1>static</h1></main>; }\n",
    )]);
    let dev = Dev::start(dir.path(), false).await;
    assert_eq!(dev.state().await["sidecar"], false);
    assert!(dev.get("/").await.body.contains("<h1>static</h1>"));
    write(
        &dev.root,
        "src/pages/index.tsx",
        "export const config = { ssr: true };\nexport default function Home() { return <main><h1>per request</h1></main>; }\n",
    );
    assert!(
        eventually(WAIT, async || {
            dev.get("/").await.body.contains("<h1>per request</h1>")
        })
        .await
    );
    assert_eq!(dev.state().await["sidecar"], true);
    // The server kept running: no restart was asked for.
    assert!(!dev.task.as_ref().unwrap().is_finished());
    dev.stop().await;
}

/// An edit that lands between the build of a page and its render drops the
/// build: the request gets the page it built, not the shell on disk.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_between_build_and_render_leaves_the_page() {
    use krate_serve::site::Site;
    if !prerequisites() {
        return;
    }
    let dir = project(&[(
        "src/pages/index.tsx",
        "export default async function P() { return <h1>made {await Promise.resolve('late')}</h1>; }\n",
    )]);
    let dev = Dev::start(dir.path(), false).await;
    let first = dev.get("/").await;
    assert!(first.body.contains("late"), "{}", first.body);
    assert!(dev.site.page("/").is_some());
    let key = "index.html".to_owned();
    dev.site
        .inner()
        .invalidate_keys(vec![key], Vec::new())
        .await;
    assert!(dev.site.page("/").is_some());
    // The same when the routes are read again, which forgets every path.
    assert!(dev.get("/").await.body.contains("late"));
    dev.site.inner().drop_all().await;
    assert!(dev.site.page("/").is_some());
    dev.stop().await;

    // The page for a missing URL too.
    let dir = site();
    let dev = Dev::start(dir.path(), false).await;
    dev.site.prepare_status(404, "/none/").await;
    dev.site.inner().drop_all().await;
    assert!(dev.site.status_page(404, "/none/").is_some());
    dev.stop().await;
}

/// The first page that needs the renderer starts it between its build and its
/// render, which takes a while: edits that drop every page meanwhile do not
/// turn the answer into the page's shell.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_page_that_starts_the_renderer_survives_edits() {
    if !prerequisites() {
        return;
    }
    let mut wrong = Vec::new();
    for _ in 0..5 {
        let dir = project(&[
            (
                "src/pages/app/_layout.tsx",
                "import { headers } from '@krate/runtime/server';\nexport default async function L({ children }: any) { return <div><p>for {(await headers()).get('host') ? 'you' : 'nobody'}</p>{children}</div>; }\n",
            ),
            (
                "src/pages/app/[slug].tsx",
                "export default function P({ params }: any) { return <h1>post {params.slug}</h1>; }\n",
            ),
        ]);
        let dev = Dev::start(dir.path(), false).await;
        let site = dev.site.inner().clone();
        // From the end of the build on: an edit during it only starts it again,
        // which a slow machine might never finish.
        let edits = tokio::spawn(async move {
            while site.stats.builds.load(std::sync::atomic::Ordering::Relaxed) == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            loop {
                site.drop_all().await;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        let r = dev.get("/app/b/").await;
        edits.abort();
        if r.status != 200 || !r.body.contains("for you") {
            wrong.push(r.body);
        }
        dev.stop().await;
    }
    assert!(wrong.is_empty(), "{} of 5: {}", wrong.len(), wrong[0]);
}

/// Pages that render per request only because of an async layout do not say
/// so in their source: the first of them starts the renderer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_async_layout_starts_the_renderer() {
    if !prerequisites() {
        return;
    }
    const LAYOUT: &str = "import { headers } from '@krate/runtime/server';\nexport default async function L({ children }: any) { return <div><p>for {(await headers()).get('host') ? 'you' : 'nobody'}</p>{children}</div>; }\n";
    const HOME: (&str, &str) = (
        "src/pages/index.tsx",
        "export default function Home() { return <h1>home</h1>; }\n",
    );
    let page = |text: &str| format!("export default function P() {{ return <h1>{text}</h1>; }}\n");
    let post =
        "export default function P({ params }: any) { return <h1>post {params.slug}</h1>; }\n";
    let listed =
        format!("export function generateStaticParams() {{ return [{{ slug: 'a' }}]; }}\n{post}");
    let client = "'use client';\nimport { useState } from 'react';\nexport default function C() { const [n, setN] = useState(0); return <button onClick={() => setN(n + 1)}>count {n}</button>; }\n";
    let (plain, missing) = (page("plain"), page("nothing here"));
    let cases: [(&str, &str, &str, u16, &str); 6] = [
        (
            "src/pages/app/plain.tsx",
            &plain,
            "/app/plain/",
            200,
            "plain",
        ),
        (
            "src/pages/app/client.tsx",
            client,
            "/app/client/",
            200,
            "count ",
        ),
        ("src/pages/app/[slug].tsx", post, "/app/b/", 200, "post "),
        ("src/pages/app/[slug].tsx", &listed, "/app/a/", 200, "post "),
        ("src/pages/app/[slug].tsx", &listed, "/app/b/", 200, "post "),
        (
            "src/pages/app/not-found.tsx",
            &missing,
            "/app/none/",
            404,
            "nothing here",
        ),
    ];
    for (file, text, url, status, wants) in cases {
        let dir = project(&[HOME, ("src/pages/app/_layout.tsx", LAYOUT), (file, text)]);
        let dev = Dev::start(dir.path(), false).await;
        assert_eq!(dev.get("/").await.status, 200);
        assert_eq!(dev.state().await["sidecar"], false, "{file}");
        let r = dev.get(url).await;
        assert_eq!(r.status, status, "{file} {url}: {}", r.body);
        assert!(
            r.body.contains("for you") && r.body.contains(wants),
            "{file} {url}: {}",
            r.body
        );
        dev.stop().await;
    }

    // A layout that turns async under an open page.
    let dir = project(&[
        HOME,
        (
            "src/pages/app/_layout.tsx",
            "export default function L({ children }: any) { return <div>{children}</div>; }\n",
        ),
        ("src/pages/app/plain.tsx", &plain),
    ]);
    let dev = Dev::start(dir.path(), false).await;
    // The reload below has to be that of the edit.
    dev.settle().await;
    let open = dev.get("/app/plain/").await;
    assert_eq!(open.status, 200);
    let mut tab = Stream::open(dev.addr, "/app/plain/", &open.revision()).await;
    tab.until("connected", WAIT).await.unwrap();
    write(&dev.root, "src/pages/app/_layout.tsx", LAYOUT);
    tab.until("reload", WAIT).await.expect("a reload");
    let r = dev.get("/app/plain/").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("for you"), "{}", r.body);
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_docs_edit_drops_only_the_pages_it_changes() {
    if !prerequisites() {
        return;
    }
    let dir = project(&[
        (
            "src/pages/index.tsx",
            "export default function Home() { return <main><h1>home</h1></main>; }\n",
        ),
        (
            "src/content/docs/a.md",
            "---\ntitle: Alpha\n---\n\nalpha body v1\n",
        ),
        (
            "src/content/docs/b.md",
            "---\ntitle: Beta\n---\n\nbeta body\n",
        ),
    ]);
    let dev = Dev::start_with(dir.path(), |o| {
        o.config.plugins = vec![krate_config::PluginConfig {
            name: "docs".into(),
            ..Default::default()
        }];
    })
    .await;
    for p in ["/", "/docs/a/", "/docs/b/"] {
        let r = dev.get(p).await;
        assert_eq!(r.status, 200, "{p}: {}", r.body);
    }
    assert!(dev.get("/docs/a/").await.body.contains("alpha body v1"));
    let ready = |st: serde_json::Value| -> Vec<String> {
        st["pages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["state"] == "ready")
            .map(|p| p["key"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(ready(dev.settle().await).len(), 3);
    let (home, other) = (dev.built("/").await, dev.built("/docs/b/").await);
    let edited = dev.built("/docs/a/").await;
    // A body edit changes one docs page: the others stay built.
    write(
        &dev.root,
        "src/content/docs/a.md",
        "---\ntitle: Alpha\n---\n\nalpha body v2\n",
    );
    let st = dev.settle().await;
    assert!(dev.built("/docs/a/").await > edited);
    assert_eq!(
        (dev.built("/").await, dev.built("/docs/b/").await),
        (home, other)
    );
    let keys = ready(st.clone());
    assert!(keys.iter().any(|k| k.starts_with("docs/b")), "{keys:?}");
    assert!(keys.iter().any(|k| k == "index.html"), "{keys:?}");
    assert!(dev.get("/docs/a/").await.body.contains("alpha body v2"));
    assert_eq!(dev.idle().await["builds"], st["builds"]);
    dev.stop().await;
}

/// `krate dev` serves the Markdown of a docs page, follows edits, and
/// forgets it when the page becomes a draft.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn docs_pages_have_their_markdown() {
    if !prerequisites() {
        return;
    }
    let dir = project(&[
        (
            "src/pages/index.tsx",
            "export default function Home() { return <p>home</p>; }\n",
        ),
        (
            "src/content/docs/a.md",
            "---\ntitle: Alpha\norder: 1\n---\n\nalpha v1\n",
        ),
    ]);
    let dev = Dev::start_with(dir.path(), |o| {
        o.config.plugins = vec![krate_config::PluginConfig {
            name: "docs".into(),
            ..Default::default()
        }];
    })
    .await;
    let r = dev.get("/docs/a/index.md").await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (200, "---\ntitle: \"Alpha\"\n---\n\nalpha v1\n")
    );
    assert_eq!(
        r.header("content-type"),
        Some("text/markdown; charset=utf-8")
    );
    let edit = |text: &str| write(&dev.root, "src/content/docs/a.md", text);
    edit("---\ntitle: Alpha\n---\n\nalpha v2\n");
    let shows = |status: u16, text: &'static str| {
        let dev = &dev;
        eventually(WAIT, async move || {
            let r = dev.get("/docs/a/index.md").await;
            r.status == status && r.body.contains(text)
        })
    };
    assert!(shows(200, "alpha v2").await, "an edit");
    edit("---\ntitle: Alpha\ndraft: true\n---\n\nalpha v2\n");
    assert!(shows(404, "").await, "a draft");
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn go_api_routes_run_in_a_go_host() {
    if !prerequisites() {
        return;
    }
    if std::process::Command::new("go")
        .arg("version")
        .output()
        .is_err()
    {
        if std::env::var("KRATE_REQUIRE_E2E").is_ok_and(|v| v == "1") {
            panic!("KRATE_REQUIRE_E2E=1: go is missing");
        }
        eprintln!("skipped: go is not installed");
        return;
    }
    let route = |msg: &str| {
        format!(
            "package api\n\nimport (\n\t\"net/http\"\n\n\t\"github.com/kratejs/krate/packages/compiler/goext/runtime\"\n)\n\nfunc GET(w http.ResponseWriter, r *http.Request) {{\n\truntime.WriteJSON(w, 200, map[string]string{{\"msg\": \"{msg}\"}})\n}}\n"
        )
    };
    let dir = project(&[
        (
            "src/pages/index.tsx",
            "export default function Home() { return <main><h1>home</h1></main>; }\n",
        ),
        ("src/api/hello.go", &route("v1")),
        (
            "src/api/users/[id].go",
            "package api\n\nimport \"net/http\"\n\nfunc Handler(w http.ResponseWriter, r *http.Request) {\n\tw.Write([]byte(r.Method + \" \" + r.PathValue(\"id\")))\n}\n",
        ),
    ]);
    let dev = Dev::start(dir.path(), false).await;
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dev.root.join(".krate/goapi-routes.json")).unwrap())
            .unwrap();
    assert_eq!(
        manifest["routes"],
        serde_json::json!([
            { "method": "GET", "path": "/api/hello" },
            { "method": "", "path": "/api/users/{id}" },
        ])
    );
    let r = get(dev.addr, "/api/hello", &[]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body.trim(), r#"{"msg":"v1"}"#);
    let r = post(dev.addr, "/api/users/42", &[], "").await;
    assert_eq!(r.body, "POST 42");
    // A method the Go route does not define: 405 with Allow, as Go.
    let r = post(dev.addr, "/api/hello", &[], "").await;
    assert_eq!(r.status, 405);
    assert_eq!(r.header("allow"), Some("GET, HEAD, OPTIONS"));
    // An edit compiles the host again and restarts it in place.
    write(&dev.root, "src/api/hello.go", &route("v2"));
    assert!(
        eventually(LONG, async || {
            try_get(dev.addr, "/api/hello").await.body.contains("v2")
        })
        .await
    );
    // A compile error is reported, and the last good host keeps serving.
    write(
        &dev.root,
        "src/api/hello.go",
        "package api\n\nfunc GET( {\n",
    );
    assert!(
        eventually(LONG, async || {
            dev.state().await["serverErrors"]
                .as_array()
                .is_some_and(|e| !e.is_empty())
        })
        .await
    );
    assert!(try_get(dev.addr, "/api/hello").await.body.contains("v2"));
    // The overlay restarts the Go host.
    let r = post(
        dev.addr,
        "/__krate/dev/action",
        &[("content-type", "application/json")],
        r#"{"action":"restart-sidecar","target":"go"}"#,
    )
    .await;
    assert_eq!(r.status, 202, "{}", r.body);
    assert!(
        eventually(WAIT, async || {
            get(dev.addr, "/api/users/7", &[]).await.body == "GET 7"
        })
        .await
    );
    dev.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rust_api_routes_compile_beside_the_server() {
    if !prerequisites() {
        return;
    }
    if let Err(e) = krate_build::rustapi::cargo_version(std::path::Path::new(".")) {
        if std::env::var("KRATE_REQUIRE_E2E").is_ok_and(|v| v == "1") {
            panic!("KRATE_REQUIRE_E2E=1: {e}");
        }
        eprintln!("skipped: {e}");
        return;
    }
    let route = |msg: &str| {
        format!(
            "use krate::prelude::*;\n\npub async fn GET() -> Json<serde_json::Value> {{\n    Json(json!({{ \"msg\": \"{msg}\" }}))\n}}\n"
        )
    };
    let dir = project(&[
        (
            "src/pages/index.tsx",
            "export default function Home() { return <main><h1>home</h1></main>; }\n",
        ),
        (
            "src/api/old.ts",
            "export function GET() { return new Response('js'); }\n",
        ),
    ]);
    let dev = Dev::start(dir.path(), false).await;
    let missing = get(dev.addr, "/api/hello", &[]).await;
    assert_eq!(missing.status, 404);
    // The first Rust route: compiled and served without a restart. Pages
    // answer meanwhile, and requests for the route wait for it.
    write(&dev.root, "src/api/hello.rs", &route("v1"));
    assert!(
        eventually(WAIT, async || {
            dev.get("/__krate/dev/routes")
                .await
                .body
                .contains("/api/hello")
        })
        .await
    );
    assert!(dev.get("/").await.body.contains("<h1>home</h1>"));
    let r = get(dev.addr, "/api/hello", &[]).await;
    assert_eq!((r.status, r.body.as_str()), (200, r#"{"msg":"v1"}"#));
    assert_eq!(get(dev.addr, "/api/old", &[]).await.body, "js");
    let r = post(dev.addr, "/api/hello", &[], "").await;
    assert_eq!(r.status, 405);
    assert_eq!(r.header("allow"), Some("GET, HEAD, OPTIONS"));

    let text = |path: &'static str| {
        let addr = dev.addr;
        async move { get(addr, path, &[]).await.body }
    };
    // Two edits at once: the last one is served.
    write(&dev.root, "src/api/hello.rs", &route("v2"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    write(&dev.root, "src/api/hello.rs", &route("v3"));
    assert!(eventually(LONG, async || { text("/api/hello").await.contains("v3") }).await);

    // A compile error names the file and line, and v3 keeps serving. A route
    // that never compiled answers with the error.
    write(
        &dev.root,
        "src/api/hello.rs",
        "pub async fn GET() -> &'static str {\n    let n: u32 = \"x\";\n    \"v4\"\n}\n",
    );
    write(
        &dev.root,
        "src/api/users/[id].rs",
        "pub async fn ANY(r: krate::Request) -> krate::Result<String> {\n    Ok(format!(\"{} {}\", r.method(), r.param::<u32>(\"id\")?))\n}\n",
    );
    assert!(
        eventually(LONG, async || {
            dev.state().await["serverErrors"]
                .to_string()
                .contains("mismatched types")
        })
        .await
    );
    let errors = dev.state().await["serverErrors"].clone();
    assert_eq!(errors[0]["source"], "Rust API");
    let detail = errors[0]["detail"].as_str().unwrap().replace('\\', "/");
    assert!(
        detail.contains("src/api/hello.rs:2:18: mismatched types"),
        "{detail}"
    );
    assert!(text("/api/hello").await.contains("v3"));
    let r = get(dev.addr, "/api/users/7", &[]).await;
    assert_eq!(r.status, 500, "{}", r.body);
    assert!(r.body.contains("mismatched types"), "{}", r.body);

    // The next save recovers.
    write(&dev.root, "src/api/hello.rs", &route("v5"));
    assert!(eventually(LONG, async || { text("/api/hello").await.contains("v5") }).await);
    assert_eq!(
        dev.state().await["serverErrors"].as_array().map(Vec::len),
        Some(0)
    );
    assert_eq!(post(dev.addr, "/api/users/7", &[], "").await.body, "POST 7");
    let r = get(dev.addr, "/api/users/x", &[]).await;
    assert_eq!(r.status, 400, "{}", r.body);

    // A file a route includes counts as its source.
    write(&dev.root, "notes/note.txt", "one");
    write(
        &dev.root,
        "src/api/note.rs",
        "pub fn GET() -> &'static str { include_str!(\"../../notes/note.txt\") }\n",
    );
    assert!(eventually(LONG, async || { text("/api/note").await == "one" }).await);
    write(&dev.root, "notes/note.txt", "two");
    assert!(eventually(LONG, async || { text("/api/note").await == "two" }).await);

    let r = post(
        dev.addr,
        "/__krate/dev/action",
        &[("content-type", "application/json")],
        r#"{"action":"restart-sidecar","target":"rust"}"#,
    )
    .await;
    assert_eq!(r.status, 202, "{}", r.body);
    assert_eq!(text("/api/users/8").await, "GET 8");

    // A host that exits is back by itself. The log has a line for each event.
    write(
        &dev.root,
        "src/api/exit.rs",
        "pub fn GET() -> &'static str {\n    if true { std::process::exit(3) }\n    \"\"\n}\n",
    );
    assert!(
        eventually(LONG, async || {
            get(dev.addr, "/api/exit", &[]).await.status != 404
        })
        .await
    );
    let log = async || {
        let logs = dev.get("/__krate/dev/logs?since=0").await.body;
        let logs: serde_json::Value = serde_json::from_str(&logs).unwrap();
        let lines = logs["lines"].as_array().unwrap().iter();
        let lines: Vec<String> = lines
            .map(|l| l["text"].as_str().unwrap().replace('\\', "/"))
            .collect();
        lines.join("\n")
    };
    assert!(
        eventually(WAIT, async || {
            log().await.contains("Rust API host restarted\n")
                || log().await.ends_with("Rust API host restarted")
        })
        .await,
        "{}",
        log().await
    );
    assert_eq!(text("/api/users/9").await, "GET 9");
    let log = log().await;
    for line in [
        "Compiling the Rust API routes",
        "* Rust API host started (1 routes, ",
        "Rust API Compilation Error",
        "src/api/hello.rs:2:18",
        "* Rust API host restarted from the overlay",
        "[krate] the Rust API host exited (exit",
    ] {
        assert!(log.contains(line), "no {line:?} in {log}");
    }

    // Two files for one route are refused; removing every route stops the
    // host.
    write(&dev.root, "src/api/note/index.rs", "pub fn GET() {}\n");
    assert!(
        eventually(LONG, async || {
            dev.state().await["serverErrors"]
                .to_string()
                .contains("both serve /api/note")
        })
        .await
    );
    for f in [
        "exit.rs",
        "hello.rs",
        "note.rs",
        "note/index.rs",
        "users/[id].rs",
    ] {
        std::fs::remove_file(dev.root.join("src/api").join(f)).unwrap();
    }
    assert!(
        eventually(LONG, async || {
            get(dev.addr, "/api/hello", &[]).await.status == 404
        })
        .await
    );
    assert!(
        !dev.task.as_ref().unwrap().is_finished(),
        "the server restarted"
    );
    dev.stop().await;
}

/// What the platform smoke test (scripts/rust-site-smoke.mjs) found: code
/// outside the project is watched, a deleted page is gone, robots.ts is
/// served, and server code gets .env values and any letter in a path.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workspace_code_removed_pages_env_files_and_any_letter() {
    if !prerequisites() {
        return;
    }
    let top = tempfile::tempdir().unwrap();
    let inner = project(&[]);
    let root = top.path().join("Jos\u{e9} 100%/app");
    std::fs::create_dir_all(root.parent().unwrap()).unwrap();
    std::fs::rename(inner.path(), &root).unwrap();
    for (rel, text) in [
        ("../shared/name.ts", "export const name = 'first';\n"),
        (".env", "SMOKE_SECRET=from-file\n"),
        (
            "src/pages/index.tsx",
            "import { name } from '../../../shared/name';\nexport default function Home() { return <h1>{name}</h1>; }\n",
        ),
        (
            "src/pages/old.tsx",
            "export default function Old() { return <h1>old page</h1>; }\n",
        ),
        (
            "src/pages/robots.ts",
            "export default function robots() { return { rules: { userAgent: '*', allow: '/ok' } }; }\n",
        ),
        (
            "src/api/items/[id].ts",
            "export async function GET(_r: Request, { params }: any) { const { id } = await params; return Response.json({ id, secret: process.env.SMOKE_SECRET }); }\n",
        ),
    ] {
        write(&root, rel, text);
    }
    let dev = Dev::start(&root, false).await;
    let r = dev.get("/api/items/%C3%A9%20%25").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("\"id\":\"\u{e9} %\""), "{}", r.body);
    assert!(r.body.contains("from-file"), "{}", r.body);
    let r = dev.get("/robots.txt").await;
    assert!(r.body.contains("Allow: /ok"), "{} {}", r.status, r.body);

    assert!(dev.get("/").await.body.contains("first"));
    write(
        &root,
        "../shared/name.ts",
        "export const name = 'second';\n",
    );
    assert!(
        eventually(WAIT, async || {
            dev.get("/").await.body.contains("second")
        })
        .await,
        "an edit outside the project reaches the page"
    );
    assert!(dev.get("/old/").await.body.contains("old page"));
    std::fs::remove_file(root.join("src/pages/old.tsx")).unwrap();
    assert!(
        eventually(WAIT, async || { dev.get("/old/").await.status == 404 }).await,
        "a deleted page is gone"
    );
    dev.stop().await;
}

/// A server component that calls a `"use server"` function runs it in the
/// render, and an edit of that file changes the page.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_page_calls_an_action_and_follows_its_edits() {
    if !prerequisites() {
        return;
    }
    let list = |n: &str| {
        format!("\"use server\";\nexport async function list() {{ return ['{n}', 'two']; }}\n")
    };
    let page = "import { list } from '../actions/notes';\nEXPORT\nexport default async function Notes() { return <main>{(await list()).join('-')}</main>; }\n";
    let fixed = page.replace("EXPORT", "export const dynamic = 'force-static';");
    let notes = list("one");
    let dir = project(&[
        ("src/actions/notes.ts", notes.as_str()),
        ("src/pages/index.tsx", &page.replace("EXPORT", "")),
        ("src/pages/fixed.tsx", &fixed),
    ]);
    let dev = Dev::start(dir.path(), false).await;
    for at in ["/", "/fixed/"] {
        let r = dev.get(at).await;
        assert!(r.body.contains("one-two"), "{at}: {}", r.body);
    }
    write(&dev.root, "src/actions/notes.ts", &list("new"));
    for at in ["/", "/fixed/"] {
        assert!(
            eventually(WAIT, async || {
                dev.get(at).await.body.contains("new-two")
            })
            .await,
            "{at}: {}",
            dev.get(at).await.body
        );
    }
    assert!(matches!(dev.stop().await, krate_dev::Exit::Stopped));
}

/// The files behind `?raw` and `?url` imports are inputs of the page.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn edits_of_raw_and_url_imports_rebuild_the_page() {
    if !prerequisites() {
        return;
    }
    let dir = project(&[
        (
            "src/pages/index.tsx",
            "import { note, url } from '../lib/data';\nexport default function Home() { return <main onClick={() => console.log(note)}>{note}<a href={url}>file</a></main>; }\n",
        ),
        (
            "src/lib/data.ts",
            "import note from './note.txt?raw';\nimport url from './doc.md?url';\nexport { note, url };\n",
        ),
        ("src/lib/note.txt", "note-v1"),
        ("src/lib/doc.md", "doc-v1"),
    ]);
    let dev = Dev::start(dir.path(), false).await;
    let first = dev.get("/").await;
    assert!(first.body.contains("note-v1"), "{}", first.body);
    let url_of = |body: &str| {
        let at = body.find("/assets/doc-").expect("the URL");
        body[at..at + body[at..].find('"').unwrap()].to_owned()
    };
    let url = url_of(&first.body);
    assert_eq!(dev.get(&url).await.body, "doc-v1");
    let _tab = Stream::open(dev.addr, "/", &first.revision()).await;
    std::fs::write(dir.path().join("src/lib/note.txt"), "note-v2").unwrap();
    assert!(
        eventually(WAIT, async || {
            dev.get("/").await.body.contains("note-v2")
        })
        .await
    );
    std::fs::write(dir.path().join("src/lib/doc.md"), "doc-v2").unwrap();
    assert!(
        eventually(WAIT, async || {
            let now = url_of(&dev.get("/").await.body);
            now != url && dev.get(&now).await.body == "doc-v2"
        })
        .await
    );
}

/// An edit of the config that lands after the server read it and before it
/// watches is checked as a later one is: a broken one does not restart it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_broken_config_from_the_start_is_not_loaded() {
    if !prerequisites() {
        return;
    }
    let dir = site();
    let root = dir.path().to_path_buf();
    let dev = Dev::start_with(dir.path(), move |o| {
        // What it was is known by now.
        write(&root, "krate.config.ts", "export default {\n");
        o.check_config = Some(std::sync::Arc::new(|| Err("it does not load".into())));
    })
    .await;
    dev.settle().await;
    assert_eq!(dev.logged("the previous settings stay").await, 1);
    assert!(dev.get("/").await.body.contains("shared-v1"));
    // Undone: nothing to restart for.
    std::fs::remove_file(dev.root.join("krate.config.ts")).unwrap();
    assert!(
        eventually(WAIT, async || dev
            .logged("krate.config.ts loads again")
            .await
            == 1)
        .await
    );
    assert!(matches!(dev.stop().await, krate_dev::Exit::Stopped));
}
