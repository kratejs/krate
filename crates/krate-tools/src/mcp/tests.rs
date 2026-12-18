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
    assert_eq!(r["result"]["protocolVersion"], "2025-11-25");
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
