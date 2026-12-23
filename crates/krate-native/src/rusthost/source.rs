//! The Rust sources of a project as the modules they are compiled as, and what
//! a name in one of them means.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use krate_diag::Diagnostic;
use syn::spanned::Spanned;
use syn::{Item, UseTree, Visibility};

use super::LAYOUT;
use crate::project::SourceFile;

/// The names of a module path, without `crate`.
pub type Names = Vec<String>;

/// A module: a file, or one written out inside of a file.
pub struct Module {
    pub names: Names,
    pub file: Rc<SourceFile>,
    pub items: Vec<Item>,
    /// What `use` brings in, by its name here.
    uses: Vec<(String, Names)>,
    /// `use x::*`.
    globs: Vec<Names>,
}

/// What a path leads to.
#[derive(Clone)]
pub enum Found {
    /// An item of the project, by its place in its module.
    Item(Rc<Module>, usize),
    /// Something of another crate, by its full path as far as it is known.
    Outside(Names),
    Unknown,
}

/// How deep `use` and aliases are followed.
const DEEP: usize = 32;

/// Names that every module has.
const PRELUDE: [&str; 24] = [
    "Option", "Result", "Vec", "String", "Box", "bool", "char", "str", "u8", "u16", "u32", "u64",
    "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64", "Some", "None",
];

/// What `krate::prelude` has for signatures.
const KRATE: [&str; 7] = ["Ctx", "Date", "Signal", "Stream", "Error", "Result", "Json"];

/// The name of an identifier, without `r#`.
pub fn plain(ident: &syn::Ident) -> String {
    let text = ident.to_string();
    text.strip_prefix("r#").map_or(text.clone(), str::to_owned)
}

pub fn segments(path: &syn::Path) -> Names {
    path.segments.iter().map(|s| plain(&s.ident)).collect()
}

/// The name of an item, when it has one.
fn name_of(item: &Item) -> Option<String> {
    let ident = match item {
        Item::Const(i) => &i.ident,
        Item::Enum(i) => &i.ident,
        Item::Fn(i) => &i.sig.ident,
        Item::Mod(i) => &i.ident,
        Item::Static(i) => &i.ident,
        Item::Struct(i) => &i.ident,
        Item::Trait(i) => &i.ident,
        Item::Type(i) => &i.ident,
        Item::Union(i) => &i.ident,
        _ => return None,
    };
    Some(plain(ident))
}

fn attributes(item: &Item) -> &[syn::Attribute] {
    match item {
        Item::Const(i) => &i.attrs,
        Item::Enum(i) => &i.attrs,
        Item::Fn(i) => &i.attrs,
        Item::Mod(i) => &i.attrs,
        Item::Static(i) => &i.attrs,
        Item::Struct(i) => &i.attrs,
        Item::Trait(i) => &i.attrs,
        Item::Type(i) => &i.attrs,
        Item::Union(i) => &i.attrs,
        Item::Use(i) => &i.attrs,
        _ => &[],
    }
}

/// Whether an item is only there in tests.
fn is_test(item: &Item) -> bool {
    attributes(item).iter().any(|a| {
        a.path().is_ident("cfg")
            && a.parse_args::<syn::Path>()
                .is_ok_and(|p| p.is_ident("test"))
    })
}

fn tree(at: &UseTree, before: &Names, module: &mut (Vec<(String, Names)>, Vec<Names>)) {
    let with = |name: String| {
        let mut all = before.clone();
        // `use a::{self}` is `a`.
        if name != "self" || before.is_empty() {
            all.push(name);
        }
        all
    };
    match at {
        UseTree::Path(p) => tree(&p.tree, &with(plain(&p.ident)), module),
        UseTree::Name(n) => {
            let full = with(plain(&n.ident));
            if let Some(name) = full.last().cloned() {
                module.0.push((name, full));
            }
        }
        UseTree::Rename(r) => module.0.push((plain(&r.rename), with(plain(&r.ident)))),
        UseTree::Glob(_) => module.1.push(before.clone()),
        UseTree::Group(g) => g.items.iter().for_each(|t| tree(t, before, module)),
    }
}

/// The modules of a project, each read when something asks for it.
pub struct Sources<'p> {
    root: &'p Path,
    /// The files by the module that they are.
    files: RefCell<BTreeMap<Names, PathBuf>>,
    known: RefCell<HashMap<Names, Option<Rc<Module>>>>,
    pub errors: RefCell<Vec<Diagnostic>>,
}

