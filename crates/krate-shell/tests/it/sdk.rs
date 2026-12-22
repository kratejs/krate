//! The SDK as a page and host code call it: ids, permissions, arguments.

use std::sync::Arc;

use bytes::Bytes;
use http::Method;
use krate_native_platform::{Handler, Request};
use krate_native_proto::ids::sdk_ids;
use krate_native_proto::permission::PermissionTable;
use krate_native_proto::wire::{Date, Frame, Payload, Value};
use krate_shell::registry::{Ctx, Registry};
use krate_shell::scheme::{Options, Server};
use krate_shell::sdk::{self, db::Database, dirs::AppInfo, fs::Scope};

struct App {
    _dir: tempfile::TempDir,
    registry: Arc<Registry>,
    server: Arc<Server>,
}

fn app(permissions: &[&str]) -> App {
    let dir = tempfile::tempdir().expect("temp dir");
    let table: Arc<PermissionTable> = Arc::default();
    let set = table.parse(permissions).expect("permissions");
    let info = AppInfo {
        id: "dev.krate.sdktest".into(),
        name: "T".into(),
        version: "1.2.3".into(),
    };
    let dirs = Arc::new(sdk::dirs::AppDirs {
        data: dir.path().join("data"),
        cache: dir.path().join("cache"),
        config: dir.path().join("config"),
        log: dir.path().join("log"),
        temp: dir.path().join("temp"),
    });
    let scope = Arc::new(Scope::of_app(&dirs).expect("scope"));
    let db = Database::of_app(&dirs);
    let mut areas = sdk::permission::area(set.clone());
    areas.extend(sdk::os::area(&info, &dirs));
    areas.extend(sdk::fs::area(&scope));
    areas.extend(sdk::db::area(&db));
    areas.extend(sdk::kv::area(&db));
    areas.extend(sdk::notify::area(&sdk::notify::NotifyArea::new(&info)));
    let registry = Arc::new(Registry::new(set));
    registry
        .register("sdk", sdk::all(areas))
        .expect("each id once");
    let server = Server::new(Options::new(registry.clone()));
    App {
        _dir: dir,
        registry,
        server,
    }
}

impl App {
    /// Calls an id as the page of a window would.
    async fn page(&self, window: &str, id: &str, args: &str) -> Result<String, (String, String)> {
        let args: Value = Frame::from_json(args.to_owned())
            .payload()
            .to_value()
            .expect("args");
        self.page_with(window, id, args)
            .await
            .map(|p| p.json().to_owned())
    }

    async fn page_with(
        &self,
        window: &str,
        id: &str,
        args: Value,
    ) -> Result<Payload, (String, String)> {
        let call = Value::Object(vec![
            ("id".into(), Value::Int(1)),
            ("fn".into(), Value::String(id.into())),
            ("args".into(), args),
        ]);
        let calls = Value::Object(vec![("calls".into(), Value::Array(vec![call]))]);
        let mut r = Request::new(Method::POST, "/__krate/call");
        r.headers
            .insert("x-krate-window", window.parse().expect("header"));
        r.body = Payload::from_value(&calls)
            .expect("encodes")
            .into_frame()
            .encode();
        let answer = self.server.clone().handle(r).await.body.collect().await;
        let frame = Frame::parse(Bytes::from(answer)).expect("one frame");
        for (name, value) in frame.members().expect("members") {
            match name.as_str() {
                // A stream answers with its name.
                "ok" | "stream" => return Ok(value),
                "err" => {
                    let v = value.to_value().expect("an error");
                    let text = |k| {
                        v.get(k)
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned()
                    };
                    return Err((text("code"), text("message")));
                }
                _ => {}
            }
        }
        panic!("{id}: no result");
    }
}

