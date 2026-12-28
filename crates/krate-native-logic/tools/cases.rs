//! Runs one of the language cases and prints what it logged. Timers of the
//! cases run when nothing else is left. Collects after every step.
use krate_js_rt::rt::{FnInfo, FnKind, arg};
use krate_js_rt::{V, Vm};
static TIMER: FnInfo = FnInfo::new("setTimeout", |cx, env, _, args| {
    cx.call_named(env[0], "push", &[arg(args, 0)])
}, 2, FnKind::Arrow);
fn main() {
    let m = match std::env::args().nth(1).as_deref() {
        Some("language") => &js_language::MOD,
        Some("builtins") => &js_builtins::MOD,
        _ => &js_async::MOD,
    };
    let mut vm = Vm::new();
    vm.enter(|cx| {
        let list = cx.array(Vec::new());
        cx.set_global("timers", list);
        cx.set_global("setTimeout", cx.func(&TIMER, &[list]));
        if cx.run_module(m).is_err() { cx.report(); }
    });
    let mut step = 0;
    loop {
        // Of everything, or of what is new with a look whether it is right.
        step += 1;
        if step % 4 == 0 { vm.collect() } else { vm.collect_new_checked() }
        let more = vm.enter(|cx| {
            cx.run_jobs();
            let list = cx.get_named(V::Obj(cx.global()), "timers").ok().unwrap();
            let f = cx.call_named(list, "shift", &[]).ok().unwrap();
            if f.nullish() { return false; }
            if cx.call(f, V::Undef, &[]).is_err() { cx.report(); }
            true
        });
        if !more { break; }
    }
    vm.enter(|cx| for l in cx.console.take() { println!("{}", l.strip_prefix("log: ").unwrap_or(&l)); });
}
