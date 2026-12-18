//! The JSX index of a source file: every element with its tag, attributes,
//! children, parent and context, built from the oxc AST as owned data so
//! edits can work on byte offsets after the AST is gone.

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};

/// What an attribute value is.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// `name="..."`: the decoded string.
    Str(String),
    /// `name={...}` with what the expression is.
    Expr(ExprKind),
    /// `name=<el />` (rare).
    Element,
}

/// The kinds of attribute expressions jsxedit reads.
#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    StringLit(String),
    /// A template literal: its raw quasis, and the number of expressions.
    Template(Vec<String>),
    /// A call of an identifier with its string literal arguments.
    Call(String, Vec<String>),
    Object,
    Other,
}

#[derive(Debug, Clone)]
pub struct AttrNode {
    pub name: String,
    pub spread: bool,
    pub start: usize,
    pub end: usize,
    pub value: Option<Value>,
}

#[derive(Debug, Clone)]
pub enum ChildNode {
    /// Raw text span and its decoded value.
    Text {
        start: usize,
        end: usize,
        value: String,
    },
    Expr {
        start: usize,
        end: usize,
    },
    Element(usize),
    Fragment(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Element(usize),
    Fragment(usize),
}

#[derive(Debug, Clone)]
pub struct Frag {
    pub start: usize,
    pub end: usize,
    pub children: Vec<ChildNode>,
}

/// The component function around an element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompInfo {
    pub name: String,
    pub exported: bool,
    pub default: bool,
    /// Start of the component's statement (its export, when exported),
    /// -1 when unknown.
    pub pos: isize,
}

#[derive(Debug, Clone)]
pub struct El {
    pub start: usize,
    pub end: usize,
    pub name: String,
    pub name_end: usize,
    pub open_end: usize,
    pub self_closing: bool,
    pub close_start: Option<usize>,
    pub attrs: Vec<AttrNode>,
    pub children: Vec<ChildNode>,
    pub parent: Option<(Owner, usize)>,
    pub dyn_: Vec<&'static str>,
    pub in_map: bool,
    pub in_cond: bool,
    pub component: Option<CompInfo>,
}

/// One import declaration.
#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub start: usize,
    pub end: usize,
    pub source: String,
    pub source_start: usize,
    pub default: String,
    pub default_end: usize,
    pub namespace: String,
    /// (imported, local).
    pub named: Vec<(String, String)>,
    /// Offsets of the braces of the named list.
    pub braces: Option<(usize, usize)>,
}

/// A top-level export of a local name.
#[derive(Debug, Clone)]
pub struct ExportOf {
    pub local: String,
    pub default: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Index {
    pub els: Vec<El>,
    pub frags: Vec<Frag>,
    pub imports: Vec<ImportDecl>,
    /// Starts of the top-level statements.
    pub top_starts: Vec<usize>,
    /// End of the directive prologue (with its semicolon), 0 for none.
    pub directives_end: usize,
    pub exports: Vec<ExportOf>,
    /// Names bound at the top level.
    pub top_names: Vec<String>,
}

/// The source type of a path: TSX for .tsx and other, JSX for .js/.jsx.
pub fn source_type(path: &str) -> SourceType {
    match path.rsplit('.').next().unwrap_or("") {
        "js" | "jsx" | "mjs" | "cjs" => SourceType::jsx(),
        "ts" | "mts" | "cts" => SourceType::ts(),
        _ => SourceType::tsx(),
    }
}

/// The parse errors (1-based line:col and message).
pub fn parse_errors(path: &str, src: &str) -> Vec<(usize, usize, String)> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, source_type(path)).parse();
    ret.diagnostics
        .errors()
        .map(|e| {
            let off = e
                .labels
                .iter()
                .find(|l| l.primary())
                .or_else(|| e.labels.first())
                .map_or(0, |l| l.offset());
            let (line, col) = super::line_col_utf16(src, off as usize);
            (line, col, e.message.to_string())
        })
        .collect()
}

