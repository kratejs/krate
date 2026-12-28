//! Which function of a written chunk is which function of the runtime.
//!
//! A native build compiles the chunks to Rust and has some functions of the
//! runtime in Rust already (`krate-native-logic/src/direct.rs`). The minifier
//! renames and inlines, so this reads its source map and writes a file for
//! each chunk, named after it: chunk names have a hash of the content. The
//! chunks themselves stay as they are.

use oxc_ast::ast::*;
use oxc_span::{SourceType, Span};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Asks for the names of the chunks bundled from now on, in `dir`.
pub fn write_to(dir: PathBuf) {
    *DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir);
}

/// Where the names go: as `write_to` said, or `KRATE_CHUNK_NAMES`.
pub(crate) fn dir() -> Option<PathBuf> {
    static ENV: OnceLock<Option<PathBuf>> = OnceLock::new();
    let env = || std::env::var_os("KRATE_CHUNK_NAMES").map(PathBuf::from);
    let asked = DIR.lock().unwrap_or_else(|e| e.into_inner()).clone();
    asked.or_else(|| ENV.get_or_init(env).clone())
}

/// A module of the runtime by its short name: `signal` for `dist/signal.js`.
fn module_of(source: &str) -> Option<&str> {
    let source = source.split(['?', '\0']).next().unwrap_or(source);
    if source.ends_with("krate:client") {
        return Some("client");
    }
    let (dir, file) = source.rsplit_once(['/', '\\'])?;
    let dir = dir.replace('\\', "/");
    let ours = dir.ends_with("@krate/runtime/dist") || dir.ends_with("packages/runtime/dist");
    ours.then(|| file.strip_suffix(".js")).flatten()
}

/// What a module declares at its top: name, where the name is, and all of it.
fn tops(program: &Program<'_>) -> Vec<(String, u32, Span)> {
    let mut out = Vec::new();
    let mut declaration = |d: &Declaration<'_>| match d {
        Declaration::FunctionDeclaration(f) => {
            if let Some(id) = &f.id {
                out.push((id.name.to_string(), id.span.start, f.span));
            }
        }
        Declaration::VariableDeclaration(v) => {
            for d in &v.declarations {
                if let BindingPattern::BindingIdentifier(id) = &d.id {
                    out.push((id.name.to_string(), id.span.start, d.span));
                }
            }
        }
        _ => {}
    };
    for s in &program.body {
        if let Some(d) = s.as_declaration() {
            declaration(d);
        } else if let Statement::ExportDeclaration(e) = s {
            declaration(&e.declaration);
        }
    }
    out
}

/// A hash for what each name at the top of a module declares. It is that of
/// the code as one printer writes it, so comments and layout do not count.
pub fn hashes(code: &str) -> BTreeMap<String, String> {
    use sha2::Digest as _;
    let allocator = oxc_allocator::Allocator::default();
    let print = |text: &str| {
        let options = oxc_parser::ParseOptions {
            preserve_parens: false,
            ..Default::default()
        };
        let text = allocator.alloc_str(text);
        let program = oxc_parser::Parser::new(&allocator, text, SourceType::mjs())
            .with_options(options)
            .parse()
            .program;
        let comments = oxc_codegen::CommentOptions::disabled();
        let options = oxc_codegen::CodegenOptions {
            comments,
            ..Default::default()
        };
        let printed = oxc_codegen::Codegen::new().with_options(options);
        printed.build(&program).code
    };
    let text = allocator.alloc_str(&print(code));
    let program = oxc_parser::Parser::new(&allocator, text, SourceType::mjs())
        .parse()
        .program;
    tops(&program)
        .into_iter()
        .map(|(name, _, span)| {
            let hash = sha2::Sha256::digest(span.source_text(text));
            let hash = hash.iter().take(6).map(|b| format!("{b:02x}")).collect();
            (name, hash)
        })
        .collect()
}

/// Positions of a source map as offsets.
struct Lines<'t> {
    text: &'t str,
    starts: Vec<usize>,
}
impl<'t> Lines<'t> {
    fn new(text: &'t str) -> Self {
        let next = text.match_indices('\n').map(|(i, _)| i + 1);
        Lines {
            text,
            starts: std::iter::once(0).chain(next).collect(),
        }
    }
    fn offset(&self, line: u32, col: u32) -> Option<u32> {
        let start = *self.starts.get(line as usize)?;
        let rest = &self.text[start..];
        if rest.as_bytes().get(..col as usize)?.is_ascii() {
            return Some(start as u32 + col);
        }
        let mut units = 0;
        for (i, c) in rest.char_indices() {
            if units >= col {
                return Some((start + i) as u32);
            }
            units += c.len_utf16() as u32;
        }
        None
    }
}

