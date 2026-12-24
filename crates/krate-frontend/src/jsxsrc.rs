//! Maps rendered elements back to their JSX source, for visual editors
//! (`devServer.sourceLocations`, `KRATE_DEV_SOURCE_LOCATIONS=1`; `krate dev`
//! only).
//!
//! [`annotate`] writes the marks into a module's text as the build loads it,
//! so the build-time render, the client compiler and the island bundles all
//! see the same ones:
//!
//! - an intrinsic element gets `data-krate-src="<path>:<line>:<col>"`, the
//!   position of its `<` in the file (1-based, columns in UTF-16 units), and
//!   `data-krate-dyn` when it is a root of a `.map()` callback or of a
//!   conditional branch. The built-in `<Link>` gets them too: it passes them
//!   on to its `<a>`.
//! - any other component tag gets a comment after its name, which the two
//!   renderers read with [`call_site`] and write as `data-krate-comp` on what
//!   the instance renders. A comment is no prop, so no component sees it.
//!
//! The marks add no line, so only columns move: [`unmark_line`] gives a
//! diagnostic its own back.

use std::collections::HashMap;
use std::path::Path;

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_span::GetSpan;

use crate::astdoc::LineIndex;

/// The location of an element.
pub const ATTR_SRC: &str = "data-krate-src";
/// The call sites of the instances an element is a root of.
pub const ATTR_COMP: &str = "data-krate-comp";
/// The list and conditional constructs an element is a root of.
pub const ATTR_DYN: &str = "data-krate-dyn";
/// Separates the call sites of [`ATTR_COMP`], outermost first.
pub const COMP_SEP: char = ';';
/// Turns source locations on for `krate dev`.
pub const ENV_VAR: &str = "KRATE_DEV_SOURCE_LOCATIONS";

const CALL_OPEN: &str = "/*@krate-src ";
const CALL_CLOSE: &str = "*/";

