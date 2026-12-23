//! examples/ built by the whole pipeline (content collections, Markdown
//! and MDX pages, the docs plugin, images, public files), hydrated in
//! Chromium.
//!
//! Opt-in like the other browser tests (`KRATE_BROWSER=chromium`, under the
//! shared browser lock). A copy of examples/ (its node_modules linked) is
//! built; the only pages left out are the two that import Go components,
//! which were removed. Every page is loaded with krate-bundler's
//! scripts/smoke.mjs: hydration must create, remove or change no element
//! and raise no error. Pages that do not hydrate cleanly are listed with a
//! reason in tests/fixtures/examples_divergences.json; the test fails on an
//! unlisted one and on a listed page that now passes. Pages whose effects
//! change attributes after hydration (`"effects": true`) are compared on
//! created and removed elements and errors only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use krate_build::{BuildOptions, Builder};

fn repo() -> PathBuf {
    krate_diag::paths::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// Pages the build leaves out, with the diagnostic code.
const NOT_BUILT: &[(&str, &str)] = &[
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

/// Browser checks beyond clean hydration, by route.
fn steps() -> BTreeMap<&'static str, serde_json::Value> {
    [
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
            "/shadcn-radix/",
            serde_json::json!([
                { "count": "krate-island[data-ssr]", "is": 5 },
                { "click": "#sx-dialog" },
                { "wait": "[role=dialog]" },
                { "contains": "[role=dialog]", "has": "Dialog body" },
                { "count": "[data-krate-island-error]", "is": 0 }
            ]),
        ),
        (
            "/blog-index/",
            serde_json::json!([
                { "text": ".blog-index li a", "is": "Hello, Collections" }
            ]),
        ),
        (
            "/blog/hello-collections/",
            serde_json::json!([
                { "text": ".blog-post h1", "is": "Hello, Collections" },
                { "contains": ".blog-post .body", "has": "Collections" }
            ]),
        ),
        (
            "/docs/configuration/",
            serde_json::json!([
                { "eval": "document.querySelectorAll('.md-content pre.chroma span.kr').length > 0", "is": true },
                { "eval": "document.querySelectorAll('.heading-anchor').length > 0", "is": true },
                { "count": ".krate-docs-search-kbd", "is": 1 }
            ]),
        ),
        (
            "/docs/components-demo/",
            serde_json::json!([
                { "eval": "document.querySelectorAll('.md-content .krate-code-block pre.chroma').length > 0", "is": true }
            ]),
        ),
        // A Sheet with no trigger opens and closes through openOverlay and
        // closeOverlay: its content's option has a radio. The page's
        // default-open dialog is modal (a click outside it only closes
        // it, as in Go), so it is closed first.
        (
            "/overlay-control/",
            serde_json::json!([
                { "eval": "document.querySelector('#imp [role=dialog]').checkVisibility()", "is": false },
                { "eval": "(document.querySelector('#default-open [data-ka=c]').click(), document.querySelector('#default-open [role=dialog]').checkVisibility())", "is": false },
                { "eval": "(document.querySelector('#imp-open').click(), document.querySelector('#imp [role=dialog]').checkVisibility())", "is": true },
                { "eval": "(document.querySelector('#imp-close').click(), document.querySelector('#imp [role=dialog]').checkVisibility())", "is": false }
            ]),
        ),
        (
            "/markdown-demo/",
            serde_json::json!([
                { "text": ".md-content h1", "is": "Markdown Plugin Demo" }
            ]),
        ),
    ]
    .into_iter()
    .collect()
}

