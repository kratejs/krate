//! `krate fix` (Go: internal/fix): conservative source rewrites for stable
//! diagnostics, gated on a clean parse. Only patterns whose intent is
//! unambiguous are rewritten:
//!
//! - KR5002: a lowercase DOM event prop given a non-string value
//!   (`onclick={go}` becomes `onClick={go}`);
//! - KR5007: `onChange` on a contentEditable element without `onInput`;
//! - KR5005: `defaultValue`/`defaultChecked` next to a controlling
//!   `value`/`checked` is removed;
//! - KR7125: a tsconfig `baseUrl` naming the directory every `paths`
//!   target already repeats becomes `"."`.
//!
//! Only built-in elements are touched; component props are free-form.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Expression, JSXAttributeItem, JSXAttributeName, JSXAttributeValue, JSXElementName,
    JSXExpression, JSXOpeningElement, UnaryOperator,
};
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType};

pub const CODE_LOWERCASE_EVENT: &str = "KR5002";
pub const CODE_VALUE_AND_DEFAULT: &str = "KR5005";
pub const CODE_CONTENT_EDITABLE_CHANGE: &str = "KR5007";

/// One safe rewrite.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Change {
    #[serde(rename = "File")]
    pub file: String,
    #[serde(rename = "Line")]
    pub line: usize,
    #[serde(rename = "Col")]
    pub col: usize,
    #[serde(rename = "Code")]
    pub code: String,
    #[serde(rename = "From")]
    pub from: String,
    #[serde(rename = "To")]
    pub to: String,
}

/// A file that did not parse, left alone.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Skipped {
    #[serde(rename = "File")]
    pub file: String,
    #[serde(rename = "Reason")]
    pub reason: String,
}

/// The outcome of a run.
#[derive(Debug, Clone, Default)]
pub struct FixResult {
    pub changes: Vec<Change>,
    pub skipped: Vec<Skipped>,
    pub applied: bool,
}

/// A whole-project plan: rewritten sources by file (relative, `/`).
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub files: BTreeMap<String, String>,
    pub changes: Vec<Change>,
    pub skipped: Vec<Skipped>,
}

/// Scans the project for safe fixes and, with `apply`, writes them.
pub fn run(root: &Path, apply: bool) -> Result<FixResult, String> {
    let plan = plan_with_codes(root, &[])?;
    if apply {
        for (rel, text) in &plan.files {
            write_keeping_mode(&root.join(rel), text).map_err(|e| format!("writing {rel}: {e}"))?;
        }
    }
    Ok(FixResult {
        changes: plan.changes,
        skipped: plan.skipped,
        applied: apply,
    })
}

/// The rewritten sources of every safe fix, restricted to `codes` when
/// any are given; nothing is written.
pub fn plan_with_codes(root: &Path, codes: &[String]) -> Result<Plan, String> {
    let allow = allow_set(codes);
    let mut plan = Plan::default();
    let mut files = Vec::new();
    walk(root, root, &mut files);
    for (rel, path) in files {
        let Ok(src) = std::fs::read(&path) else {
            continue;
        };
        let src = String::from_utf8_lossy(&src).into_owned();
        match fix_source(&path, &src, allow.as_ref()) {
            Err(reason) => plan.skipped.push(Skipped { file: rel, reason }),
            Ok((_, changes)) if changes.is_empty() => {}
            Ok((out, mut changes)) => {
                for c in &mut changes {
                    c.file.clone_from(&rel);
                }
                plan.changes.extend(changes);
                plan.files.insert(rel, out);
            }
        }
    }
    if let Some((out, changes)) = fix_tsconfig(root)
        && allow
            .as_ref()
            .is_none_or(|a| a.contains(CODE_TSCONFIG_BASE_URL))
    {
        plan.files.insert("tsconfig.json".into(), out);
        plan.changes.extend(changes);
    }
    Ok(plan)
}

