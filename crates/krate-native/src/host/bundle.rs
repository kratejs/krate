//! The bundles with host code: one script for the QuickJS runtime of the shell,
//! and an ES module for each other runtime.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use krate_bundler::{
    BundleRequest, Bundler, EntryPoint, Platform, ResolveHook, ScriptForm, ScriptOptions,
    SourceTransform,
};
use krate_diag::Diagnostic;
use krate_frontend::Resolver;
use krate_jseval::tiers;
use oxc_sourcemap::{SourceMap, SourceMapBuilder};

use super::islands::{Graph, installed_in};
use super::{QUICKJS, Registration, Unit, compat, stub};
use crate::project::{Project, SourceFile, relative};

const BUNDLE: &str = "KR7192";
const NODE_BUILTIN: &str = "KR7230";

const ENTRY: &str = "krate-host:entry";
const CHILD_RUNTIME: &str = "krate-hostchild:runtime";
/// The program that serves host code outside of the shell.
const CHILD_SOURCE: &str = include_str!("../../../../packages/native/hostchild/hostchild.mjs");

/// Packages written for CommonJS ask for the built-in modules of Node with
/// `require`, which an ES module does not have.
pub const CHILD_BANNER: &str =
    "import { createRequire as __krateCreateRequire } from \"node:module\";
const require = __krateCreateRequire(import.meta.url);";

/// Decorators such as `@host` are no syntax of any runtime.
struct Blank;

impl SourceTransform for Blank {
    fn transform(&self, path: &str, source: &str) -> Option<Result<String, Vec<Diagnostic>>> {
        let scan = tiers::scan_tiers(Path::new(path), source)?;
        Some(Ok(scan.source))
    }
}

/// Finds the files of the project, by their paths or by its path aliases. The
/// bundler would escape a `#` in a path, which is then the name of no file.
struct Files(Resolver);

impl ResolveHook for Files {
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String> {
        if !specifier.starts_with('.') {
            self.0.matches_path_alias(specifier)?;
        }
        self.0.try_resolve(importer, specifier)
    }
}

/// A finished bundle.
pub struct Script {
    pub code: String,
    /// Names the files of the project by their paths below the root, and the
    /// lines of inline functions by those of their pages.
    pub map: String,
    pub graph: Graph,
}

pub struct Bundles<'b> {
    pub project: &'b Project<'b>,
    pub bundler: &'b dyn Bundler,
    pub resolver: &'b Resolver,
    /// The modules with functions that were in the UI, by their ids.
    pub units: &'b BTreeMap<String, Unit>,
}

