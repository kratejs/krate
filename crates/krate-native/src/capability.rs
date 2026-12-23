//! Which permissions the code of an app needs, so that a build grants these and
//! no others.
//!
//! It reads the imports of `@krate/app/<module>` and the ids of the SDK in texts,
//! in the UI and in TypeScript host code. What cannot be told, such as a
//! namespace that is passed on, counts as the whole module. A call whose name is
//! made at run time is not seen. Go host code is trusted and needs none.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use krate_diag::Diagnostic;
use krate_frontend::graph::{BindingKind, ImportKind, module_info};
use krate_native_proto::ids::{SdkId, lookup, sdk_ids};
use krate_native_proto::permission::PermissionTable;
use oxc_ast::AstKind;
use oxc_ast::ast::{StringLiteral, TemplateLiteral};
use oxc_ast_visit::Visit;
use oxc_semantic::Semantic;
use rayon::prelude::*;

use crate::features::Uses;
use crate::placement::Placement;
use crate::project::{Project, SourceFile, is_script, names_of};

const NOT_ALLOWED: &str = "KR7210";
const PACKAGE: &str = "@krate/app/";
/// How many places the report has for a permission.
const SHOWN: usize = 3;

/// Where a permission is needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub file: String,
    pub line: i64,
    pub column: i64,
    /// In host code, and not in the UI.
    pub host: bool,
    /// The import or the id that needs it.
    pub symbol: String,
    text: String,
}

/// The permissions an app needs, with the places.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Needs(pub BTreeMap<String, Vec<Site>>);

/// Whether a list of permissions grants one, by itself or by what it implies.
pub fn covers(list: &[String], permission: &str) -> bool {
    // A name that does not exist is an error of the config.
    let granted = PermissionTable::default().expand_all(list);
    list.iter().any(|p| p == permission) || granted.is_ok_and(|all| all.contains(permission))
}

impl Needs {
    pub fn of(project: &Project<'_>, placement: &Placement) -> Self {
        let scripts = project.files.par_iter().filter(|f| is_script(&f.path));
        let found: Vec<Vec<(&SdkId, Site)>> = scripts
            .filter(|f| f.text.contains("krate/"))
            .map(|f| {
                let whole = placement.module(&f.path).is_some_and(|m| m.whole.is_some());
                Scan::file(f, whole)
            })
            .collect();
        let mut needs = Self::default();
        for (id, site) in found.into_iter().flatten() {
            if !id.permission.is_empty() {
                needs.add(&id.permission, site);
            }
        }
        needs
    }

    /// Adds a place, but one file tells of the same thing once.
    fn add(&mut self, permission: &str, site: Site) {
        let sites = self.0.entry(permission.to_owned()).or_default();
        if !sites
            .iter()
            .any(|s| s.file == site.file && s.symbol == site.symbol)
        {
            sites.push(site);
        }
    }

    /// Adds a permission that the config asks for and not the code.
    pub fn require(&mut self, permission: &str) {
        self.0.entry(permission.to_owned()).or_default();
    }

    /// Adds what pages ask the webview for. The shell refuses that to a window
    /// without the permission.
    pub fn add_webview(&mut self, uses: &Uses) {
        let (file, line) = uses.at.clone().unwrap_or_default();
        let site = |symbol: &str| Site {
            file: file.clone(),
            line: i64::try_from(line).unwrap_or(0),
            column: 1,
            host: false,
            symbol: symbol.into(),
            text: String::new(),
        };
        if uses.camera || uses.microphone {
            self.add("media", site("getUserMedia"));
        } else if uses.screen {
            self.add("media", site("getDisplayMedia"));
        }
        if uses.location {
            self.add("location", site("navigator.geolocation"));
        }
    }

    /// The names, without those that another one implies.
    pub fn permissions(&self) -> Vec<String> {
        let all: Vec<&String> = self.0.keys().collect();
        let others = |p: &String| -> Vec<String> {
            let others = all.iter().filter(|o| **o != p);
            others.map(|o| (*o).clone()).collect()
        };
        let kept = all.iter().filter(|p| !covers(&others(p), p));
        kept.map(|p| (*p).clone()).collect()
    }

    /// The places that need a permission, or one that it implies.
    pub fn sites(&self, permission: &str) -> Vec<&Site> {
        let own = self.0.get(permission).into_iter().flatten();
        let list = [permission.to_owned()];
        let implied = self.0.iter();
        let implied = implied.filter(|(o, _)| *o != permission && covers(&list, o));
        own.chain(implied.flat_map(|(_, s)| s)).collect()
    }

    /// The uses that the list of the config does not allow. An app without a
    /// list allows what it uses.
    pub fn refused(&self, allowed: &[String]) -> Vec<Diagnostic> {
        if allowed.is_empty() {
            return Vec::new();
        }
        let missing = self.0.iter().filter(|(p, _)| !covers(allowed, p));
        let each = missing.flat_map(|(permission, sites)| {
            sites.iter().map(move |s| {
                let message = format!(
                    "{} needs the {permission:?} permission, which native.permissions does not allow",
                    s.symbol
                );
                let hint = format!(
                    "add {permission:?} to native.permissions in the config, or remove the call"
                );
                Diagnostic::new(&s.file, s.line, s.column, message, hint, &s.text)
                    .with_code(NOT_ALLOWED)
            })
        });
        each.collect()
    }