/// One file's rewritten source and fixes (`rel` relative to root, `/`).
pub fn plan_file(
    root: &Path,
    rel: &str,
    codes: &[String],
) -> Result<(String, Vec<Change>), String> {
    let allow = allow_set(codes);
    let rel = crate::paths::clean_slash(rel);
    if rel == "tsconfig.json" {
        return Ok(match fix_tsconfig(root) {
            Some((out, changes))
                if allow
                    .as_ref()
                    .is_none_or(|a| a.contains(CODE_TSCONFIG_BASE_URL)) =>
            {
                (out, changes)
            }
            _ => (String::new(), Vec::new()),
        });
    }
    let abs = root.join(&rel);
    if !fixable(&abs) {
        return Ok((String::new(), Vec::new()));
    }
    let src = std::fs::read_to_string(&abs).map_err(|e| e.to_string())?;
    let (out, mut changes) = fix_source(&abs, &src, allow.as_ref())?;
    for c in &mut changes {
        c.file.clone_from(&rel);
    }
    Ok((out, changes))
}

/// Writes one file's safe fixes ([`plan_file`]) and returns them.
pub fn apply_file(root: &Path, rel: &str, codes: &[String]) -> Result<Vec<Change>, String> {
    let (out, changes) = plan_file(root, rel, codes)?;
    if changes.is_empty() {
        return Ok(changes);
    }
    let rel = crate::paths::clean_slash(rel);
    write_keeping_mode(&root.join(&rel), &out).map_err(|e| format!("writing {rel}: {e}"))?;
    Ok(changes)
}

fn allow_set(codes: &[String]) -> Option<BTreeSet<String>> {
    let set: BTreeSet<String> = codes
        .iter()
        .map(|c| c.trim().to_owned())
        .filter(|c| !c.is_empty())
        .collect();
    (!set.is_empty()).then_some(set)
}

/// Writes atomically, keeping the file's permissions.
pub fn write_keeping_mode(path: &Path, text: &str) -> std::io::Result<()> {
    let perms = std::fs::metadata(path).ok().map(|m| m.permissions());
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut tmp, text.as_bytes())?;
    if let Some(p) = perms {
        tmp.as_file().set_permissions(p)?;
    }
    tmp.persist(path).map(|_| ()).map_err(|e| e.error)
}

/// Source files in directory walk order (entries by name), skipping
/// node_modules, dist, .krate and .git.
fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, std::path::PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            if matches!(
                e.file_name().to_str(),
                Some("node_modules" | "dist" | ".krate" | ".git")
            ) {
                continue;
            }
            walk(root, &path, out);
        } else if fixable(&path) {
            let rel = crate::paths::rel_slash(root, &path);
            out.push((rel, path));
        }
    }
}

fn fixable(path: &Path) -> bool {
    let base = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if base.ends_with(".d.ts") {
        return false;
    }
    matches!(
        Path::new(&base).extension().and_then(|e| e.to_str()),
        Some("tsx" | "jsx" | "ts" | "js")
    )
}

struct Edit {
    start: usize,
    end: usize,
    at: usize,
    to: String,
    code: &'static str,
}

/// The fixed source and its changes, or the first parse error.
pub fn fix_source(
    path: &Path,
    src: &str,
    allow: Option<&BTreeSet<String>>,
) -> Result<(String, Vec<Change>), String> {
    // Blanking keeps every offset, so edits still apply to src.
    let blanked = krate_jseval::tiers::blank_tier_decorators(path, src);
    let alloc = Allocator::default();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("tsx");
    let source_type = match ext {
        "ts" => SourceType::ts(),
        "js" => SourceType::jsx(),
        "jsx" => SourceType::jsx(),
        _ => SourceType::tsx(),
    };
    let parsed = Parser::new(&alloc, &blanked, source_type).parse();
    if let Some(e) = parsed.diagnostics.errors().next() {
        return Err(e.message.to_string());
    }
    let mut v = Collect {
        src,
        edits: Vec::new(),
    };
    v.visit_program(&parsed.program);
    let mut edits = v.edits;
    if let Some(a) = allow {
        edits.retain(|e| a.contains(e.code));
    }
    if edits.is_empty() {
        return Ok((src.to_owned(), Vec::new()));
    }
    edits.sort_by_key(|e| std::cmp::Reverse(e.start));
    let mut out = src.to_owned();
    let mut last = src.len() + 1;
    let mut changes = Vec::new();
    for e in edits {
        if e.end < e.start || e.end > out.len() || e.end > last {
            continue;
        }
        let from = out[e.start..e.end].to_owned();
        out.replace_range(e.start..e.end, &e.to);
        last = e.start;
        let (line, col) = line_col(src, e.at);
        changes.push(Change {
            file: String::new(),
            line,
            col,
            code: e.code.into(),
            from,
            to: e.to,
        });
    }
    changes.sort_by_key(|c| (c.line, c.col));
    Ok((out, changes))
}

