//! A session keeps its module loaded between calls.

use std::cell::Cell;
use std::rc::Rc;

use krate_jseval::{HostFn, Options, Session};

#[test]
fn calls_reuse_the_loaded_module_and_await_promises() {
    let dir = tempfile::tempdir().unwrap();
    let calls = Rc::new(Cell::new(0));
    let seen = calls.clone();
    let host: HostFn = Rc::new(move |args: &[String]| {
        seen.set(seen.get() + 1);
        match args.first().map(String::as_str) {
            Some("fail") => Err("no such thing".into()),
            Some(a) => Ok(Some(a.to_uppercase())),
            None => Ok(None),
        }
    });
    let opts = Options {
        source: r#"
let n = 0;
globalThis.next = (s) => String(++n) + ":" + upper(s);
globalThis.later = async (s) => { await null; return "late " + s; };
globalThis.guarded = () => { try { upper("fail"); } catch (e) { return e instanceof TypeError ? e.message : "?"; } };
globalThis.__krateEvalResult = "ready";
"#
        .into(),
        resolve_dir: dir.path().to_path_buf(),
        ..Default::default()
    };
    let (s, result) = Session::open(&opts, vec![("upper".into(), host)]).unwrap();
    assert_eq!(result, "\"ready\"");
    assert_eq!(s.call("next", &["a".into()]).unwrap(), "1:A");
    assert_eq!(s.call("next", &["b".into()]).unwrap(), "2:B");
    assert_eq!(s.call("later", &["x".into()]).unwrap(), "late x");
    assert_eq!(s.call("guarded", &[]).unwrap(), "no such thing");
    assert_eq!(calls.get(), 3);
    assert!(s.call("missing", &[]).is_err());
}