impl<'p> Sources<'p> {
    /// `files` has the module of each file as generated code names it, such as
    /// `crate::lib::tasks`.
    pub fn new(root: &'p Path, files: &BTreeMap<PathBuf, String>) -> Self {
        let names = |path: &String| -> Names {
            let parts = path.split("::").skip(1);
            parts
                .map(|p| p.strip_prefix("r#").unwrap_or(p).to_owned())
                .collect()
        };
        let files = files.iter().map(|(f, m)| (names(m), f.clone())).collect();
        Self {
            root,
            files: RefCell::new(files),
            known: RefCell::default(),
            errors: RefCell::default(),
        }
    }

    fn error(&self, f: &SourceFile, span: proc_macro2::Span, message: String, hint: &str) {
        let error = at(f, span, LAYOUT, message, hint);
        self.errors.borrow_mut().push(error);
    }

    pub fn module_of(&self, file: &Path) -> Option<Rc<Module>> {
        let files = self.files.borrow();
        let names = files.iter().find(|(_, f)| *f == file)?.0.clone();
        drop(files);
        self.module(&names)
    }

    pub fn module(&self, names: &Names) -> Option<Rc<Module>> {
        if let Some(known) = self.known.borrow().get(names) {
            return known.clone();
        }
        let file = self.files.borrow().get(names).cloned();
        let module = match file {
            Some(file) => self.read(names, file),
            None => {
                // It may be written out in the module above it.
                let above = names.split_last().map(|(_, above)| above.to_vec());
                let _ = above
                    .filter(|a| !a.is_empty())
                    .and_then(|a| self.module(&a));
                self.known.borrow().get(names).cloned().flatten()
            }
        };
        self.known
            .borrow_mut()
            .insert(names.clone(), module.clone());
        module
    }

    fn read(&self, names: &Names, path: PathBuf) -> Option<Rc<Module>> {
        let text = std::fs::read_to_string(&path).ok()?;
        let file = Rc::new(SourceFile::new(self.root, path, text));
        // Without the mark of its encoding, which the parser takes for code.
        let text = file.text.strip_prefix('\u{feff}').unwrap_or(&file.text);
        match syn::parse_file(text) {
            Ok(parsed) => Some(self.keep(names.clone(), &file, parsed.items)),
            Err(e) => {
                let hint = "fix the syntax; `cargo check` shows the same error with more of it";
                self.error(&file, e.span(), e.to_string(), hint);
                None
            }
        }
    }

    fn keep(&self, names: Names, file: &Rc<SourceFile>, items: Vec<Item>) -> Rc<Module> {
        let mut found = (Vec::new(), Vec::new());
        let mut items: Vec<Item> = items.into_iter().filter(|i| !is_test(i)).collect();
        for item in &mut items {
            match item {
                Item::Use(u) => {
                    let mut tree_of = (Vec::new(), Vec::new());
                    tree(&u.tree, &Vec::new(), &mut tree_of);
                    found.0.extend(tree_of.0);
                    found.1.extend(tree_of.1);
                }
                Item::Mod(m) => {
                    let mut inner = names.clone();
                    inner.push(plain(&m.ident));
                    match m.content.take() {
                        Some((_, items)) => {
                            let module = self.keep(inner.clone(), file, items);
                            self.known.borrow_mut().insert(inner, Some(module));
                        }
                        None => self.declared(m, inner, file),
                    }
                }
                _ => {}
            }
        }
        Rc::new(Module {
            names,
            file: file.clone(),
            items,
            uses: found.0,
            globs: found.1,
        })
    }

    /// `mod x;`, which only a `mod.rs` needs: the build declares every other
    /// file itself.
    fn declared(&self, m: &syn::ItemMod, names: Names, file: &Rc<SourceFile>) {
        let name = plain(&m.ident);
        if file.path.file_name().is_some_and(|f| f == "mod.rs") {
            let dir = file.path.parent().unwrap_or(self.root);
            let places = [
                dir.join(format!("{name}.rs")),
                dir.join(&name).join("mod.rs"),
            ];
            if let Some(path) = places.into_iter().find(|p| p.is_file()) {
                self.files.borrow_mut().insert(names, path);
            }
            return;
        }
        let message =
            format!("`mod {name};` in host code: the files below src are modules already");
        let hint = format!(
            "remove the line and name the module by its path, such as `use super::{name};` or `use crate::lib::{name};`"
        );
        self.error(file, m.span(), message, &hint);
    }

