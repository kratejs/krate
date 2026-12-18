//! jsx_edit: ops applied in order, all or nothing, to one element.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use super::index::ImportDecl;
use super::inspect::{Attr, ClassInfo, ObjLiteral, find_attr};
use super::{File, Point, is_intrinsic};

/// One edit. `op` selects the operation; the other fields are its
/// arguments.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Op {
    #[serde(default)]
    pub op: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: Option<AttrValue>,
    #[serde(default)]
    pub add: Vec<String>,
    #[serde(default)]
    pub remove: Vec<String>,
    #[serde(default)]
    pub set: BTreeMap<String, String>,
    #[serde(default)]
    pub index: Option<i64>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub before: Option<Loc>,
    #[serde(default)]
    pub after: Option<Loc>,
    #[serde(default)]
    pub position: String,
    #[serde(default)]
    pub jsx: String,
    #[serde(default)]
    pub imports: Vec<ImportSpec>,
    #[serde(default)]
    pub path: String,
}

/// setAttr's value: a string or an expression source.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AttrValue {
    #[serde(default)]
    pub string: Option<String>,
    #[serde(default)]
    pub expression: Option<String>,
}

/// A source location (an element's opening `<`).
#[derive(Debug, Clone, Copy, Default, Deserialize, serde::Serialize, PartialEq, Eq)]
pub struct Loc {
    pub line: usize,
    pub col: usize,
}

/// An import a snippet needs.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ImportSpec {
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default)]
    pub default: String,
}

/// Reads the ops argument of jsx_edit.
pub fn decode_ops(raw: &serde_json::Value) -> Result<Vec<Op>, String> {
    let ops: Vec<Op> = serde_json::from_value(raw.clone()).map_err(|e| format!("ops: {e}"))?;
    if ops.is_empty() {
        return Err("provide ops (a non-empty array)".into());
    }
    Ok(ops)
}

/// The new text of every file an edit changes.
#[derive(Debug, Clone, Default)]
pub struct EditResult {
    pub files: BTreeMap<String, String>,
    pub created: BTreeSet<String>,
    pub order: Vec<String>,
    /// Where the element starts after the edit (None when removed).
    pub loc: Option<Point>,
}

/// Whether a project-relative path exists.
pub type ExistsFn = std::sync::Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// What an edit needs beyond the file.
#[derive(Clone, Default)]
pub struct Env {
    pub exists: Option<ExistsFn>,
}

impl std::fmt::Debug for Env {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Env").finish_non_exhaustive()
    }
}

/// Replaces [start, end) with text.
#[derive(Debug, Clone)]
pub(crate) struct Splice {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

fn sp(start: usize, end: usize, text: impl Into<String>) -> Splice {
    Splice {
        start,
        end,
        text: text.into(),
    }
}

pub(crate) struct Editor {
    pub path: String,
    pub src: String,
    log: Vec<Splice>,
    pub extra: BTreeMap<String, String>,
    pub order: Vec<String>,
    pub env: Env,
}

impl Editor {
    fn map_offset(&self, mut off: usize) -> Option<usize> {
        for s in &self.log {
            if off >= s.end && !(s.start == s.end && off == s.start) {
                off = off + s.text.len() - (s.end - s.start);
            } else if off >= s.start && off < s.end {
                return None;
            }
        }
        Some(off)
    }

