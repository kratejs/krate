//! Go's deploy tests (deploy_test.go, deploy_targets_test.go,
//! route_rules_test.go, immutable_test.go) against the Rust adapters.

use super::*;
use krate_config::{Redirect, Rewrite, RouteCondition};

fn test_config(root: &Path) -> Config {
    let mut cfg = Config::default_for(root);
    cfg.redirects = vec![
        Redirect {
            source: "/old/".into(),
            destination: "/new/".into(),
            permanent: true,
            ..Default::default()
        },
        Redirect {
            source: "/temp".into(),
            destination: "/x".into(),
            ..Default::default()
        },
    ];
    cfg.rewrites = vec![Rewrite {
        source: "/app/*".into(),
        destination: "/app.html".into(),
        ..Default::default()
    }];
    cfg
}

#[test]
fn netlify_redirects() {
    let d = tempfile::tempdir().unwrap();
    let files = emit("netlify", &test_config(d.path()), d.path(), d.path(), false).unwrap();
    assert_eq!(files.len(), 1);
    let got = std::fs::read_to_string(d.path().join("_redirects")).unwrap();
    for want in [
        "/old/\t/new/\t301",
        "/temp\t/x\t302",
        "/app/*\t/app.html\t200",
    ] {
        assert!(got.contains(want), "{got}");
    }
}

fn vercel_doc(cfg: &Config, d: &Path) -> serde_json::Value {
    emit("vercel", cfg, d, d, false).unwrap();
    serde_json::from_str(&std::fs::read_to_string(d.join("vercel.json")).unwrap()).unwrap()
}

#[test]
fn vercel_trailing_slash_from_config() {
    for (mode, want) in [
        ("", serde_json::Value::Null),
        ("ignore", serde_json::Value::Null),
        ("always", true.into()),
        ("never", false.into()),
    ] {
        let d = tempfile::tempdir().unwrap();
        let mut cfg = Config::default_for(d.path());
        cfg.trailing_slash = mode.into();
        let doc = vercel_doc(&cfg, d.path());
        assert_eq!(
            doc.get("trailingSlash").cloned().unwrap_or_default(),
            want,
            "{mode}"
        );
    }
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::default_for(d.path());
    cfg.trailing_slash = "never".into();
    cfg.deploy.options = krate_config::gotype::GoMap(Some(
        [("trailingSlash".to_owned(), "true".to_owned())]
            .into_iter()
            .collect(),
    ));
    assert_eq!(vercel_doc(&cfg, d.path())["trailingSlash"], true);
}

#[test]
fn vercel_redirects_and_rewrites() {
    let d = tempfile::tempdir().unwrap();
    let doc = vercel_doc(&test_config(d.path()), d.path());
    assert_eq!(doc["redirects"].as_array().unwrap().len(), 2);
    assert_eq!(doc["redirects"][0]["permanent"], true);
    assert_eq!(doc["redirects"][1]["permanent"], false);
    assert_eq!(doc["rewrites"][0]["destination"], "/app.html");
    assert_eq!(doc["rewrites"][0]["source"], "/app/:path*");
    assert_eq!(doc["$schema"], VERCEL_SCHEMA);
}

#[test]
fn conditional_rules_are_skipped_on_netlify_and_kept_on_vercel() {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::default_for(d.path());
    cfg.redirects = vec![
        Redirect {
            source: "/a".into(),
            destination: "/b".into(),
            status_code: 307,
            has: vec![RouteCondition {
                type_: "query".into(),
                key: "x".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        Redirect {
            source: "/c".into(),
            destination: "/d".into(),
            status_code: 308,
            ..Default::default()
        },
    ];
    emit("netlify", &cfg, d.path(), d.path(), false).unwrap();
    let got = std::fs::read_to_string(d.path().join("_redirects")).unwrap();
    assert!(got.contains("# skipped /a: has/missing conditions need a server"));
    assert!(got.contains("/c\t/d\t308"));
    let doc = vercel_doc(&cfg, d.path());
    assert_eq!(doc["redirects"][0]["statusCode"], 307);
    assert_eq!(doc["redirects"][0]["has"][0]["key"], "x");
    assert!(doc["redirects"][0].get("permanent").is_none());
}

#[test]
fn translate_rules() {
    assert_eq!(
        translate_rule("/blog/:slug*", "/posts/:slug", false),
        ("/blog/*".into(), "/posts/:splat".into())
    );
    assert_eq!(
        translate_rule("/legacy/*", "/docs/:splat", true),
        ("/legacy/:path*".into(), "/docs/:path*".into())
    );
}

#[test]
fn server_features_block_static_targets() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("dist/.krate")).unwrap();
    std::fs::write(
        d.path().join("dist/.krate/manifest.json"),
        r#"{"pages":[],"apiRoutes":[{"route":"/api/x","file":".krate/server/r0.mjs"}],"middleware":null}"#,
    )
    .unwrap();
    let cfg = Config::default_for(d.path());
    let out = d.path().join("dist");
    // A static host cannot run them (netlify, vercel and cloudflare build
    // the portable server instead).
    let err = emit("gh-pages", &cfg, d.path(), &out, false).unwrap_err();
    assert!(err.contains("API routes"), "{err}");
    assert!(out.join(".krate").exists(), "nothing is removed on refusal");
    std::fs::write(out.join(".krate/publish.json"), "{}").unwrap();
    emit("netlify", &cfg, d.path(), &out, true).unwrap();
    assert!(
        !out.join(".krate/manifest.json").exists(),
        "--static-only drops server output"
    );
    assert!(
        out.join(".krate/publish.json").exists(),
        "the build marker stays"
    );
}

#[test]
fn dockerfile() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("dist")).unwrap();
    std::fs::write(d.path().join("pnpm-lock.yaml"), "").unwrap();
    let cfg = Config::default_for(d.path());
    let files = emit("docker", &cfg, d.path(), &d.path().join("dist"), false).unwrap();
    assert_eq!(files.len(), 2);
    let df = std::fs::read_to_string(d.path().join("Dockerfile")).unwrap();
    for want in [
        "FROM node:22-bookworm-slim AS build",
        "RUN corepack enable\n",
        "RUN pnpm install --frozen-lockfile",
        "COPY --chown=node:node package.json pnpm-lock.yaml ./",
        "pnpm prune --prod",
        "cp -a \"dist/.\" \"/tmp/runtime/dist/\"",
        "USER node",
        "HEALTHCHECK",
        "CMD [\"node\", \"node_modules/@krate/core/bin/krate.js\", \"start\"]",
    ] {
        assert!(df.contains(want), "missing {want}:\n{df}");
    }
    std::fs::write(d.path().join("Dockerfile"), "FROM scratch\n").unwrap();
    assert!(emit("docker", &cfg, d.path(), &d.path().join("dist"), false).is_err());
}

