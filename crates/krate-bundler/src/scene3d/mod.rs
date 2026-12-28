//! Build-time compilation of 3D scenes, as Go's `internal/scene3d`.
//!
//! `@krate/3d`: a `<Canvas>` whose scene the pass fully understands is
//! replaced by `<K3dCanvas setup={(canvas) => { ... }} />`, a plain
//! component whose setup makes the Filament engine calls directly: static
//! transforms are folded into world matrices, repeated meshes become one
//! instanced draw, reactive props become effects that write the engine.
//! A scene it cannot analyse stays as written (the runtime Canvas renders
//! it) with a KR8701 warning naming the construct. Custom
//! `<shaderMaterial>`s are compiled by Filament's matc (see
//! [`ShaderCompiler`]).
//!
//! `@krate/three`: the provably static parts of a `<Canvas>` become one
//! `<K3CompiledScene build={...} />` per parent that builds the three.js
//! objects directly; everything else stays on the reconciler.
//!
//! Both passes edit the module text where the bundler prepares it, and
//! keep every line where it was so later diagnostics point at the source.

mod colors;
mod fold;
mod k3d;
pub mod matc;
mod math;
mod three;

use std::path::{Path, PathBuf};

use krate_diag::Diagnostic;
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};

/// The Filament release the packaged materials (packages/3d/materials)
/// are built for, and the matc that compiles custom shaders.
pub const FILAMENT_VERSION: &str = "1.53.4";

/// Compiles a generated Filament material source (`.mat` text) into
/// `out_dir`, returning the `.filamat` path. Errors are diagnostics
/// without a position; the pass places them at the `<shaderMaterial>`.
pub trait ShaderCompiler: Send + Sync + std::fmt::Debug {
    fn compile(&self, mat: &[u8], out_dir: &Path) -> Result<PathBuf, Diagnostic>;
}

/// The site URLs of the engine files a scene loads at run time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Assets {
    /// filament.js (filament.wasm sits next to it).
    pub filament_url: String,
    /// The directory of the packaged `.filamat` files.
    pub material_base: String,
}

/// What the build provides to the pass.
pub(crate) trait Env {
    /// The engine files, registered as site assets. An error becomes the
    /// KR8702 warning.
    fn assets(&self) -> Result<Assets, String>;
    /// Compiles a material source and returns the `.filamat` URL.
    fn shader(&self, mat: &[u8]) -> Result<String, Diagnostic>;
}

/// Whether the module can hold a scene either pass compiles.
pub(crate) fn mentions(source: &str) -> bool {
    source.contains("@krate/3d") || source.contains("@krate/three")
}

/// The module with its scenes compiled (None when nothing changed) and
/// the pass's diagnostics: KR8701/KR8702 warnings, and errors for a
/// custom shader that does not compile.
pub(crate) fn rewrite(
    path: &str,
    source: &str,
    env: &dyn Env,
) -> (Option<String>, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let mut code = None;
    if source.contains("@krate/3d") {
        code = with_module(path, source, |m| k3d::rewrite(m, env, &mut diags));
    }
    let text = code.as_deref().unwrap_or(source);
    if text.contains("@krate/three")
        && let Some(next) = with_module(path, text, three::rewrite)
    {
        code = Some(next);
    }
    (code, diags)
}

/// A parsed module and its scopes.
pub(super) struct Module<'b, 'a> {
    pub(super) path: &'b str,
    pub(super) src: &'a str,
    pub(super) program: &'b Program<'a>,
    pub(super) semantic: &'b Semantic<'a>,
    pub(super) lines: krate_frontend::astdoc::LineIndex<'a>,
}

fn with_module<R>(
    path: &str,
    source: &str,
    f: impl FnOnce(&Module<'_, '_>) -> Option<R>,
) -> Option<R> {
    let alloc = Allocator::default();
    let st = SourceType::from_path(path).unwrap_or_else(|_| SourceType::tsx());
    let ret = Parser::new(&alloc, source, st).parse();
    if ret.diagnostics.has_errors() {
        return None;
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&ret.program)
        .semantic;
    f(&Module {
        path,
        src: source,
        program: &ret.program,
        semantic: &semantic,
        lines: krate_frontend::astdoc::LineIndex::new(source),
    })
}

impl<'a> Module<'_, 'a> {
    pub(super) fn text(&self, span: Span) -> &'a str {
        span.source_text(self.src)
    }

    /// The 1-based line and column of an offset, and that source line.
    pub(super) fn position(&self, offset: u32) -> (i64, i64, String) {
        let (line, col) = self.lines.line_col(offset as usize);
        let text = self
            .src
            .lines()
            .nth(line - 1)
            .unwrap_or("")
            .trim_end_matches('\r');
        (line as i64, col as i64, text.to_owned())
    }

    /// The outermost JSX elements `is_target` accepts, in source order.
    pub(super) fn outermost(
        &self,
        is_target: impl Fn(&JSXElement<'a>) -> bool,
    ) -> Vec<&'a JSXElement<'a>> {
        let mut found: Vec<&'a JSXElement<'a>> = self
            .semantic
            .nodes()
            .iter()
            .filter_map(|n| match n.kind() {
                oxc_ast::AstKind::JSXElement(el) if is_target(el) => Some(el),
                _ => None,
            })
            .collect();
        found.sort_by_key(|el| el.span.start);
        let mut out: Vec<&'a JSXElement<'a>> = Vec::new();
        for el in found {
            if !out
                .iter()
                .any(|o| o.span.start <= el.span.start && el.span.end <= o.span.end)
            {
                out.push(el);
            }
        }
        out
    }

    /// The span of each reference to a symbol.
    pub(super) fn reference_spans(&self, sym: oxc_syntax::symbol::SymbolId) -> Vec<Span> {
        let scoping = self.semantic.scoping();
        scoping
            .get_resolved_reference_ids(sym)
            .iter()
            .map(|r| {
                let node = scoping.get_reference(*r).node_id();
                self.semantic.nodes().kind(node).span()
            })
            .collect()
    }
}

