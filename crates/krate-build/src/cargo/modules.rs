//! Folders of sources as the modules of a generated crate.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use super::relative;
use crate::rustapi::scan::Tree;

/// A Rust identifier for a file or folder name.
pub fn identifier(name: &str, taken: &mut BTreeSet<String>) -> String {
    let name = name.trim_matches(['[', ']', '.']);
    let mut id: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if id.is_empty() || id == "_" || id.starts_with(|c: char| c.is_ascii_digit()) {
        id.insert(0, '_');
    }
    if matches!(id.as_str(), "self" | "Self" | "super" | "crate") {
        id.push('_');
    }
    let mut unique = id.clone();
    let mut n = 2;
    while !taken.insert(unique.clone()) {
        unique = format!("{id}_{n}");
        n += 1;
    }
    unique
}

/// Edition 2024's keywords; a module with such a name is written `r#type`.
const KEYWORDS: &str = " abstract as async await become box break const continue do dyn else enum extern false final fn for gen if impl in let loop macro match mod move mut override priv pub ref return static struct trait true try type typeof unsafe unsized use virtual where while yield ";

pub fn raw(id: &str) -> String {
    if KEYWORDS.contains(&format!(" {id} ")) {
        format!("r#{id}")
    } else {
        id.to_owned()
    }
}

/// The files of a module tree.
#[derive(Default)]
pub struct Generated {
    pub files: BTreeMap<PathBuf, String>,
    /// The module of each source.
    pub modules: BTreeMap<PathBuf, String>,
}

/// The `mod.rs` of a folder and of those below it. Helpers and folders keep
/// their names (`crate::users::_shared`); route files are `route_<name>`.
pub fn write_modules(
    tree: &Tree,
    dir: &Path,
    module: &str,
    helpers_only: bool,
    out: &mut Generated,
) -> std::io::Result<String> {
    std::fs::create_dir_all(dir)?;
    let mut text = String::new();
    let mut taken = BTreeSet::new();
    let declare = |text: &mut String, id: &str, file: &Path| -> std::io::Result<()> {
        let path = relative(dir, file)?;
        let _ = writeln!(text, "#[path = {path:?}]\npub mod {};", raw(id));
        Ok(())
    };
    for (stem, file) in &tree.files {
        if helpers_only || stem.starts_with('_') {
            let id = identifier(stem, &mut taken);
            declare(&mut text, &id, file)?;
            out.modules
                .insert(file.clone(), format!("{module}::{}", raw(&id)));
        }
    }
    for (name, sub) in &tree.dirs {
        let id = identifier(name, &mut taken);
        let helper = helpers_only || name.starts_with('_');
        // A helper folder with a mod.rs is an ordinary module.
        if let Some((_, own)) = sub.files.iter().find(|(s, _)| helper && s == "mod") {
            declare(&mut text, &id, own)?;
            out.modules
                .insert(own.clone(), format!("{module}::{}", raw(&id)));
            continue;
        }
        // Cargo's `lib.rs` and `main.rs` are beside the folders at the top, and
        // `lib/mod.rs` would be the same module as the first.
        let root = module == "crate" && ["lib", "main"].contains(&&*id);
        let place = if root {
            format!("{id}-folder")
        } else {
            id.clone()
        };
        let sub_dir = dir.join(&place);
        let sub_module = format!("{module}::{}", raw(&id));
        let body = write_modules(sub, &sub_dir, &sub_module, helper, out)?;
        out.files.insert(sub_dir.join("mod.rs"), body);
        if root {
            let _ = writeln!(text, "#[path = \"{place}/mod.rs\"]");
        }
        let _ = writeln!(text, "pub mod {};", raw(&id));
    }
    for (stem, file) in &tree.files {
        if !(helpers_only || stem.starts_with('_')) {
            let id = identifier(
                &format!("route_{}", stem.trim_matches(['[', ']', '.'])),
                &mut taken,
            );
            declare(&mut text, &id, file)?;
            out.modules.insert(file.clone(), format!("{module}::{id}"));
        }
    }
    Ok(text)
}