    pub(crate) fn apply(&mut self, mut list: Vec<Splice>) {
        list.sort_by_key(|s| std::cmp::Reverse(s.start));
        for s in &list {
            self.src.replace_range(s.start..s.end, &s.text);
        }
        for s in list.into_iter().rev() {
            self.log.push(s);
        }
    }
}

/// Applies `ops`, in order and all or nothing, to the element of `path`
/// (content `src`) whose opening tag starts at line:col.
pub fn edit(
    path: &str,
    src: &str,
    line: usize,
    col: usize,
    ops: &[Op],
    env: Env,
) -> Result<EditResult, String> {
    let f = File::parse(path, src)?;
    let el = f.element(line, col)?;
    let mut e = Editor {
        path: path.to_owned(),
        src: src.to_owned(),
        log: Vec::new(),
        extra: BTreeMap::new(),
        order: Vec::new(),
        env,
    };
    let mut targets: BTreeMap<usize, usize> = BTreeMap::new();
    for (i, op) in ops.iter().enumerate() {
        for l in [op.before, op.after].into_iter().flatten() {
            let t = f
                .element(l.line, l.col)
                .map_err(|err| format!("ops[{i}] ({}): {err}", op.op))?;
            targets.insert(i, f.el(t).start);
        }
    }
    let mut cur = Some(f.el(el).start);
    for (i, op) in ops.iter().enumerate() {
        let Some(at) = cur else {
            return Err(format!(
                "ops[{i}] ({}): the element was removed by an earlier op",
                op.op
            ));
        };
        let f = File::parse(path, &e.src).map_err(|err| format!("ops[{i}] ({}): {err}", op.op))?;
        let el = f.element_at_offset(at).ok_or_else(|| {
            format!(
                "ops[{i}] ({}): lost track of the element after the earlier ops",
                op.op
            )
        })?;
        let target = match targets.get(&i) {
            Some(&t) => Some(e.map_offset(t).ok_or_else(|| {
                format!(
                    "ops[{i}] ({}): the target element was changed by an earlier op",
                    op.op
                )
            })?),
            None => None,
        };
        cur = e
            .run(&f, el, op, target)
            .map_err(|err| format!("ops[{i}] ({}): {err}", op.op))?;
    }
    File::parse(path, &e.src)
        .map_err(|err| format!("refusing the edit: the result would not parse: {err}"))?;
    let mut res = EditResult::default();
    res.files.insert(path.to_owned(), e.src.clone());
    res.order.push(path.to_owned());
    for p in &e.order {
        res.files.insert(p.clone(), e.extra[p].clone());
        res.created.insert(p.clone());
        res.order.push(p.clone());
    }
    if let Some(at) = cur
        && let Ok(nf) = File::parse(path, &e.src)
    {
        res.loc = Some(nf.point(at));
    }
    Ok(res)
}

/// name="value" for a string value, or name={"..."} when it needs escapes.
pub(crate) fn jsx_attr_text(name: &str, value: &str) -> String {
    if !value.contains(['"', '&', '\n', '\r', '{', '}', '<', '>']) {
        return format!("{name}=\"{value}\"");
    }
    format!("{name}={{{}}}", js_quote(value))
}

/// `s` as a double-quoted JS string.
pub(crate) fn js_quote(s: &str) -> String {
    let mut b = String::with_capacity(s.len() + 2);
    b.push('"');
    for c in s.chars() {
        match c {
            '\\' => b.push_str("\\\\"),
            '"' => b.push_str("\\\""),
            '\n' => b.push_str("\\n"),
            '\r' => b.push_str("\\r"),
            '\t' => b.push_str("\\t"),
            '\u{2028}' => b.push_str("\\u2028"),
            '\u{2029}' => b.push_str("\\u2029"),
            c => b.push(c),
        }
    }
    b.push('"');
    b
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().enumerate().all(|(i, c)| {
            c == '_'
                || c == '$'
                || c.is_ascii_alphabetic()
                || i > 0 && (c.is_ascii_digit() || c == '-' || c == ':')
        })
}

fn check_expression(src: &str) -> Result<(), String> {
    if src.trim().is_empty() {
        return Err("the expression is empty".into());
    }
    let wrapped = format!("const __krate_x = <x a={{{src}}} />;\n");
    if let Some((l, c, m)) = super::index::parse_errors("x.tsx", &wrapped)
        .into_iter()
        .next()
    {
        return Err(format!("{src:?} is not a valid expression: {l}:{c}: {m}"));
    }
    Ok(())
}

fn check_snippet(jsx: &str) -> Result<(), String> {
    if jsx.trim().is_empty() {
        return Err("give jsx, the JSX to insert".into());
    }
    let wrapped = format!("const __krate_x = <>{jsx}</>;\n");
    if let Some((l, c, m)) = super::index::parse_errors("x.tsx", &wrapped)
        .into_iter()
        .next()
    {
        return Err(format!("jsx does not parse: {l}:{c}: {m}"));
    }
    Ok(())
}

fn dedupe(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in list {
        for w in c.split_whitespace() {
            if !out.iter().any(|x| x == w) {
                out.push(w.to_owned());
            }
        }
    }
    out
}

fn valid_css_prop(name: &str) -> bool {
    if let Some(rest) = name.strip_prefix("--") {
        return !rest.is_empty()
            && !name.contains([' ', '\t', '\n', '"', '\'', '{', '}', ':', ';']);
    }
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric())
        && name.as_bytes()[0].is_ascii_lowercase()
}