/// 1-based line and column (in characters) of a byte offset.
fn line_col(src: &str, at: usize) -> (usize, usize) {
    let before = &src[..at.min(src.len())];
    let line = before.matches('\n').count() + 1;
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    (line, before[line_start..].chars().count() + 1)
}

struct Collect<'s> {
    src: &'s str,
    edits: Vec<Edit>,
}

fn attr_name<'a>(
    item: &'a JSXAttributeItem<'_>,
) -> Option<(&'a str, &'a oxc_ast::ast::JSXAttribute<'a>)> {
    match item {
        JSXAttributeItem::Attribute(a) => match &a.name {
            JSXAttributeName::Identifier(id) => Some((id.name.as_str(), a)),
            JSXAttributeName::NamespacedName(_) => None,
        },
        JSXAttributeItem::SpreadAttribute(_) => None,
    }
}

fn is_string_literal(v: Option<&JSXAttributeValue<'_>>) -> bool {
    match v {
        Some(JSXAttributeValue::StringLiteral(_)) => true,
        Some(JSXAttributeValue::ExpressionContainer(c)) => {
            matches!(&c.expression, JSXExpression::StringLiteral(_))
        }
        _ => false,
    }
}

fn is_undefined(v: Option<&JSXAttributeValue<'_>>) -> bool {
    let Some(JSXAttributeValue::ExpressionContainer(c)) = v else {
        return false;
    };
    let e = match &c.expression {
        JSXExpression::EmptyExpression(_) => return false,
        other => other.to_expression(),
    };
    match e.without_parentheses() {
        Expression::Identifier(id) => id.name == "undefined",
        Expression::NullLiteral(_) => true,
        Expression::UnaryExpression(u) => u.operator == UnaryOperator::Void,
        _ => false,
    }
}

impl<'a> Visit<'a> for Collect<'_> {
    fn visit_jsx_opening_element(&mut self, el: &JSXOpeningElement<'a>) {
        if let JSXElementName::Identifier(id) = &el.name {
            let tag = id.name.as_str();
            if tag.starts_with(|c: char| c.is_ascii_lowercase()) && !tag.contains(['-', '.', ':']) {
                self.element(tag, el);
            }
        }
        oxc_ast_visit::walk::walk_jsx_opening_element(self, el);
    }
}

