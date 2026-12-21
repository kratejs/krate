//! examples/ built with the Rust pipeline, hydrated in Chromium.
//!
//! Opt-in like the other browser tests (`KRATE_BROWSER=chromium`, under the
//! shared browser lock). A copy of examples/ (its node_modules linked) is
//! built; pages that cannot build in this stage are reported by the build
//! and must be the ones listed below. Every page is loaded with
//! scripts/smoke.mjs: hydration must create, remove or change no element
//! and raise no error, and a few pages are driven (a counter, a class
//! component, Radix islands). Pages that do not hydrate cleanly yet are
//! listed with a reason in tests/fixtures/examples_divergences.json; the
//! test fails on an unlisted one and on a listed page that now passes.

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use common::*;

/// Pages the build leaves out, with why.
const NOT_BUILT: &[(&str, &str)] = &[
    ("src/pages/blog-index.tsx", ""), // krate/content (Stage 8): could not resolve
    ("src/pages/go-component.tsx", "KR8010"), // Go components were removed
    ("src/pages/server-runtime-demo.tsx", "KR8010"),
];

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        let name = e.file_name();
        if name == "node_modules" || name == "dist" || name == ".krate" {
            continue;
        }
        if p.is_dir() {
            copy_dir(&p, &to.join(&name));
        } else {
            std::fs::copy(&p, to.join(&name)).unwrap();
        }
    }
}

#[test]
fn examples_hydrate_in_chromium() {
    let Some(browser) = std::env::var("KRATE_BROWSER")
        .ok()
        .map(|b| b.trim().to_lowercase())
        .filter(|b| !b.is_empty())
    else {
        eprintln!("skipped: set KRATE_BROWSER=chromium");
        return;
    };
    let examples = repo().join("examples");
    if !runtime_built() || !examples.join("node_modules").is_dir() {
        panic!("the runtime or examples/node_modules is missing");
    }
    let root = project("examples");
    copy_dir(&examples, &root);
    #[cfg(unix)]
    std::os::unix::fs::symlink(examples.join("node_modules"), root.join("node_modules"))
        .expect("link node_modules");
    let builder = {
        let opts = krate_config::LoadOptions {
            command: "build".into(),
            mode: "production".into(),
            ..Default::default()
        };
        let (cfg, _) = krate_config::load_with(&root.to_string_lossy(), &opts);
        let cfg = cfg.expect("examples config");
        let mut app = krate_bundler::AppConfig::for_project(&root, runtime_dist());
        app.pages_dir = root.join("src/pages");
        app.out_dir = root.join("dist");
        app.resolver = krate_frontend::Resolver::from_config(&cfg);
        app
    };
    let out = build(&builder).unwrap_or_else(|e| panic!("{e:#?}"));
    // The pages left out are the expected ones.
    let mut left_out: Vec<(String, String)> = out
        .diagnostics
        .iter()
        .filter(|d| !d.is_warning())
        .map(|d| {
            let rel = Path::new(&d.file)
                .strip_prefix(&root)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| d.file.clone());
            (rel, d.code.as_str().to_owned())
        })
        .collect();
    left_out.sort();
    left_out.dedup();
    let want: Vec<(String, String)> = NOT_BUILT
        .iter()
        .map(|(f, c)| ((*f).to_owned(), (*c).to_owned()))
        .collect();
    assert_eq!(left_out, want, "pages left out of the build");

    let steps: BTreeMap<&str, serde_json::Value> = [
        (
            "/",
            serde_json::json!([
                { "text": ".counter .count", "is": "0" },
                { "click": ".counter button" },
                { "text": ".counter .count", "is": "1" },
                { "count": ".counter button[hidden]", "is": 0 },
                { "click": ".tab-buttons label:nth-child(2)" },
                { "eval": "document.querySelector('.tab-content').innerText.trim()", "is": "Content for Tab 2" }
            ]),
        ),
        (
            "/react-suspense/",
            serde_json::json!([
                {"text":"[data-testid=use-content]","is":"Hello from use()"},
                {"text":"[data-testid=sibling-slow]","is":"slow"},
                {"text":"[data-testid=inner-content]","is":"nested content"},
                {"click":"[data-testid=lazy-panel]"},
                {"text":"[data-testid=lazy-panel]","is":"Lazy panel: 1"}
            ]),
        ),
        (
            "/edge-cases/",
            serde_json::json!([
                {"text":".api-method","is":"GET"},
                {"text":".api-message","is":"Hello from your custom krate API route!"}
            ]),
        ),
        (
            "/decorators/",
            serde_json::json!([
                {"text":"#dec-js","is":"FROM JS"},
                {"text":"#dec-ts","is":"one-ts two-ts"},
                {"text":"#dec-other","is":"three-other"},
                {"click":"#dec-button"},{"text":"#dec-button","is":"1"}
            ]),
        ),
        (
            "/csssignals/",
            serde_json::json!([
                {"click":"label:has-text('Toggle panel')"},
                {"eval":"document.querySelector('.sig-row').innerText.includes('Toggle is on')", "is":true},
                {"click":"label:has-text('Open settings')"},
                {"wait":"label:has-text('Notifications')"},
                {"click":"label:has-text('Notifications')"},
                {"wait":"label:has-text('Sound')"}
            ]),
        ),
        (
            "/react-class/",
            serde_json::json!([
                { "caught": "no data at build time", "boundary": "ErrorBoundary" },
                // Server HTML redacts the exception. The browser's retry
                // still reports the actual local exception to componentDidCatch.
                { "contains": "[data-testid=fallback-build]", "has": "Server render failed" },
                { "contains": "[data-testid=class-log]", "has": "caught build: no data at build time" },
                { "text": "[data-testid=count]", "is": "n=1 doubled=2" },
                { "click": "[data-testid=inc]" },
                { "text": "[data-testid=count]", "is": "n=2 doubled=4" }
            ]),
        ),
        (
            "/shadcn-radix/",
            serde_json::json!([
                { "count": "krate-island[data-ssr]", "is": 5 },
                { "click": "#sx-dialog" },
                { "wait": "[role=dialog]" },
                { "contains": "[role=dialog]", "has": "Dialog body" },
                { "count": "[data-krate-island-error]", "is": 0 }
            ]),
        ),
    ]
    .into_iter()
    .collect();
    let pages: Vec<serde_json::Value> = out
        .pages
        .iter()
        .map(|p| {
            let path = if p.html_file == "404.html" {
                "/404.html".to_owned()
            } else {
                p.route.clone()
            };
            let s = steps.get(p.route.as_str()).cloned().unwrap_or_default();
            serde_json::json!({ "path": path, "steps": s, "captureMount": matches!(path.as_str(), "/edge-cases/" | "/react-suspense/") })
        })
        .collect();
    // The standalone bundler does not publish the static assets.
    copy_dir(&root.join("public"), &builder.out_dir);
    let dir = root.join(".smoke");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plan.json"),
        serde_json::json!({ "root": builder.out_dir, "browser": browser, "pages": pages, "api": {"/api/hello":root.join("src/api/hello.ts")} })
            .to_string(),
    )
    .unwrap();
    let status = Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/smoke.mjs"))
        .arg(dir.join("plan.json"))
        .arg(dir.join("out.json"))
        .status()
        .expect("node");
    assert!(status.success(), "smoke.mjs failed");
    let results: BTreeMap<String, serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(dir.join("out.json")).unwrap()).unwrap();
    let listed: BTreeMap<String, Expected> = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/examples_divergences.json"),
        )
        .unwrap(),
    )
    .unwrap();
    verify(&pages, &results, &listed);
}

