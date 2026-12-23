//! Go's check tests (check_test.go, custom_test.go, duplicate_meta_test.go,
//! rules_links_test.go).

use super::*;

fn doc(body: &str, head: &str) -> String {
    let head = if head.is_empty() {
        r#"<title>Hello World</title>
<meta name="description" content="A test page.">
<link rel="canonical" href="https://example.com/">
<meta property="og:title" content="Hello World">
<meta property="og:type" content="website">
<meta property="og:url" content="https://example.com/">"#
    } else {
        head
    };
    format!("<!DOCTYPE html>\n<html lang=\"en\"><head>{head}</head><body>{body}</body></html>")
}

fn page(route: &str, source: &str, html: String) -> Page {
    Page {
        route: route.into(),
        source: source.into(),
        html,
        ..Page::default()
    }
}

fn has(fs: &[Finding], rule: &str) -> bool {
    fs.iter().any(|f| f.rule == rule)
}

#[test]
fn img_alt_missing() {
    let fs = run(
        &CheckConfig::default_config(),
        &mut [page(
            "/",
            "src/pages/index.tsx",
            doc(r#"<img src="/a.png">"#, ""),
        )],
    )
    .unwrap();
    assert!(has(&fs, "a11y/img-alt"), "{fs:?}");
}

#[test]
fn ignore_and_severity_override() {
    let mut cfg = CheckConfig::default_config();
    cfg.ignore.insert("seo/canonical".into());
    cfg.rules.insert("seo/description".into(), Severity::Error);
    let html = "<!DOCTYPE html><html lang=\"en\"><head><title>x</title></head><body><h1>x</h1></body></html>";
    let fs = run(&cfg, &mut [page("/", "", html.into())]).unwrap();
    assert!(!has(&fs, "seo/canonical"));
    assert!(
        fs.iter()
            .filter(|f| f.rule == "seo/description")
            .all(|f| f.severity == Severity::Error)
    );
    assert!(has(&fs, "seo/description"));
}

#[test]
fn request_shell_skips_content_rules() {
    let cfg = CheckConfig::default_config();
    let shell = "<div id=root><!--suspense:page--><!--/suspense:page--></div>";
    let mut p = page("/", "src/pages/index.tsx", doc(shell, "<title>App</title>"));
    p.js_bytes = 10;
    let fs = run(&cfg, &mut [p]).unwrap();
    assert!(
        fs.iter()
            .all(|f| f.category != "a11y" && f.category != "seo"),
        "{fs:?}"
    );
    let rendered = r#"<div id=root><!--suspense:page--><p>hi</p><!--/suspense:page--></div><img src="/a.png">"#;
    let fs = run(
        &cfg,
        &mut [page("/", "src/pages/index.tsx", doc(rendered, ""))],
    )
    .unwrap();
    assert!(has(&fs, "a11y/img-alt"));
}

#[test]
fn custom_rule() {
    let dir = tempfile::tempdir().unwrap();
    let rule = dir.path().join("rules/no-todo.ts");
    std::fs::create_dir_all(rule.parent().unwrap()).unwrap();
    std::fs::write(
        &rule,
        r#"export default function check(page: any) {
  const out: any[] = [];
  if (page.route === "/todo") {
    out.push({ rule: "custom/no-todo", message: "route /todo is banned", severity: "error", line: 3, col: 1 });
  }
  return out;
}
"#,
    )
    .unwrap();
    let mut cfg = CheckConfig::default_config();
    cfg.root = dir.path().to_string_lossy().into_owned();
    cfg.custom = vec![rule.to_string_lossy().into_owned()];
    let fs = run(
        &cfg,
        &mut [
            page("/todo", "src/pages/todo.tsx", doc("<h1>Todo</h1>", "")),
            page("/ok", "src/pages/ok.tsx", doc("<h1>Ok</h1>", "")),
        ],
    )
    .unwrap();
    let f = fs
        .iter()
        .find(|f| f.rule == "custom/no-todo")
        .expect("custom finding");
    assert_eq!(f.severity, Severity::Error);
    assert_eq!(f.route, "/todo");
    assert_eq!(f.line, 3);
    assert_eq!(f.category, "custom");
}