impl Collect<'_> {
    fn element(&mut self, tag: &str, el: &JSXOpeningElement<'_>) {
        let attrs: Vec<(&str, &oxc_ast::ast::JSXAttribute<'_>)> =
            el.attributes.iter().filter_map(attr_name).collect();
        let by_name = |n: &str| attrs.iter().rev().find(|(k, _)| *k == n).map(|(_, a)| *a);
        for (name, a) in &attrs {
            if let Some(to) = lowercase_event_replacement(name)
                && to != *name
                && !is_string_literal(a.value.as_ref())
            {
                let start = a.span.start as usize;
                self.edits.push(Edit {
                    start,
                    end: start + name.len(),
                    at: start,
                    to,
                    code: CODE_LOWERCASE_EVENT,
                });
            }
        }
        if !matches!(tag, "input" | "textarea" | "select")
            && by_name("contentEditable").is_some()
            && by_name("onInput").is_none()
            && let Some(a) = by_name("onChange")
        {
            let start = a.span.start as usize;
            self.edits.push(Edit {
                start,
                end: start + "onChange".len(),
                at: start,
                to: "onInput".into(),
                code: CODE_CONTENT_EDITABLE_CHANGE,
            });
        }
        for (ctl, def) in [("value", "defaultValue"), ("checked", "defaultChecked")] {
            let (Some(c), Some(d)) = (by_name(ctl), by_name(def)) else {
                continue;
            };
            if is_undefined(c.value.as_ref()) {
                continue;
            }
            let at = d.span.start as usize;
            let end = d.span().end as usize;
            let bytes = self.src.as_bytes();
            let mut start = at;
            while start > 0 && matches!(bytes[start - 1], b' ' | b'\t' | b'\r' | b'\n') {
                start -= 1;
            }
            self.edits.push(Edit {
                start,
                end,
                at,
                to: String::new(),
                code: CODE_VALUE_AND_DEFAULT,
            });
        }
    }
}

const REACT_DOM_EVENTS: &[&str] = &[
    "Abort",
    "AnimationEnd",
    "AnimationIteration",
    "AnimationStart",
    "AuxClick",
    "BeforeInput",
    "BeforeToggle",
    "Blur",
    "CanPlay",
    "CanPlayThrough",
    "Cancel",
    "Change",
    "Click",
    "Close",
    "CompositionEnd",
    "CompositionStart",
    "CompositionUpdate",
    "ContextMenu",
    "Copy",
    "Cut",
    "DoubleClick",
    "Drag",
    "DragEnd",
    "DragEnter",
    "DragExit",
    "DragLeave",
    "DragOver",
    "DragStart",
    "Drop",
    "DurationChange",
    "Emptied",
    "Encrypted",
    "Ended",
    "Error",
    "Focus",
    "GotPointerCapture",
    "Input",
    "Invalid",
    "KeyDown",
    "KeyPress",
    "KeyUp",
    "Load",
    "LoadStart",
    "LoadedData",
    "LoadedMetadata",
    "LostPointerCapture",
    "MouseDown",
    "MouseEnter",
    "MouseLeave",
    "MouseMove",
    "MouseOut",
    "MouseOver",
    "MouseUp",
    "Paste",
    "Pause",
    "Play",
    "Playing",
    "PointerCancel",
    "PointerDown",
    "PointerEnter",
    "PointerLeave",
    "PointerMove",
    "PointerOut",
    "PointerOver",
    "PointerUp",
    "Progress",
    "RateChange",
    "Reset",
    "Resize",
    "Scroll",
    "ScrollEnd",
    "Seeked",
    "Seeking",
    "Select",
    "Stalled",
    "Submit",
    "Suspend",
    "TimeUpdate",
    "Toggle",
    "TouchCancel",
    "TouchEnd",
    "TouchMove",
    "TouchStart",
    "TransitionCancel",
    "TransitionEnd",
    "TransitionRun",
    "TransitionStart",
    "VolumeChange",
    "Waiting",
    "Wheel",
];

fn react_event(lower: &str) -> Option<&'static str> {
    REACT_DOM_EVENTS
        .iter()
        .find(|e| e.eq_ignore_ascii_case(lower))
        .copied()
}

/// The React spelling of a lowercase DOM event prop (`onclick`,
/// `onclickcapture`), or None.
pub fn lowercase_event_replacement(prop: &str) -> Option<String> {
    if prop.len() <= 2 || !prop.starts_with("on") {
        return None;
    }
    let mut name = prop[2..].to_lowercase();
    let mut capture = false;
    if let Some(base) = name.strip_suffix("capture")
        && react_event(base).is_some()
        && base != "gotpointer"
        && base != "lostpointer"
    {
        name = base.to_owned();
        capture = true;
    }
    let want = react_event(&name)?;
    Some(format!("on{want}{}", if capture { "Capture" } else { "" }))
}

