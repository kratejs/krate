//! test262 <test262 dir> <out dir> <krate-js-rt dir> <list> [per crate]
//!
//! Writes a workspace with the listed tests of test262 compiled: crates of
//! `per crate` tests each and the runner `tools/test262/run.rs`. The harness
//! files the tests include are modules of their own that set globals. See
//! `tools/test262/test262.py`, which picks the list and reads the results.

use krate_native_logic::compile::{Exports, Output, compile, exports};
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;
use std::path::Path;

fn rust(source: &str, ty: SourceType) -> Result<Output, String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, ty).parse();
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
    Ok(compile(&parsed.program, &s, source, "m.js", &e))
}

fn write(path: &Path, text: &str) {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return;
    }
    std::fs::create_dir_all(path.parent().expect("a directory")).expect("writable");
    std::fs::write(path, text).expect("writable");
}

/// The words of `key: [a, b]` or of a list below `key:` in the front matter.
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
        return inline
            .trim_end_matches(']')
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    lines
        .map_while(|l| l.trim().strip_prefix("- ").map(str::to_string))
        .collect()
}

/// A harness file as a module that gives its names to every module.
fn global_harness(source: &str) -> String {
    let mut out = source.to_string();
    for line in source.lines() {
        for word in ["function ", "async function ", "var ", "const ", "let ", "class "] {
            if let Some(rest) = line.strip_prefix(word) {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
                    .collect();
                if !name.is_empty() {
                    let _ = write!(out, "\nglobalThis.{name} = {name};");
                }
            }
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [suite, out, rt, list, rest @ ..] = &args[..] else {
        eprintln!("usage: test262 <test262 dir> <out dir> <krate-js-rt dir> <list> [per crate]");
        std::process::exit(2);
    };
    let (suite, out) = (Path::new(suite), Path::new(out));
    let per: usize = rest.first().and_then(|n| n.parse().ok()).unwrap_or(250);
    let list = std::fs::read_to_string(list).expect("the list");
    let tests: Vec<&str> = list
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let manifest = |name: &str, deps: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[dependencies]\nkrate-js-rt = {{ path = {rt:?} }}\n{deps}"
        )
    };
    let lib = |name: &str, text: &str| {
        write(
            &out.join(name).join("src/lib.rs"),
            &format!("#![allow(warnings)]\n#![forbid(unsafe_code)]\n{text}"),
        );
        write(&out.join(name).join("Cargo.toml"), &manifest(name, ""));
    };

    let mut harness: BTreeMap<String, String> = BTreeMap::new();
    let mut skipped = String::new();
    let mut crates = Vec::new();
    let mut wanted = BTreeSet::from(["assert.js".to_string(), "sta.js".to_string()]);
    let mut all = String::new();
    for (c, chunk) in tests.chunks(per).enumerate() {
        let name = format!("b{c}");
        let mut text = String::new();
        let mut table = String::new();
        for (i, path) in chunk.iter().enumerate() {
            let n = c * per + i;
            let source = std::fs::read_to_string(suite.join("test").join(path)).unwrap_or_default();
            // The sample excludes modules and sloppy-only tests. Even in
            // strict scripts, top-level this is the global object.
            let strict = format!("\"use strict\";\n{source}");
            let output = match rust(&strict, SourceType::script()) {
                Ok(o) if o.unsupported.is_empty() => o,
                Ok(o) => {
                    let _ = writeln!(skipped, "{path}\tnot compiled: {}", o.unsupported[0]);
                    continue;
                }
                Err(e) => {
                    let _ = writeln!(skipped, "{path}\t{e}");
                    continue;
                }
            };
            write(
                &out.join(&name).join(format!("src/t{n}.rs")),
                &format!("#![allow(warnings)]\n{}", output.code),
            );
            let _ = writeln!(text, "mod t{n};");
            let mut includes = vec!["assert.js".to_string(), "sta.js".to_string()];
            if listed(&source, "flags").iter().any(|f| f == "async") {
                includes.push("doneprintHandle.js".into());
            }
            includes.extend(listed(&source, "includes"));
            wanted.extend(includes.iter().cloned());
            let includes: Vec<String> = includes
                .iter()
                .map(|f| format!("\"{f}\""))
                .collect();
            let _ = writeln!(
                table,
                "    ({n}, {path:?}, &[{}], &t{n}::MOD),",
                includes.join(", ")
            );
        }
        let _ = writeln!(
            text,
            "use krate_js_rt::rt::ModInfo;\npub static TESTS: &[(usize, &str, &[&str], &ModInfo)] = &[\n{table}];"
        );
        lib(&name, &text);
        let _ = writeln!(all, "{name} = {{ path = \"../{name}\" }}");
        crates.push(name);
    }
    for file in &wanted {
        let source = std::fs::read_to_string(suite.join("harness").join(file)).unwrap_or_default();
        match rust(&global_harness(&source), SourceType::mjs()) {
            Ok(o) if o.unsupported.is_empty() => {
                harness.insert(file.clone(), o.code);
            }
            _ => eprintln!("harness file not compiled: {file}"),
        }
    }
    let mut text = String::new();
    let mut table = String::new();
    for (i, (file, code)) in harness.iter().enumerate() {
        write(
            &out.join("harness/src").join(format!("h{i}.rs")),
            &format!("#![allow(warnings)]\n{code}"),
        );
        let _ = writeln!(text, "mod h{i};");
        let _ = writeln!(table, "    ({file:?}, &h{i}::MOD),");
    }
    let _ = writeln!(
        text,
        "use krate_js_rt::rt::ModInfo;\npub static FILES: &[(&str, &ModInfo)] = &[\n{table}];"
    );
    lib("harness", &text);

    let tables: Vec<String> = crates.iter().map(|c| format!("{c}::TESTS")).collect();
    write(
        &out.join("app/Cargo.toml"),
        &manifest("run262", &format!("harness = {{ path = \"../harness\" }}\n{all}")),
    );
    write(
        &out.join("app/src/main.rs"),
        &format!(
            "{}\nstatic TABLES: &[&[Test]] = &[{}];\n",
            include_str!("../../tools/test262/run.rs"),
            tables.join(", ")
        ),
    );
    write(
        &out.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"harness\", \"b*\"]\n",
    );
    write(&out.join("skipped.tsv"), &skipped);
    println!(
        "{} tests in {} crates, {} not compiled",
        tests.len(),
        crates.len(),
        skipped.lines().count()
    );
}
