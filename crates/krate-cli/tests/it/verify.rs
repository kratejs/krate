//! Exercise the real CLI and stdio transport against a temporary static site.
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

fn cli(root: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_krate-rs"));
    c.current_dir(root).env(
        "NODE_PATH",
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../node_modules"),
    );
    c
}

#[test]
fn incomplete_inputs_have_a_distinct_exit_status() {
    let d = tempfile::tempdir().unwrap();
    for args in [
        vec!["--viewport", "300"],
        vec!["--ci", "--sample", "1"],
        vec!["--from", "build"],
    ] {
        let out = cli(d.path())
            .args(["verify", "--json"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(!result["incomplete"].as_array().unwrap().is_empty());
    }
}

#[test]
fn verify_layout_vision_and_recheck() {
    if std::env::var_os("KRATE_REQUIRE_E2E").is_none() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let dist = root.join("dist");
    for name in [".krate", "other", "nested", "center"] {
        std::fs::create_dir_all(dist.join(name)).unwrap()
    }
    let wide = "<!doctype html><style>body{margin:0}header{width:378px;height:60px;background:orange}</style><header id='nav'>Header</header>";
    for file in ["index.html", "other/index.html"] {
        std::fs::write(dist.join(file), wide).unwrap()
    }
    std::fs::write(
        dist.join("nested/index.html"),
        "<!doctype html><main style='overflow:auto'><div style='width:800px'>scroll</div></main>",
    )
    .unwrap();
    std::fs::write(dist.join("center/index.html"),"<!doctype html><style>body{margin:0}main{padding-left:20px}button{width:40px}</style><main><button>OK</button></main>").unwrap();
    let manifest = json!({"pages":[{"path":"/","mode":"ssg"},{"path":"/other/","mode":"ssg"},{"path":"/nested/","mode":"ssg"},{"path":"/center/","mode":"ssg"}]});
    std::fs::write(dist.join(".krate/manifest.json"), manifest.to_string()).unwrap();
    let contract = json!({"contracts":[{"route":"/center","assert":[{"check":"center","target":"button","relativeTo":"main","box":"content","axis":"inline","tolerancePx":2}]}]});
    std::fs::write(root.join("krate.verify.json"), contract.to_string()).unwrap();
    let verify = |args: &[&str], code: i32| {
        let out = cli(root)
            .args(["verify", "--json", "--viewport", "360x800"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let r = verify(&[], 1);
    assert_eq!(r["metrics"]["screenshots"], 0);
    assert_eq!(r["metrics"]["launches"], 1);
    assert_eq!(r["metrics"]["replays"], 3);
    assert_eq!(r["findings"].as_array().unwrap().len(), 2);
    let issue = &r["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["check"] == "overflow")
        .unwrap();
    assert_eq!(issue["instances"].as_array().unwrap().len(), 2);
    assert_eq!(issue["instances"][0]["evidence"]["offset"], 18);
    let center = &r["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["check"] == "center")
        .unwrap();
    assert_eq!(center["instances"][0]["evidence"]["offset"], -150);
    assert_eq!(
        verify(&["--sequential", "/nested"], 0)["metrics"]["scans"],
        0
    );
    std::fs::write(
        dist.join("center/index.html"),
        "<!doctype html><main>Missing button</main>",
    )
    .unwrap();
    verify(&["/center"], 2);

    let mut child = cli(root)
        .args(["mcp", "--allow-tasks", "browser"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut writer = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut call = |name: &str, args: Value| {
        let request = json!({"id":1,"jsonrpc":"2.0","method":"tools/call","params":{"name":name,"arguments":args}});
        writeln!(writer, "{request}").unwrap();
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            let data: Value = serde_json::from_str(&line).unwrap();
            if data["id"] == 1 {
                assert!(
                    data.get("error").is_none() && data["result"]["isError"] != true,
                    "{data}"
                );
                break data["result"].clone();
            }
        }
    };
    let original = call(
        "verify_layout",
        json!({"routes":["/","/other/"],"widths":[360,390]}),
    );
    let finding = &original["structuredContent"]["findings"][0]["findingId"];
    let image = call(
        "page_vision",
        json!({"findingId":finding,"view":"crop","overlay":true}),
    );
    assert_eq!(image["content"][1]["mimeType"], "image/png");
    assert!(
        image["content"][1]["data"]
            .as_str()
            .unwrap()
            .starts_with("iVBOR")
    );
    assert_eq!(
        image["structuredContent"]["vision"]["frames"][0]["clip"]["width"],
        360
    );
    std::fs::write(dist.join("index.html"), wide.replace("378px", "100%")).unwrap();
    let result = call("verify_recheck", json!({"findingIds":[finding]}));
    let comparison = &result["structuredContent"]["comparison"];
    assert_eq!(comparison["persistent"].as_array().unwrap().len(), 1);
    assert_eq!(comparison["resolved"].as_array().unwrap().len(), 1);
    std::fs::write(
        dist.join("index.html"),
        "<!doctype html><main>Different page</main>",
    )
    .unwrap();
    let result = call("verify_recheck", json!({"findingIds":[finding]}));
    let comparison = &result["structuredContent"]["comparison"];
    assert_eq!(comparison["inconclusive"].as_array().unwrap().len(), 1);
    assert_eq!(comparison["resolved"].as_array().unwrap().len(), 0);
    drop(writer);
    assert!(child.wait().unwrap().success());
}

#[test]
fn verify_breakpoints_and_intentional_scrolling() {
    if std::env::var_os("KRATE_REQUIRE_E2E").is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let dist = root.join("dist");
    std::fs::create_dir_all(dist.join(".krate")).unwrap();
    std::fs::write(
        dist.join("index.html"),
        r#"<!doctype html>
        <style>
            body {margin:0}
            header {position:sticky;top:0;width:100vw}
            main {overflow:auto;scroll-snap-type:x mandatory}
            article {width:900px;scroll-snap-align:start}
            aside {overflow:clip}
            aside div {transform:translateX(100%)}
            @media (min-width:25.5em) and (max-width:408.8px) { #probe {width:500px} }
        </style>
        <header>Menu</header><main><article>Carousel</article></main>
        <aside><div>Drawer</div></aside><footer id="probe">Only at 408</footer>"#,
    )
    .unwrap();
    std::fs::write(
        dist.join(".krate/manifest.json"),
        r#"{"pages":[{"route":"/","mode":0}]}"#,
    )
    .unwrap();
    let out = cli(root)
        .args(["verify", "--ci", "--json"])
        .output()
        .unwrap();
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{r}");
    assert_eq!(r["findings"].as_array().unwrap().len(), 1);
    let issue = &r["findings"][0];
    assert_eq!(issue["target"], "#probe");
    assert_eq!(issue["instances"].as_array().unwrap().len(), 1);
    assert_eq!(issue["instances"][0]["width"], 408);
    for width in [407, 409] {
        assert!(
            r["cases"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["width"] == width && c["issues"] == json!([]))
        );
    }
    assert_eq!(r["metrics"]["imageBytes"], 0);
}