fn style_key(name: &str) -> String {
    if name.starts_with("--") {
        js_quote(name)
    } else {
        name.to_owned()
    }
}

fn escape_jsx_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('{', "&#123;")
        .replace('}', "&#125;")
}

fn article(kind: &str) -> String {
    if kind == "element" || kind == "expression" {
        format!("an {kind}")
    } else {
        format!("a {kind}")
    }
}

fn describe_class(ci: &ClassInfo) -> String {
    match ci.kind {
        "template" => "a template literal".into(),
        "call" => format!("a {}() call", ci.call),
        _ => "an expression".into(),
    }
}

const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// Moves text written at indent `from` to indent `to`.
pub(crate) fn reindent(text: &str, from: &str, to: &str, eol: &str) -> String {
    let norm = text.replace("\r\n", "\n");
    let lines: Vec<String> = norm
        .split('\n')
        .enumerate()
        .map(|(i, l)| {
            if i == 0 || l.is_empty() {
                l.to_owned()
            } else {
                format!("{to}{}", l.strip_prefix(from).unwrap_or(l))
            }
        })
        .collect();
    lines.join(eol)
}

impl File {
    /// Where a new attribute goes and the text before it.
    fn attr_insert_at(&self, i: usize) -> (usize, String) {
        let el = self.el(i);
        let Some(last) = el.attrs.last() else {
            return (el.name_end, " ".into());
        };
        if self.starts_line(last.start) && self.point(last.start).line != self.point(el.start).line
        {
            return (
                last.end,
                format!("{}{}", self.eol(), self.indent_of(last.start)),
            );
        }
        (last.end, " ".into())
    }

    fn uses_class_attr(&self) -> bool {
        let (mut class, mut class_name) = (0, 0);
        for el in &self.idx.els {
            for a in &el.attrs {
                if a.spread {
                    continue;
                }
                match a.name.as_str() {
                    "class" => class += 1,
                    "className" => class_name += 1,
                    _ => {}
                }
            }
        }
        class > class_name
    }

    fn comma_after(&self, off: usize) -> usize {
        self.src[off..].find(',').map_or(off, |i| off + i + 1)
    }

    /// The span removing [start, end) takes away.
    fn cut(&self, start: usize, end: usize) -> (usize, usize) {
        let b = self.src.as_bytes();
        if self.starts_line(start) && self.ends_line(end) {
            let from = self.line_start(start);
            let mut to = self.line_end(end);
            if self.src[to..].starts_with("\r\n") {
                to += 2;
            } else if to < self.src.len() {
                to += 1;
            }
            return (from, to);
        }
        let mut to = end;
        while to < b.len() && (b[to] == b' ' || b[to] == b'\t') {
            to += 1;
        }
        if to == end || self.ends_line(to) {
            let mut from = start;
            while from > 0 && (b[from - 1] == b' ' || b[from - 1] == b'\t') {
                from -= 1;
            }
            return (from, end);
        }
        (start, to)
    }

    fn place_near(
        &self,
        t_start: usize,
        t_end: usize,
        after: bool,
        text: &str,
        text_indent: &str,
    ) -> (Splice, usize) {
        let eol = self.eol();
        if self.starts_line(t_start) && self.ends_line(t_end) {
            let ind = self.indent_of(t_start).to_owned();
            let body = reindent(text, text_indent, &ind, eol);
            if after {
                let at = self.line_end(t_end);
                return (
                    sp(at, at, format!("{eol}{ind}{body}")),
                    at + eol.len() + ind.len(),
                );
            }
            let at = self.line_start(t_start);
            return (sp(at, at, format!("{ind}{body}{eol}")), at + ind.len());
        }
        if after {
            return (sp(t_end, t_end, format!(" {text}")), t_end + 1);
        }
        (sp(t_start, t_start, format!("{text} ")), t_start)
    }

    fn sibling(&self, i: usize, target: usize) -> Result<usize, String> {
        let t = self
            .element_at_offset(target)
            .ok_or("the target element is gone")?;
        if t == i {
            return Err("the target is the element itself".into());
        }
        let name = &self.el(i).name;
        let Some((owner, _, _)) = self.parent(i) else {
            return Err(format!(
                "<{name}> is not a child of an element (it is part of an expression); move the expression instead"
            ));
        };
        match self.parent(t) {
            Some((o, _, _)) if o == owner => Ok(t),
            _ => {
                let p = self.point(self.el(t).start);
                Err(format!(
                    "<{}> at {}:{} is not a sibling of <{name}>: moves stay inside the same parent",
                    self.el(t).name,
                    p.line,
                    p.col
                ))
            }
        }
    }