/// The `@krate/...` import declarations of a module and the value
/// bindings they make.
pub(super) fn value_imports<'a>(
    program: &'a Program<'a>,
) -> impl Iterator<Item = (&'a ImportDeclaration<'a>, &'a str)> {
    program.body.iter().filter_map(|s| match s {
        Statement::ImportDeclaration(d) if d.import_kind.is_value() => {
            Some((&**d, d.source.value.as_str()?))
        }
        _ => None,
    })
}

/// The name an import specifier imports (`default` and `*` for the
/// default and namespace forms).
pub(super) fn imported_name<'a>(s: &ImportDeclarationSpecifier<'a>) -> Option<&'a str> {
    match s {
        ImportDeclarationSpecifier::ImportSpecifier(s) if s.import_kind.is_value() => {
            match &s.imported {
                ModuleExportName::IdentifierName(n) => Some(n.name.as_str()),
                ModuleExportName::IdentifierReference(n) => Some(n.name.as_str()),
                ModuleExportName::StringLiteral(n) => n.value.as_str(),
            }
        }
        ImportDeclarationSpecifier::ImportSpecifier(_) => None,
        ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => Some("default"),
        ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => Some("*"),
    }
}

/// A JSX tag name as written (`mesh`, `Canvas`, `K.Canvas`).
pub(super) fn tag_name(name: &JSXElementName<'_>) -> String {
    fn member(m: &JSXMemberExpression<'_>) -> String {
        let object = match &m.object {
            JSXMemberExpressionObject::IdentifierReference(id) => id.name.to_string(),
            JSXMemberExpressionObject::MemberExpression(inner) => member(inner),
            JSXMemberExpressionObject::ThisExpression(_) => "this".into(),
        };
        format!("{object}.{}", m.property.name)
    }
    match name {
        JSXElementName::Identifier(id) => id.name.to_string(),
        JSXElementName::IdentifierReference(id) => id.name.to_string(),
        JSXElementName::NamespacedName(n) => format!("{}:{}", n.namespace.name, n.name.name),
        JSXElementName::MemberExpression(m) => member(m),
        JSXElementName::ThisExpression(_) => "this".into(),
    }
}

/// A lower-case scene tag such as `mesh` (not a component).
pub(super) fn intrinsic_name<'a>(el: &JSXElement<'a>) -> Option<&'a str> {
    match &el.opening_element.name {
        JSXElementName::Identifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

/// An attribute value.
#[derive(Clone, Copy)]
pub(super) enum AttrVal<'a> {
    /// `flag` without a value.
    True,
    Str(&'a StringLiteral<'a>),
    Expr(&'a Expression<'a>),
    /// An element or empty container as the value.
    Other(Span),
}

#[derive(Clone, Copy)]
pub(super) struct Attr<'a> {
    pub(super) name: &'a str,
    /// The whole `name={value}` item.
    pub(super) span: Span,
    pub(super) val: AttrVal<'a>,
}

/// The attributes of an element in order, or Err with the offset of a
/// spread.
pub(super) fn attributes<'a>(o: &'a JSXOpeningElement<'a>) -> Result<Vec<Attr<'a>>, u32> {
    o.attributes
        .iter()
        .map(|item| match item {
            JSXAttributeItem::SpreadAttribute(s) => Err(s.span.start),
            JSXAttributeItem::Attribute(a) => {
                let name = match &a.name {
                    JSXAttributeName::Identifier(id) => id.name.as_str(),
                    // A namespaced name is never a prop the passes know.
                    JSXAttributeName::NamespacedName(_) => "(namespaced)",
                };
                let val = match &a.value {
                    None => AttrVal::True,
                    Some(JSXAttributeValue::StringLiteral(s)) => AttrVal::Str(s),
                    Some(JSXAttributeValue::ExpressionContainer(c)) => {
                        match c.expression.as_expression() {
                            Some(e) => AttrVal::Expr(e),
                            None => AttrVal::Other(c.span),
                        }
                    }
                    Some(v) => AttrVal::Other(v.span()),
                };
                Ok(Attr {
                    name,
                    span: a.span,
                    val,
                })
            }
        })
        .collect()
}

