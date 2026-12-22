use std::sync::Arc;

use krate_native_proto::manifest::{
    Manifest, RENDERER_VAR, RENDERER_WINDOW_VAR, check_icon, is_local,
};
use krate_native_proto::permission::PermissionTable;
use serde_json::{Value, json};

fn parse(mut v: Value) -> Result<Manifest, String> {
    if v.get("appId").is_none() {
        v["appId"] = json!("com.acme.app");
    }
    Manifest::parse(v.to_string().as_bytes(), "app.json", &Arc::default())
}

#[test]
fn defaults() {
    let m = parse(json!({})).expect("minimal manifest");
    assert_eq!(m.product_name, "com.acme.app");
    assert_eq!((m.window.width, m.window.height), (1024, 768));
    assert_eq!(
        (m.window.title.as_str(), m.window.path.as_str()),
        ("com.acme.app", "/")
    );
    assert!(m.window.is_resizable() && m.webview_features().webgl);
    assert_eq!(m.assets, "dist");
    assert_eq!(m.memory_profile().name(), "balanced");
}

#[test]
fn reads_what_go_writes() {
    // Go writes nil slices as null.
    let m = parse(json!({
        "window": {"title": "T", "width": 0, "height": 0, "path": ""},
        "fallbacks": null,
        "gohost": {"binary": "host/app", "funcs": ["a.B"], "streams": null, "signals": null},
        "hostjs": {"bundle": "host/host.js", "map": "", "memoryMB": 12},
        "features": {"media": true, "webaudio": false, "webgl": false, "webrtc": false, "spellcheck": false},
        "someday": {"new": 1},
        "debug": false
    }))
    .expect("manifest");
    let go = m.go_host.expect("gohost");
    assert_eq!(go.funcs, ["a.B"]);
    assert!(go.signals.is_empty());
    assert_eq!(m.host_js.expect("hostjs").memory_mb, 12);
    assert!(!m.features.expect("features").webgl);
}

