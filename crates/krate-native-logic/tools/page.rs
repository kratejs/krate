//! A page of the bench app on compiled scripts, without a window. Reads
//! commands as krate-headless does.
use krate_js_rt::object::{Kind, Obj};
use krate_js_rt::promise::State;
use krate_js_rt::rt::ModInfo;
use krate_js_rt::{Cx, V, Vm};
use std::io::BufRead;

static MODULES: &[&ModInfo] = &[
    &js_krate_boot_DIk2Y5ej::MOD, &js_krate_router_Dy9Kd3qP::MOD, &js_work_C0ayV7Ri::MOD, &js_list_Pj7e6PC1::MOD,
];

fn rss() -> u64 {
    let s = std::fs::read_to_string("/proc/self/statm").unwrap();
    s.split(' ').nth(1).unwrap().parse::<u64>().unwrap() * 4
}

/// Turns the loop until `done` or until nothing happens for `ms`.
fn turns(vm: &mut Vm, ms: f64, done: impl for<'g> Fn(Cx<'g>) -> bool) {
    let start = std::time::Instant::now();
    let stress = std::env::var_os("GC_STRESS").is_some();
    loop {
        let wait = vm.enter(|cx| cx.turn(true));
        match stress {
            true if vm.enter(|cx| cx.pools.objs.len()) % 4 == 0 => vm.collect(),
            true => vm.collect_new_checked(),
            false => vm.tidy(),
        }
        if vm.enter(|cx| done(cx)) {
            return;
        }
        let left = ms - start.elapsed().as_secs_f64() * 1000.0;
        match wait {
            _ if left <= 0.0 => return,
            Some(w) if w <= 0.0 => {}
            Some(w) => std::thread::sleep(std::time::Duration::from_secs_f64(w.min(left).max(0.0) / 1000.0)),
            None => return,
        }
    }
}

/// The document in this program, or over the C border when BORDER is set.
fn over(host: krate_js_rt::doc_host::DocHost) -> Box<dyn krate_js_rt::abi::Host> {
    let host: Box<dyn krate_js_rt::abi::Host> = Box::new(host);
    if std::env::var_os("BORDER").is_none() { return host; }
    // SAFETY: the table was made here and is never freed.
    Box::new(unsafe { krate_js_rt::abi::RemoteHost::new(krate_js_rt::abi::serve_host(host)) })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (root, page) = (&args[1], &args[2]);
    let mut o = krate_doc::Options::new(root, page.as_str());
    o.viewport = (1280, 800);
    let t = std::time::Instant::now();
    let doc = krate_doc::Doc::open(&o).expect("the page");
    let t1 = t.elapsed();
    let mut vm = Vm::new();
    let url = format!("{}/{}", krate_doc::ORIGIN, page.trim_end_matches("index.html"));
    vm.enter(|cx| {
        let host = krate_js_rt::doc_host::DocHost::new(doc, &url).unwrap();
        cx.open(over(host), MODULES);
        if cx.run_module(&js_krate_boot_DIk2Y5ej::MOD).is_err() {
            cx.report();
        }
        cx.loaded();
    });
    let t2 = t.elapsed();
    turns(&mut vm, 400.0, |_| false);
    eprintln!("load: document {:.1} ms, scripts {:.1} ms", t1.as_secs_f64() * 1e3, (t2 - t1).as_secs_f64() * 1e3);
    vm.enter(|cx| {
        if cx.run_module(&js_page::MOD).is_err() || cx.run_module(&js_mounts::MOD).is_err() {
            cx.report();
        }
    });
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let w: Vec<&str> = line.split_whitespace().collect();
        match w[..] {
            // `call name` waits for what a global function of a script gives.
            ["measure" | "mounts", ..] | ["call", _] => {
                vm.enter(|cx| {
                    let name = w[1];
                    let n = V::Num(w.get(2).map_or(0.0, |n| n.parse().unwrap()));
                    let r = if w[0] == "call" {
                        cx.call_named(V::Obj(cx.global()), name, &[])
                    } else if w[0] == "mounts" {
                        let b = cx.get_named(V::Obj(cx.global()), "krateMounts").ok().unwrap();
                        cx.call_named(b, name, &[n])
                    } else {
                        let b = cx.get_named(V::Obj(cx.global()), "krateBench").ok().unwrap();
                        cx.call_named(b, "measure", &[cx.str(name), n])
                    };
                    match r {
                        Ok(p) => cx.set_global("krateDone", p),
                        Err(_) => cx.report(),
                    }
                });
                turns(&mut vm, 60000.0, |cx| {
                    let p = cx.get_named(V::Obj(cx.global()), "krateDone").ok().unwrap();
                    !matches!(p, V::Obj(Obj { kind: Kind::Promise(p), .. }) if matches!(p.state.get(), State::Pending))
                });
                vm.enter(|cx| {
                    let p = cx.get_named(V::Obj(cx.global()), "krateDone").ok().unwrap();
                    if let V::Obj(Obj { kind: Kind::Promise(p), .. }) = p {
                        match p.state.get() {
                            State::Done(v) => {
                                let s = krate_js_rt::builtins::json_text(cx, &[v]).ok().unwrap();
                                println!("ok {}", cx.show(s));
                            }
                            State::Failed(e) => println!("err {}", cx.describe(e)),
                            State::Pending => println!("err still pending"),
                        }
                    }
                    cx.set_global("krateDone", V::Undef);
                });
            }
            ["html"] => vm.enter(|cx| {
                let s = cx.str(&cx.html());
                let s = krate_js_rt::builtins::json_text(cx, &[s]).ok().unwrap();
                println!("ok {}", cx.show(s));
            }),
            ["signal", n] => {
                std::process::Command::new("kill").args([format!("-{n}"), std::process::id().to_string()]).status().unwrap();
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            ["held"] => vm.enter(|cx| {
                // Collections in variables of modules, which live as long as the page.
                for m in cx.modules.borrow().iter() {
                    for (i, v) in m.vars.iter().enumerate() {
                        let V::Obj(o) = v.get() else { continue };
                        let n = match &o.kind {
                            Kind::Map(t) | Kind::Set(t) => t.borrow().len(),
                            Kind::Weak(t) => t.borrow().len(),
                            Kind::Array(a) => a.borrow().len(),
                            _ => {
                                for a in cx.own_keys(o).ok().unwrap() {
                                    if let Ok(V::Obj(Obj { kind: Kind::Array(x), .. })) = cx.get_atom(V::Obj(o), a) {
                                        if x.borrow().len() > 50 { println!("ok {} var {i}.{} has {}", m.info.url, cx.atom_name(a), x.borrow().len()); }
                                    }
                                }
                                0
                            }
                        };
                        if n > 50 { println!("ok {} var {i} has {n}", m.info.url); }
                    }
                }
            }),
            ["gc"] => {
                let t = std::time::Instant::now();
                vm.collect();
                println!("ok {:.2} ms", t.elapsed().as_secs_f64() * 1e3);
            }
            ["heap"] => vm.enter(|cx| {
                let (w, d, l) = cx.node_count();
                println!(
                    "ok objects {} strings {} cells {} shapes {} wrappers {w} detached {d} listening {l} rss {} kB",
                    cx.pools.objs.len(), cx.pools.strs.len(), cx.pools.cells.len(), cx.pools.shapes.len(), rss()
                );
            }),
            ["console"] => vm.enter(|cx| {
                for l in cx.console.take() {
                    println!("ok {l}");
                }
            }),
            ["rest", ms] => { turns(&mut vm, ms.parse().unwrap(), |_| false); println!("ok"); }
            _ => println!("err what?"),
        }
    }
}