/// Builds the index, or the parse errors.
pub fn build(path: &str, src: &str) -> Result<Index, Vec<(usize, usize, String)>> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, source_type(path)).parse();
    if ret.diagnostics.has_errors() {
        return Err(parse_errors(path, src));
    }
    let program = &ret.program;
    let mut b = Builder {
        src,
        idx: Index::default(),
        frames: Vec::new(),
        ranges: Ranges::default(),
        decl_start: Vec::new(),
    };
    b.top_level(program);
    b.visit_program(program);
    let mut idx = b.idx;
    let ranges = b.ranges;
    for el in &mut idx.els {
        let s = el.start;
        el.in_map = ranges.map_bodies.iter().any(|r| contains(*r, s));
        el.in_cond = ranges.branches.iter().any(|r| contains(*r, s));
        for (starts, token) in &ranges.marks {
            if starts.contains(&s) && !el.dyn_.contains(token) {
                el.dyn_.push(token);
            }
        }
    }
    // Elements in source order.
    let mut order: Vec<usize> = (0..idx.els.len()).collect();
    order.sort_by_key(|&i| idx.els[i].start);
    if order.iter().enumerate().any(|(a, b)| a != *b) {
        remap(&mut idx, &order);
    }
    Ok(idx)
}

fn contains(r: (usize, usize), off: usize) -> bool {
    r.0 <= off && off < r.1
}

/// Reorders the elements (`order[new] = old`), fixing every reference.
fn remap(idx: &mut Index, order: &[usize]) {
    let mut new_of = vec![0; order.len()];
    for (n, &o) in order.iter().enumerate() {
        new_of[o] = n;
    }
    let fix_children = |c: &mut Vec<ChildNode>| {
        for ch in c.iter_mut() {
            if let ChildNode::Element(i) = ch {
                *i = new_of[*i];
            }
        }
    };
    let mut els: Vec<El> = order.iter().map(|&o| idx.els[o].clone()).collect();
    for el in &mut els {
        fix_children(&mut el.children);
        if let Some((Owner::Element(i), _)) = &mut el.parent {
            *i = new_of[*i];
        }
    }
    for f in &mut idx.frags {
        fix_children(&mut f.children);
    }
    idx.els = els;
}

#[derive(Default)]
struct Ranges {
    map_bodies: Vec<(usize, usize)>,
    branches: Vec<(usize, usize)>,
    /// Dyn tokens by element start, in walk order (outermost first).
    marks: Vec<(Vec<usize>, &'static str)>,
}

#[derive(Clone)]
enum Frame {
    Comp { name: String, pos: usize },
    Export { pos: usize, default: bool },
    Other,
}

struct Builder<'s> {
    src: &'s str,
    idx: Index,
    frames: Vec<Frame>,
    ranges: Ranges,
    decl_start: Vec<usize>,
}

fn s(span: Span) -> (usize, usize) {
    (span.start as usize, span.end as usize)
}

/// A JS string value as UTF-8 (lone surrogates make it empty).
fn js(s: oxc_str::JSStr<'_>) -> String {
    s.as_str().unwrap_or_default().to_owned()
}

/// The tag name as written (`div`, `Card.Body`, `svg:rect`).
pub fn element_name(n: &JSXElementName<'_>) -> String {
    match n {
        JSXElementName::Identifier(i) => i.name.to_string(),
        JSXElementName::IdentifierReference(i) => i.name.to_string(),
        JSXElementName::NamespacedName(n) => format!("{}:{}", n.namespace.name, n.name.name),
        JSXElementName::MemberExpression(m) => member_name(m),
        JSXElementName::ThisExpression(_) => "this".into(),
    }
}

fn member_name(m: &JSXMemberExpression<'_>) -> String {
    let obj = match &m.object {
        JSXMemberExpressionObject::IdentifierReference(i) => i.name.to_string(),
        JSXMemberExpressionObject::MemberExpression(inner) => member_name(inner),
        JSXMemberExpressionObject::ThisExpression(_) => "this".into(),
    };
    format!("{obj}.{}", m.property.name)
}

