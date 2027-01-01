//! `<Icon>` in the browser's code. The pages have their icons in the HTML;
//! the browser needs the pictures only of the tags it can render itself.
//!
//! A name written on a tag is compiled to a marker, which [`ClientIcons::apply`]
//! replaces with the picture: it is in the module that shows it, and is
//! left out of the bundle with it. Any other tag looks its name up in a
//! table ([`ClientIcons::table`]) of the icons the browser's modules can
//! name: those the pages rendered with their tags, and the strings they
//! write where a name is read from.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use crate::app::{CompiledPage, PageHooks, ships_entry};
use crate::client::{ClientCompiler, CompiledModule};
use crate::tiers::TierAnalyzer;

/// What the ids of the modules with a page's pictures have.
const ICONS: &str = "-icons/";
/// The helper of a tag whose name is computed.
const NAMED: &str = "iconNamed";

#[derive(Debug, Default)]
pub(crate) struct ClientIcons {
    /// The pictures written on tags, as JavaScript.
    written: BTreeMap<String, String>,
    /// The pictures of computed names, as a JavaScript object.
    pub table: Option<String>,
    /// The same for each page, by slug, in parts that pages share.
    pages: BTreeMap<String, Vec<Arc<str>>>,
}

impl ClientIcons {
    pub fn collect(
        compiled: &[CompiledPage],
        modules: &BTreeMap<String, Arc<CompiledModule>>,
        tiers: &TierAnalyzer,
        compiler: &ClientCompiler,
        hooks: &dyn PageHooks,
    ) -> Self {
        let js = |name: &str| hooks.client_icon(name).map(|icon| icon.to_string());
        let written = modules
            .values()
            .flat_map(|m| &m.client.icon_names)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|name| Some((name.clone(), js(name)?)))
            .collect();
        let named = |m: &CompiledModule| m.client.client.contains(NAMED);
        let mut table = None;
        let mut pages = BTreeMap::new();
        if modules.values().any(|m| named(m)) {
            let all: Vec<&CompiledPage> = compiled.iter().collect();
            let reached = reached(&all, tiers, compiler);
            // A package of the workspace is compiled under its own path.
            let real = |p: &str| -> String {
                krate_diag::paths::canonicalize(std::path::Path::new(p)).map_or_else(
                    |_| p.to_owned(),
                    |p| krate_diag::paths::native(p).to_string_lossy().into_owned(),
                )
            };
            let is_named = |p: &String| {
                let m = modules.get(p).or_else(|| modules.get(&real(p)));
                m.is_some_and(|m| named(m))
            };
            // The modules with such tags, by each of their paths.
            let mut tags: BTreeSet<String> = BTreeSet::new();
            for p in reached.iter().filter(|p| is_named(p)) {
                tags.extend([p.clone(), real(p)]);
            }
            if !tags.is_empty() {
                let sources: Vec<(String, String)> = reached
                    .iter()
                    .filter_map(|p| Some((p.clone(), source_of(compiled, p, compiler)?)))
                    .collect();
                let possible = crate::server_icons::possible_names(&sources);
                let object = |names: &BTreeSet<&String>| {
                    let entries: Vec<String> = names
                        .iter()
                        .filter_map(|n| Some(format!("{}: {}", serde_json::json!(n), js(n)?)))
                        .collect();
                    (!entries.is_empty()).then(|| format!("{{ {} }}", entries.join(", ")))
                };
                // Another module's tags have their pictures.
                let rendered = |c: &'_ CompiledPage| -> Vec<String> {
                    c.rendered_icons
                        .iter()
                        .filter(|(module, _)| tags.contains(module))
                        .map(|(_, name)| name.clone())
                        .collect()
                };
                let shown: BTreeSet<String> = compiled.iter().flat_map(rendered).collect();
                table = object(&possible.values().flatten().chain(&shown).collect());
                let parts: BTreeMap<&String, Arc<str>> = possible
                    .iter()
                    .filter_map(|(p, names)| Some((p, object(&names.iter().collect())?.into())))
                    .collect();
                // The pages of a route have one script.
                let mut routes: BTreeMap<Vec<&PathBuf>, Vec<&CompiledPage>> = BTreeMap::new();
                for c in compiled.iter().filter(|c| ships_entry(c) && !c.server_only) {
                    let files = c.page.layouts.iter().chain([&c.page.source]);
                    routes.entry(files.collect()).or_default().push(c);
                }
                for same in routes.into_values() {
                    let own = self::reached(&same[..1], tiers, compiler);
                    if !own.iter().any(|p| tags.contains(p)) {
                        continue;
                    }
                    let mut all: Vec<Arc<str>> =
                        own.iter().filter_map(|p| parts.get(p).cloned()).collect();
                    let shown: BTreeSet<String> = same.iter().flat_map(|c| rendered(c)).collect();
                    let has = |n: &String| {
                        let mut all = own.iter().filter_map(|p| possible.get(p));
                        all.any(|names| names.contains(n))
                    };
                    all.extend(object(&shown.iter().filter(|n| !has(n)).collect()).map(Into::into));
                    for c in same {
                        pages.insert(c.page.slug.clone(), all.clone());
                    }
                }
            }
        }
        ClientIcons {
            written,
            table,
            pages,
        }
    }

    /// The pictures of the names a page's own modules can compute, as modules
    /// that fill the table of `helpers`, by id.
    pub fn modules_of(&self, slug: &str, helpers: &str) -> Vec<(String, String)> {
        let parts = self.pages.get(slug).into_iter().flatten();
        parts
            .map(|object| {
                let hash = crate::app::content_hash(object.as_bytes());
                let code = format!(
                    "import {{ iconAssets }} from {helpers:?};\nfor (const [name, icon] of Object.entries({object})) iconAssets.set(name, icon);\n"
                );
                (format!("{helpers}{ICONS}{hash}"), code)
            })
            .collect()
    }

    /// The code of a client module with the pictures of its tags. One that
    /// several tags show is a constant, on the first line so that the others
    /// keep their numbers.
    pub fn apply<'c>(&self, code: &'c str) -> Cow<'c, str> {
        let mut uses: BTreeMap<String, usize> = BTreeMap::new();
        krate_renderer::client::replace_icons(code, |name| {
            *uses.entry(name.to_owned()).or_default() += 1;
            None
        });
        if uses.is_empty() {
            return Cow::Borrowed(code);
        }
        let mut shared = String::new();
        let mut names: BTreeMap<String, String> = BTreeMap::new();
        for (name, _) in uses.iter().filter(|(_, n)| **n > 1) {
            if let Some(js) = self.written.get(name) {
                let id = format!("$krateIcon{}", names.len());
                shared.push_str(&format!("const {id} = {js}; "));
                names.insert(name.clone(), id);
            }
        }
        let out = krate_renderer::client::replace_icons(code, |name| {
            names.get(name).or_else(|| self.written.get(name)).cloned()
        });
        Cow::Owned(shared + &out)
    }

    /// The pictures, for cache keys of what is built with them.
    pub fn key(&self) -> String {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        for (name, js) in &self.written {
            h.update(format!("{name}\0{js}\0"));
        }
        format!("{:x}", h.finalize())
    }
}