/// Whether the value of [`ENV_VAR`] asks for source locations.
pub fn env_enabled(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// The root-relative path of `path` when it is project source: inside
/// `root`, and in no dependency or generated directory.
pub fn rel_path(root: &Path, path: &Path) -> Option<String> {
    let inside = |root: &Path, path: &Path| -> Option<String> {
        let rel = path.strip_prefix(root).ok()?;
        Some(rel.to_string_lossy().replace('\\', "/"))
    };
    let rel = inside(root, path).or_else(|| {
        // One of them may go through a symlink (/var on macOS).
        inside(
            &krate_diag::paths::canonicalize(root).ok()?,
            &krate_diag::paths::canonicalize(path).ok()?,
        )
    })?;
    let own = !rel.is_empty()
        && rel
            .split('/')
            .all(|s| s != "node_modules" && s != ".." && !s.starts_with('.'));
    // What neither an attribute nor a comment on one line can hold.
    (own && !rel.contains(['\n', '\r']) && !rel.contains(CALL_CLOSE)).then_some(rel)
}

/// Elements that get no location: document and head elements, raw text and
/// template elements.
fn unmarked(tag: &str) -> bool {
    matches!(
        tag,
        "html"
            | "head"
            | "body"
            | "meta"
            | "link"
            | "title"
            | "script"
            | "style"
            | "base"
            | "noscript"
            | "template"
            | "slot"
            | "krate-head"
    )
}

/// The callback of `xs.map(fn)` / `xs.flatMap(fn)` when it is an arrow.
pub fn map_callback<'a, 'b>(c: &'b CallExpression<'a>) -> Option<&'b ArrowFunctionExpression<'a>> {
    let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else {
        return None;
    };
    if m.property.name != "map" && m.property.name != "flatMap" {
        return None;
    }
    match c.arguments.first()? {
        Argument::ArrowFunctionExpression(a) => Some(a),
        _ => None,
    }
}

/// The expressions an arrow returns (not those of nested functions).
pub fn fn_results<'a, 'b>(f: &'b ArrowFunctionExpression<'a>) -> Vec<&'b Expression<'a>> {
    fn stmts<'a, 'b>(list: &'b [Statement<'a>], out: &mut Vec<&'b Expression<'a>>) {
        for st in list {
            match st {
                Statement::ReturnStatement(r) => out.extend(&r.argument),
                Statement::BlockStatement(b) => stmts(&b.body, out),
                Statement::IfStatement(i) => {
                    stmts(std::slice::from_ref(&i.consequent), out);
                    if let Some(a) = &i.alternate {
                        stmts(std::slice::from_ref(a), out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    match &f.body {
        ArrowFunctionBody::FunctionBody(b) => stmts(&b.statements, &mut out),
        body => out.extend(body.as_expression()),
    }
    out
}

/// The offsets of the elements an expression renders at its top level.
pub fn roots(e: &Expression<'_>, out: &mut Vec<usize>) {
    match e {
        Expression::JSXElement(el) => out.push(el.span.start as usize),
        Expression::JSXFragment(f) => roots_of_children(&f.children, out),
        Expression::ConditionalExpression(c) => {
            roots(&c.consequent, out);
            roots(&c.alternate, out);
        }
        Expression::LogicalExpression(l) => {
            roots(&l.right, out);
            if l.operator != LogicalOperator::And {
                roots(&l.left, out);
            }
        }
        Expression::ParenthesizedExpression(p) => roots(&p.expression, out),
        Expression::TSAsExpression(t) => roots(&t.expression, out),
        Expression::TSSatisfiesExpression(t) => roots(&t.expression, out),
        Expression::TSTypeAssertion(t) => roots(&t.expression, out),
        Expression::TSNonNullExpression(t) => roots(&t.expression, out),
        _ => {}
    }
}

fn roots_of_children(children: &[JSXChild<'_>], out: &mut Vec<usize>) {
    for c in children {
        match c {
            JSXChild::Element(el) => out.push(el.span.start as usize),
            JSXChild::Fragment(f) => roots_of_children(&f.children, out),
            JSXChild::ExpressionContainer(ec) => {
                if let Some(e) = ec.expression.as_expression() {
                    roots(e, out);
                }
            }
            _ => {}
        }
    }
}

/// An element to mark.
struct Found {
    start: usize,
    /// Where its attributes go.
    at: usize,
    /// The tag of a component; None for an element that takes attributes.
    component: Option<String>,
}

struct Marks<'s> {
    source: &'s str,
    /// `<Link>` is the compiler's built-in tag.
    link: bool,
    found: Vec<Found>,
    /// The constructs an element is a root of, outermost first.
    dyns: HashMap<usize, Vec<&'static str>>,
}

impl Marks<'_> {
    fn dynamic(&mut self, starts: Vec<usize>, token: &'static str) {
        for s in starts {
            let list = self.dyns.entry(s).or_default();
            if !list.contains(&token) {
                list.push(token);
            }
        }
    }
}

impl<'a> Visit<'a> for Marks<'_> {
    fn visit_jsx_element(&mut self, el: &JSXElement<'a>) {
        let open = &el.opening_element;
        let name = open.name.span();
        let tag = &self.source[name.start as usize..name.end as usize];
        let intrinsic = tag.starts_with(|c: char| c.is_ascii_lowercase()) && !tag.contains('.');
        let own = open.attributes.iter().any(|a| {
            matches!(a, JSXAttributeItem::Attribute(a)
                if a.name.as_identifier().is_some_and(|n| n.name == ATTR_SRC))
        });
        if intrinsic || self.link && tag == "Link" {
            if !own && !unmarked(tag) {
                self.found.push(Found {
                    start: el.span.start as usize,
                    at: open
                        .type_arguments
                        .as_ref()
                        .map_or(name.end, |t| t.span.end) as usize,
                    component: None,
                });
            }
        } else {
            self.found.push(Found {
                start: el.span.start as usize,
                at: name.end as usize,
                component: Some(tag.split_whitespace().collect()),
            });
        }
        walk::walk_jsx_element(self, el);
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Some(f) = map_callback(c) {
            let mut starts = Vec::new();
            for e in fn_results(f) {
                roots(e, &mut starts);
            }
            self.dynamic(starts, "map");
        }
        walk::walk_call_expression(self, c);
    }

    fn visit_conditional_expression(&mut self, c: &ConditionalExpression<'a>) {
        let mut starts = Vec::new();
        roots(&c.consequent, &mut starts);
        roots(&c.alternate, &mut starts);
        self.dynamic(starts, "cond");
        walk::walk_conditional_expression(self, c);
    }

    fn visit_logical_expression(&mut self, l: &LogicalExpression<'a>) {
        let mut starts = Vec::new();
        roots(&l.right, &mut starts);
        if l.operator != LogicalOperator::And {
            roots(&l.left, &mut starts);
        }
        self.dynamic(starts, "cond");
        walk::walk_logical_expression(self, l);
    }
}

/// Whether `<Link>` is the compiler's built-in tag in a program: nothing but
/// an import from Krate binds the name at its top level.
fn builtin_link(program: &Program<'_>) -> bool {
    fn names(d: &Declaration<'_>) -> bool {
        match d {
            Declaration::FunctionDeclaration(f) => f.id.as_ref().is_some_and(|i| i.name == "Link"),
            Declaration::ClassDeclaration(c) => c.id.as_ref().is_some_and(|i| i.name == "Link"),
            Declaration::VariableDeclaration(v) => v.declarations.iter().any(|d| {
                d.id.get_binding_identifiers()
                    .iter()
                    .any(|i| i.name == "Link")
            }),
            _ => false,
        }
    }
    !program.body.iter().any(|st| match st {
        Statement::ImportDeclaration(d) => {
            d.source.value != "@krate/runtime"
                && d.source.value != "@krate/core"
                && d.specifiers
                    .iter()
                    .flatten()
                    .any(|s| s.local().name == "Link")
        }
        Statement::ExportNamedDeclaration(e) => e.declaration.as_ref().is_some_and(names),
        Statement::ExportDefaultDeclaration(e) => match &e.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                f.id.as_ref().is_some_and(|i| i.name == "Link")
            }
            ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                c.id.as_ref().is_some_and(|i| i.name == "Link")
            }
            _ => false,
        },
        st => st.as_declaration().is_some_and(names),
    })
}

/// `source`, the text of the project file `rel`, with the marks of its JSX.
/// None when it has no JSX, or does not parse.
pub fn annotate(path: &Path, source: &str, rel: &str) -> Option<String> {
    if !source.contains('<') {
        return None;
    }
    crate::with_allocator(|alloc| {
        let source_type = crate::parse::source_type_for_path(path);
        let ret = oxc_parser::Parser::new(alloc, source, source_type).parse();
        if ret.diagnostics.has_errors() {
            return None;
        }
        let mut marks = Marks {
            source,
            link: builtin_link(&ret.program),
            found: Vec::new(),
            dyns: HashMap::default(),
        };
        marks.visit_program(&ret.program);
        let Marks {
            mut found, dyns, ..
        } = marks;
        if found.is_empty() {
            return None;
        }
        found.sort_by_key(|f| f.at);
        let lines = LineIndex::new(source);
        let mut out = String::with_capacity(source.len() + found.len() * 64);
        let mut last = 0;
        for f in &found {
            out.push_str(&source[last..f.at]);
            last = f.at;
            let (line, col) = lines.line_col(f.start);
            match &f.component {
                Some(name) => {
                    out.push_str(&format!("{CALL_OPEN}{name}@{rel}:{line}:{col}{CALL_CLOSE}"));
                }
                None => {
                    let rel = krate_diag::escape::html(rel);
                    out.push_str(&format!(" {ATTR_SRC}=\"{rel}:{line}:{col}\""));
                    if let Some(d) = dyns.get(&f.start) {
                        out.push_str(&format!(" {ATTR_DYN}=\"{}\"", d.join(" ")));
                    }
                }
            }
        }
        out.push_str(&source[last..]);
        Some(out)
    })
}

/// The call site (`Name@path:line:col`) of the component tag whose name ends
/// at `name_end` in an annotated source.
pub fn call_site(source: &str, name_end: u32) -> Option<&str> {
    let rest = source.get(name_end as usize..)?.strip_prefix(CALL_OPEN)?;
    Some(&rest[..rest.find(CALL_CLOSE)?])
}

/// The mark at the start of `s`: its length.
fn mark_len(s: &str) -> Option<usize> {
    if let Some(rest) = s.strip_prefix(CALL_OPEN) {
        return Some(CALL_OPEN.len() + rest.find(CALL_CLOSE)? + CALL_CLOSE.len());
    }
    let rest = s.strip_prefix(' ')?;
    let value = [ATTR_SRC, ATTR_DYN]
        .iter()
        .find_map(|a| rest.strip_prefix(a)?.strip_prefix("=\""))?;
    Some(s.len() - value.len() + value.find('"')? + 1)
}

/// A line of an annotated source as the file has it, and the column (1-based,
/// UTF-16) that `col` of the annotated line is there.
pub fn unmark_line(line: &str, col: usize) -> (String, usize) {
    let mut out = String::with_capacity(line.len());
    let mut at = 1;
    let mut own = 1;
    let mut found = None;
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        if let Some(n) = mark_len(rest) {
            let end = at + rest[..n].encode_utf16().count();
            // Inside a mark: where it was put.
            if found.is_none() && col < end && col >= at {
                found = Some(own);
            }
            at = end;
            rest = &rest[n..];
            continue;
        }
        if found.is_none() && at >= col {
            found = Some(own);
        }
        out.push(c);
        at += c.len_utf16();
        own += c.len_utf16();
        rest = &rest[c.len_utf8()..];
    }
    (out, found.unwrap_or(own + col.saturating_sub(at)))
}