#[test]
fn examples_build_and_hydrate_in_chromium() {
    let Some(browser) = std::env::var("KRATE_BROWSER")
        .ok()
        .map(|b| b.trim().to_lowercase())
        .filter(|b| !b.is_empty())
    else {
        eprintln!("skipped: set KRATE_BROWSER=chromium");
        return;
    };
    let examples = repo().join("examples");
    assert!(
        examples.join("node_modules").is_dir()
            && repo()
                .join("packages/runtime/dist/krate-features.json")
                .is_file(),
        "the runtime or examples/node_modules is missing"
    );
    // The copied go.mod resolves the local compiler via ../packages/compiler.
    let fixture = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = fixture.path().join("examples");
    krate_diag::paths::link_dir(repo().join("packages"), fixture.path().join("packages"))
        .expect("link workspace packages");
    copy_dir(&examples, &root);
    krate_diag::paths::link_dir(examples.join("node_modules"), root.join("node_modules"))
        .expect("link node_modules");
    let opts = krate_config::LoadOptions {
        command: "build".into(),
        mode: "production".into(),
        ..Default::default()
    };
    let (cfg, _) = krate_config::load_with(&root.to_string_lossy(), &opts);
    let cfg = cfg.expect("examples config");
    let report = Builder::for_project(&root, cfg)
        .build(&BuildOptions {
            keep_going: true,
            ..Default::default()
        })
        .unwrap_or_else(|f| panic!("{:#?}", f.diagnostics));
    let mut left_out: Vec<(String, String)> = report
        .diagnostics
        .iter()
        .filter(|d| !d.is_warning())
        .map(|d| {
            let rel = Path::new(&d.file)
                .strip_prefix(&root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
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
    assert_eq!(report.failed, NOT_BUILT.len(), "pages that failed");
    // Markdown, MDX, collection and docs pages are built.
    let built: Vec<&str> = report.routes.iter().map(|r| r.path.as_str()).collect();
    for p in [
        "/markdown/",
        "/markdown-demo/",
        "/testing/",
        "/blog-index/",
        "/blog/hello-collections/",
        "/docs/",
        "/docs/guides/advanced/",
    ] {
        assert!(built.contains(&p), "{p} not built: {built:?}");
    }

    // Islands given state and its setter (a controlled Switch, Checkbox
    // and Tooltip) are server-rendered with the initial state, as in Go:
    // their setters only run in event handlers and change callbacks.
    let demo = std::fs::read_to_string(root.join("dist/react-demo/index.html")).unwrap();
    for want in [
        r#"role="switch" aria-checked="true""#,
        r#"data-testid="live-checkbox""#,
        ">Hover me</button>",
    ] {
        assert!(demo.contains(want), "{want} not in the server HTML");
    }

    let steps = steps();
    let pages: Vec<serde_json::Value> = report
        .routes
        .iter()
        .filter(|r| !r.template)
        .map(|r| {
            let path = if r.html_file == "404.html" {
                "/404.html".to_owned()
            } else {
                r.path.clone()
            };
            let s = steps.get(path.as_str()).cloned().unwrap_or_default();
            serde_json::json!({ "path": path, "steps": s, "captureMount": matches!(path.as_str(), "/edge-cases/" | "/react-suspense/") })
        })
        .collect();
    let dir = root.join(".smoke");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plan.json"),
        serde_json::json!({ "root": root.join("dist"), "browser": browser, "pages": pages, "api": {"/api/hello":root.join("src/api/hello.ts")} })
            .to_string(),
    )
    .unwrap();
    let status = Command::new("node")
        .arg(repo().join("crates/krate-bundler/scripts/smoke.mjs"))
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
        if listed[path].effects {
            issues.retain(|i| !i.starts_with("attrs: "));
        }
        let expected = &listed[path].issues;
        // What an effect adds may come after the probe on a slow machine; more
        // than what is listed never passes.
        let late = listed[path].effects && issues.iter().all(|i| expected.contains(i));
        if &issues != expected && !late {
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
    /// The page's effects change attributes once it is up (the CSS scope
    /// keyboard enhancer, a scroll-spy, a copy button): attribute changes
    /// are not compared; elements created or removed and errors still are.
    #[serde(default)]
    effects: bool,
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
            effects: false,
        },
    )]);
    verify(&pages, &results, &listed);
}

#[test]
#[should_panic(expected = "built routes")]
fn missing_clean_route_is_a_failure() {
    let listed = BTreeMap::from([(
        "/demo/".into(),
        Expected {
            issues: vec![],
            effects: false,
        },
    )]);
    verify(&[], &BTreeMap::new(), &listed);
}