pub const CODE_TSCONFIG_BASE_URL: &str = "KR7125";

/// The tsconfig fix: a `baseUrl` naming a subdirectory that every `paths`
/// target repeats (and that exists only under the root) becomes `"."`.
pub fn fix_tsconfig(root: &Path) -> Option<(String, Vec<Change>)> {
    let src = std::fs::read_to_string(root.join("tsconfig.json")).ok()?;
    let stripped = krate_config::tsconfig_paths::strip_jsonc(src.as_bytes());
    let v: serde_json::Value = serde_json::from_slice(&stripped).ok()?;
    let co = v.get("compilerOptions")?;
    let base = clean_rel(co.get("baseUrl")?.as_str()?);
    let paths = co.get("paths")?.as_object()?;
    if paths.is_empty()
        || base.is_empty()
        || base == "."
        || base.starts_with("..")
        || base.starts_with('/')
    {
        return None;
    }
    for targets in paths.values() {
        let targets = targets.as_array()?;
        if targets.is_empty() {
            return None;
        }
        for t in targets {
            if !target_meant_root(root, &base, t.as_str()?) {
                return None;
            }
        }
    }
    let (start, end, line, col) = find_base_url_value(&src)?;
    let out = format!("{}\".\"{}", &src[..start], &src[end..]);
    Some((
        out,
        vec![Change {
            file: "tsconfig.json".into(),
            line,
            col,
            code: CODE_TSCONFIG_BASE_URL.into(),
            from: src[start..end].to_owned(),
            to: "\".\"".into(),
        }],
    ))
}

fn clean_rel(p: &str) -> String {
    let p = p.replace('\\', "/");
    if p.is_empty() {
        return String::new();
    }
    crate::paths::clean(&p)
}

fn target_meant_root(root: &Path, base: &str, target: &str) -> bool {
    let t = clean_rel(target);
    if t.is_empty() || t == "." || t.starts_with('/') || t.starts_with("..") {
        return false;
    }
    if t != base && !t.starts_with(&format!("{base}/")) {
        return false;
    }
    let literal = t.split('*').next().unwrap_or("").trim_end_matches('/');
    if literal.is_empty() {
        return false;
    }
    root.join(literal).exists() && !root.join(base).join(literal).exists()
}

/// The span (quotes included), 1-based line and column of the string
/// value of compilerOptions.baseUrl in JSONC source.
fn find_base_url_value(src: &str) -> Option<(usize, usize, usize, usize)> {
    let b = src.as_bytes();
    let mut keys: Vec<String> = Vec::new();
    let mut depth = 0usize;
    let (mut line, mut line_start) = (1usize, 0usize);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
            line_start = i + 1;
            i += 1;
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                if b[i] == b'\n' {
                    line += 1;
                    line_start = i + 1;
                }
                i += 1;
            }
            i += 2;
        } else if c == b'{' {
            depth += 1;
            if keys.len() < depth {
                keys.resize(depth, String::new());
            }
            keys[depth - 1].clear();
            i += 1;
        } else if c == b'}' {
            if depth > 0 {
                keys[depth - 1].clear();
                depth -= 1;
            }
            i += 1;
        } else if c == b'"' {
            let s = i;
            i += 1;
            while i < b.len() && b[i] != b'"' {
                if b[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            if i >= b.len() {
                return None;
            }
            i += 1;
            let text = &src[s..i];
            let mut j = i;
            while j < b.len() && matches!(b[j], b' ' | b'\t' | b'\r' | b'\n') {
                j += 1;
            }
            if j < b.len() && b[j] == b':' && depth > 0 {
                if let Ok(k) = serde_json::from_str::<String>(text) {
                    keys[depth - 1] = k;
                }
                continue;
            }
            if depth == 2 && keys[0] == "compilerOptions" && keys[1] == "baseUrl" {
                return Some((s, i, line, s - line_start + 1));
            }
        } else {
            i += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests;