/// Gives the diagnostics of annotated files the lines and columns the files
/// have. A diagnostic without its line is looked up in the file.
pub fn unmark_diagnostics(root: &Path, diagnostics: &mut [krate_diag::Diagnostic]) {
    let mut files: HashMap<String, Option<String>> = HashMap::default();
    for d in diagnostics {
        if d.line <= 0 || d.col <= 0 {
            continue;
        }
        if !d.source.is_empty() {
            let (line, col) = unmark_line(&d.source, d.col as usize);
            if line != d.source {
                d.col = col as i64;
                d.source = line;
            }
            continue;
        }
        let marked = files.entry(d.file.clone()).or_insert_with(|| {
            let path = root.join(&d.file);
            let rel = rel_path(root, &path)?;
            annotate(&path, &std::fs::read_to_string(&path).ok()?, &rel)
        });
        if let Some(line) = marked
            .as_ref()
            .and_then(|m| m.split('\n').nth(d.line as usize - 1))
        {
            d.col = unmark_line(line, d.col as usize).1 as i64;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(source: &str) -> String {
        annotate(Path::new("/p/src/a.tsx"), source, "src/a.tsx").expect("annotated")
    }

    #[test]
    fn elements_get_attributes_and_components_a_comment() {
        assert_eq!(
            mark("const a = <main><Card title=\"x\"/><ui.Row /><br/></main>;"),
            "const a = <main data-krate-src=\"src/a.tsx:1:11\"><Card/*@krate-src Card@src/a.tsx:1:17*/ title=\"x\"/><ui.Row/*@krate-src ui.Row@src/a.tsx:1:34*/ /><br data-krate-src=\"src/a.tsx:1:44\"/></main>;"
        );
        // UTF-16 columns, type arguments, head elements.
        assert_eq!(
            mark(
                "const e = \"\u{1f600}\"; const a = <><T<string> x={1} /><title>t</title><p/></>;"
            ),
            "const e = \"\u{1f600}\"; const a = <><T/*@krate-src T@src/a.tsx:1:29*/<string> x={1} /><title>t</title><p data-krate-src=\"src/a.tsx:1:64\"/></>;"
        );
    }

    #[test]
    fn list_and_conditional_roots_are_named() {
        let out = mark(
            "const a = <ul>{xs.map((x) => x ? <li><b/></li> : <><i/></>)}{y && <p/>}{z.map((x) => { if (x) return <s/>; return <u/>; })}</ul>;",
        );
        for want in [
            "<li data-krate-src=\"src/a.tsx:1:34\" data-krate-dyn=\"map cond\">",
            "<b data-krate-src=\"src/a.tsx:1:38\"/>",
            "<i data-krate-src=\"src/a.tsx:1:52\" data-krate-dyn=\"map cond\"/>",
            "<p data-krate-src=\"src/a.tsx:1:67\" data-krate-dyn=\"cond\"/>",
            "<s data-krate-src=\"src/a.tsx:1:102\" data-krate-dyn=\"map\"/>",
        ] {
            assert!(out.contains(want), "{want} in {out}");
        }
    }

    #[test]
    fn only_the_built_in_link_takes_attributes() {
        assert!(mark("const a = <Link href=\"/\" />;").contains("<Link data-krate-src="));
        assert!(
            mark("import { Link } from '@krate/runtime'; const a = <Link />;")
                .contains("<Link data-krate-src=")
        );
        for own in [
            "import { Link } from 'other'; const a = <Link />;",
            "import Link from 'next/link'; const a = <Link />;",
            "function Link() {} const a = <Link />;",
            "export const Link = 1; const a = <Link />;",
        ] {
            assert!(mark(own).contains("<Link/*@krate-src Link@"), "{own}");
        }
    }

    #[test]
    fn a_file_without_jsx_or_with_an_error_is_left_alone() {
        let p = Path::new("a.tsx");
        assert_eq!(annotate(p, "const a = 1 < 2;", "a.tsx"), None);
        assert_eq!(annotate(p, "const a = <p>;", "a.tsx"), None);
        // An element that names its own source keeps it.
        assert_eq!(
            annotate(p, "const a = <p data-krate-src=\"x\" />;", "a.tsx"),
            None
        );
    }

    #[test]
    fn call_sites_are_read_back() {
        let out = mark("const a = <Card />;");
        let end = out.find("Card").unwrap() + 4;
        assert_eq!(call_site(&out, end as u32), Some("Card@src/a.tsx:1:11"));
        assert_eq!(call_site("<Card />", 5), None);
        assert_eq!(call_site("<Card />", 500), None);
    }

    #[test]
    fn a_line_and_its_columns_come_back() {
        let src = "const a = ok ? <p>\u{1f600}<Card x={y}/></p> : <b/>;";
        let marked = mark(src);
        for (i, c) in marked.char_indices() {
            let col = marked[..i].encode_utf16().count() + 1;
            let (line, own) = unmark_line(&marked, col);
            assert_eq!(line, src);
            let at: usize = {
                let (mut n, mut b) = (1, 0);
                for ch in src.chars() {
                    if n >= own {
                        break;
                    }
                    n += ch.len_utf16();
                    b += ch.len_utf8();
                }
                b
            };
            // Outside a mark, the same character is at both.
            if marked[i..].starts_with("y}")
                || c == '\u{1f600}'
                || marked[i..].starts_with("b data")
            {
                assert_eq!(src[at..].chars().next(), Some(c), "{col} {own}");
            }
        }
        assert_eq!(unmark_line("plain", 3), ("plain".into(), 3));
        assert_eq!(unmark_line("ab", 9), ("ab".into(), 9));
    }

    #[test]
    fn only_project_files_have_a_path() {
        let root = Path::new("/p");
        let rel = |p: &str| rel_path(root, Path::new(p));
        assert_eq!(rel("/p/src/a.tsx").as_deref(), Some("src/a.tsx"));
        for p in [
            "/q/a.tsx",
            "/p/node_modules/a/b.tsx",
            "/p/.krate/a.tsx",
            "/p/a*/b.tsx",
        ] {
            assert_eq!(rel(p), None, "{p}");
        }
    }

    #[test]
    fn the_environment_variable() {
        for on in ["1", "true", " Yes ", "ON"] {
            assert!(env_enabled(Some(on)), "{on}");
        }
        for off in [None, Some(""), Some("0"), Some("false")] {
            assert!(!env_enabled(off), "{off:?}");
        }
    }
}