fn verify(
    pages: &[serde_json::Value],
    results: &BTreeMap<String, serde_json::Value>,
    listed: &BTreeMap<String, Expected>,
) {
    let mut routes: Vec<_> = pages.iter().map(|p| p["path"].as_str().unwrap()).collect();
    routes.sort();
    assert_eq!(
        routes,
        listed.keys().map(String::as_str).collect::<Vec<_>>(),
        "built routes"
    );
    assert_eq!(
        routes,
        results.keys().map(String::as_str).collect::<Vec<_>>(),
        "tested routes"
    );
    let mut problems = Vec::new();
    let mut clean = 0;
    for (path, r) in results {
        let mut issues = Vec::new();
        let mut random_ids = BTreeMap::new();
        // Passive effects append these rows after hydration. Check the
        // complete ordered log, including the ref observed by the effect.
        let expected_log = match path.as_str() {
            "/react-branches/" => Some(serde_json::json!(["log: mount new ref"])),
            "/react-keys/" => Some(serde_json::json!([
                "log: mount 1",
                "log: mount 2",
                "log: mount 3"
            ])),
            _ => None,
        };
        if let Some(expected) = &expected_log {
            assert_eq!(&r["created"], expected, "{path}");
        }
        for key in ["errors", "failures", "created", "removed", "attrs"] {
            if key == "created" && expected_log.is_some() {
                continue;
            }
            for v in r[key].as_array().into_iter().flatten() {
                let s = v.as_str().unwrap_or_default();
                let mut signature = if key == "errors" {
                    s.lines().next().unwrap_or_default()
                } else {
                    s
                }
                .to_owned();
                if key == "attrs"
                    && let Some((prefix, id)) = s.rsplit_once('-')
                    && matches!(
                        prefix,
                        "<span> id: null -> krate-tooltip"
                            | "<span> id: null -> krate-hover-card"
                            | "<span> aria-describedby: null -> krate-tooltip"
                            | "<span> aria-describedby: null -> krate-hover-card"
                    )
                    && id.len() == 6
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                {
                    let kind = prefix.split_once("krate-").unwrap().1;
                    assert_eq!(
                        *random_ids.entry(kind).or_insert(id),
                        id,
                        "{path} {kind} reference"
                    );
                    signature = format!("{prefix}-<id>");
                }
                issues.push(format!("{key}: {signature}"));
            }
        }
        let expected = &listed[path].issues;
        if &issues != expected {
            problems.push(format!("{path}: expected {expected:?}, got {issues:?}"));
        } else if issues.is_empty() {
            clean += 1;
        }
    }
    eprintln!(
        "examples: {} pages built, {clean} hydrate cleanly, {} listed",
        results.len(),
        listed.values().filter(|v| !v.issues.is_empty()).count()
    );
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[derive(serde::Deserialize)]
struct Expected {
    #[serde(default)]
    issues: Vec<String>,
}

#[test]
#[should_panic(expected = "unexpected error")]
fn listed_changes_cannot_hide_new_errors() {
    let pages = [serde_json::json!({"path":"/demo/"})];
    let results = BTreeMap::from([(
        "/demo/".into(),
        serde_json::json!({"created":["<p>"],"errors":["unexpected error"]}),
    )]);
    let listed = BTreeMap::from([(
        "/demo/".into(),
        Expected {
            issues: vec!["created: <p>".into()],
        },
    )]);
    verify(&pages, &results, &listed);
}

#[test]
#[should_panic(expected = "built routes")]
fn missing_clean_route_is_a_failure() {
    let listed = BTreeMap::from([("/demo/".into(), Expected { issues: vec![] })]);
    verify(&[], &BTreeMap::new(), &listed);
}