impl Bundles<'_> {
    /// The path of a module below the root, or of the page it was cut from.
    pub fn shown(&self, id: &str) -> String {
        match self.units.get(id) {
            Some(unit) => unit.file.rel.clone(),
            None => relative(self.project.root, Path::new(id)),
        }
    }

    /// Bundles host functions for a runtime.
    pub fn make(&self, all: &[Registration], runtime: &str) -> Result<Script, Vec<Diagnostic>> {
        let modules: BTreeSet<&str> = all.iter().map(|r| &*r.from).collect();
        self.of_entry(stub::entry(all, runtime != QUICKJS), &modules, runtime)
    }

    /// Bundles a worker, which is a module that runs in a process of its own.
    pub fn worker(&self, module: &str, runtime: &str) -> Result<Script, Vec<Diagnostic>> {
        let entry = stub::worker(module);
        self.of_entry(entry, &BTreeSet::from([module]), runtime)
    }

    /// Bundles an entry that imports the modules.
    fn of_entry(
        &self,
        entry: String,
        modules: &BTreeSet<&str>,
        runtime: &str,
    ) -> Result<Script, Vec<Diagnostic>> {
        let child = runtime != QUICKJS;
        let root = self.project.root;
        let mut request = BundleRequest::new(Platform::Node, root);
        let units = self.units.iter();
        let units = units.map(|(id, unit)| (id.clone(), unit.split.host.clone()));
        request.virtual_modules = units.collect();
        request.virtual_modules.insert(ENTRY.into(), entry);
        if child {
            let source = CHILD_SOURCE.to_owned();
            request.virtual_modules.insert(CHILD_RUNTIME.into(), source);
        }
        request.entries = vec![EntryPoint {
            name: "host".into(),
            module: ENTRY.into(),
        }];
        // Deno knows the modules of Node only by their full names.
        let builtins = krate_frontend::resolve::NODE_BUILTINS.iter();
        request.alias = builtins
            .map(|name| (format!("{name}$"), format!("node:{name}")))
            .collect();
        // For the entry, which has no path that `Files` could start from.
        let modules = modules.iter().map(|m| (format!("{m}$"), (*m).to_owned()));
        request.alias.extend(modules);
        request.define = vec![("process.env.NODE_ENV".into(), "\"production\"".into())];
        request.transform = Some(Arc::new(Blank));
        request.resolve_hook = Some(Arc::new(Files(self.resolver.clone())));
        request.minify = false;
        request.single_file = true;
        request.entry_names = "[name].js".into();
        let conditions: &[&str] = match runtime {
            QUICKJS => &["import", "default"],
            "bun" => &["bun", "node", "import", "default"],
            "deno" => &["deno", "node", "import", "default"],
            _ => &["node", "import", "default"],
        };
        request.script = Some(ScriptOptions {
            form: if child {
                ScriptForm::Module
            } else {
                ScriptForm::Enclosed
            },
            target: if child { "es2022" } else { "es2020" }.into(),
            conditions: conditions.iter().map(|c| (*c).to_owned()).collect(),
            main_fields: (!child).then(|| vec!["module".into(), "main".into()]),
            banner: if child {
                CHILD_BANNER.into()
            } else {
                String::new()
            },
        });
        let out = self.bundler.bundle(&request);
        let out = out.map_err(|errors| self.errors(errors))?;
        let text = |path: &str| {
            let file = out.file(path).map(|f| f.contents.clone());
            file.and_then(|c| String::from_utf8(c).ok())
        };
        let (Some(code), Some(map)) = (text("host.js"), text("host.js.map")) else {
            let message = "the bundler made no host bundle";
            return Err(vec![Diagnostic::error(message).with_code(BUNDLE)]);
        };
        Ok(Script {
            code,
            map: self.project_map(&map),
            graph: out.graph,
        })
    }

    /// Errors of the bundler, in the files that people wrote.
    fn errors(&self, errors: Vec<Diagnostic>) -> Vec<Diagnostic> {
        let shown = |mut e: Diagnostic| {
            e.message = format!("host bundle: {}", e.message);
            if e.code.is_empty() {
                e = e.with_code(BUNDLE);
            }
            if e.hint.is_empty() {
                e.hint = "host code is bundled as one script: fix the error, or move the work to a Go host function".into();
            }
            let id = self.project.root.join(&e.file);
            let id = id.to_string_lossy().into_owned();
            if let Some(unit) = self.units.get(&id) {
                let line = unit.split.origin(usize::try_from(e.line).unwrap_or(1));
                let at = unit.file.at_line(line, BUNDLE, String::new(), "");
                (e.file, e.line, e.source) = (at.file, at.line, at.source);
            }
            e
        };
        errors.into_iter().map(shown).collect()
    }

    /// The map with the files of the project and not those of the bundler.
    fn project_map(&self, json: &str) -> String {
        let Ok(map) = SourceMap::from_json_string(json) else {
            return json.to_owned();
        };
        let root = self.project.root;
        // The bundler writes into a directory of this name, which never exists.
        let out = root.join("out");
        let mut units = Vec::new();
        let mut files: Vec<(String, String)> = Vec::new();
        for (source, content) in map.get_sources().zip(map.get_source_contents()) {
            let path = krate_diag::paths::native(out.join(source.unwrap_or_default()));
            let path = super::ui::plain(&path);
            let unit = self.units.get(&*path.to_string_lossy());
            units.push(unit);
            files.push(match unit {
                Some(unit) => (unit.file.rel.clone(), unit.file.text.clone()),
                None => (
                    relative(root, &path),
                    content.unwrap_or_default().to_owned(),
                ),
            });
        }
        let mut builder = SourceMapBuilder::default();
        let sources: Vec<u32> = files
            .iter()
            .map(|(name, text)| builder.add_source_and_content(name, text))
            .collect();
        for token in map.get_tokens() {
            let source = token.get_source_id();
            let (mut line, mut column) = (token.get_src_line(), token.get_src_col());
            if let Some(Some(unit)) = source.map(|s| units[s as usize]) {
                (line, column) = unit.split.origin_of(line, column);
            }
            let name = token.get_name_id().and_then(|n| map.get_name(n));
            let name = name.map(|n| builder.add_name(n));
            builder.add_token(
                token.get_dst_line(),
                token.get_dst_col(),
                line,
                column,
                source.map(|s| sources[s as usize]),
                name,
            );
        }
        builder.into_sourcemap().to_json_string()
    }

    /// QuickJS has none of Node's modules, so a call that needs one would fail.
    pub fn builtin_errors(&self, graph: &Graph) -> Vec<Diagnostic> {
        // One message for each package or file, with all it asks for.
        let mut asks: BTreeMap<String, (&str, BTreeSet<&str>)> = BTreeMap::new();
        for (id, imports) in graph {
            let builtins = imports.iter().filter(|i| i.starts_with("node:"));
            let builtins: BTreeSet<&str> = builtins.map(|b| &**b).collect();
            if builtins.is_empty() {
                continue;
            }
            let shown = self.shown(id);
            let who = installed_in(&shown).map_or(shown.clone(), str::to_owned);
            asks.entry(who)
                .or_insert((id, BTreeSet::new()))
                .1
                .extend(builtins);
        }
        let error = |(who, (id, builtins)): (String, (&str, BTreeSet<&str>))| {
            let shown = self.shown(id);
            let package = installed_in(&shown).is_some();
            let names: Vec<String> = builtins.iter().map(|b| format!("{b:?}")).collect();
            let more = names.len().saturating_sub(3);
            let mut list = names[..names.len().min(3)].join(", ");
            if more > 0 {
                list.push_str(&format!(" and {more} more"));
            }
            let message = if package {
                format!(
                    "host code imports the package {who}, which uses the Node built-in {list}; the embedded QuickJS runtime has no Node built-ins"
                )
            } else {
                format!(
                    "host code imports the Node built-in {list}; the embedded QuickJS runtime has no Node built-ins"
                )
            };
            let hint = format!(
                "run this code on a full runtime: add {{ {who:?}: \"node\" }} to native.host.islands, or set native.host.runtime to \"node\" (or \"bun\"/\"deno\"); a Go host function works too"
            );
            let first = builtins.first().copied().unwrap_or_default();
            self.at_import(id, first, message, &hint)
        };
        asks.into_iter().map(error).collect()
    }

    /// Warns of what the modules of a QuickJS bundle use and it does not have.
    pub fn missing_apis(&self, graph: &Graph) -> Vec<Diagnostic> {
        let mut told = BTreeSet::new();
        let mut out = Vec::new();
        for id in graph.keys() {
            if let Some(unit) = self.units.get(id) {
                let path = unit.file.path.clone();
                let text = unit.split.host.clone();
                let cut = SourceFile::new(self.project.root, path, text);
                for w in compat::check(&cut, &mut told) {
                    let line = unit.split.origin(usize::try_from(w.line).unwrap_or(1));
                    let at = unit.file.at_line(line, w.code.as_str(), w.message, &w.hint);
                    out.push(at.with_severity(w.severity));
                }
            } else if let Ok(text) = std::fs::read_to_string(id) {
                let f = SourceFile::new(self.project.root, id.into(), text);
                out.extend(compat::check(&f, &mut told));
            }
        }
        out
    }

    /// A diagnostic where a module imports a specifier.
    fn at_import(&self, id: &str, specifier: &str, message: String, hint: &str) -> Diagnostic {
        let bare = specifier.trim_start_matches("node:");
        let has = |line: &str| {
            let names = [specifier, bare];
            let quoted = names
                .iter()
                .flat_map(|n| [format!("\"{n}\""), format!("'{n}'")]);
            quoted.into_iter().any(|q| line.contains(&q))
        };
        if let Some(unit) = self.units.get(id) {
            let line = unit.file.text.lines().position(has).map_or(1, |n| n + 1);
            return unit.file.at_line(line, NODE_BUILTIN, message, hint);
        }
        let text = std::fs::read_to_string(id).unwrap_or_default();
        let line = text.lines().position(has).map_or(1, |n| n + 1);
        let file = SourceFile::new(self.project.root, id.into(), text);
        file.at_line(line, NODE_BUILTIN, message, hint)
    }
}
