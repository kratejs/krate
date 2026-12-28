//! logic <dist> <out dir> <krate-js-rt dir>: which pages of a built site run
//! compiled, and the crates of its logic. Then build `krate_app_logic` there.

use krate_native_logic::plan::{self, Runs};
use krate_native_logic::project::{Runtime, write};
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dist, out, rt] = &args[..] else {
        eprintln!("usage: logic <dist> <out dir> <krate-js-rt dir>");
        std::process::exit(2);
    };
    let mut plan = plan::plan(Path::new(dist), &plan::platform()).expect("a built site");
    // Names from the bundler make functions of the runtime direct.
    let names = std::env::var_os("KRATE_CHUNK_NAMES");
    if let Some(dir) = names.filter(|_| std::env::var("KRATE_LOGIC").as_deref() != Ok("plain")) {
        plan.read_names(Path::new(&dir));
    }
    let (mut compiled, mut beside, mut engine) = (0, 0, 0);
    for (page, p) in &plan.pages {
        match &p.runs {
            Runs::Compiled => compiled += 1,
            Runs::Beside(s) => {
                beside += 1;
                println!("{page}: beside an engine for {}", s.join(", "));
            }
            Runs::Engine(why) => {
                engine += 1;
                println!("{page}: on the engine: {}", why.join("; "));
            }
        }
    }
    let w = write(&plan, Path::new(out), &Runtime::Path(Path::new(rt)))
        .expect("a directory to write to");
    for u in &w.unsupported {
        println!("throws when it runs: {u}");
    }
    for why in &w.without {
        println!("not direct: {why}");
    }
    println!("{} functions of the runtime are direct code", w.direct);
    println!(
        "{compiled} pages compiled, {beside} beside an engine, {engine} on the engine; {} crates, {} functions from {} bytes of JavaScript",
        w.crates.len(),
        w.functions,
        w.javascript
    );
}
