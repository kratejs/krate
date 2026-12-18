//! extractComponent: moves a self-contained subtree into a new component
//! file and renders the component in its place.

use std::collections::BTreeMap;

use super::File;
use super::edit::{Editor, ImportSpec, import_line, js_quote, reindent};

/// Names a subtree may use without an import.
const JS_GLOBALS: &[&str] = &[
    "undefined",
    "NaN",
    "Infinity",
    "globalThis",
    "window",
    "document",
    "console",
    "Math",
    "JSON",
    "Date",
    "Number",
    "String",
    "Boolean",
    "Array",
    "Object",
    "Promise",
    "Intl",
    "Symbol",
    "Map",
    "Set",
    "RegExp",
    "Error",
    "URL",
    "URLSearchParams",
    "encodeURIComponent",
    "decodeURIComponent",
    "parseInt",
    "parseFloat",
    "isNaN",
    "navigator",
    "location",
    "fetch",
    "setTimeout",
    "clearTimeout",
    "requestAnimationFrame",
    "alert",
    "localStorage",
    "sessionStorage",
    "event",
    // Tags the Krate compiler provides.
    "Head",
    "Link",
    "Icon",
    "Image",
    "Script",
    "Style",
    "SyntaxHighlight",
    "Suspense",
    "Fragment",
    "Slot",
];

fn valid_component_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c == '_' || c == '$' || c.is_ascii_alphanumeric())
}

fn dir(p: &str) -> &str {
    match p.rfind('/') {
        Some(0) => "/",
        Some(i) => &p[..i],
        None => ".",
    }
}

/// `target` relative to `base`, slash separated.
pub(crate) fn rel_slash(base: &str, target: &str) -> String {
    let base = crate::paths::clean(base);
    let target = crate::paths::clean(target);
    let b: Vec<&str> = if base == "." {
        Vec::new()
    } else {
        base.split('/').collect()
    };
    let t: Vec<&str> = target.split('/').collect();
    let mut i = 0;
    while i < b.len() && i < t.len() && b[i] == t[i] {
        i += 1;
    }
    let mut parts: Vec<&str> = vec![".."; b.len() - i];
    parts.extend(&t[i..]);
    parts.join("/")
}

/// The import specifier of `to` from the file `from`, extension dropped.
pub(crate) fn rel_import(from: &str, to: &str) -> String {
    let to = match to.rfind('.') {
        Some(i) if !to[i..].contains('/') => &to[..i],
        _ => to,
    };
    let rel = rel_slash(dir(from), to);
    if rel.starts_with('.') {
        rel
    } else {
        format!("./{rel}")
    }
}

/// A relative specifier of `from` rewritten to resolve the same from `to`.
fn rebase(spec: &str, from: &str, to: &str) -> String {
    if !spec.starts_with('.') {
        return spec.to_owned();
    }
    let target = crate::paths::clean(&format!("{}/{spec}", dir(from)));
    let rel = rel_slash(dir(to), &target);
    if rel.starts_with('.') {
        rel
    } else {
        format!("./{rel}")
    }
}

impl Editor {
    pub(crate) fn extract(&mut self, f: &File, i: usize, op: &super::Op) -> Result<usize, String> {
        if !valid_component_name(&op.name) {
            return Err("give name, a PascalCase component name".into());
        }
        let p = crate::paths::clean_slash(&op.path);
        if op.path.is_empty() || p.starts_with('/') || p == ".." || p.starts_with("../") {
            return Err("give path, a project-relative .tsx or .jsx file".into());
        }
        if !(p.ends_with(".tsx") || p.ends_with(".jsx")) {
            return Err("path must end in .tsx or .jsx".into());
        }
        if p == self.path
            || self.extra.get(&p).is_some_and(|s| !s.is_empty())
            || self.env.exists.as_ref().is_some_and(|ex| ex(&p))
        {
            return Err(format!("{p} already exists"));
        }
        if f.idx.top_names.iter().any(|n| *n == op.name) {
            return Err(format!("{} is already a name in {}", op.name, f.path));
        }
        let el = f.el(i);
        if f.parent(i).is_none() && el.in_map {
            return Err(format!(
                "<{}> is rendered by a .map callback and uses the row's values; extract it by hand",
                el.name
            ));
        }
        let mut needs: Vec<(String, String, String)> = Vec::new();
        let mut local = Vec::new();
        for n in super::index::free_names(&f.path, &f.src, el.start) {
            if let Some((im, remote)) = f.import_of(&n) {
                needs.push((n, remote, im.source.clone()));
                continue;
            }
            if JS_GLOBALS.contains(&n.as_str()) {
                continue;
            }
            local.push(n);
        }
        if !local.is_empty() {
            return Err(format!(
                "the subtree uses {}, defined in {}; extractComponent moves self-contained JSX only (pass these as props by hand, or move them first)",
                local.join(", "),
                f.path
            ));
        }
        let mut by_source: BTreeMap<String, ImportSpec> = BTreeMap::new();
        let mut ns_lines = Vec::new();
        for (local, remote, source) in &needs {
            let spec = rebase(source, &f.path, &p);
            if remote == "namespace" {
                ns_lines.push(format!("import * as {local} from {};", js_quote(&spec)));
                continue;
            }
            let is = by_source.entry(spec.clone()).or_insert_with(|| ImportSpec {
                from: spec.clone(),
                ..Default::default()
            });
            if remote == "default" {
                is.default.clone_from(local);
            } else if remote == local {
                is.names.push(local.clone());
            } else {
                is.names.push(format!("{remote} as {local}"));
            }
        }
        let mut lines: Vec<String> = by_source
            .values()
            .map(|is| import_line(&is.default, &is.names, &is.from))
            .collect();
        lines.extend(ns_lines);
        let subtree = reindent(
            &f.src[el.start..el.end],
            f.indent_of(el.start),
            "    ",
            "\n",
        );
        let mut b = String::new();
        for l in &lines {
            b.push_str(l);
            b.push('\n');
        }
        if !lines.is_empty() {
            b.push('\n');
        }
        b.push_str(&format!("export function {}() {{\n", op.name));
        if subtree.contains('\n') {
            b.push_str(&format!("  return (\n    {subtree}\n  );\n"));
        } else {
            b.push_str(&format!("  return {subtree};\n"));
        }
        b.push_str("}\n");
        if f.is_crlf() {
            b = b.replace('\n', "\r\n");
        }
        File::parse(&p, &b).map_err(|e| format!("the new component would not parse: {e}"))?;
        self.extra.insert(p.clone(), b);
        self.order.push(p.clone());

        let mut start = el.start;
        let mut list = vec![super::edit::Splice {
            start: el.start,
            end: el.end,
            text: format!("<{} />", op.name),
        }];
        let imp = f.import_splices(
            i,
            &[ImportSpec {
                from: rel_import(&f.path, &p),
                names: vec![op.name.clone()],
                default: String::new(),
            }],
        )?;
        for s in &imp {
            if s.start <= start {
                start = start + s.text.len() - (s.end - s.start);
            }
        }
        list.extend(imp);
        self.apply(list);
        Ok(start)
    }
}
