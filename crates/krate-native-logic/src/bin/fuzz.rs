//! fuzz <programs dir> <out dir> <krate-js-rt dir> [per crate]
//!
//! Writes a workspace with every `.js` of a directory compiled, each a module
//! of its own, and the runner `tools/fuzz/run.rs`. `tools/fuzz/fuzz.mjs`
//! writes the programs and compares what they print with Node.

use krate_native_logic::compile::{Exports, compile, exports};
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;

fn rust(source: &str) -> Result<String, String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::mjs()).parse();
    if let Some(e) = parsed.diagnostics.first() {
        return Err(format!("does not parse: {e}"));
    }
    let s = SemanticBuilder::new()
        .build(&parsed.program)
        .semantic
        .into_scoping();
    let e: HashMap<String, Exports> = [(
        "m.js".to_string(),
        exports(&parsed.program, &s, "crate".to_string()),
    )]
    .into();
    let o = compile(&parsed.program, &s, source, "m.js", &e);
    match o.unsupported.first() {
        Some(u) => Err(format!("not compiled: {u}")),
        None => Ok(format!("#![allow(warnings)]\n{}", o.code)),
    }
}

fn write(path: &Path, text: &str) {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return;
    }
    std::fs::create_dir_all(path.parent().expect("a directory")).expect("writable");
    std::fs::write(path, text).expect("writable");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [programs, out, rt, rest @ ..] = &args[..] else {
        eprintln!("usage: fuzz <programs dir> <out dir> <krate-js-rt dir> [per crate]");
        std::process::exit(2);
    };
    let (programs, out) = (Path::new(programs), Path::new(out));
    let per: usize = rest.first().and_then(|n| n.parse().ok()).unwrap_or(50);
    let mut names: Vec<String> = std::fs::read_dir(programs)
        .expect("the programs")
        .filter_map(|f| f.ok()?.file_name().into_string().ok())
        .filter_map(|f| f.strip_suffix(".js").map(str::to_string))
        .filter(|f| f != "prelude")
        .collect();
    names.sort();
    let manifest = |name: &str, deps: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[dependencies]\nkrate-js-rt = {{ path = {rt:?} }}\n{deps}"
        )
    };
    let read = |name: &str| std::fs::read_to_string(programs.join(format!("{name}.js"))).expect("readable");
    let mut skipped = String::new();
    let mut crates = Vec::new();
    let mut deps = String::new();
    for (c, chunk) in names.chunks(per).enumerate() {
        let name = format!("b{c}");
        let (mut text, mut table) = (String::new(), String::new());
        for (i, program) in chunk.iter().enumerate() {
            let source = read(program);
            let code = std::panic::catch_unwind(|| rust(&source))
                .unwrap_or_else(|_| Err("the compiler panics".into()));
            match code {
                Ok(code) => {
                    write(&out.join(&name).join(format!("src/t{i}.rs")), &code);
                    let _ = writeln!(text, "mod t{i};");
                    let _ = writeln!(table, "    ({program:?}, &t{i}::MOD),");
                }
                Err(why) => {
                    let _ = writeln!(skipped, "{program}\t{why}");
                }
            }
        }
        let _ = writeln!(
            text,
            "use krate_js_rt::rt::ModInfo;\npub static PROGRAMS: &[(&str, &ModInfo)] = &[\n{table}];"
        );
        write(&out.join(&name).join("src/lib.rs"), &format!("#![allow(warnings)]\n#![forbid(unsafe_code)]\n{text}"));
        write(&out.join(&name).join("Cargo.toml"), &manifest(&name, ""));
        let _ = writeln!(deps, "{name} = {{ path = \"../{name}\" }}");
        crates.push(name);
    }
    write(&out.join("prelude/src/lib.rs"), &rust(&read("prelude")).expect("the prelude compiles"));
    write(&out.join("prelude/Cargo.toml"), &manifest("prelude", ""));
    let tables: Vec<String> = crates.iter().map(|c| format!("{c}::PROGRAMS")).collect();
    write(&out.join("app/Cargo.toml"), &manifest("fuzzrun", &format!("prelude = {{ path = \"../prelude\" }}\n{deps}")));
    write(
        &out.join("app/src/main.rs"),
        &format!("{}\nstatic TABLES: &[&[Program]] = &[{}];\n", include_str!("../../tools/fuzz/run.rs"), tables.join(", ")),
    );
    // The runtime is optimised: rounds in an unoptimised one take very long.
    write(
        &out.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"prelude\", \"b*\"]\n\n[profile.dev.package.krate-js-rt]\nopt-level = 2\n",
    );
    write(&out.join("skipped.tsv"), &skipped);
    println!("{} programs in {} crates, {} not compiled", names.len(), crates.len(), skipped.lines().count());
}