    /// The import declaration binding `local`, with its imported name
    /// ("default", "namespace" or the remote name).
    pub(crate) fn import_of(&self, local: &str) -> Option<(&ImportDecl, String)> {
        for im in &self.idx.imports {
            if im.default == local {
                return Some((im, "default".into()));
            }
            if im.namespace == local {
                return Some((im, "namespace".into()));
            }
            if let Some((remote, _)) = im.named.iter().find(|(_, l)| l == local) {
                return Some((im, remote.clone()));
            }
        }
        None
    }

    /// Imports added in first-request order; a module is patched once.
    pub(crate) fn import_splices(
        &self,
        i: usize,
        specs: &[ImportSpec],
    ) -> Result<Vec<Splice>, String> {
        if specs.is_empty() {
            return Ok(Vec::new());
        }
        let mut modules: BTreeMap<&str, &ImportDecl> = BTreeMap::new();
        for im in &self.idx.imports {
            match modules.get(im.source.as_str()) {
                Some(prev) if prev.namespace.is_empty() => {}
                _ => {
                    modules.insert(&im.source, im);
                }
            }
        }
        let locals = super::index::bindings_near(&self.path, &self.src, self.el(i).start);
        let mut requested: BTreeMap<String, (String, String)> = BTreeMap::new();
        let mut add = |from: &str, local: &str, remote: &str| -> Result<bool, String> {
            if !valid_name(local) || local.contains(['-', ':']) {
                return Err(format!("{local:?} is not an import name"));
            }
            let want = (from.to_owned(), remote.to_owned());
            let mut prev = requested.get(local).cloned();
            if prev.is_none()
                && let Some((im, name)) = self.import_of(local)
            {
                prev = Some((im.source.clone(), name));
            }
            if locals.contains(local) || prev.as_ref().is_some_and(|p| *p != want) {
                return Err(format!(
                    "cannot import {local} from {from:?}: {local} is already bound in {}; choose a different local name",
                    self.path
                ));
            }
            requested.insert(local.to_owned(), want);
            Ok(prev.is_none())
        };
        let mut pending: BTreeMap<String, ImportSpec> = BTreeMap::new();
        let mut order: Vec<String> = Vec::new();
        for spec in specs {
            if spec.from.trim().is_empty() {
                return Err("an import needs from".into());
            }
            if !pending.contains_key(&spec.from) {
                pending.insert(
                    spec.from.clone(),
                    ImportSpec {
                        from: spec.from.clone(),
                        ..Default::default()
                    },
                );
                order.push(spec.from.clone());
            }
            if !spec.default.is_empty() {
                let mut old = pending[&spec.from].default.clone();
                if let Some(im) = modules.get(spec.from.as_str())
                    && !im.default.is_empty()
                {
                    old.clone_from(&im.default);
                }
                if !old.is_empty() && old != spec.default {
                    return Err(format!(
                        "{} is already imported from {:?} as {old}",
                        spec.default, spec.from
                    ));
                }
                if add(&spec.from, &spec.default, "default")? {
                    pending.get_mut(&spec.from).expect("pending").default = spec.default.clone();
                }
            }
            for n in &spec.names {
                if add(&spec.from, n, n)? {
                    pending
                        .get_mut(&spec.from)
                        .expect("pending")
                        .names
                        .push(n.clone());
                }
            }
        }
        let mut out = Vec::new();
        let mut fresh = Vec::new();
        for from in &order {
            let s = &pending[from];
            let im = modules.get(from.as_str());
            if im.is_some() && s.default.is_empty() && s.names.is_empty() {
                continue;
            }
            match im {
                Some(im) if im.namespace.is_empty() => {
                    out.extend(self.merge_import(im, &s.default, &s.names)?);
                }
                _ => fresh.push(import_line(&s.default, &s.names, from)),
            }
        }
        if !fresh.is_empty() {
            let (at, prefix, suffix) = self.new_import_at();
            out.push(sp(
                at,
                at,
                format!("{prefix}{}{suffix}", fresh.join(self.eol())),
            ));
        }
        Ok(out)
    }

