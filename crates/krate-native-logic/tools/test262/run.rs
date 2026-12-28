//! Runs compiled tests of test262, each in a realm of its own:
//! `run262 <first>` prints `run <n>` before each test and `pass <n>` or
//! `fail <n> <why>` after it.
use krate_js_rt::rt::{FnInfo, FnKind, ModInfo, arg};
use krate_js_rt::{Cx, V, Vm};
use std::io::Write as _;

type Test = (usize, &'static str, &'static [&'static str], &'static ModInfo);

static DETACH: FnInfo = FnInfo::new(
    "detachArrayBuffer",
    |cx, _, _, args| krate_js_rt::buffer::detach(cx, arg(args, 0)),
    1,
    FnKind::Arrow,
);

static PRINT: FnInfo = FnInfo::new(
    "print",
    |cx, _, _, args| {
        let line = cx.describe(arg(args, 0));
        cx.log(line);
        Ok(V::Undef)
    },
    1,
    FnKind::Arrow,
);

/// The name of the error that is on its way, and its text.
fn thrown<'g>(cx: Cx<'g>) -> (String, String) {
    let e = cx.caught();
    // What `toString` says: the errors of the suite are plain objects.
    let text = match cx.to_string(e) {
        Ok(text) => text,
        Err(_) => cx.describe(e),
    };
    let name = cx
        .get_named(e, "constructor")
        .and_then(|c| cx.get_named(c, "name"))
        .map(|n| cx.show(n))
        .unwrap_or_default();
    cx.caught();
    (name, text)
}

fn run(test: &Test, negative: &str) -> Result<(), String> {
    let (_, _, includes, module) = *test;
    let mut vm = Vm::new();
    let is_async = includes.contains(&"doneprintHandle.js");
    let mut result = vm.enter(|cx| {
        let host = cx.object();
        cx.define(host, cx.atom("detachArrayBuffer"), cx.func(&DETACH, &[]), 0);
        cx.set_global("$262", V::Obj(host));
        cx.set_global("print", cx.func(&PRINT, &[]));
        for file in includes {
            let Some((_, m)) = harness::FILES.iter().find(|f| f.0 == *file) else {
                return Err(format!("no harness file {file}"));
            };
            if cx.run_module(m).is_err() {
                return Err(format!("{file}: {}", thrown(cx).1));
            }
        }
        let ran = cx.run_module(module);
        let error = ran.is_err().then(|| thrown(cx));
        match (error, negative) {
            (None, "") => Ok(()),
            (None, want) => Err(format!("no {want}")),
            (Some((name, _)), want) if name == want => Ok(()),
            (Some((_, text)), _) => Err(text),
        }
    });
    if result.is_ok() {
        result = vm.enter(|cx| {
            cx.run_jobs();
            let lines = cx.console.take();
            if !is_async || lines.iter().any(|l| l == "Test262:AsyncTestComplete") {
                return Ok(());
            }
            Err(lines.first().cloned().unwrap_or_else(|| "$DONE not called".into()))
        });
    }
    if std::env::var_os("GC_STRESS").is_some() {
        vm.collect();
        vm.collect();
    }
    result
}

fn main() {
    let first: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(0);
    // The errors the negative tests expect, `path\tname` a line.
    let negative = std::env::var_os("NEGATIVE")
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    std::panic::set_hook(Box::new(|_| {}));
    let out = std::io::stdout();
    let mut done = 0;
    for test in TABLES.iter().flat_map(|t| t.iter()).filter(|t| t.0 >= first) {
        // A process holds so many modules; the driver starts the next one.
        done += 1;
        if done > 900 {
            std::process::exit(3);
        }
        println!("run {}", test.0);
        let _ = out.lock().flush();
        let want = negative
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .find(|l| l.0 == test.1)
            .map_or("", |l| l.1);
        let r = std::panic::catch_unwind(|| run(test, want)).unwrap_or_else(|p| {
            let why = p
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| p.downcast_ref::<&str>().copied())
                .unwrap_or("");
            Err(format!("panic: {why}"))
        });
        match r {
            Ok(()) => println!("pass {}", test.0),
            Err(why) => {
                let why: String = why.replace(['\n', '\t'], " ").chars().take(160).collect();
                println!("fail {} {why}", test.0);
            }
        }
    }
}