/// The modules the entries of the pages import: of an async page, its Krate
/// islands and not its server components.
fn reached(
    pages: &[&CompiledPage],
    tiers: &TierAnalyzer,
    compiler: &ClientCompiler,
) -> BTreeSet<String> {
    let mut queue: Vec<String> = Vec::new();
    for c in pages.iter().filter(|c| ships_entry(c)) {
        if c.server_only {
            for island in c.server_islands.iter().flat_map(|a| &a.islands) {
                let path = crate::server_islands::island_module_path(island);
                for specifier in imports_of(&path, &island.source) {
                    // The component itself is imported by its path.
                    if std::path::Path::new(&specifier).is_absolute() {
                        queue.push(specifier);
                    } else {
                        queue.extend(tiers.resolve(&island.module, &specifier));
                    }
                }
                queue.push(path);
            }
        } else {
            let entry = c.page.layouts.iter().chain([&c.page.source]);
            queue.extend(entry.map(|p| p.to_string_lossy().into_owned()));
        }
    }
    let mut seen = BTreeSet::new();
    while let Some(path) = queue.pop() {
        if crate::server_icons::is_scanned(&path, compiler) && seen.insert(path.clone()) {
            queue.extend(tiers.import_targets(&path));
        }
    }
    seen
}

/// What an island's module imports.
fn imports_of(path: &str, source: &str) -> Vec<String> {
    krate_frontend::with_allocator(|alloc| {
        let st = crate::islands::source_type(path);
        let program = oxc_parser::Parser::new(alloc, source, st).parse().program;
        krate_frontend::graph::module_info(&program, source, path)
            .imports
            .into_iter()
            .filter(|r| !r.type_only && !r.elided)
            .map(|r| r.specifier)
            .collect()
    })
}

/// The source of a module, also of an island's, which is no file.
fn source_of(compiled: &[CompiledPage], path: &str, compiler: &ClientCompiler) -> Option<String> {
    if !path.contains("__krate_island__") {
        return compiler.read(path).ok();
    }
    compiled
        .iter()
        .flat_map(|c| c.server_islands.iter().flat_map(|a| &a.islands))
        .find(|i| crate::server_islands::island_module_path(i) == path)
        .map(|i| i.source.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_of_several_tags_is_one_constant() {
        let icons = ClientIcons {
            written: [("a", "[1]"), ("b", "[2]")]
                .map(|(n, js)| (n.to_owned(), js.to_owned()))
                .into(),
            ..ClientIcons::default()
        };
        let code = r#"f("krate:icon/a", "krate:icon/b", "krate:icon/a", "krate:icon/gone");"#;
        assert_eq!(
            icons.apply(code),
            r#"const $krateIcon0 = [1]; f($krateIcon0, [2], $krateIcon0, "gone");"#
        );
        assert!(matches!(icons.apply("f()"), Cow::Borrowed(_)));
    }
}