    /// Where a new import declaration goes: after the last import, else
    /// after the directive prologue, else at the top.
    fn new_import_at(&self) -> (usize, String, String) {
        let eol = self.eol().to_owned();
        let end = match self.idx.imports.last() {
            Some(im) => im.end,
            None => self.idx.directives_end,
        };
        if end == 0 {
            return (0, String::new(), eol);
        }
        let tail = self.src[end..self.line_end(end)].trim();
        if tail.is_empty() || tail.starts_with("//") {
            return (self.line_end(end), eol, String::new());
        }
        (end, eol.clone(), eol)
    }

    /// Adds a default and named imports to an existing declaration.
    fn merge_import(
        &self,
        im: &ImportDecl,
        def: &str,
        names: &[String],
    ) -> Result<Vec<Splice>, String> {
        let cannot = || format!("cannot read the import of {:?}", im.source);
        if im.default.is_empty()
            && im.namespace.is_empty()
            && im.named.is_empty()
            && im.braces.is_none()
        {
            let at = im.source_start;
            return Ok(vec![sp(at, at, import_clause(def, names))]);
        }
        if !im.default.is_empty() && im.braces.is_none() {
            let at = im.default_end;
            return Ok(vec![sp(at, at, format!(", {{ {} }}", names.join(", ")))]);
        }
        let (_, close) = im.braces.ok_or_else(cannot)?;
        let mut out = Vec::new();
        if !def.is_empty() {
            let at = im.start + "import".len();
            out.push(sp(at, at, format!(" {def},")));
        }
        if names.is_empty() {
            return Ok(out);
        }
        // The last significant character before `}` (comments skipped).
        let last = last_sig_before(&self.src, im.start, close).ok_or_else(cannot)?;
        let all = names.join(", ");
        let text = match self.src.as_bytes()[last] {
            b'{' => format!(" {all} "),
            b',' => format!(" {all},"),
            _ => format!(", {all}"),
        };
        out.push(sp(last + 1, last + 1, text));
        Ok(out)
    }
}

/// The offset of the last non-space, non-comment byte in [from, before).
fn last_sig_before(src: &str, from: usize, before: usize) -> Option<usize> {
    let b = src.as_bytes();
    let mut last = None;
    let mut i = from;
    while i < before {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < before && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < before && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
                continue;
            }
            b' ' | b'\t' | b'\r' | b'\n' => {}
            _ => last = Some(i),
        }
        i += 1;
    }
    last
}

pub(crate) fn import_line(def: &str, names: &[String], from: &str) -> String {
    format!("import {}{};", import_clause(def, names), js_quote(from))
}

fn import_clause(def: &str, names: &[String]) -> String {
    if def.is_empty() && names.is_empty() {
        return String::new();
    }
    let mut parts = Vec::new();
    if !def.is_empty() {
        parts.push(def.to_owned());
    }
    if !names.is_empty() {
        parts.push(format!("{{ {} }}", names.join(", ")));
    }
    format!("{} from ", parts.join(", "))
}

impl Editor {
    fn run(
        &mut self,
        f: &File,
        i: usize,
        op: &Op,
        target: Option<usize>,
    ) -> Result<Option<usize>, String> {
        let start = f.el(i).start;
        match op.op.as_str() {
            "setAttr" => self.set_attr(f, i, op).map(|()| Some(start)),
            "removeAttr" => self.remove_attr(f, i, &op.name).map(|()| Some(start)),
            "setClass" => self.set_class(f, i, op).map(|()| Some(start)),
            "setStyle" => self.set_style(f, i, op).map(|()| Some(start)),
            "setText" => self.set_text(f, i, op).map(|()| Some(start)),
            "move" => self.move_(f, i, op, target).map(Some),
            "remove" => self.remove(f, i).map(|()| None),
            "insert" => self.insert(f, i, op).map(Some),
            "extractComponent" => self.extract(f, i, op).map(Some),
            "" => Err("missing op".into()),
            other => Err(format!(
                "unknown op {other:?} (want setAttr, removeAttr, setClass, setStyle, setText, move, remove, insert or extractComponent)"
            )),
        }
    }

