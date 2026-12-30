//! Protocol and tool tests (Go's server_test/service_test essentials).

use super::*;

fn call(s: &mut Server, msg: Value) -> Value {
    serde_json::from_str(&s.handle_line(&msg.to_string()).unwrap()).unwrap()
}

fn project() -> (tempfile::TempDir, Server) {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("src/pages")).unwrap();
    std::fs::write(
        d.path().join("src/pages/index.tsx"),
        "export default function Page() {\n  return <main><button onclick={go}>Go</button></main>;\n}\n",
    )
    .unwrap();
    std::fs::write(d.path().join(".env"), "SECRET=1\n").unwrap();
    let s = Server::new(d.path().to_path_buf());
    (d, s)
}

#[test]
fn initialize_negotiates_and_lists_the_catalog() {
    let (_d, mut s) = project();
    let r = call(
        &mut s,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),
    );
    assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
    let r = call(
        &mut s,
        json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}),
    );
    assert_eq!(r["result"]["protocolVersion"], "2024-11-05");
    assert!(
        s.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .is_none()
    );
    let r = call(
        &mut s,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),
    );
    assert_eq!(r["result"]["tools"].as_array().unwrap().len(), 50);
    let r = call(&mut s, json!({"jsonrpc":"2.0","id":4,"method":"bogus"}));
    assert_eq!(r["error"]["code"], -32601);
    let r = call(
        &mut s,
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"nope"}}),
    );
    assert_eq!(r["error"]["message"], "unknown tool: nope");
}

#[test]
fn file_tools_honour_the_policy() {
    let (_d, mut s) = project();
    let r = call(
        &mut s,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_files","arguments":{}}}),
    );
    assert_eq!(
        r["result"]["structuredContent"]["files"],
        json!(["src/pages/index.tsx"])
    );
    let r = call(
        &mut s,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"read_file","arguments":{"path":".env"}}}),
    );
    assert_eq!(r["result"]["isError"], true);
    let r = call(
        &mut s,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search_project","arguments":{"query":"ONCLICK"}}}),
    );
    assert_eq!(r["result"]["structuredContent"]["count"], 1);
    assert_eq!(r["result"]["structuredContent"]["matches"][0]["col"], 24);
}

#[test]
fn safe_fixes_dry_run_then_apply_then_undo() {
    let (d, mut s) = project();
    let r = call(
        &mut s,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"apply_safe_fixes","arguments":{}}}),
    );
    let t = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(t.starts_with("Dry run (apply: true to safe fixes)."), "{t}");
    assert!(
        t.contains("KR5002 src/pages/index.tsx:2:24 \"onclick\" -> \"onClick\""),
        "{t}"
    );
    call(
        &mut s,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"apply_safe_fixes","arguments":{"apply":true}}}),
    );
    let src = std::fs::read_to_string(d.path().join("src/pages/index.tsx")).unwrap();
    assert!(src.contains("onClick={go}"));
    call(
        &mut s,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"undo","arguments":{}}}),
    );
    let src = std::fs::read_to_string(d.path().join("src/pages/index.tsx")).unwrap();
    assert!(src.contains("onclick={go}"));
}

#[test]
fn jsx_tools() {
    let (d, mut s) = project();
    let r = call(
        &mut s,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"jsx_inspect","arguments":{"file":"src/pages/index.tsx","line":2,"col":16}}}),
    );
    assert_eq!(r["result"]["structuredContent"]["tag"], "button");
    let r = call(
        &mut s,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"jsx_edit","arguments":{"file":"src/pages/index.tsx","line":2,"col":16,"includeSources":true,"ops":[{"op":"setAttr","name":"type","value":{"string":"button"}}]}}}),
    );
    let sc = &r["result"]["structuredContent"];
    assert_eq!(sc["applied"], false);
    assert!(
        sc["sources"]["src/pages/index.tsx"]
            .as_str()
            .unwrap()
            .contains("type=\"button\"")
    );
    assert!(
        std::fs::read_to_string(d.path().join("src/pages/index.tsx"))
            .unwrap()
            .contains("<button onclick={go}>")
    );
}

/// A loopback server answering the dev endpoints the MCP tools read.
fn fake_dev_server(state: Value) -> std::net::SocketAddr {
    use std::io::{BufRead as _, Write as _};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let mut r = std::io::BufReader::new(&s);
            let mut first = String::new();
            let _ = r.read_line(&mut first);
            // Read the rest of the request: closing with unread bytes resets it.
            let mut line = String::new();
            while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            let body = if first.contains("/__krate/state") {
                state.to_string()
            } else {
                r#"{"type":"status","buildOk":true}"#.to_owned()
            };
            let _ = write!(
                &s,
                "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
        }
    });
    addr
}

fn tool(s: &mut Server, name: &str, args: Value) -> Value {
    let r = call(
        s,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}),
    );
    let text = r["result"]["content"][0]["text"].as_str().unwrap_or("");
    serde_json::from_str(text)
        .unwrap_or_else(|_| json!({ "text": text, "isError": r["result"]["isError"] }))
}