    /// The permissions and where they come from, for people.
    pub fn report(&self, allowed: &[String]) -> String {
        let permissions = self.permissions();
        let mut out = String::new();
        if permissions.is_empty() {
            out.push_str("permissions: none needed (app.json grants nothing)\n");
        } else {
            let n = permissions.len();
            let _ = writeln!(out, "permissions: {n} (derived from the code)");
        }
        for p in &permissions {
            let _ = writeln!(out, "  {p}");
            // With the places of what it implies, which has no line of its own.
            let sites = self.sites(p);
            for s in sites.iter().take(SHOWN) {
                let _ = writeln!(out, "    {}:{}  {}", s.file, s.line, s.symbol);
            }
            if sites.len() > SHOWN {
                let _ = writeln!(out, "    ... and {} more", sites.len() - SHOWN);
            }
        }
        if !allowed.is_empty() {
            let _ = writeln!(out, "allowlist: {}", allowed.join(", "));
        }
        out
    }
}

/// Reads one file.
struct Scan<'f> {
    file: &'f SourceFile,
    host: bool,
    found: Vec<(&'static SdkId, Site)>,
}

impl Scan<'_> {
    fn file(file: &SourceFile, host: bool) -> Vec<(&'static SdkId, Site)> {
        let mut scan = Scan {
            file,
            host,
            found: Vec::new(),
        };
        file.parsed(|parsed, tiers| {
            if parsed.has_errors() {
                // The build tells of them.
                return;
            }
            let text = tiers.map_or(&*file.text, |t| &*t.source);
            let info = module_info(parsed.program, text, &file.path.to_string_lossy());
            let mut names = None;
            for i in info.imports.iter().filter(|i| !i.type_only && !i.elided) {
                let Some(module) = i.specifier.strip_prefix(PACKAGE) else {
                    continue;
                };
                let module = module.split('/').next().unwrap_or(module);
                let from = format!("from {PACKAGE}{module}");
                match i.kind {
                    ImportKind::SideEffect => {}
                    ImportKind::Dynamic | ImportKind::Require => {
                        scan.module(module, i.start, &format!("import({PACKAGE}{module})"));
                    }
                    ImportKind::ReexportAll => {
                        scan.module(module, i.start, &format!("export * {from}"));
                    }
                    ImportKind::Static | ImportKind::ReexportNamed => {
                        for b in i.bindings.iter().filter(|b| !b.type_only && !b.elided) {
                            match b.kind {
                                BindingKind::Named => {
                                    scan.export(module, &b.imported, i.start, &from)
                                }
                                BindingKind::Default => {
                                    scan.module(module, i.start, &format!("default {from}"));
                                }
                                BindingKind::Namespace => {
                                    let names =
                                        names.get_or_insert_with(|| names_of(parsed.program));
                                    scan.namespace(names, module, &b.local, i.start, &from);
                                }
                            }
                        }
                    }
                }
            }
            scan.visit_program(parsed.program);
        });
        scan.found
    }

    fn site(&self, at: u32, symbol: String) -> Site {
        let d = self.file.at(at, "", String::new(), "");
        Site {
            file: d.file,
            line: d.line,
            column: d.col,
            host: self.host,
            symbol,
            text: d.source,
        }
    }

    fn add(&mut self, ids: impl Iterator<Item = &'static SdkId>, at: u32, symbol: &str) {
        let site = self.site(at, symbol.to_owned());
        self.found.extend(ids.map(|id| (id, site.clone())));
    }

    fn module(&mut self, module: &str, at: u32, symbol: &str) {
        self.add(sdk_ids().iter().filter(|i| i.module == module), at, symbol);
    }

    fn export(&mut self, module: &str, name: &str, at: u32, from: &str) {
        let reached = |i: &&SdkId| i.module == module && i.exports.iter().any(|e| e == name);
        self.add(
            sdk_ids().iter().filter(reached),
            at,
            &format!("{name} {from}"),
        );
    }

    /// A namespace counts as the members that are read of it. Used in another
    /// way it is the whole module.
    fn namespace(&mut self, names: &Semantic<'_>, module: &str, local: &str, at: u32, from: &str) {
        let scoping = names.scoping();
        let symbol = scoping.get_root_binding(local.into());
        let uses = symbol
            .into_iter()
            .flat_map(|s| scoping.get_resolved_references(s));
        let member = |node| match names.nodes().parent_kind(node) {
            AstKind::StaticMemberExpression(m) => Some(m.property.name.to_string()),
            _ => None,
        };
        let members: Option<Vec<String>> = uses.map(|r| member(r.node_id())).collect();
        match members {
            Some(members) => {
                for m in members {
                    self.export(module, &m, at, from);
                }
            }
            None => self.module(module, at, &format!("* as {local} {from}")),
        }
    }

    /// An id of the SDK in a text. One whose operation is made at run time counts
    /// as its whole area.
    fn text(&mut self, text: &str, at: u32) {
        let Some((area, operation)) = text.strip_prefix("krate/").and_then(|t| t.split_once('.'))
        else {
            return;
        };
        let end = operation.find(|c: char| !c.is_ascii_alphabetic());
        let id = format!(
            "krate/{area}.{}",
            &operation[..end.unwrap_or(operation.len())]
        );
        match lookup(&id) {
            Some(known) => self.add(std::iter::once(known), at, &id),
            None => self.add(sdk_ids().iter().filter(|i| i.area == area), at, &id),
        }
    }
}

impl<'a> Visit<'a> for Scan<'_> {
    fn visit_string_literal(&mut self, s: &StringLiteral<'a>) {
        if let Some(text) = s.value.as_str() {
            self.text(text, s.span.start);
        }
    }

    fn visit_template_literal(&mut self, t: &TemplateLiteral<'a>) {
        if let Some(text) = t.quasis.first() {
            self.text(&text.value.raw, t.span.start);
        }
        oxc_ast_visit::walk::walk_template_literal(self, t);
    }
}