    fn set_attr(&mut self, f: &File, i: usize, op: &Op) -> Result<(), String> {
        if !valid_name(&op.name) {
            return Err("give name, a JSX attribute name".into());
        }
        let text = match &op.value {
            Some(AttrValue {
                string: Some(s),
                expression: None,
            }) => jsx_attr_text(&op.name, s),
            Some(AttrValue {
                string: None,
                expression: Some(x),
            }) => {
                check_expression(x)?;
                format!("{}={{{}}}", op.name, x.trim())
            }
            _ => return Err("give value as {\"string\": ...} or {\"expression\": ...}".into()),
        };
        let attrs = f.attrs(i);
        if let Some(a) = find_attr(&attrs, &[&op.name]) {
            let n = &f.el(i).attrs[a.index];
            self.apply(vec![sp(n.start, n.end, text)]);
            return Ok(());
        }
        let (at, sep) = f.attr_insert_at(i);
        self.apply(vec![sp(at, at, format!("{sep}{text}"))]);
        Ok(())
    }

    fn remove_attr(&mut self, f: &File, i: usize, name: &str) -> Result<(), String> {
        if name.is_empty() {
            return Err("give name".into());
        }
        let el = f.el(i);
        for (k, a) in el.attrs.iter().enumerate() {
            if a.spread || a.name != name {
                continue;
            }
            let from = if k > 0 {
                el.attrs[k - 1].end
            } else {
                el.name_end
            };
            self.apply(vec![sp(from, a.end, "")]);
            return Ok(());
        }
        Err(format!("<{}> has no {name} attribute", el.name))
    }

    fn set_class(&mut self, f: &File, i: usize, op: &Op) -> Result<(), String> {
        if op.add.is_empty() && op.remove.is_empty() {
            return Err("give add and/or remove (class names)".into());
        }
        let attrs = f.attrs(i);
        let Some(ci) = f.class_info(i, &attrs) else {
            if op.add.is_empty() {
                return Ok(());
            }
            let name = if is_intrinsic(&f.el(i).name) && f.uses_class_attr() {
                "class"
            } else {
                "className"
            };
            let (at, sep) = f.attr_insert_at(i);
            self.apply(vec![sp(
                at,
                at,
                format!("{sep}{}", jsx_attr_text(name, &dedupe(&op.add).join(" "))),
            )]);
            return Ok(());
        };
        if !ci.editable {
            return Err(format!(
                "{} is {}, not a string literal; edit it with setAttr",
                ci.attribute,
                describe_class(&ci)
            ));
        }
        let a: &Attr = find_attr(&attrs, &[&ci.attribute]).ok_or("class attribute is gone")?;
        let drop: BTreeSet<&str> = op
            .remove
            .iter()
            .flat_map(|c| c.split_whitespace())
            .collect();
        let mut tokens: Vec<String> = Vec::new();
        for t in &ci.tokens {
            if !drop.contains(t.as_str()) && !tokens.contains(t) {
                tokens.push(t.clone());
            }
        }
        for c in &op.add {
            for w in c.split_whitespace() {
                if !tokens.iter().any(|t| t == w) {
                    tokens.push(w.to_owned());
                }
            }
        }
        let n = &f.el(i).attrs[a.index];
        self.apply(vec![sp(
            n.start,
            n.end,
            jsx_attr_text(&ci.attribute, &tokens.join(" ")),
        )]);
        Ok(())
    }