#[test]
fn dev_tools_read_the_live_dev_server() {
    let (d, mut s) = project();
    let root = d.path();
    // Nothing running: status says so and logs are missing.
    let st = tool(&mut s, "dev_server_status", json!({}));
    assert_eq!(st["running"], false);
    assert!(st["hint"].as_str().unwrap().contains("dev_server"));
    let logs = tool(&mut s, "get_logs", json!({}));
    assert!(logs["text"].as_str().unwrap().contains("no dev log yet"));

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let at = super::devtools::rfc3339(now);
    let state = json!({
        "pid": 42, "buildOk": false, "built": true, "rebuilds": 3,
        "lastEventAt": "2026-12-19T10:20:30.045Z",
        "diagnostics": [{"file": root.join("src/pages/index.tsx"), "line": 2, "col": 3,
            "message": "\u{1b}[31mbad\u{1b}[0m", "code": "KR1001", "hint": "fix it"}],
        "clientErrors": [{"message": "boom", "stack": "a\nb", "url": "/x", "line": 4, "col": 5,
            "time": "2026-12-19T10:20:31.5Z"}],
    });
    let addr = fake_dev_server(state);
    std::fs::create_dir_all(root.join(".krate")).unwrap();
    std::fs::write(
        root.join(".krate/dev-server.json"),
        json!({"pid": 42, "host": "localhost", "port": addr.port(),
            "url": format!("http://localhost:{}", addr.port()),
            "startedAt": "2026-12-19T10:00:00.5Z"})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        root.join(".krate/dev.log"),
        format!(
            "2026-01-01T00:00:00Z api proxy error: long ago\n{at} built / (ssg)\n{at} warning KR9 slow\n{at} SSR renderer exited unexpectedly\n"
        ),
    )
    .unwrap();

    let st = tool(&mut s, "dev_server_status", json!({}));
    assert_eq!(st["running"], true);
    assert_eq!(st["pid"], 42);
    assert_eq!(st["buildOk"], false);
    assert_eq!(st["diagnosticCount"], 1);
    assert_eq!(st["browserErrorCount"], 1);
    assert_eq!(st["rebuilds"], 3);
    assert_eq!(st["lastBuildAt"], "2026-12-19T10:20:30Z");
    assert_eq!(st["startedAt"], "2026-12-19T10:00:00Z");
    assert_eq!(st["logFile"], ".krate/dev.log");

    let errs = tool(&mut s, "get_errors", json!({}));
    assert_eq!(errs["source"], "dev-server");
    assert_eq!(errs["total"], 3, "{errs}");
    assert_eq!(
        errs["counts"],
        json!({"browser": 1, "build": 1, "server-log": 1})
    );
    let e = &errs["errors"];
    assert_eq!(e[0]["file"], "src/pages/index.tsx");
    assert_eq!(e[0]["message"], "bad");
    assert_eq!(e[0]["code"], "KR1001");
    assert_eq!(e[1]["kind"], "browser");
    assert_eq!(e[1]["time"], "2026-12-19T10:20:31Z");
    assert_eq!(e[2]["message"], "SSR renderer exited unexpectedly");
    let only = tool(&mut s, "get_errors", json!({"kind": "browser"}));
    assert_eq!(only["total"], 1);
    let bad = tool(&mut s, "get_errors", json!({"kind": "nope"}));
    assert_eq!(bad["isError"], true);

    let logs = tool(&mut s, "get_logs", json!({"level": "warn"}));
    assert_eq!(logs["lines"], json!([format!("{at} warning KR9 slow")]));
    let logs = tool(&mut s, "get_logs", json!({"since": "1h", "lines": 2}));
    assert_eq!(logs["returned"], 2);
    assert_eq!(logs["truncated"], true);
    let bad = tool(&mut s, "get_logs", json!({"since": "yesterday"}));
    assert!(bad["text"].as_str().unwrap().contains("since must be"));

    // dev_server is gated by allowTasks and never stops a foreign server.
    let gated = tool(&mut s, "dev_server", json!({"action": "start"}));
    assert!(
        gated["text"].as_str().unwrap().contains("allowTasks"),
        "{gated}"
    );
    std::fs::write(root.join(".krate/mcp.json"), r#"{"allowTasks":["dev"]}"#).unwrap();
    let mut s = Server::new(root.to_path_buf());
    let dry = tool(&mut s, "dev_server", json!({"action": "restart"}));
    assert_eq!(dry["dryRun"], true);
    let foreign = tool(
        &mut s,
        "dev_server",
        json!({"action": "stop", "apply": true}),
    );
    assert!(
        foreign["text"]
            .as_str()
            .unwrap()
            .contains("not started by this tool")
    );
}

#[cfg(unix)]
#[test]
fn dev_server_starts_and_stops_its_child() {
    let (d, mut s) = project();
    let root = d.path().to_path_buf();
    std::fs::create_dir_all(root.join(".krate")).unwrap();
    std::fs::write(root.join(".krate/mcp.json"), r#"{"allowTasks":["dev"]}"#).unwrap();
    let mut s2 = Server::new(root.clone());
    drop(std::mem::replace(&mut s, Server::new(root.clone())));
    // A child that writes its record the way krate dev does, then waits.
    let script = r#"echo "{\"pid\":$$,\"host\":\"localhost\",\"port\":1,\"url\":\"http://localhost:1\"}" > .krate/dev-server.json; echo started; exec sleep 600"#;
    *s2.service.dev_command_override.borrow_mut() =
        Some(("sh".into(), vec!["-c".into(), script.into()]));
    let r = tool(
        &mut s2,
        "dev_server",
        json!({"action": "start", "apply": true}),
    );
    assert_eq!(r["started"], true, "{r}");
    assert_eq!(r["url"], "http://localhost:1");
    let pid = r["pid"].as_u64().unwrap();
    let st = tool(&mut s2, "dev_server_status", json!({}));
    assert_eq!(st["managed"]["running"], true);
    assert_eq!(st["managed"]["pid"], pid);
    let again = tool(
        &mut s2,
        "dev_server",
        json!({"action": "start", "apply": true}),
    );
    assert_eq!(again["started"], false);
    let stop = tool(
        &mut s2,
        "dev_server",
        json!({"action": "stop", "apply": true}),
    );
    assert_eq!(stop["stopped"], true);
    assert!(
        !std::path::Path::new(&format!("/proc/{pid}")).exists() || {
            std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.contains(" Z "))
        }
    );
    // A child that dies at once explains itself.
    *s2.service.dev_command_override.borrow_mut() = Some((
        "sh".into(),
        vec!["-c".into(), "echo config broken >&2; exit 3".into()],
    ));
    let r = tool(
        &mut s2,
        "dev_server",
        json!({"action": "start", "apply": true}),
    );
    assert!(r["text"].as_str().unwrap().contains("config broken"), "{r}");
}

#[test]
fn verify_tools_follow_browser_policy_and_session_identity() {
    let (d, mut server) = project();
    let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    let disabled = call(&mut server, list.clone());
    let mut enabled = Server::with_options(Options {
        root: d.path().into(),
        allow_tasks: vec!["browser".into()],
        ..Default::default()
    });
    let names = call(&mut enabled, list);
    for name in ["verify_layout", "page_vision", "verify_recheck"] {
        assert!(
            !disabled["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == name)
        );
        assert!(
            names["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == name)
        );
        let req = json!({"id":2,"method":"tools/call","params":{"name":name,"arguments":{"runId":"foreign"}}});
        assert_eq!(call(&mut server, req.clone())["result"]["isError"], true);
        let ans = call(&mut enabled, req);
        assert!(
            ans["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("expired")
        );
    }
    std::fs::create_dir_all(d.path().join(".krate")).unwrap();
    std::fs::write(
        d.path().join(".krate/mcp.json"),
        r#"{"readOnlyMode":true,"allowTasks":["browser"]}"#,
    )
    .unwrap();
    let mut locked = Server::with_options(Options {
        root: d.path().into(),
        allow_tasks: vec!["browser".into()],
        ..Default::default()
    });
    let res = call(
        &mut locked,
        json!({"id":3,"method":"tools/call","params":{"name":"page_vision"}}),
    );
    assert_eq!(res["result"]["isError"], true);
}

#[test]
fn verify_cancellation_is_per_request() {
    let registry = PendingChecks::default();
    let request = json!({"id":8,"method":"tools/call","params":{"name":"verify_layout"}});
    let flag = registry.observe(&request).unwrap();
    let cancel = json!({"method":"notifications/cancelled","params":{"requestId":8}});
    PendingChecks::default().observe(&cancel);
    assert!(!flag.load(std::sync::atomic::Ordering::Relaxed));
    registry.observe(&cancel);
    assert!(flag.load(std::sync::atomic::Ordering::Relaxed));
    assert!(
        !registry
            .observe(&request)
            .unwrap()
            .load(std::sync::atomic::Ordering::Relaxed)
    );
}

#[test]
fn verify_respects_storage_file_policy() {
    let (dir, _) = project();
    std::fs::create_dir(dir.path().join("dist")).unwrap();
    std::fs::write(
        dir.path().join("krate.verify.json"),
        r#"{"states":{"test":{"storageState":".env"}}}"#,
    )
    .unwrap();
    let mut server = Server::with_options(Options {
        root: dir.path().into(),
        config: Some(krate_config::Config {
            out_dir: "dist".into(),
            ..Default::default()
        }),
        allow_tasks: vec!["browser".into()],
        ..Default::default()
    });
    let result = call(
        &mut server,
        json!({"id":1,"method":"tools/call",
        "params":{"name":"verify_layout","arguments":{"state":"test"}}}),
    );
    assert!(
        result["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("denies the named storage fixture"),
        "{result}"
    );
}