fn string_args(args: &[Argument<'_>]) -> Vec<String> {
    args.iter()
        .filter_map(|a| match a {
            Argument::StringLiteral(s) => Some(js(s.value)),
            _ => None,
        })
        .collect()
}

fn expr_kind(e: &Expression<'_>) -> ExprKind {
    match e {
        Expression::StringLiteral(s) => ExprKind::StringLit(js(s.value)),
        Expression::TemplateLiteral(t) => {
            ExprKind::Template(t.quasis.iter().map(|q| q.value.raw.to_string()).collect())
        }
        Expression::CallExpression(c) => match &c.callee {
            Expression::Identifier(id) => {
                ExprKind::Call(id.name.to_string(), string_args(&c.arguments))
            }
            _ => ExprKind::Other,
        },
        Expression::ObjectExpression(_) => ExprKind::Object,
        _ => ExprKind::Other,
    }
}

/// The callback of `xs.map(fn)` / `xs.flatMap(fn)` when it is an arrow.
fn map_callback<'a, 'b>(c: &'b CallExpression<'a>) -> Option<&'b ArrowFunctionExpression<'a>> {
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
fn fn_results<'a, 'b>(f: &'b ArrowFunctionExpression<'a>) -> Vec<&'b Expression<'a>> {
    fn stmts<'a, 'b>(list: &'b [Statement<'a>], expr: bool, out: &mut Vec<&'b Expression<'a>>) {
        for st in list {
            match st {
                Statement::ReturnStatement(r) => {
                    if let Some(v) = &r.argument {
                        out.push(v);
                    }
                }
                Statement::ExpressionStatement(e) if expr => out.push(&e.expression),
                Statement::BlockStatement(b) => stmts(&b.body, expr, out),
                Statement::IfStatement(i) => {
                    stmts(std::slice::from_ref(&i.consequent), expr, out);
                    if let Some(a) = &i.alternate {
                        stmts(std::slice::from_ref(a), expr, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    match &f.body {
        ArrowFunctionBody::FunctionBody(b) => stmts(&b.statements, false, &mut out),
        body => {
            if let Some(e) = body.as_expression() {
                out.push(e);
            }
        }
    }
    out
}

/// The elements an expression renders at its top level (starts).
fn roots(e: &Expression<'_>, out: &mut Vec<usize>) {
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

impl<'s> Builder<'s> {
    fn top_level(&mut self, p: &Program<'_>) {
        for d in &p.directives {
            self.idx.directives_end = d.span.end as usize;
        }
        for st in &p.body {
            self.idx.top_starts.push(st.span().start as usize);
            match st {
                // Type-only imports are erased: they bind nothing at runtime.
                Statement::ImportDeclaration(im) if im.import_kind.is_type() => {}
                Statement::ImportDeclaration(im) => {
                    let mut d = ImportDecl {
                        start: im.span.start as usize,
                        end: im.span.end as usize,
                        source: js(im.source.value),
                        source_start: im.source.span.start as usize,
                        default: String::new(),
                        default_end: 0,
                        namespace: String::new(),
                        named: Vec::new(),
                        braces: None,
                    };
                    for spec in im.specifiers.iter().flatten() {
                        match spec {
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(x) => {
                                d.default = x.local.name.to_string();
                                d.default_end = x.span.end as usize;
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(x) => {
                                d.namespace = x.local.name.to_string();
                            }
                            ImportDeclarationSpecifier::ImportSpecifier(x)
                                if x.import_kind.is_type() => {}
                            ImportDeclarationSpecifier::ImportSpecifier(x) => d
                                .named
                                .push((x.imported.name().to_string(), x.local.name.to_string())),
                        }
                    }
                    d.braces = find_braces(self.src, d.start, d.source_start);
                    for n in [&d.default, &d.namespace] {
                        if !n.is_empty() {
                            self.idx.top_names.push(n.clone());
                        }
                    }
                    for (_, l) in &d.named {
                        self.idx.top_names.push(l.clone());
                    }
                    self.idx.imports.push(d);
                }
                Statement::FunctionDeclaration(f) => self.top_fn(f),
                Statement::ClassDeclaration(c) => self.top_class(c),
                Statement::VariableDeclaration(v) => self.top_var(v),
                Statement::ExportDeclaration(e) => match &e.declaration {
                    Declaration::FunctionDeclaration(f) => self.top_fn(f),
                    Declaration::ClassDeclaration(c) => self.top_class(c),
                    Declaration::VariableDeclaration(v) => self.top_var(v),
                    _ => {}
                },
                Statement::ExportNamedDeclaration(e) => {
                    for spec in &e.specifiers {
                        let local = spec.local.name().to_string();
                        self.idx.exports.push(ExportOf {
                            default: spec.exported.name() == "default",
                            local,
                        });
                    }
                }
                Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        if let Some(id) = &f.id {
                            self.idx.top_names.push(id.name.to_string());
                        }
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                        if let Some(id) = &c.id {
                            self.idx.top_names.push(id.name.to_string());
                        }
                    }
                    ExportDefaultDeclarationKind::Identifier(id) => {
                        self.idx.exports.push(ExportOf {
                            local: id.name.to_string(),
                            default: true,
                        })
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn top_fn(&mut self, f: &Function<'_>) {
        if let Some(id) = &f.id {
            self.idx.top_names.push(id.name.to_string());
        }
    }

    fn top_class(&mut self, c: &Class<'_>) {
        if let Some(id) = &c.id {
            self.idx.top_names.push(id.name.to_string());
        }
    }

    fn top_var(&mut self, v: &VariableDeclaration<'_>) {
        for d in &v.declarations {
            let mut names = Vec::new();
            binding_names(&d.id, &mut names);
            self.idx.top_names.extend(names);
        }
    }

    fn component(&self) -> Option<CompInfo> {
        for (i, f) in self.frames.iter().enumerate().rev() {
            let Frame::Comp { name, pos } = f else {
                continue;
            };
            if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
                continue;
            }
            let mut c = CompInfo {
                name: name.clone(),
                exported: false,
                default: false,
                pos: *pos as isize,
            };
            for outer in self.frames[..i].iter().rev() {
                if let Frame::Export { pos, default } = outer {
                    c.exported = true;
                    c.default = *default;
                    c.pos = *pos as isize;
                }
            }
            if !c.exported
                && let Some(e) = self.idx.exports.iter().find(|e| e.local == c.name)
            {
                c.exported = true;
                c.default = e.default;
            }
            return Some(c);
        }
        None
    }

    fn children(&mut self, list: &oxc_allocator::Vec<'_, JSXChild<'_>>) -> Vec<ChildNode> {
        let mut out = Vec::new();
        for c in list {
            match c {
                JSXChild::Text(t) => {
                    let (start, end) = s(t.span);
                    let raw = &self.src[start..end];
                    if raw.trim().is_empty() && raw.contains(['\n', '\r']) {
                        continue;
                    }
                    out.push(ChildNode::Text {
                        start,
                        end,
                        value: krate_markdown::escape::unescape_html(raw),
                    });
                }
                JSXChild::ExpressionContainer(ec) => {
                    if matches!(ec.expression, JSXExpression::EmptyExpression(_)) {
                        continue;
                    }
                    let (start, end) = s(ec.span);
                    out.push(ChildNode::Expr { start, end });
                }
                JSXChild::Element(_) | JSXChild::Fragment(_) | JSXChild::Spread(_) => {
                    // Filled by the caller as it visits them.
                    out.push(ChildNode::Expr {
                        start: usize::MAX,
                        end: 0,
                    });
                }
            }
        }
        out
    }

    /// Visits the children of an owner, recording parents.
    fn visit_children<'a>(&mut self, owner: Owner, list: &oxc_allocator::Vec<'a, JSXChild<'a>>) {
        let mut kids = self.children(list);
        let mut k = 0;
        for c in list {
            match c {
                JSXChild::Text(t) => {
                    let raw = &self.src[t.span.start as usize..t.span.end as usize];
                    if !(raw.trim().is_empty() && raw.contains(['\n', '\r'])) {
                        k += 1;
                    }
                }
                JSXChild::ExpressionContainer(ec) => {
                    if !matches!(ec.expression, JSXExpression::EmptyExpression(_)) {
                        k += 1;
                    }
                    self.visit_jsx_expression_container(ec);
                }
                JSXChild::Element(el) => {
                    let i = self.element(el, Some((owner, k)));
                    kids[k] = ChildNode::Element(i);
                    k += 1;
                }
                JSXChild::Fragment(f) => {
                    let i = self.fragment(f);
                    kids[k] = ChildNode::Fragment(i);
                    k += 1;
                }
                JSXChild::Spread(sp) => {
                    let (start, end) = s(sp.span);
                    kids[k] = ChildNode::Expr { start, end };
                    k += 1;
                    self.visit_expression(&sp.expression);
                }
            }
        }
        match owner {
            Owner::Element(i) => self.idx.els[i].children = kids,
            Owner::Fragment(i) => self.idx.frags[i].children = kids,
        }
    }

    fn fragment<'a>(&mut self, f: &JSXFragment<'a>) -> usize {
        let (start, end) = s(f.span);
        let i = self.idx.frags.len();
        self.idx.frags.push(Frag {
            start,
            end,
            children: Vec::new(),
        });
        self.frames.push(Frame::Other);
        self.visit_children(Owner::Fragment(i), &f.children);
        self.frames.pop();
        i
    }

    fn element<'a>(&mut self, el: &JSXElement<'a>, parent: Option<(Owner, usize)>) -> usize {
        let o = &el.opening_element;
        let (start, end) = s(el.span);
        let attrs = o
            .attributes
            .iter()
            .map(|a| match a {
                JSXAttributeItem::SpreadAttribute(sp) => AttrNode {
                    name: String::new(),
                    spread: true,
                    start: sp.span.start as usize,
                    end: sp.span.end as usize,
                    value: None,
                },
                JSXAttributeItem::Attribute(at) => AttrNode {
                    name: match &at.name {
                        JSXAttributeName::Identifier(id) => id.name.to_string(),
                        JSXAttributeName::NamespacedName(n) => {
                            format!("{}:{}", n.namespace.name, n.name.name)
                        }
                    },
                    spread: false,
                    start: at.span.start as usize,
                    end: at.span.end as usize,
                    value: at.value.as_ref().map(|v| match v {
                        JSXAttributeValue::StringLiteral(sl) => {
                            Value::Str(krate_markdown::escape::unescape_html(&js(sl.value)))
                        }
                        JSXAttributeValue::ExpressionContainer(c) => match &c.expression {
                            JSXExpression::EmptyExpression(_) => Value::Expr(ExprKind::Other),
                            e => Value::Expr(expr_kind(e.to_expression())),
                        },
                        _ => Value::Element,
                    }),
                },
            })
            .collect();
        let i = self.idx.els.len();
        self.idx.els.push(El {
            start,
            end,
            name: element_name(&o.name),
            name_end: o.name.span().end as usize,
            open_end: o.span.end as usize,
            self_closing: el.closing_element.is_none(),
            close_start: el.closing_element.as_ref().map(|c| c.span.start as usize),
            attrs,
            children: Vec::new(),
            parent,
            dyn_: Vec::new(),
            in_map: false,
            in_cond: false,
            component: self.component(),
        });
        self.frames.push(Frame::Other);
        for a in &o.attributes {
            self.visit_jsx_attribute_item(a);
        }
        self.visit_children(Owner::Element(i), &el.children);
        self.frames.pop();
        i
    }
}

/// Names a binding pattern binds.
pub fn binding_names(p: &BindingPattern<'_>, out: &mut Vec<String>) {
    match p {
        BindingPattern::BindingIdentifier(id) => out.push(id.name.to_string()),
        BindingPattern::ObjectPattern(o) => {
            for prop in &o.properties {
                binding_names(&prop.value, out);
            }
            if let Some(r) = &o.rest {
                binding_names(&r.argument, out);
            }
        }
        BindingPattern::ArrayPattern(a) => {
            for e in &a.elements {
                if let Some(p) = e.as_binding_pattern() {
                    binding_names(p, out);
                }
            }
            if let Some(r) = &a.rest {
                binding_names(&r.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(a) => binding_names(&a.left, out),
    }
}

/// The offsets of `{` and `}` of an import's named list, scanning the
/// clause before the source string (comments skipped).
fn find_braces(src: &str, start: usize, source_start: usize) -> Option<(usize, usize)> {
    let b = src.as_bytes();
    let mut i = start;
    let mut open = None;
    while i < source_start {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < source_start && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < source_start && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
                continue;
            }
            b'{' => open = Some(i),
            b'}' => return open.map(|o| (o, i)),
            _ => {}
        }
        i += 1;
    }
    None
}

impl<'a> Visit<'a> for Builder<'_> {
    fn visit_jsx_element(&mut self, el: &JSXElement<'a>) {
        self.element(el, None);
    }

    fn visit_jsx_fragment(&mut self, f: &JSXFragment<'a>) {
        self.fragment(f);
    }

    fn visit_function(&mut self, f: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
        match &f.id {
            Some(id) if f.is_declaration() => self.frames.push(Frame::Comp {
                name: id.name.to_string(),
                pos: f.span.start as usize,
            }),
            _ => self.frames.push(Frame::Other),
        }
        walk::walk_function(self, f, flags);
        self.frames.pop();
    }

    fn visit_variable_declaration(&mut self, d: &VariableDeclaration<'a>) {
        self.decl_start.push(d.span.start as usize);
        walk::walk_variable_declaration(self, d);
        self.decl_start.pop();
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        let arrow = matches!(d.init, Some(Expression::ArrowFunctionExpression(_)));
        match (&d.id, arrow) {
            (BindingPattern::BindingIdentifier(id), true) => self.frames.push(Frame::Comp {
                name: id.name.to_string(),
                pos: self
                    .decl_start
                    .last()
                    .copied()
                    .unwrap_or(d.span.start as usize),
            }),
            _ => self.frames.push(Frame::Other),
        }
        walk::walk_variable_declarator(self, d);
        self.frames.pop();
    }

    fn visit_export_declaration(&mut self, e: &ExportDeclaration<'a>) {
        self.frames.push(Frame::Export {
            pos: e.span.start as usize,
            default: false,
        });
        walk::walk_export_declaration(self, e);
        self.frames.pop();
    }

    fn visit_export_default_declaration(&mut self, e: &ExportDefaultDeclaration<'a>) {
        self.frames.push(Frame::Export {
            pos: e.span.start as usize,
            default: true,
        });
        walk::walk_export_default_declaration(self, e);
        self.frames.pop();
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Some(f) = map_callback(c) {
            self.ranges.map_bodies.push(s(f.span));
            let mut starts = Vec::new();
            for e in fn_results(f) {
                roots(e, &mut starts);
            }
            self.mark(starts, "map");
        }
        walk::walk_call_expression(self, c);
    }

    fn visit_conditional_expression(&mut self, c: &ConditionalExpression<'a>) {
        self.ranges.branches.push(s(c.consequent.span()));
        self.ranges.branches.push(s(c.alternate.span()));
        let mut starts = Vec::new();
        roots(&c.consequent, &mut starts);
        roots(&c.alternate, &mut starts);
        self.mark(starts, "cond");
        walk::walk_conditional_expression(self, c);
    }

    fn visit_logical_expression(&mut self, l: &LogicalExpression<'a>) {
        self.ranges.branches.push(s(l.right.span()));
        let mut starts = Vec::new();
        roots(&l.right, &mut starts);
        if l.operator != LogicalOperator::And {
            roots(&l.left, &mut starts);
        }
        self.mark(starts, "cond");
        walk::walk_logical_expression(self, l);
    }
}

impl Builder<'_> {
    /// Records a dyn token for elements by start; elements are created
    /// later in the walk, so the marks are applied at the end.
    fn mark(&mut self, starts: Vec<usize>, token: &'static str) {
        self.ranges.marks.push((starts, token));
    }
}

/// The names that could hide an import at the element starting at
/// `el_start`: every binding of the file except those inside functions,
/// classes and catch clauses that do not enclose the element, plus the
/// locals of type-only imports.
pub fn bindings_near(path: &str, src: &str, el_start: usize) -> std::collections::BTreeSet<String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, source_type(path)).parse();
    let mut v = Bindings {
        at: el_start,
        names: Default::default(),
    };
    v.visit_program(&ret.program);
    for st in &ret.program.body {
        if let Statement::ImportDeclaration(im) = st {
            for spec in im.specifiers.iter().flatten() {
                let type_only = im.import_kind.is_type()
                    || matches!(spec, ImportDeclarationSpecifier::ImportSpecifier(x) if x.import_kind.is_type());
                if type_only {
                    v.names.insert(spec.local().name.to_string());
                }
            }
        }
    }
    v.names
}

struct Bindings {
    at: usize,
    names: std::collections::BTreeSet<String>,
}

impl Bindings {
    fn within(&self, span: Span) -> bool {
        span.start as usize <= self.at && self.at < span.end as usize
    }

    fn pattern(&mut self, p: &BindingPattern<'_>) {
        let mut out = Vec::new();
        binding_names(p, &mut out);
        self.names.extend(out);
    }
}

impl<'a> Visit<'a> for Bindings {
    fn visit_function(&mut self, f: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
        if let Some(id) = &f.id {
            self.names.insert(id.name.to_string());
        }
        if self.within(f.span) {
            walk::walk_function(self, f, flags);
        }
    }

    fn visit_class(&mut self, c: &Class<'a>) {
        if let Some(id) = &c.id {
            self.names.insert(id.name.to_string());
        }
        if self.within(c.span) {
            walk::walk_class(self, c);
        }
    }

    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        if self.within(f.span) {
            walk::walk_arrow_function_expression(self, f);
        }
    }

    fn visit_formal_parameter(&mut self, p: &FormalParameter<'a>) {
        self.pattern(&p.pattern);
        walk::walk_formal_parameter(self, p);
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        self.pattern(&d.id);
        walk::walk_variable_declarator(self, d);
    }

    fn visit_catch_clause(&mut self, c: &CatchClause<'a>) {
        if !self.within(c.span) {
            return;
        }
        if let Some(p) = &c.param {
            self.pattern(&p.pattern);
        }
        walk::walk_catch_clause(self, c);
    }

    fn visit_jsx_element(&mut self, el: &JSXElement<'a>) {
        if self.within(el.span) {
            walk::walk_jsx_element(self, el);
        }
    }

    fn visit_import_declaration(&mut self, _: &ImportDeclaration<'a>) {}
}

/// The names the element at `el_start` uses without declaring them, in
/// order of first use (components by their first segment).
pub fn free_names(path: &str, src: &str, el_start: usize) -> Vec<String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, source_type(path)).parse();
    let mut find = FindElement {
        at: el_start,
        names: None,
    };
    find.visit_program(&ret.program);
    find.names.unwrap_or_default()
}

struct FindElement {
    at: usize,
    names: Option<Vec<String>>,
}

impl<'a> Visit<'a> for FindElement {
    fn visit_jsx_element(&mut self, el: &JSXElement<'a>) {
        if self.names.is_some() {
            return;
        }
        if el.span.start as usize == self.at {
            let mut f = Free::default();
            f.visit_jsx_element(el);
            let declared = f.declared;
            self.names = Some(
                f.used
                    .into_iter()
                    .filter(|n| !declared.contains(n) && n != "this" && n != "arguments")
                    .collect(),
            );
            return;
        }
        walk::walk_jsx_element(self, el);
    }
}

#[derive(Default)]
struct Free {
    used: Vec<String>,
    declared: std::collections::BTreeSet<String>,
}

impl Free {
    fn use_(&mut self, n: &str) {
        if !n.is_empty() && !self.used.iter().any(|u| u == n) {
            self.used.push(n.to_owned());
        }
    }
}

impl<'a> Visit<'a> for Free {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.use_(id.name.as_str());
    }

    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        self.declared.insert(id.name.to_string());
    }
}