    fn set_style(&mut self, f: &File, i: usize, op: &Op) -> Result<(), String> {
        if op.set.is_empty() && op.remove.is_empty() {
            return Err("give set (camelCase property: value) and/or remove".into());
        }
        for k in op.set.keys() {
            if !valid_css_prop(k) {
                return Err(format!(
                    "{k:?} is not a camelCase style property (write backgroundColor, not background-color)"
                ));
            }
        }
        for k in &op.remove {
            if !valid_css_prop(k) {
                return Err(format!("{k:?} is not a camelCase style property"));
            }
        }
        let keys: Vec<&String> = op.set.keys().collect();
        let attrs = f.attrs(i);
        let Some(a) = find_attr(&attrs, &["style"]) else {
            if keys.is_empty() {
                return Ok(());
            }
            let parts: Vec<String> = keys
                .iter()
                .map(|k| format!("{}: {}", style_key(k), js_quote(&op.set[*k])))
                .collect();
            let (at, sep) = f.attr_insert_at(i);
            self.apply(vec![sp(
                at,
                at,
                format!("{sep}style={{{{ {} }}}}", parts.join(", ")),
            )]);
            return Ok(());
        };
        let Some(obj): Option<ObjLiteral> = f.style_object(i, a) else {
            let after = a.text.find('=').map_or("", |e| a.text[e + 1..].trim());
            return Err(format!(
                "style is {after}, not an object literal; edit it with setAttr"
            ));
        };
        let drop: BTreeSet<&str> = op
            .remove
            .iter()
            .filter(|k| !op.set.contains_key(*k))
            .map(String::as_str)
            .collect();
        let removing = obj
            .entries
            .iter()
            .any(|en| !en.spread && drop.contains(en.key.as_str()));
        let mut done: BTreeSet<String> = BTreeSet::new();
        let body = &f.src[obj.open + 1..obj.close];
        let multiline = body.contains(['\n', '\r']);
        let eol = f.eol();
        let add_for = |done: &BTreeSet<String>| -> Vec<String> {
            keys.iter()
                .filter(|k| !done.contains(k.as_str()))
                .map(|k| format!("{}: {}", style_key(k), js_quote(&op.set[*k])))
                .collect()
        };
        if removing {
            let mut parts = Vec::new();
            let mut ind = String::new();
            for en in &obj.entries {
                if !en.spread && drop.contains(en.key.as_str()) {
                    continue;
                }
                if !en.spread && op.set.contains_key(&en.key) {
                    done.insert(en.key.clone());
                    parts.push(format!(
                        "{}{}",
                        &f.src[en.start..en.val_start],
                        js_quote(&op.set[&en.key])
                    ));
                } else {
                    parts.push(f.src[en.start..en.end].to_owned());
                }
                if ind.is_empty() {
                    ind = f.indent_of(en.start).to_owned();
                }
            }
            parts.extend(add_for(&done));
            let text = if parts.is_empty() {
                "{}".to_owned()
            } else if multiline {
                if ind.is_empty() {
                    ind = format!("{}{}", f.indent_of(obj.open), f.indent_unit());
                }
                let mut t = format!("{{{eol}{ind}{}", parts.join(&format!(",{eol}{ind}")));
                if obj.trailing {
                    t.push(',');
                }
                t.push_str(&format!("{eol}{}}}", f.indent_of(obj.close)));
                t
            } else {
                format!("{{ {} }}", parts.join(", "))
            };
            self.apply(vec![sp(obj.open, obj.close + 1, text)]);
            return Ok(());
        }
        let mut list = Vec::new();
        for en in &obj.entries {
            if !en.spread && op.set.contains_key(&en.key) {
                done.insert(en.key.clone());
                list.push(sp(en.val_start, en.val_end, js_quote(&op.set[&en.key])));
            }
        }
        let add = add_for(&done);
        if !add.is_empty() {
            match obj.entries.last() {
                None => list.push(sp(obj.open + 1, obj.close, format!(" {} ", add.join(", ")))),
                Some(last) if multiline => {
                    let ind = f.indent_of(last.start).to_owned();
                    let mut text: String = add.iter().map(|s| format!(",{eol}{ind}{s}")).collect();
                    let mut at = last.end;
                    if obj.trailing {
                        text = format!("{},", text.strip_prefix(',').unwrap_or(&text));
                        at = f.comma_after(last.end);
                    }
                    list.push(sp(at, at, text));
                }
                Some(last) => {
                    let (at, text) = if obj.trailing {
                        (f.comma_after(last.end), format!(" {},", add.join(", ")))
                    } else {
                        (last.end, format!(", {}", add.join(", ")))
                    };
                    list.push(sp(at, at, text));
                }
            }
        }
        if !list.is_empty() {
            self.apply(list);
        }
        Ok(())
    }

    fn set_text(&mut self, f: &File, i: usize, op: &Op) -> Result<(), String> {
        let idx = op
            .index
            .ok_or("give index, the child index of a text child (see jsx_inspect children)")?;
        let el = f.el(i);
        let kids = f.children(i);
        if kids.is_empty()
            && idx == 0
            && !el.self_closing
            && let Some(close) = el.close_start
        {
            self.apply(vec![sp(el.open_end, close, escape_jsx_text(&op.text))]);
            return Ok(());
        }
        if idx < 0 || idx as usize >= kids.len() {
            return Err(format!(
                "<{}> has {} children; index {idx} is out of range",
                el.name,
                kids.len()
            ));
        }
        let k = &kids[idx as usize];
        if k.kind != "text" {
            return Err(format!(
                "child {idx} of <{}> is {}, not text",
                el.name,
                article(k.kind)
            ));
        }
        self.apply(vec![sp(
            k.range.start.offset,
            k.range.end.offset,
            escape_jsx_text(&op.text),
        )]);
        Ok(())
    }