impl<'a> Module<'_, 'a> {
    /// An attribute value as a JavaScript expression.
    pub(super) fn val_text(&self, v: AttrVal<'a>) -> String {
        match v {
            AttrVal::True => "true".into(),
            AttrVal::Str(s) => fold::str_lit(s.value.as_str().unwrap_or("")),
            AttrVal::Expr(e) => self.expr_text(e),
            AttrVal::Other(span) => self.text(span).to_owned(),
        }
    }

    /// An expression's source, parenthesized where a comma would split it.
    pub(super) fn expr_text(&self, e: &Expression<'a>) -> String {
        let t = self.text(e.span());
        if matches!(e.without_parentheses(), Expression::SequenceExpression(_))
            && !matches!(e, Expression::ParenthesizedExpression(_))
        {
            format!("({t})")
        } else {
            t.to_owned()
        }
    }
}

/// `text` as the object of a call or member access.
pub(super) fn callee(text: &str) -> String {
    let simple = text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '.');
    if simple {
        text.to_owned()
    } else {
        format!("({text})")
    }
}

/// The value of an attribute folded to a constant.
fn fold_attr(
    f: &fold::Folder<'_, '_>,
    v: AttrVal<'_>,
    sc: Option<&fold::Scope<'_>>,
) -> Option<fold::Value> {
    match v {
        AttrVal::True => Some(fold::Value::Bool(true)),
        AttrVal::Str(s) => Some(fold::Value::Str(s.value.as_str()?.to_owned())),
        AttrVal::Expr(e) => f.fold(e, sc),
        AttrVal::Other(_) => None,
    }
}

/// The expression a list callback returns: `(x) => <el/>` or
/// `(x) => { return <el/>; }`.
pub(super) fn returned<'a>(f: &'a ArrowFunctionExpression<'a>) -> Option<&'a Expression<'a>> {
    if let Some(e) = f.get_expression() {
        return Some(e);
    }
    match f.get_function_body()?.statements.as_slice() {
        [Statement::ReturnStatement(r)] => r.argument.as_ref(),
        _ => None,
    }
}

/// The plain parameter names of a list callback (at most two), with their
/// symbols.
pub(super) fn plain_params<'a>(
    f: &'a ArrowFunctionExpression<'a>,
) -> Option<Vec<(&'a str, oxc_syntax::symbol::SymbolId)>> {
    if f.params.rest.is_some() || f.params.items.len() > 2 || f.r#async {
        return None;
    }
    f.params
        .items
        .iter()
        .map(|p| match &p.pattern {
            BindingPattern::BindingIdentifier(id) if p.initializer.is_none() => {
                Some((id.name.as_str(), id.symbol_id.get()?))
            }
            _ => None,
        })
        .collect()
}

/// `{LIST.map((item, i) => ...)}`: the list and the callback.
pub(super) fn map_call<'a>(
    e: &'a Expression<'a>,
) -> Option<(&'a Expression<'a>, &'a ArrowFunctionExpression<'a>)> {
    let Expression::CallExpression(call) = e else {
        return None;
    };
    if call.optional || call.arguments.len() != 1 {
        return None;
    }
    let Expression::StaticMemberExpression(m) = &call.callee else {
        return None;
    };
    if m.optional || m.property.name != "map" {
        return None;
    }
    match &call.arguments[0] {
        Argument::ArrowFunctionExpression(f) => Some((&m.object, f)),
        _ => None,
    }
}

/// The three element sources of a literal `[x, y, z]`.
pub(super) fn literal_vec3<'a>(m: &Module<'_, 'a>, v: AttrVal<'a>) -> Option<Vec<String>> {
    let AttrVal::Expr(Expression::ArrayExpression(arr)) = v else {
        return None;
    };
    if arr.elements.len() != 3 {
        return None;
    }
    arr.elements
        .iter()
        .map(|el| el.as_expression().map(|e| m.expr_text(e)))
        .collect()
}

/// `replacement` padded with the line breaks `span` held, so the lines
/// after it keep their numbers. `at` is where in the replacement the
/// breaks may go (a point where whitespace is insignificant).
pub(super) fn keep_lines(m: &Module<'_, '_>, span: Span, replacement: &str, at: usize) -> String {
    let had = m.text(span).matches('\n').count();
    let has = replacement.matches('\n').count();
    if had <= has {
        return replacement.to_owned();
    }
    let mut out = String::with_capacity(replacement.len() + had - has);
    out.push_str(&replacement[..at]);
    out.push_str(&"\n".repeat(had - has));
    out.push_str(&replacement[at..]);
    out
}

/// Applies non-overlapping edits to `src`; an insertion goes before a
/// replacement that starts at the same offset.
pub(super) fn apply(src: &str, mut edits: Vec<(Span, String)>) -> String {
    edits.sort_by_key(|(s, _)| (s.start, s.end));
    let mut out = String::with_capacity(src.len());
    let mut pos = 0usize;
    for (span, text) in edits {
        let (start, end) = (span.start as usize, span.end as usize);
        if start < pos {
            continue;
        }
        out.push_str(&src[pos..start]);
        out.push_str(&text);
        pos = end;
    }
    out.push_str(&src[pos..]);
    out
}

#[cfg(test)]
mod tests;