#[tokio::test]
async fn every_id_exists_and_is_gated() {
    // "net" gates no id, so every gated one is denied.
    let denied = app(&["net"]);
    let all: Vec<String> = PermissionTable::default()
        .iter()
        .map(|p| p.name.clone())
        .collect();
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let granted = app(&all);
    for row in sdk_ids() {
        let e = denied.page("w1", &row.id, "[]").await;
        if row.permission.is_empty() {
            assert_ne!(
                e.err().map(|e| e.0).as_deref(),
                Some("permission_denied"),
                "{}",
                row.id
            );
        } else {
            let (code, message) = e.expect_err(&row.id);
            assert_eq!(code, "permission_denied", "{}", row.id);
            assert!(message.contains(&row.permission), "{}: {message}", row.id);
        }
        // With the permission it answers, if only to say that it cannot.
        let code = granted.page("w1", &row.id, "[]").await.err().map(|e| e.0);
        assert!(
            !matches!(code.as_deref(), Some("not_found" | "permission_denied")),
            "{}: {code:?}",
            row.id
        );
    }
    assert_eq!(
        granted
            .page("w1", "krate/nope.x", "[]")
            .await
            .expect_err("unknown")
            .0,
        "not_found"
    );
}

#[tokio::test]
async fn a_scope_narrows_one_window() {
    let a = app(&["kv", "db"]);
    a.registry
        .permissions()
        .scope("w1", &["kv"])
        .expect("a subset");
    assert_eq!(
        a.page("w1", "krate/kv.get", r#"["k"]"#).await.as_deref(),
        Ok("null")
    );
    assert_eq!(
        a.page("w1", "krate/db.query", r#"["select 1"]"#)
            .await
            .expect_err("narrowed")
            .0,
        "permission_denied"
    );
    assert_eq!(
        a.page("main", "krate/db.query", r#"["select 1 as n"]"#)
            .await
            .as_deref(),
        Ok(r#"[{"n":1}]"#)
    );
    assert_eq!(
        a.page("w1", "krate/permission.query", r#"["db"]"#)
            .await
            .as_deref(),
        Ok("true"),
        "the app has it"
    );
    // Host code is not limited.
    let none = app(&["net"]);
    let v = none
        .registry
        .invoke(Ctx::default(), "krate/kv.keys", Payload::no_args())
        .await
        .expect("trusted");
    assert_eq!(v.json(), "[]");
}

#[tokio::test]
async fn arguments_are_checked() {
    let a = app(&["fs", "kv", "os:info", "notify"]);
    for (id, args, says) in [
        (
            "krate/notify.send",
            r#"[{"body":"b"}]"#,
            "title is required",
        ),
        (
            "krate/notify.send",
            r#"[{"title":"t","actions":[{"label":"Open"}]}]"#,
            "notification action needs an id",
        ),
        ("krate/notify.close", "[]", "missing argument 0 (id)"),
        ("krate/fs.readFile", "[]", "missing argument 0 (path)"),
        ("krate/fs.readFile", "[5]", "argument 0 (path)"),
        ("krate/fs.readFile", r#"["a","b"]"#, "too many arguments"),
        (
            "krate/fs.writeFile",
            r#"["a","text"]"#,
            "argument 1 (data): expected bytes, found a string",
        ),
        ("krate/kv.set", r#"["a"]"#, "missing argument 1 (value)"),
        ("krate/os.info", "[1]", "too many arguments"),
        ("krate/fs.remove", r#"["a",1]"#, "argument 1 (recursive)"),
    ] {
        let (code, message) = a.page("w", id, args).await.expect_err(id);
        assert!(
            code == "bad_args" && message.starts_with(id) && message.contains(says),
            "{id} {args}: {code} {message}"
        );
    }
}

#[tokio::test]
async fn files() {
    let a = app(&["fs"]);
    let write = Value::Array(vec![
        Value::String("n.bin".into()),
        Value::Bytes(Bytes::from_static(&[0, 255])),
    ]);
    a.page_with("w", "krate/fs.writeFile", write)
        .await
        .expect("written");
    let read = a
        .page_with(
            "w",
            "krate/fs.readFile",
            Value::Array(vec![Value::String("n.bin".into())]),
        )
        .await
        .expect("read");
    assert_eq!(read.blobs(), [Bytes::from_static(&[0, 255])]);
    assert_eq!(
        a.page("w", "krate/fs.readText", r#"["n.bin"]"#)
            .await
            .as_deref(),
        Ok("\"\\u0000\u{fffd}\"")
    );
    let list = a
        .page("w", "krate/fs.readDir", r#"["."]"#)
        .await
        .expect("list");
    assert!(
        list.starts_with(r#"[{"name":"n.bin","isDir":false,"size":2,"modTime":{"$d":"2"#),
        "{list}"
    );
    assert_eq!(
        a.page("w", "krate/fs.remove", r#"["n.bin",null]"#)
            .await
            .as_deref(),
        Ok("null")
    );
    assert_eq!(
        a.page("w", "krate/fs.exists", r#"["n.bin"]"#)
            .await
            .as_deref(),
        Ok("false")
    );
    assert_eq!(
        a.page("w", "krate/fs.readText", r#"["/etc/passwd"]"#)
            .await
            .expect_err("outside")
            .0,
        "permission_denied"
    );
}

#[tokio::test]
async fn database_values_and_errors() {
    let a = app(&["db"]);
    let ok = async |id: &str, args: &str| {
        a.page("w", id, args)
            .await
            .unwrap_or_else(|e| panic!("{id} {args}: {e:?}"))
    };
    let create = r#"["CREATE TABLE t(id INTEGER PRIMARY KEY, i, f, s TEXT UNIQUE, b)"]"#;
    assert_eq!(
        ok("krate/db.exec", create).await,
        r#"{"rowsAffected":0,"lastInsertId":0}"#
    );
    let row = Value::Array(vec![
        Value::String("INSERT INTO t(i, f, s, b) VALUES(?, ?, ?, ?)".into()),
        Value::Array(vec![
            Value::Bool(true),
            Value::Float(2.5),
            Value::Date(Date(0)),
            Value::Bytes(Bytes::from_static(b"x")),
        ]),
    ]);
    let done = a
        .page_with("w", "krate/db.exec", row)
        .await
        .expect("inserted");
    assert_eq!(done.json(), r#"{"rowsAffected":1,"lastInsertId":1}"#);
    let query = Value::Array(vec![Value::String(
        "SELECT s, i, f, b, NULL AS n FROM t".into(),
    )]);
    let rows = a
        .page_with("w", "krate/db.query", query)
        .await
        .expect("rows");
    assert_eq!(
        rows.json(),
        r#"[{"s":"1970-01-01T00:00:00.000Z","i":1,"f":2.5,"b":{"$b":0},"n":null}]"#
    );
    assert_eq!(rows.blobs(), [Bytes::from_static(b"x")]);
    assert_eq!(
        ok(
            "krate/db.query",
            r#"["SELECT 1 AS a; SELECT ? AS b, ? AS c", [7, "x"]]"#
        )
        .await,
        r#"[{"b":7,"c":"x"}]"#
    );

    for (args, code) in [
        (r#"["SELEKT 1"]"#, "sql_error"),
        (r#"["SELECT ?"]"#, "sql_error"),
        (r#"["SELECT 1", [2]]"#, "sql_error"),
        (
            r#"["INSERT INTO t(s) VALUES('1970-01-01T00:00:00.000Z')"]"#,
            "constraint",
        ),
        (r#"["SELECT ?", [[1]]]"#, "bad_args"),
        (r#"["SELECT 1; ATTACH 'x.db' AS y"]"#, "forbidden_sql"),
        (r#"["vacuum into 'x.db'"]"#, "forbidden_sql"),
    ] {
        assert_eq!(
            a.page("w", "krate/db.exec", args).await.expect_err(args).0,
            code,
            "{args}"
        );
    }
}

#[tokio::test]
async fn a_transaction_is_all_or_nothing() {
    let a = app(&["db"]);
    let exec = async |id: &str, args: &str| a.page("w", id, args).await;
    exec("krate/db.exec", r#"["CREATE TABLE t(v TEXT UNIQUE)"]"#)
        .await
        .expect("created");
    let insert = |v: &str| format!(r#"{{"sql":"INSERT INTO t VALUES(?)","params":["{v}"]}}"#);
    let two = format!("[[{},{}]]", insert("a"), insert("b"));
    assert_eq!(
        exec("krate/db.transaction", &two).await.as_deref(),
        Ok(r#"[{"rowsAffected":1,"lastInsertId":1},{"rowsAffected":1,"lastInsertId":2}]"#)
    );
    let (code, message) = exec(
        "krate/db.transaction",
        &format!("[[{},{}]]", insert("c"), insert("a")),
    )
    .await
    .expect_err("twice");
    assert!(
        code == "constraint" && message.starts_with("statement 1: "),
        "{code} {message}"
    );
    // Refused as a whole, before anything ran.
    let attach = format!(r#"[[{},{{"sql":"ATTACH 'x' AS y"}}]]"#, insert("z"));
    assert_eq!(
        exec("krate/db.transaction", &attach)
            .await
            .expect_err("attach")
            .0,
        "forbidden_sql"
    );
    assert_eq!(
        exec(
            "krate/db.query",
            r#"["SELECT group_concat(v) AS v FROM t"]"#
        )
        .await
        .as_deref(),
        Ok(r#"[{"v":"a,b"}]"#)
    );
}

#[test]
fn statements_that_reach_other_files_are_found() {
    use krate_shell::sdk::db::check_sql;
    for ok in [
        "SELECT 1",
        "insert into t values('attach database x')",
        "SELECT 'x'; -- ATTACH\nSELECT 2",
        "/* ATTACH */ SELECT 1",
        "SELECT \"attach\" FROM t",
        "SELECT attach FROM t",
        "CREATE TABLE detach_log(a)",
        "UPDATE t SET a = 'VACUUM'",
        "",
        "SELECT 'open",
        "SELECT [a;attach] FROM t",
        "SELECT 'é'; SELECT 1",
    ] {
        assert!(check_sql(ok).is_ok(), "{ok}");
    }
    for bad in [
        "ATTACH DATABASE '/etc/x' AS y",
        "  \n attach 'x' AS y",
        "SELECT 1; ATTACH 'x' AS y",
        "DETACH y",
        "VACUUM",
        "/* c */ VACUUM INTO 'x'",
        "SELECT 'a''b'; ATTACH 'x' AS y",
        "-- hi\nATTACH 'x' AS y",
        "SELECT \"a;b\"; ATTACH 'x' AS y",
        ";;ATTACH 'x' AS y",
    ] {
        assert!(check_sql(bad).is_err(), "{bad}");
    }
}

/// The engine itself refuses a second file, whatever the text check thinks.
#[test]
fn the_engine_opens_one_file_only() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = Database::new(dir.path().join("app.db"));
    db.with(|c| c.execute_batch("CREATE TABLE t(a); INSERT INTO t VALUES(1)"))
        .expect("works");
    let other = dir.path().join("other.db");
    for sql in [
        format!("ATTACH '{}' AS y", other.display()),
        format!("VACUUM INTO '{}'", other.display()),
    ] {
        assert!(db.with(|c| c.execute_batch(&sql)).is_err(), "{sql}");
        assert!(!other.exists(), "{sql}");
    }
}

#[tokio::test]
async fn stored_values_keep_their_kind() {
    let a = app(&["kv"]);
    let value = Value::Object(vec![
        ("when".into(), Value::Date(Date(5))),
        ("data".into(), Value::Bytes(Bytes::from_static(b"\0\x01"))),
        (
            "tags".into(),
            Value::Set(vec![Value::Int(1), Value::String("é".into())]),
        ),
        ("$b".into(), Value::Null),
    ]);
    for key in ["b", "a/2", "a/1", "%", ""] {
        a.page_with(
            "w",
            "krate/kv.set",
            Value::Array(vec![Value::String(key.into()), value.clone()]),
        )
        .await
        .expect("set");
    }
    let got = a
        .page_with(
            "w",
            "krate/kv.get",
            Value::Array(vec![Value::String("a/1".into())]),
        )
        .await
        .expect("get");
    assert_eq!(got.to_value(), Ok(value));
    assert_eq!(
        a.page("w", "krate/kv.keys", r#"["a/"]"#).await.as_deref(),
        Ok(r#"["a/1","a/2"]"#)
    );
    assert_eq!(
        a.page("w", "krate/kv.keys", "[]").await.as_deref(),
        Ok(r#"["","%","a/1","a/2","b"]"#)
    );
    a.page("w", "krate/kv.delete", r#"["a/1"]"#)
        .await
        .expect("deleted");
    assert_eq!(
        a.page("w", "krate/kv.get", r#"["a/1"]"#).await.as_deref(),
        Ok("null")
    );
}

#[tokio::test]
async fn facts_about_the_app_and_the_machine() {
    let a = app(&["os:info", "shell:openExternal"]);
    let info: serde_json::Value =
        serde_json::from_str(&a.page("w", "krate/os.info", "[]").await.expect("info"))
            .expect("json");
    assert_eq!(
        (info["appId"].as_str(), info["appVersion"].as_str()),
        (Some("dev.krate.sdktest"), Some("1.2.3"))
    );
    assert!(
        ["linux", "darwin", "windows"].contains(&info["os"].as_str().unwrap_or_default()),
        "{info}"
    );
    assert!(
        ["amd64", "arm64"].contains(&info["arch"].as_str().unwrap_or_default()),
        "{info}"
    );
    assert!(
        !info["locale"].as_str().unwrap_or_default().is_empty()
            && !info["hostname"].as_str().unwrap_or_default().is_empty(),
        "{info}"
    );
    let dir: String =
        serde_json::from_str(&a.page("w", "krate/os.logDir", "[]").await.expect("dir"))
            .expect("text");
    assert!(std::path::Path::new(&dir).is_dir());
    assert_eq!(
        a.page("w", "krate/os.openExternal", r#"["file:///etc/passwd"]"#)
            .await
            .expect_err("a file")
            .0,
        "bad_args"
    );
}

/// Uses the credential store of this machine, so somebody has to ask for it.
/// On Linux it wants a session bus with a keyring that is unlocked.
#[tokio::test]
async fn secrets_are_kept_by_the_system() {
    if std::env::var("KRATE_TEST_SECRETS").as_deref() != Ok("1") {
        eprintln!("skipped: set KRATE_TEST_SECRETS=1 to use the credential store");
        return;
    }
    let a = app(&["os:secrets", "os:secrets.read"]);
    let call = |id: &'static str, args: String| {
        let a = &a;
        async move { a.page("w", id, &args).await }
    };
    // Two runs at once must not meet.
    let key = format!("caf\u{e9} {}", std::process::id());
    let get = || call("krate/os.secretGet", format!("[{key:?}]"));
    assert_eq!(get().await.as_deref(), Ok("null"));
    for value in ["first", "s\u{e9}cret \u{1f511}\\n", ""] {
        let set = call("krate/os.secretSet", format!("[{key:?},{value:?}]")).await;
        assert_eq!(set.as_deref(), Ok("null"));
        let want = serde_json::to_string(value).expect("json");
        assert_eq!(get().await, Ok(want));
    }
    for _ in 0..2 {
        let gone = call("krate/os.secretDelete", format!("[{key:?}]")).await;
        assert_eq!(gone.as_deref(), Ok("null"), "also when it is gone already");
        assert_eq!(get().await.as_deref(), Ok("null"));
    }
}

#[tokio::test]
async fn keys_of_secrets_are_checked() {
    let a = app(&["os:secrets", "os:secrets.read"]);
    let long = format!("[{:?}]", "x".repeat(257));
    for (id, args) in [
        ("krate/os.secretGet", r#"[""]"#),
        ("krate/os.secretGet", &long),
        ("krate/os.secretDelete", r#"["a\u0000b"]"#),
        ("krate/os.secretSet", r#"["","x"]"#),
    ] {
        let e = a.page("w", id, args).await.expect_err("refused");
        assert_eq!(e.0, "bad_args", "{id} {args}");
    }
    let denied = app(&["os:secrets"]);
    let e = denied.page("w", "krate/os.secretGet", r#"["k"]"#).await;
    assert_eq!(e.expect_err("another permission").0, "permission_denied");
}