    fn move_(
        &mut self,
        f: &File,
        i: usize,
        op: &Op,
        target: Option<usize>,
    ) -> Result<usize, String> {
        if op.before.is_some() == op.after.is_some() {
            return Err("give before or after, the location of a sibling element".into());
        }
        let el = f.el(i);
        if el.in_map {
            return Err(format!(
                "<{}> is rendered by a .map callback: every row comes from the same source, so it cannot move among its siblings",
                el.name
            ));
        }
        let t = f.sibling(i, target.unwrap_or(usize::MAX))?;
        let text = f.src[el.start..el.end].to_owned();
        let (from, to) = f.cut(el.start, el.end);
        let te = f.el(t);
        let (ins, mut at) = f.place_near(
            te.start,
            te.end,
            op.after.is_some(),
            &text,
            f.indent_of(el.start),
        );
        if from < ins.start {
            at -= to - from;
        }
        self.apply(vec![sp(from, to, ""), ins]);
        Ok(at)
    }

    fn remove(&mut self, f: &File, i: usize) -> Result<(), String> {
        let el = f.el(i);
        if f.parent(i).is_none() {
            return Err(format!(
                "<{}> is not a child of an element (it is a component's return value or part of an expression); remove it with edit_file",
                el.name
            ));
        }
        let (from, to) = f.cut(el.start, el.end);
        self.apply(vec![sp(from, to, "")]);
        Ok(())
    }

    fn insert(&mut self, f: &File, i: usize, op: &Op) -> Result<usize, String> {
        check_snippet(&op.jsx)?;
        let jsx = op.jsx.replace("\r\n", "\n").trim().to_owned();
        let eol = f.eol();
        let el = f.el(i);
        let mut start = el.start;
        let mut list = Vec::new();
        match op.position.as_str() {
            "before" | "after" => {
                if f.parent(i).is_none() {
                    return Err(format!(
                        "<{}> is not a child of an element; insert into its parent instead",
                        el.name
                    ));
                }
                let (s, _) = f.place_near(el.start, el.end, op.position == "after", &jsx, "");
                if op.position == "before" {
                    start += s.text.len();
                }
                list.push(s);
            }
            "firstChild" | "lastChild" => {
                if VOID_ELEMENTS.contains(&el.name.to_lowercase().as_str()) {
                    return Err(format!(
                        "<{}> is a void element and cannot have children",
                        el.name
                    ));
                }
                let ind = f.indent_of(el.start).to_owned();
                let child = format!("{ind}{}", f.indent_unit());
                let body = reindent(&jsx, "", &child, eol);
                if el.self_closing {
                    let b = f.src.as_bytes();
                    let mut end = el.open_end - 2;
                    while end > el.name_end && (b[end - 1] == b' ' || b[end - 1] == b'\t') {
                        end -= 1;
                    }
                    let inner = if jsx.contains('\n') {
                        format!("{eol}{child}{body}{eol}{ind}")
                    } else {
                        jsx.clone()
                    };
                    list.push(sp(end, el.open_end, format!(">{inner}</{}>", el.name)));
                } else {
                    let close = el.close_start.ok_or("the element has no closing tag")?;
                    if op.position == "firstChild" {
                        let at = el.open_end;
                        let rest = f.src[at..close].trim_start_matches([' ', '\t']);
                        if rest.starts_with(['\n', '\r']) {
                            list.push(sp(at, at, format!("{eol}{child}{body}")));
                        } else {
                            list.push(sp(at, at, jsx.clone()));
                        }
                    } else if f.starts_line(close)
                        && f.point(close).line != f.point(el.open_end).line
                    {
                        let ls = f.line_start(close);
                        list.push(sp(ls, ls, format!("{child}{body}{eol}")));
                    } else {
                        list.push(sp(close, close, jsx.clone()));
                    }
                }
            }
            _ => return Err("give position: firstChild, lastChild, before or after".into()),
        }
        let imp = f.import_splices(i, &op.imports)?;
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
