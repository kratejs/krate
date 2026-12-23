use krate_native::memory::{Point, Report, Sample, Size, Usage, routes};

fn point(roles: &[(&str, i64, i64)]) -> Point {
    let mut point = Point::default();
    for (role, pss, private_dirty) in roles {
        let usage = Usage {
            pss: pss << 20,
            private_dirty: private_dirty << 20,
        };
        point.roles.insert((*role).into(), usage);
        point.total += usage;
    }
    point
}

fn report() -> Report {
    let app = point(&[("shell", 60, 40), ("gohost", 12, 10)]);
    let floor = point(&[("shell", 50, 35), ("webview:gpu", 3, 2)]);
    Report {
        os: "linux",
        source: "smaps_rollup".into(),
        window: Size {
            width: 1024,
            height: 768,
        },
        samples: vec![
            Sample {
                name: "afterLoad",
                app_minus_floor: Some(app.minus(&floor)),
                app: app.clone(),
                floor: Some(floor),
            },
            Sample {
                name: "hidden",
                app,
                floor: None,
                app_minus_floor: None,
            },
        ],
        notes: vec!["a remark".into()],
    }
}

#[test]
fn the_difference_has_the_roles_of_both() {
    let text = report().text();
    let rows: Vec<Vec<&str>> = text
        .lines()
        .map(|l| l.split_whitespace().collect())
        .collect();
    let row = |words: &str| {
        let words: Vec<&str> = words.split(' ').collect();
        assert!(rows.contains(&words), "{words:?} in\n{text}");
    };
    row("gohost 12.0 / 10.0 0.0 / 0.0 +12.0 / +10.0");
    row("webview:gpu 0.0 / 0.0 3.0 / 2.0 -3.0 / -2.0");
    row("total 72.0 / 50.0 53.0 / 37.0 +19.0 / +13.0");
    row("total 72.0 / 50.0");
    row("note: a remark");
}

#[test]
fn the_report_keeps_what_is_in_it() {
    let dir = tempfile::tempdir().expect("a directory");
    let file = dir.path().join("report.json");
    std::fs::write(&file, r#"{"appId":"a.b","targets":[]}"#).expect("a report");
    report().write(dir.path()).expect("written");
    let text = std::fs::read(&file).expect("the report");
    let all: serde_json::Value = serde_json::from_slice(&text).expect("JSON");
    assert_eq!(all["appId"], "a.b");
    let sample = &all["memory"]["samples"][0];
    assert_eq!(sample["name"], "afterLoad");
    let more = &sample["appMinusFloor"]["total"];
    assert_eq!(more["privateDirty"], 13 << 20);
    assert!(all["memory"]["samples"][1].get("floor").is_none());
}

#[test]
fn pages_without_parameters_are_visited() {
    let dir = tempfile::tempdir().expect("a directory");
    for page in [
        "index.html",
        "404.html",
        "about.html",
        "tasks/index.html",
        "tasks/[id].html",
        "assets/a.js",
    ] {
        let path = dir.path().join(page);
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("made");
        std::fs::write(path, "").expect("a page");
    }
    assert_eq!(routes(dir.path()), ["/", "/about", "/tasks/"]);
}