    /// What a path means where `from` uses it.
    pub fn resolve(&self, from: &Rc<Module>, path: &[String]) -> Found {
        self.follow(from, path, 0)
    }

    fn follow(&self, from: &Rc<Module>, path: &[String], depth: usize) -> Found {
        let Some((first, rest)) = path.split_first().filter(|_| depth < DEEP) else {
            return Found::Unknown;
        };
        match first.as_str() {
            "crate" => return self.below(&[], rest, depth),
            "self" => return self.below(&from.names, rest, depth),
            "super" => {
                let up = from.names.len().saturating_sub(1);
                return self.below(&from.names[..up], rest, depth);
            }
            _ => {}
        }
        match self.here(from, path, depth) {
            Found::Unknown => {}
            found => return found,
        }
        if rest.is_empty() {
            if PRELUDE.contains(&first.as_str()) {
                return Found::Outside(vec!["std".into(), first.clone()]);
            }
            return Found::Unknown;
        }
        Found::Outside(path.to_vec())
    }

    /// A path that starts with a name of a module: an item, something it uses,
    /// or a module below it.
    fn here(&self, from: &Rc<Module>, path: &[String], depth: usize) -> Found {
        let (first, rest) = (&path[0], &path[1..]);
        let item = |i: &Item| !matches!(i, Item::Mod(_)) && name_of(i).as_ref() == Some(first);
        if let Some(n) = from.items.iter().position(item) {
            // A path into an item, such as a variant, is no type.
            return if rest.is_empty() {
                Found::Item(from.clone(), n)
            } else {
                Found::Unknown
            };
        }
        if let Some((_, full)) = from.uses.iter().find(|(name, _)| name == first) {
            // `use chrono;` means the crate itself.
            if full[0] == *first && full.len() == 1 {
                return Found::Outside(path.to_vec());
            }
            let full: Names = full.iter().chain(rest).cloned().collect();
            return self.follow(from, &full, depth + 1);
        }
        let mut below = from.names.clone();
        below.push(first.clone());
        if !rest.is_empty() && self.module(&below).is_some() {
            return self.below(&below, rest, depth);
        }
        for glob in &from.globs {
            if glob[0] == "krate" {
                if rest.is_empty() && KRATE.contains(&first.as_str()) {
                    return Found::Outside(vec!["krate".into(), first.clone()]);
                }
                continue;
            }
            let full: Names = glob.iter().chain(path).cloned().collect();
            // A glob of another crate may have the name, or may not.
            match self.follow(from, &full, depth + 1) {
                Found::Item(m, n) => return Found::Item(m, n),
                Found::Outside(p) if p != full => return Found::Outside(p),
                _ => {}
            }
        }
        Found::Unknown
    }

    /// A path from a module that is known by its names.
    fn below(&self, base: &[String], path: &[String], depth: usize) -> Found {
        let mut names = base.to_vec();
        for (n, part) in path.iter().enumerate() {
            if part == "super" {
                names.pop();
                continue;
            }
            if part == "self" {
                continue;
            }
            if let Some(module) = self.module(&names) {
                match self.here(&module, &path[n..], depth + 1) {
                    Found::Unknown => {}
                    found => return found,
                }
            }
            names.push(part.clone());
        }
        Found::Unknown
    }
}

pub fn is_public(vis: &Visibility) -> bool {
    matches!(vis, Visibility::Public(_))
}

/// A diagnostic at a span of a file.
pub fn at(
    f: &SourceFile,
    span: proc_macro2::Span,
    code: &str,
    message: String,
    hint: &str,
) -> Diagnostic {
    let start = span.start();
    let text = f.text.split('\n').nth(start.line.saturating_sub(1));
    let text = text.unwrap_or_default().trim_end_matches('\r');
    let column = i64::try_from(start.column + 1).unwrap_or(1);
    let line = i64::try_from(start.line.max(1)).unwrap_or(1);
    Diagnostic::new(&f.rel, line, column, message, hint, text).with_code(code)
}