#[test]
fn a_manifest_survives_a_round_trip() {
    let m = parse(json!({
        "window": {"chrome": {"titleBar": "hidden", "titleBarOverlay": {"height": 40}}, "permissions": []},
        "permissions": ["kv"],
        "workers": [{"name": "w", "runtime": "node", "entry": "host/w.js", "restart": {"policy": "always", "backoffMs": 5}}],
        "singleInstance": true
    }))
    .expect("manifest");
    let text = serde_json::to_string(&m).expect("encodes");
    assert!(
        !text.contains("updater") && text.contains(r#""permissions":[]"#),
        "{text}"
    );
    assert!(text.contains(r#""backoffMs":5"#), "{text}");
    let again = Manifest::parse(text.as_bytes(), "app.json", &Arc::default()).expect("again");
    assert_eq!(again, m);
}

#[test]
fn strict_permissions_and_window_scope() {
    let table: Arc<PermissionTable> = Arc::default();
    let m = parse(json!({"strictPermissions": true})).expect("strict");
    let set = m.permission_set(&table).expect("set");
    assert!(
        !set.allows("kv") && !set.allows("window"),
        "strict without a list grants nothing"
    );
    let m = parse(json!({"permissions": ["kv", "window"], "window": {"permissions": ["kv"]}}));
    assert_eq!(
        m.expect("scope").window.permissions,
        Some(vec!["kv".to_string()])
    );
    let e = parse(json!({"permissions": ["kv"], "window": {"permissions": ["fs"]}}));
    assert!(
        e.expect_err("outside the app's set")
            .contains("window.permissions")
    );
}

#[test]
fn refusals_name_the_field() {
    let ok = json!({"runtime": "node", "entry": "a.js", "command": ["node", "{entry}"]});
    for (field, v) in [
        ("appId", json!({"appId": "../x"})),
        ("window.path", json!({"window": {"path": "tasks"}})),
        (
            "window.contextMenu",
            json!({"window": {"contextMenu": "off"}}),
        ),
        (
            "window.chrome: titleBar",
            json!({"window": {"chrome": {"titleBar": "big"}}}),
        ),
        (
            "window.chrome: backdrop",
            json!({"window": {"chrome": {"backdrop": "glass"}}}),
        ),
        (
            "titleBarOverlay.color",
            json!({"window": {"chrome": {"titleBarOverlay": {"color": "red"}}}}),
        ),
        (
            "trafficLightPosition",
            json!({"window": {"chrome": {"trafficLightPosition": {"x": -1, "y": 0}}}}),
        ),
        ("plugins", json!({"plugins": ["Bad_Name"]})),
        ("permissions", json!({"permissions": ["nope"]})),
        (
            "media.policy",
            json!({"media": {"policy": {"camera": "maybe"}}}),
        ),
        (
            "media.policy",
            json!({"media": {"policy": {"smell": "allow"}}}),
        ),
        ("automation.port", json!({"automation": {"port": 70000}})),
        ("icon", json!({"icon": "../icon.png"})),
        ("icon", json!({"icon": "/etc/icon.png"})),
        ("icon", json!({"icon": "a/../../icon.png"})),
        ("extensions[1]", json!({"extensions": ["a/x", "b/x"]})),
        (
            "workers[0]",
            json!({"workers": [{"name": "w", "runtime": "perl", "entry": "x"}]}),
        ),
        (
            "workers[0].permissions",
            json!({"workers": [{"name": "w", "runtime": "go", "entry": "x", "permissions": ["fs"]}]}),
        ),
        ("memory", json!({"memory": "tiny"})),
        ("hostjs.bundle", json!({"hostjs": {"bundle": "../host.js"}})),
        (
            "hostjs.memoryMB",
            json!({"hostjs": {"bundle": "h.js", "memoryMB": -1}}),
        ),
        ("assets", json!({"assets": "/usr"})),
        (
            "fallbacks[0]",
            json!({"fallbacks": [{"pattern": "x", "file": "y"}]}),
        ),
        ("gohost", json!({"gohost": {"binary": "b", "funcs": [""]}})),
        (
            "hostchildren[0].runtime",
            json!({"hostchildren": [{"runtime": "perl", "entry": "x"}]}),
        ),
        ("hostchildren[1].entry", json!({"hostchildren": [ok, ok]})),
        (
            "hostchildren[0].command",
            json!({"hostchildren": [{"runtime": "node", "entry": "x", "command": ["node"]}]}),
        ),
    ] {
        let e = parse(v.clone()).expect_err(field);
        assert!(e.contains(field) && e.starts_with("app.json: "), "{v}: {e}");
    }
}

#[test]
fn local_paths() {
    for good in ["a", "a/b", "./a", "a/../b", "."] {
        assert!(is_local(good), "{good}");
    }
    for bad in ["", "/a", "..", "../a", "a/../../b", "a\0b"] {
        assert!(!is_local(bad), "{bad}");
    }
    if cfg!(windows) {
        for bad in ["C:\\a", "c:a", "\\a", "a\\..\\..\\b", "nul", "x/COM1.txt"] {
            assert!(!is_local(bad), "{bad}");
        }
    }
}

#[test]
fn icons() {
    assert_eq!(check_icon("i.png", b"\x89PNG\r\n\x1a\nrest"), Ok(()));
    assert!(
        check_icon("i.png", b"GIF89a")
            .expect_err("gif")
            .contains("not a PNG")
    );
    let big = vec![0; (4 << 20) + 1];
    assert!(
        check_icon("i.png", &big)
            .expect_err("big")
            .contains("larger than")
    );
}

#[test]
fn the_renderer_of_a_run() {
    let app = |more: &str| {
        let json = format!(r#"{{"appId":"com.acme.app"{more}}}"#);
        Manifest::parse(json.as_bytes(), "app.json", &Arc::default())
    };
    let choice = |m: &Manifest, vars: &[(&str, &str)]| {
        m.renderer_choice(|name| {
            let given = vars.iter().find(|(n, _)| *n == name);
            given.map(|(_, v)| (*v).to_owned())
        })
    };
    let own = |r: &str, w: &str| Ok((r.to_owned(), w.to_owned()));
    let plain = app("").expect("valid");
    assert_eq!(choice(&plain, &[]), own("webview", "cpu"));
    let native = app(r#","renderer":"native","rendererWindow":"gpui""#).expect("valid");
    assert_eq!(choice(&native, &[]), own("native", "gpui"));
    let vars = [(RENDERER_VAR, "webview"), (RENDERER_WINDOW_VAR, "cpu")];
    assert_eq!(choice(&native, &vars), own("webview", "cpu"));
    let e = choice(&plain, &[(RENDERER_VAR, "gtk")]).expect_err("no such renderer");
    assert!(e.contains("\"gtk\"") && e.contains(RENDERER_VAR), "{e}");
    for bad in [r#","renderer":"gtk""#, r#","rendererWindow":"metal""#] {
        assert!(app(bad).expect_err(bad).contains("must be"));
    }
}
