//! Community plugin serve hooks (Go's wirePluginServeHandlers and
//! servehooks_test.go): ServeRequest answers or rewrites a request before
//! the site sees it, ServeResponse rewrites complete responses, and a
//! streamed response passes through untouched.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::*;
use hyper::StatusCode;
use krate_serve::{BuiltSite, ServeOptions, Server};

const PLUGIN: &str = r#"export default function () {
  return {
    name: 'serve-fixture',
    hooks: {
      ServeRequest(ctx) {
        if (ctx.path === '/__krate/veto') {
          return { action: 'respond', status: 418, headers: { 'X-Plugin': 'veto' }, body: 'vetoed ' + (ctx.headers['X-Test'] || '') };
        }
        if (ctx.path === '/old/') return { action: 'rewrite', newURL: '/about/' };
        return { action: 'continue' };
      },
      ServeResponse(ctx) {
        if (!String(ctx.headers['Content-Type'] || '').startsWith('text/html')) return { action: 'continue' };
        return { headers: Object.assign({}, ctx.headers, { 'X-Js-Plugin': '1' }), body: ctx.body + '\n<!-- served-by-js-plugin -->' };
      },
    },
  };
}
"#;

fn project(root: &Path) {
    write(
        root,
        "package.json",
        r#"{"name":"serve-hooks","private":true,"type":"module"}"#,
    );
    write(
        root,
        "src/pages/about.tsx",
        "export default function About() { return <main><h1>About</h1></main>; }\n",
    );
    write(
        root,
        "src/components/Slow.runtime.tsx",
        "export default async function Slow() {\n  await new Promise((r) => setTimeout(r, 50));\n  return <p id=\"slow\">slow done</p>;\n}\n",
    );
    write(
        root,
        "src/pages/stream.tsx",
        "// @server\nimport { Suspense } from '@krate/runtime';\nimport Slow from '../components/Slow.runtime';\nexport default function Stream() {\n  return <main><Suspense fallback={<p>wait</p>}><Slow /></Suspense></main>;\n}\n",
    );
    write(root, "plugins/serve.js", PLUGIN);
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_serve_hooks_answer_rewrite_and_rewrite_responses() {
    if !prerequisites() {
        return;
    }
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("krate-serve-hooks");
    let _ = std::fs::remove_dir_all(&root);
    project(&root);
    let dst = root.join("node_modules/@krate/runtime");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    krate_diag::paths::link_dir(repo().join("packages/runtime"), &dst).unwrap();
    let mut cfg = config(&root);
    cfg.plugins = vec![krate_config::PluginConfig {
        name: "serve-fixture".into(),
        module: "./plugins/serve.js".into(),
        ..Default::default()
    }];
    let report = krate_build::Builder::for_project(&root, cfg.clone())
        .build(&krate_build::BuildOptions::default())
        .unwrap_or_else(|f| panic!("build failed: {:?}", f.diagnostics));
    assert!(report.succeeded(), "{:?}", report.diagnostics);

    let hooks = krate_dev::plugin_serve_hooks(&root, &cfg)
        .unwrap()
        .expect("the plugin has serve hooks");
    let site = Arc::new(BuiltSite::open(&root.join("dist")).unwrap());
    let server = Server::bind(
        ServeOptions {
            root: root.clone(),
            config: cfg,
            host: "127.0.0.1".into(),
            port: 0,
            log_requests: false,
            dev: false,
            hooks: Some(hooks),
            image_renderer: None,
            env_mode: None,
        },
        site,
    )
    .await
    .unwrap();
    let base = format!("http://{}", server.local_addr());
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(server.run(async {
        let _ = rx.await;
    }));

    // ServeRequest responds.
    let r = get(&format!("{base}/__krate/veto"), &[("x-test", "yes")]).await;
    assert_eq!(r.status, StatusCode::IM_A_TEAPOT);
    assert_eq!(r.header("x-plugin"), "veto");
    assert_eq!(r.text(), "vetoed yes");

    // ServeResponse rewrites a complete page (and its length).
    let r = get(&format!("{base}/about/"), &[]).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.text().ends_with("\n<!-- served-by-js-plugin -->"),
        "{}",
        r.text()
    );
    assert_eq!(r.header("x-js-plugin"), "1");
    assert_eq!(r.header("content-length"), r.body.len().to_string());

    // ServeRequest rewrites the path; the response hook still runs.
    let r = get(&format!("{base}/old/"), &[]).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.text().contains("<h1>About</h1>"), "{}", r.text());
    assert!(r.text().ends_with("<!-- served-by-js-plugin -->"));

    // A streamed page passes through untouched.
    let r = get(&format!("{base}/stream/"), &[]).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.text().contains("slow done"), "{}", r.text());
    assert!(!r.text().contains("served-by-js-plugin"), "{}", r.text());

    let _ = tx.send(());
    task.await.unwrap().unwrap();
}