/// `is <name in the chunk> <module>#<name>` for each top-level name, and
/// `has <name in the chunk> <module>#<name>` for code of another function
/// that is in it. `-` is the code of the module itself. `src` has the hash
/// of the source of each function that is in the chunk.
pub(crate) fn names(code: &str, map: &rolldown_sourcemap::SourceMap) -> String {
    let allocator = oxc_allocator::Allocator::default();
    let parse = |text: &str| {
        let text = allocator.alloc_str(text);
        let p = oxc_parser::Parser::new(&allocator, text, SourceType::mjs()).parse();
        tops(&p.program)
    };
    let mut sources = BTreeMap::new();
    let mut texts = BTreeMap::new();
    let contents: Vec<_> = map.get_sources().zip(map.get_source_contents()).collect();
    for (id, (source, content)) in contents.iter().enumerate() {
        if let (Some(module), Some(text)) = (source.and_then(module_of), content) {
            sources.insert(id as u32, (module, Lines::new(text), parse(text)));
            texts.insert(module, *text);
        }
    }
    let mut out = String::new();
    if sources.is_empty() {
        return out;
    }
    let chunk = parse(code);
    let lines = Lines::new(code);
    let within = |all: &[(String, u32, Span)], at: u32| {
        let i = all.partition_point(|t| t.2.start <= at).checked_sub(1)?;
        (at < all[i].2.end).then_some(i)
    };
    let mut is = BTreeMap::new();
    let mut has = BTreeSet::new();
    for t in map.get_tokens() {
        let Some((module, text, names)) = t.get_source_id().and_then(|s| sources.get(&s)) else {
            continue;
        };
        let (Some(dst), Some(src)) = (
            lines.offset(t.get_dst_line(), t.get_dst_col()),
            text.offset(t.get_src_line(), t.get_src_col()),
        ) else {
            continue;
        };
        let to = within(&chunk, dst).map(|i| &chunk[i]);
        let from = within(names, src).map(|i| &names[i]);
        let from_name = format!("{module}#{}", from.map_or("-", |f| &f.0));
        if let (Some(to), Some(from)) = (to, from)
            && to.1 == dst
            && from.1 == src
        {
            is.insert(to.0.clone(), from_name.clone());
        }
        has.insert((to.map_or("-".to_string(), |t| t.0.clone()), from_name));
    }
    for (name, what) in &is {
        let _ = writeln!(out, "is {name} {what}");
    }
    let used: BTreeSet<String> = has.iter().map(|h| h.1.clone()).collect();
    for (module, text) in texts {
        for (name, hash) in hashes(text) {
            let what = format!("{module}#{name}");
            if used.contains(&what) {
                let _ = writeln!(out, "src {what} {hash}");
            }
        }
    }
    for (name, what) in has {
        if is.get(&name) != Some(&what) {
            let _ = writeln!(out, "has {name} {what}");
        }
    }
    out
}

/// Writes the names of the chunks of a bundle, which may be from the cache.
pub(crate) fn save(out: &crate::BundleOutput) {
    let Some(dir) = dir() else { return };
    for f in out.files.iter().filter(|f| !f.names.is_empty()) {
        let name = f.path.rsplit('/').next().unwrap_or(&f.path);
        let _ = std::fs::create_dir_all(&dir);
        // Without its names a chunk is compiled as plain JavaScript.
        let _ = std::fs::write(dir.join(format!("{name}.names")), &f.names);
    }
}

/// The hashes of what stands for functions of the runtime at `dist` in builds
/// that do not use their features, by module and name.
pub fn left_out(dist: &std::path::Path) -> BTreeMap<String, String> {
    use crate::lean_runtime::{Feature, virtual_modules};
    let all = BTreeSet::from([Feature::Refs, Feature::Controls]);
    let mut out = BTreeMap::new();
    for (file, code) in virtual_modules(dist, &all).into_iter().flatten() {
        let Some(module) = module_of(&file) else {
            continue;
        };
        for (name, hash) in hashes(&code) {
            out.insert(format!("{module}#{name}"), hash);
        }
    }
    out
}