#[test]
fn duplicate_meta_counts_and_failure_threshold() {
    let html = r#"<html><head><title>Same title</title><meta name="description" content="Same description"></head><body>Page</body></html>"#;
    for (rules, errors, warnings) in [
        (None, 0, 2),
        (Some(Severity::Error), 2, 0),
        (Some(Severity::Off), 0, 0),
    ] {
        let mut cfg = CheckConfig {
            active: true,
            ..Default::default()
        };
        if let Some(s) = rules {
            cfg.rules.insert("seo/duplicate-meta".into(), s);
        }
        let fs = run(
            &cfg,
            &mut [page("/a", "", html.into()), page("/b", "", html.into())],
        )
        .unwrap();
        let dups: Vec<Finding> = fs
            .into_iter()
            .filter(|f| f.rule == "seo/duplicate-meta")
            .collect();
        let (e, w) = counts(&dups);
        assert_eq!((e, w), (errors, warnings), "{dups:?}");
        assert_eq!(failing(&dups, Severity::Warning), e + w > 0);
        assert_eq!(failing(&dups, Severity::Error), e > 0);
        if let Some(f) = dups.first() {
            assert_eq!(f.route, "/a");
        }
    }
}

#[test]
fn broken_link() {
    let mut cfg = CheckConfig {
        active: true,
        ..Default::default()
    };
    cfg.routes = ["/", "/about/", "/about"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let html = doc(
        r#"<a href="/missing/">bad</a><a href="/about/">ok</a><a href="https://x.test/">ext</a><a href="/logo.png">asset</a>"#,
        "",
    );
    let fs = run(&cfg, &mut [page("/", "", html)]).unwrap();
    assert_eq!(
        fs.iter().filter(|f| f.rule == "seo/broken-link").count(),
        1,
        "{fs:?}"
    );
}

#[test]
fn report_format_matches_go() {
    let fs = vec![
        Finding {
            rule: "seo/og-image".into(),
            severity: Severity::Warning,
            route: "/".into(),
            message: "missing og:image".into(),
            hint: "Set it.".into(),
            ..Finding::default()
        },
        Finding {
            rule: "a11y/img-alt".into(),
            severity: Severity::Error,
            route: "/a".into(),
            message: "m".into(),
            ..Finding::default()
        },
    ];
    assert_eq!(
        format(&fs, false),
        "  /\n    ! seo/og-image  missing og:image\n        -> hint: Set it.\n\n  /a\n    x a11y/img-alt  m\n"
    );
    assert_eq!(summary(1, 2, false), "1 error(s) - 2 warning(s)");
    assert_eq!(
        summary(0, 2, true),
        "\x1b[90m0 error(s)\x1b[0m\x1b[90m - \x1b[0m\x1b[33m2 warning(s)\x1b[0m"
    );
    assert_eq!(
        summary(1, 0, true),
        "\x1b[91m1 error(s)\x1b[0m\x1b[90m - \x1b[0m\x1b[90m0 warning(s)\x1b[0m"
    );
}

#[test]
fn title_length_is_advisory_unless_the_project_requires_it() {
    let mut cfg = CheckConfig::default_config();
    let title = |cfg: &CheckConfig, text: &str| {
        let p = page("/", "index.tsx", doc("", &format!("<title>{text}</title>")));
        page_findings(cfg, &p, &Doc::parse(&p.html))
            .into_iter()
            .find(|f| f.rule == "seo/title")
            .map(|f| f.severity)
    };
    assert_eq!(title(&cfg, ""), Some(Severity::Error));
    assert_eq!(title(&cfg, &"a".repeat(60)), None);
    let long = "a".repeat(61);
    assert_eq!(title(&cfg, &long), Some(Severity::Warning));
    cfg.rules.insert("seo/title".into(), Severity::Error);
    assert_eq!(title(&cfg, &long), Some(Severity::Error));
}
