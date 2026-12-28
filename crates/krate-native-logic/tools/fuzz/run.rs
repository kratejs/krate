//! Runs compiled programs of the fuzzer, each in a realm of its own:
//! `fuzzrun [first]` prints `== name` and what the program logged. A program
//! that sets `step` is run for rounds with a collection after each, and prints
//! a hash of each round, or with `ROUND=n` the lines of that round.
use krate_js_rt::rt::ModInfo;
use krate_js_rt::{Cx, V, Vm};
use std::io::Write as _;

type Program = (&'static str, &'static ModInfo);
const ROUNDS: u32 = 200;

fn lines<'g>(cx: Cx<'g>) -> Vec<String> {
    let all = cx.console.take();
    all.into_iter()
        .map(|l| l.strip_prefix("log: ").map(str::to_string).unwrap_or(l))
        .collect()
}

fn hash(lines: &[String]) -> u32 {
    lines.iter().flat_map(|l| l.bytes().chain([10])).fold(0x811c9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x01000193))
}

fn run(program: &Program, out: &mut impl std::io::Write) {
    let mut vm = Vm::new();
    let stepped = vm.enter(|cx| {
        if cx.run_module(&prelude::MOD).is_err() {
            cx.report();
        }
        if cx.run_module(program.1).is_err() {
            cx.report();
        }
        cx.run_jobs();
        cx.get_named(V::Obj(cx.global()), "step").ok().is_some_and(|f| !f.nullish())
    });
    if !stepped {
        vm.collect_new_checked();
        vm.enter(|cx| {
            cx.run_jobs();
            for l in lines(cx) {
                let _ = writeln!(out, "{l}");
            }
        });
        return;
    }
    let shown: Option<u32> = std::env::var("ROUND").ok().and_then(|r| r.parse().ok());
    // Without collections caches and shapes live longer; both ways are run.
    let collect = std::env::var_os("NOCOLLECT").is_none();
    for round in 0..ROUNDS {
        vm.enter(|cx| {
            let step = cx.get_named(V::Obj(cx.global()), "step").ok().unwrap();
            if cx.call(step, V::Undef, &[V::Num(f64::from(round))]).is_err() {
                cx.report();
            }
            cx.run_jobs();
            let lines = lines(cx);
            match shown {
                None => {
                    let _ = writeln!(out, "round {round} {}", hash(&lines));
                }
                Some(r) if r == round => {
                    for l in lines {
                        let _ = writeln!(out, "{l}");
                    }
                }
                Some(_) => {}
            }
        });
        if collect {
            if round % 4 == 3 { vm.collect() } else { vm.collect_new_checked() }
        }
    }
}

fn main() {
    let only: Vec<String> = std::env::args().skip(1).collect();
    std::panic::set_hook(Box::new(|p| println!("\npanic: {}", p.to_string().replace('\n', " "))));
    for program in TABLES.iter().flat_map(|t| t.iter()) {
        if !only.is_empty() && !only.iter().any(|n| n == program.0) {
            continue;
        }
        let out = std::io::stdout();
        let mut out = out.lock();
        let _ = writeln!(out, "== {}", program.0);
        let _ = out.flush();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(program, &mut out)));
        let _ = out.flush();
    }
}
