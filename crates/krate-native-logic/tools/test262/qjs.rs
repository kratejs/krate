//! The same tests on QuickJS, with the output of `run.rs`:
//! `qjs262 <test262 dir> <list> <first>`.
use rquickjs::{CatchResultExt, Context, Runtime, function::Func, prelude::Coerced};
use std::cell::RefCell;
use std::io::Write as _;
use std::rc::Rc;

fn listed(source: &str, key: &str) -> Vec<String> {
    let meta = source
        .split_once("/*---")
        .and_then(|s| s.1.split_once("---*/"))
        .map_or("", |s| s.0);
    let mut lines = meta.lines();
    let Some(first) = lines.find_map(|l| l.strip_prefix(key)?.strip_prefix(':')) else {
        return Vec::new();
    };
    if let Some(inline) = first.trim().strip_prefix('[') {
        let inline = inline.trim_end_matches(']').split(',');
        return inline.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    }
    lines
        .map_while(|l| l.trim().strip_prefix("- ").map(str::to_string))
        .collect()
}

fn run(suite: &str, path: &str, negative: &str) -> Result<(), String> {
    let read = |p: String| std::fs::read_to_string(p).unwrap_or_default();
    let source = read(format!("{suite}/test/{path}"));
    let is_async = listed(&source, "flags").iter().any(|f| f == "async");
    let mut includes = vec!["assert.js".to_string(), "sta.js".to_string()];
    if is_async {
        includes.push("doneprintHandle.js".into());
    }
    includes.extend(listed(&source, "includes"));
    let runtime = Runtime::new().map_err(|e| e.to_string())?;
    runtime.set_memory_limit(512 << 20);
    runtime.set_max_stack_size(4 << 20);
    let start = std::time::Instant::now();
    runtime.set_interrupt_handler(Some(Box::new(move || start.elapsed().as_secs() >= 5)));
    let context = Context::full(&runtime).map_err(|e| e.to_string())?;
    let lines = Rc::new(RefCell::new(Vec::<String>::new()));
    let out = lines.clone();
    context.with(|ctx| {
        let host = rquickjs::Object::new(ctx.clone()).map_err(|e| e.to_string())?;
        host.set("detachArrayBuffer", Func::from(|mut b: rquickjs::ArrayBuffer<'_>| b.detach()))
            .map_err(|e| e.to_string())?;
        ctx.globals().set("$262", host).map_err(|e| e.to_string())?;
        let print = Func::from(move |s: Coerced<String>| out.borrow_mut().push(s.0));
        ctx.globals().set("print", print).map_err(|e| e.to_string())?;
        for file in &includes {
            ctx.eval::<(), _>(read(format!("{suite}/harness/{file}")))
                .catch(&ctx)
                .map_err(|e| format!("{file}: {e}"))?;
        }
        let ran = ctx.eval::<(), _>(format!("\"use strict\";\n{source}")).catch(&ctx);
        match ran {
            Ok(()) if negative.is_empty() => Ok(()),
            Err(rquickjs::CaughtError::Error(rquickjs::Error::WouldBlock)) if negative.is_empty() => Ok(()),
            Ok(()) => Err(format!("no {negative}")),
            Err(e) => {
                let name = match &e {
                    rquickjs::CaughtError::Exception(x) => x
                        .get::<_, rquickjs::Object>("constructor")
                        .and_then(|c| c.get::<_, String>("name"))
                        .unwrap_or_default(),
                    rquickjs::CaughtError::Value(v) => v
                        .as_object()
                        .and_then(|o| o.get::<_, rquickjs::Object>("constructor").ok())
                        .and_then(|c| c.get::<_, String>("name").ok())
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                if !negative.is_empty() && name == negative {
                    Ok(())
                } else {
                    Err(e.to_string())
                }
            }
        }
    })?;
    context.with(|ctx| {
        // A job that throws leaves the others for the next call.
        for _ in 0..100 {
            if ctx.drain_jobs().is_ok() {
                break;
            }
        }
    });
    if is_async && !lines.borrow().iter().any(|l| l == "Test262:AsyncTestComplete") {
        return Err(lines.borrow().first().cloned().unwrap_or_else(|| "$DONE not called".into()));
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (suite, list) = (&args[0], std::fs::read_to_string(&args[1]).expect("the list"));
    let first: usize = args[2].parse().unwrap_or(0);
    let negative = std::env::var_os("NEGATIVE")
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let tests = list.lines().filter(|l| !l.is_empty() && !l.starts_with('#'));
    for (n, path) in tests.enumerate().skip(first) {
        println!("run {n}");
        let _ = std::io::stdout().flush();
        let want = negative
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .find(|l| l.0 == path)
            .map_or("", |l| l.1);
        match run(suite, path, want) {
            Ok(()) => println!("pass {n}"),
            Err(why) => {
                let why: String = why.replace(['\n', '\t'], " ").chars().take(160).collect();
                println!("fail {n} {why}");
            }
        }
    }
}