pub(super) fn write_rust_api(root: &Path) {
    let p = crate::rustapi::manifest_path(root, crate::rustapi::Profile::Release);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, r#"{"binary":"host-1","routes":[]}"#).unwrap();
}

#[test]
fn compiled_api_routes_need_a_server_and_their_toolchain() {
    let d = tempfile::tempdir().unwrap();
    let out = d.path().join("dist");
    std::fs::create_dir_all(out.join(".krate")).unwrap();
    std::fs::write(out.join(".krate/manifest.json"), r#"{"pages":[]}"#).unwrap();
    write_rust_api(d.path());
    let cfg = Config::default_for(d.path());
    // The output itself has no server features: it must not be published as
    // a static site that lacks its API.
    for target in ["gh-pages", "netlify", "node"] {
        let err = emit(target, &cfg, d.path(), &out, false).unwrap_err();
        assert!(err.contains("Rust API routes"), "{target}: {err}");
    }
    emit("docker", &cfg, d.path(), &out, false).unwrap();
    let df = std::fs::read_to_string(d.path().join("Dockerfile")).unwrap();
    assert!(df.contains("COPY --from=rust:1-slim-bookworm"), "{df}");
    assert!(df.contains("CARGO_HOME=/home/node/.cargo"));
    assert!(!df.contains("golang"));
    std::fs::write(crate::goapi::manifest_path(d.path()), "{}").unwrap();
    emit("docker", &cfg, d.path(), &out, false).unwrap();
    let df = std::fs::read_to_string(d.path().join("Dockerfile")).unwrap();
    assert!(df.contains("COPY --from=golang:1.26"), "{df}");
}

#[test]
fn trace_includes_in_the_dockerfile() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("dist")).unwrap();
    let mut cfg = Config::default_for(d.path());
    let json = r#"{"/api/*":["./content/**/*.md","../shared/x.json"]}"#;
    let parsed = krate_config::json::parse(json.as_bytes()).unwrap();
    let mut dec = krate_config::gotype::Dec::default();
    krate_config::gotype::GoType::decode(&mut cfg.output_file_tracing_includes, &parsed, &mut dec)
        .unwrap();
    emit("docker", &cfg, d.path(), &d.path().join("dist"), false).unwrap();
    let df = std::fs::read_to_string(d.path().join("Dockerfile")).unwrap();
    assert!(df.contains("RUN for p in content; do"), "{df}");
    assert!(df.contains("# glob \"../shared/x.json\""), "{df}");
}

#[test]
fn cloudflare_caps_header_rules() {
    let d = tempfile::tempdir().unwrap();
    let out = d.path();
    for i in 0..150 {
        let p = out.join(format!("x{i:03}/a-AbCdEf12.js"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x".repeat(i + 1)).unwrap();
        std::fs::write(out.join(format!("x{i:03}/plain.txt")), "x").unwrap();
    }
    // Not under /assets: not hashed by name, so no rules at all here.
    let cfg = Config::default_for(out);
    let a = immutable::rules(&cfg, out);
    assert!(a.rules.is_empty());
    let many = immutable::AutoHeaders {
        rules: (0..150)
            .map(|i| HeaderRule {
                source: format!("/x{i:03}/a-AbCdEf12.js"),
                ..Default::default()
            })
            .collect(),
        omitted: 0,
    };
    let capped = many.capped(out, 10, CLOUDFLARE_MAX_HEADER_RULES);
    assert_eq!(capped.rules.len(), 90);
    assert_eq!(capped.omitted, 60);
    assert_eq!(capped.rules[0].source, "/x149/a-AbCdEf12.js");
}

#[test]
fn static_hosts() {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::default_for(d.path());
    assert!(is_static_host("gh-pages", &cfg, false));
    for t in ["vercel", "netlify", "cloudflare"] {
        assert!(!is_static_host(t, &cfg, false));
        assert!(is_static_host(t, &cfg, true));
    }
    assert!(!is_static_host("node", &cfg, true));
    // The platform's function cannot take this project.
    cfg.compat.user_agent = true;
    assert!(is_static_host("netlify", &cfg, false));
    assert!(!is_static_host("docker", &cfg, false));
}
