//! Warnings about a module's source that Krate's Go compiler gives too
//! (same codes and wording): a JSX attribute written twice (KR8359), a
//! list row without a key (KR6001), an effect without a dependency array
//! (KR2002), a plain `<a href>` or `<img src>` that misses the base path
//! (KR7144), event and form-control props React warns about (KR5001,
//! KR5002, KR5004 to KR5007), hook dependency problems (KR2001 to
//! KR2006), content props with children (KR8032), empty boolean
//! attributes (KR8361), Sass, Less and Stylus imports (KR7123) and a
//! component tag that names nothing.

use krate_diag::{Diagnostic, Severity};
use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};

/// The built-in tags a module may use without importing them.
const GLOBAL_TAGS: &[&str] = &[
    "Head",
    "Icon",
    "Image",
    "Link",
    "Script",
    "Style",
    "Suspense",
    "SyntaxHighlight",
    "Show",
    "For",
    "Fragment",
];

struct Cx<'s> {
    path: &'s str,
    source: &'s str,
    out: Vec<Diagnostic>,
}

impl Cx<'_> {
    fn warn(&mut self, at: Span, code: &str, msg: String, hint: &str) {
        self.report(at, code, msg, hint, Severity::Warning);
    }

    fn report(&mut self, at: Span, code: &str, msg: String, hint: &str, severity: Severity) {
        let offset = (at.start as usize).min(self.source.len());
        let line_start = self.source[..offset].rfind('\n').map_or(0, |i| i + 1);
        let line_end = self.source[offset..]
            .find('\n')
            .map_or(self.source.len(), |i| offset + i);
        let line = self.source[..offset].matches('\n').count() as i64 + 1;
        let col = self.source[line_start..offset].chars().count() as i64 + 1;
        let mut d = Diagnostic::new(
            self.path,
            line,
            col,
            msg,
            hint,
            &self.source[line_start..line_end],
        )
        .with_severity(severity);
        if !code.is_empty() {
            d = d.with_code(code);
        }
        self.out.push(d);
    }
}

#[cfg(test)]
pub fn module(path: &str, source: &str, base_path: &str) -> Vec<Diagnostic> {
    module_with_renderers(path, source, base_path, &std::collections::BTreeSet::new())
}

/// Like [`module`], skipping HTML/React DOM element lints inside children of
/// `@renderer` boundary components (such as `<Canvas><mesh ... /></Canvas>`).
pub fn module_with_renderers(
    path: &str,
    source: &str,
    base_path: &str,
    renderers: &std::collections::BTreeSet<String>,
) -> Vec<Diagnostic> {
    if !source.contains('<') && !source.contains("use") && !source.contains("import") {
        return Vec::new();
    }
    let Ok(st) = SourceType::from_path(path) else {
        return Vec::new();
    };
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, source, st).parse();
    if ret.diagnostics.has_errors() {
        return Vec::new();
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&ret.program)
        .semantic;
    let mut cx = Cx {
        path,
        source,
        out: Vec::new(),
    };
    for stmt in &ret.program.body {
        if let Statement::ImportDeclaration(d) = stmt {
            stylesheet_import(&mut cx, d);
        }
    }
    let in_renderer = |id: oxc_syntax::node::NodeId| {
        if renderers.is_empty() {
            return false;
        }
        semantic.nodes().ancestor_kinds(id).any(|k| {
            matches!(k, AstKind::JSXElement(el) if renderers.contains(&tag_name(&el.opening_element, source)))
        })
    };
    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::JSXElement(el) => {
                if !in_renderer(node.id()) {
                    content_props(&mut cx, el);
                }
            }
            AstKind::JSXOpeningElement(o) => {
                if !in_renderer(node.id()) {
                    events_and_forms(&mut cx, o);
                    empty_boolean_attrs(&mut cx, o);
                    duplicate_attrs(&mut cx, o);
                    base_path_url(&mut cx, o, base_path);
                    unresolved_tag(&mut cx, o, &semantic);
                }
            }
            AstKind::CallExpression(c) => {
                effect_deps(&mut cx, c, &semantic);
                list_key(&mut cx, c, &semantic);
            }
            AstKind::NewExpression(n) => intl(&mut cx, n, node.id(), &semantic),
            _ => {}
        }
    }
    cx.out
}

fn tag_name(o: &JSXOpeningElement<'_>, source: &str) -> String {
    match &o.name {
        JSXElementName::Identifier(i) => i.name.to_string(),
        JSXElementName::IdentifierReference(i) => i.name.to_string(),
        n => n.span().source_text(source).to_owned(),
    }
}

/// KR8358: `new Intl.X(...)` in markup cannot be evaluated by the build.
fn intl(
    cx: &mut Cx<'_>,
    n: &NewExpression<'_>,
    id: oxc_syntax::node::NodeId,
    semantic: &Semantic<'_>,
) {
    let Expression::StaticMemberExpression(m) = n.callee.without_parentheses() else {
        return;
    };
    if !matches!(m.object.without_parentheses(), Expression::Identifier(o) if o.name == "Intl") {
        return;
    }
    let Some(container) = semantic.nodes().ancestor_kinds(id).find_map(|k| match k {
        AstKind::JSXExpressionContainer(c) => c.expression.as_expression().map(|e| e.span()),
        AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => Some(Span::default()),
        _ => None,
    }) else {
        return;
    };
    if container.is_empty() {
        return;
    }
    let text = container.source_text(cx.source).to_owned();
    cx.warn(
        container,
        "KR8358",
        format!(
            "`{text}` cannot be evaluated at build time (new Intl.{}(...)), so it is empty in the HTML and the page ships the runtime to compute it",
            m.property.name
        ),
        "format with toISOString(), the getUTC* methods or toLocaleDateString(\"en-US\", { timeZone: \"UTC\" }), which the build evaluates, or pass the formatted text as a prop",
    );
}

/// An expression as Go's parser keeps it: without parentheses and
/// TypeScript wrappers.
fn bare<'a, 'b>(e: &'b Expression<'a>) -> &'b Expression<'a> {
    match e.without_parentheses() {
        Expression::TSAsExpression(x) => bare(&x.expression),
        Expression::TSSatisfiesExpression(x) => bare(&x.expression),
        Expression::TSNonNullExpression(x) => bare(&x.expression),
        Expression::TSTypeAssertion(x) => bare(&x.expression),
        e => e,
    }
}

/// An attribute's value as an expression (None for a bare attribute or
/// an element value).
fn attr_expr<'b, 'a>(v: Option<&'b JSXAttributeValue<'a>>) -> Option<&'b Expression<'a>> {
    match v? {
        JSXAttributeValue::ExpressionContainer(c) => c.expression.as_expression().map(bare),
        _ => None,
    }
}

/// A string-literal attribute value (`"x"` or `{"x"}`).
fn attr_str<'b>(v: Option<&'b JSXAttributeValue<'_>>) -> Option<&'b str> {
    match v? {
        JSXAttributeValue::StringLiteral(s) => s.value.as_str(),
        v => match attr_expr(Some(v))? {
            Expression::StringLiteral(s) => s.value.as_str(),
            _ => None,
        },
    }
}

/// `undefined`, `null` or `void x`.
fn is_undefined(e: &Expression<'_>) -> bool {
    match bare(e) {
        Expression::Identifier(i) => i.name == "undefined",
        Expression::NullLiteral(_) => true,
        Expression::UnaryExpression(u) => u.operator == UnaryOperator::Void,
        _ => false,
    }
}

/// React's development warnings about event and form-control props on a
/// built-in element, reported at build time as Go reports them.
fn events_and_forms(cx: &mut Cx<'_>, o: &JSXOpeningElement<'_>) {
    use crate::events::{react_event, split_event_prop};
    let JSXElementName::Identifier(tag) = &o.name else {
        return;
    };
    let tag = tag.name.as_str();
    // Components and custom elements accept arbitrary props and events.
    if !tag.starts_with(|c: char| c.is_ascii_lowercase()) || tag.contains(['-', '.', ':']) {
        return;
    }
    let mut attrs: Vec<(&str, &JSXAttribute<'_>)> = Vec::new();
    let mut spread = false;
    for a in &o.attributes {
        match a {
            JSXAttributeItem::SpreadAttribute(_) => spread = true,
            JSXAttributeItem::Attribute(a) => {
                if let JSXAttributeName::Identifier(n) = &a.name {
                    attrs.push((n.name.as_str(), a));
                }
            }
        }
    }
    let get = |name: &str| {
        attrs
            .iter()
            .rev()
            .find(|(n, _)| *n == name)
            .map(|(_, a)| *a)
    };
    // CSS signal controllers are compiler-owned inputs.
    if attr_str(get("class").and_then(|a| a.value.as_ref()))
        .is_some_and(|c| c.split_whitespace().any(|c| c == "krc-h"))
    {
        return;
    }
    for &(name, a) in &attrs {
        if name.len() <= 2 || !name.starts_with("on") {
            continue;
        }
        if name.as_bytes()[2].is_ascii_uppercase() {
            let (event, _) = split_event_prop(name);
            let known = react_event(event);
            if known == Some(event) {
                continue;
            }
            let hint = match known {
                Some(want) => format!("did you mean on{want}?"),
                None => match event
                    .to_ascii_lowercase()
                    .strip_suffix("capture")
                    .and_then(react_event)
                {
                    Some(want) => format!("did you mean on{want}Capture?"),
                    None => "check the spelling against React's event list; to listen for a custom DOM event, call ref.current.addEventListener in an effect".into(),
                },
            };
            cx.warn(
                a.span,
                "KR5001",
                format!("unknown event handler `{name}` on <{tag}>: React ignores it"),
                &hint,
            );
            continue;
        }
        // onclick="..." is an inline HTML handler string, not a React prop.
        if a.value.is_none() || attr_str(a.value.as_ref()).is_some() {
            continue;
        }
        let rest = &name[2..];
        if let Some(want) = react_event(rest).filter(|w| w.to_ascii_lowercase() == rest) {
            cx.warn(
                a.span,
                "KR5002",
                format!(
                    "invalid event handler `{name}` on <{tag}>: React event props are camelCase"
                ),
                &format!("rename it to on{want}"),
            );
        }
    }
    let form = matches!(tag, "input" | "textarea" | "select");
    if let (Some(change), Some(_)) = (get("onChange"), get("contentEditable"))
        && !form
    {
        cx.warn(
            change.span,
            "KR5007",
            format!("onChange never fires on a contentEditable <{tag}>"),
            "listen with onInput instead",
        );
    }
    if !form {
        return;
    }
    let input_type = attr_str(get("type").and_then(|a| a.value.as_ref()))
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let handled = ["onChange", "onInput", "readOnly", "disabled"]
        .iter()
        .any(|n| get(n).is_some());
    for (ctl_name, def_name) in [("value", "defaultValue"), ("checked", "defaultChecked")] {
        let Some(ctl) = get(ctl_name) else { continue };
        let value = attr_expr(ctl.value.as_ref());
        if value.is_some_and(is_undefined) {
            continue;
        }
        if let Some(def) = get(def_name) {
            cx.warn(
                def.span,
                "KR5005",
                format!("<{tag}> has both {ctl_name} and {def_name}; {def_name} is ignored"),
                &format!(
                    "keep {ctl_name} for a controlled field or {def_name} for an uncontrolled one, not both"
                ),
            );
        }
        if let Some(Expression::ConditionalExpression(c)) = value
            && is_undefined(&c.consequent) != is_undefined(&c.alternate)
        {
            let empty = if ctl_name == "checked" { "false" } else { "''" };
            cx.warn(
                ctl.span,
                "KR5006",
                format!(
                    "<{tag}> {ctl_name} can switch between undefined (uncontrolled) and a value (controlled)"
                ),
                &format!("use {empty} instead of undefined so the field stays controlled"),
            );
        }
        let read_only_type = ctl_name == "value"
            && tag == "input"
            && matches!(
                input_type.as_str(),
                "button" | "checkbox" | "image" | "hidden" | "radio" | "reset" | "submit"
            );
        if !handled && !spread && !read_only_type {
            cx.warn(
                ctl.span,
                "KR5004",
                format!("<{tag}> has {ctl_name} but no onChange handler, so it renders a read-only field"),
                &format!(
                    "add onChange to update the state, use {def_name} for an uncontrolled field, or set readOnly"
                ),
            );
        }
    }
}

fn duplicate_attrs(cx: &mut Cx<'_>, o: &JSXOpeningElement<'_>) {
    let mut seen: Vec<String> = Vec::new();
    for a in &o.attributes {
        let JSXAttributeItem::Attribute(a) = a else {
            continue;
        };
        let name = match &a.name {
            JSXAttributeName::Identifier(i) => i.name.to_string(),
            JSXAttributeName::NamespacedName(n) => format!("{}:{}", n.namespace.name, n.name.name),
        };
        if seen.contains(&name) {
            let tag = tag_name(o, cx.source);
            cx.warn(
                a.span,
                "KR8359",
                format!("<{tag}> has the attribute `{name}` more than once; the last one wins"),
                &format!("remove the earlier `{name}`, or merge the values into one attribute"),
            );
        } else {
            seen.push(name);
        }
    }
}

fn base_path_url(cx: &mut Cx<'_>, o: &JSXOpeningElement<'_>, base: &str) {
    if base.is_empty() {
        return;
    }
    let JSXElementName::Identifier(tag) = &o.name else {
        return;
    };
    let (attr, hint) = match tag.name.as_str() {
        "a" => (
            "href",
            "use <Link> for a page on this site: it adds the base path; for a page served outside this site on the same domain, add data-krate-no-base (or use <Link basePath={false}>)",
        ),
        "img" => (
            "src",
            "use <Image> or import the file: both add the base path",
        ),
        _ => return,
    };
    let mut target = None;
    for a in &o.attributes {
        let JSXAttributeItem::Attribute(a) = a else {
            continue;
        };
        let Some(n) = a.name.as_identifier() else {
            continue;
        };
        match n.name.as_str() {
            "data-krate-link" | "data-krate-external" | "data-krate-no-base" => return,
            n if n == attr => target = a.value.as_ref(),
            _ => {}
        }
    }
    let Some(JSXAttributeValue::StringLiteral(s)) = target else {
        return;
    };
    let v = s.value.as_str().unwrap_or("");
    if !v.starts_with('/') || v.starts_with("//") || v == base || v.starts_with(&format!("{base}/"))
    {
        return;
    }
    cx.warn(
        o.span,
        "KR7144",
        format!(
            "<{} {attr}={v:?}> ignores the site base path {base:?}, so it points outside the site",
            tag.name
        ),
        hint,
    );
}

fn unresolved_tag(cx: &mut Cx<'_>, o: &JSXOpeningElement<'_>, semantic: &Semantic<'_>) {
    let JSXElementName::IdentifierReference(id) = &o.name else {
        return;
    };
    let name = id.name.as_str();
    if !name.starts_with(|c: char| c.is_ascii_uppercase()) || GLOBAL_TAGS.contains(&name) {
        return;
    }
    let resolved = id
        .reference_id
        .get()
        .and_then(|r| semantic.scoping().get_reference(r).symbol_id())
        .is_some();
    if !resolved {
        cx.warn(
            o.span,
            "KR1008",
            format!("component <{name}> could not be resolved and will not render"),
            &format!(
                "import <{name}> (or check its spelling); a component must be a function declaration or a const bound to an arrow or function expression"
            ),
        );
    }
}

/// The name a callee has when it is imported from React (`useEffect`,
/// `React.useEffect`).
fn react_api<'a>(callee: &'a Expression<'a>, semantic: &Semantic<'_>) -> Option<&'a str> {
    let (name, local) = match callee.without_parentheses() {
        Expression::Identifier(i) => (i.name.as_str(), i),
        Expression::StaticMemberExpression(m) => match m.object.without_parentheses() {
            Expression::Identifier(o) => (m.property.name.as_str(), o),
            _ => return None,
        },
        _ => return None,
    };
    let sym = local
        .reference_id
        .get()
        .and_then(|r| semantic.scoping().get_reference(r).symbol_id())?;
    let decl = semantic.scoping().symbol_declaration(sym);
    let from_react = semantic.nodes().ancestor_kinds(decl).any(|k| {
        matches!(k, AstKind::ImportDeclaration(d) if matches!(d.source.value.as_str(), Some("react" | "preact/compat" | "preact/hooks")))
    });
    from_react.then_some(name)
}

/// A dependency argument React treats as omitted (undefined or null).
fn no_deps(e: Option<&Expression<'_>>) -> bool {
    match e.map(bare) {
        None => true,
        Some(Expression::Identifier(i)) => i.name == "undefined" || i.name == "null",
        Some(Expression::NullLiteral(_)) => true,
        _ => false,
    }
}

/// A dependency argument that can never be an array.
fn non_array(e: &Expression<'_>) -> bool {
    !no_deps(Some(e))
        && matches!(
            bare(e),
            Expression::StringLiteral(_)
                | Expression::NumericLiteral(_)
                | Expression::BooleanLiteral(_)
                | Expression::BigIntLiteral(_)
                | Expression::RegExpLiteral(_)
                | Expression::ObjectExpression(_)
                | Expression::ArrowFunctionExpression(_)
                | Expression::TemplateLiteral(_)
        )
}

/// Go's React hook warnings: effects, memos and callbacks without a
/// usable dependency array (KR2002, KR2004, KR2005), a dependency
/// argument that is not an array (KR2006) or a binding that is not an
/// array literal (KR2001), and an async effect callback (KR2003).
fn effect_deps(cx: &mut Cx<'_>, c: &CallExpression<'_>, semantic: &Semantic<'_>) {
    let Some(api) = react_api(&c.callee, semantic) else {
        return;
    };
    let effect = matches!(api, "useEffect" | "useLayoutEffect" | "useInsertionEffect");
    if !effect && !matches!(api, "useMemo" | "useCallback") || c.arguments.is_empty() {
        return;
    }
    let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
    if effect
        && let Some(Expression::ArrowFunctionExpression(f)) = arg(0).map(bare)
        && f.r#async
    {
        cx.warn(
            f.span,
            "KR2003",
            format!("{api} callback is async; the Promise it returns is not a cleanup function"),
            &format!(
                "call an async function inside the effect instead: {api}(() => {{ load(); return cleanup; }}, deps)"
            ),
        );
    }
    let deps = arg(1);
    let usable = match deps {
        Some(d) if non_array(d) => {
            cx.warn(
                d.span(),
                "KR2006",
                format!("{api} dependency argument is not an array; it is ignored"),
                "pass an array such as [a, b], or omit the argument",
            );
            false
        }
        d => !no_deps(d),
    };
    if usable {
        if let Some(Expression::Identifier(id)) = deps.map(bare)
            && !fixed_array(deps.unwrap(), semantic)
        {
            let name = id.name.as_str();
            cx.warn(
                id.span,
                "KR2001",
                format!(
                    "{api} dependency array `{name}` is not an array literal in this component; it is compared at run time but a captured array never changes"
                ),
                &format!(
                    "write the dependencies inline, e.g. {api}(fn, [a, b]), or declare `const {name} = [a, b]` in the component body"
                ),
            );
        }
        return;
    }
    match api {
        "useMemo" if c.arguments.len() == 1 => cx.warn(
            c.span,
            "KR2005",
            "useMemo has no dependency array; it recomputes when a signal it reads changes".into(),
            "pass the dependencies explicitly, e.g. useMemo(fn, [a, b])",
        ),
        "useMemo" => {}
        "useCallback" => cx.warn(
            c.span,
            "KR2004",
            "useCallback has no dependency array; the callback keeps one identity for the component's lifetime".into(),
            "pass the dependencies the callback reads, e.g. useCallback(fn, [a, b])",
        ),
        _ => cx.warn(
            c.span,
            "KR2002",
            format!(
                "{api} has no dependency array; it re-runs after commits that change this component's state or props"
            ),
            &format!(
                "pass the dependencies explicitly, e.g. {api}(fn, [a, b]), or [] to run once after mount"
            ),
        ),
    }
}

/// KR7123: a Sass, Less or Stylus import would add no styles (Krate has
/// no compiler for them).
fn stylesheet_import(cx: &mut Cx<'_>, d: &ImportDeclaration<'_>) {
    let Some(spec) = d.source.value.as_str() else {
        return;
    };
    let base = match spec.rfind('?') {
        Some(i) if i > 0 && i < spec.len() - 1 => &spec[..i],
        _ => spec,
    };
    let ext = base.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let lang = match ext.as_deref() {
        Some("scss" | "sass") => "Sass",
        Some("less") => "Less",
        Some("styl" | "stylus") => "Stylus",
        _ => return,
    };
    cx.report(
        d.span,
        "KR7123",
        format!("{lang} files are not supported: {spec:?} would add no styles"),
        &format!(
            "Krate has no {lang} compiler. Compile it to CSS first (for example `sass src/styles.scss src/styles.css` in a prebuild script) and import the .css file, or port the styles to CSS or Tailwind"
        ),
        Severity::Error,
    );
}

/// KR8032: `innerHTML` or `textContent` replaces an element's content, so
/// an element with both one of them and children is an error.
fn content_props(cx: &mut Cx<'_>, el: &JSXElement<'_>) {
    let JSXElementName::Identifier(tag) = &el.opening_element.name else {
        return;
    };
    if !tag.name.starts_with(|c: char| c.is_ascii_lowercase()) {
        return;
    }
    let meaningful = el.children.iter().any(|c| match c {
        JSXChild::Text(t) => {
            let v = t.value.as_str();
            !(v.trim().is_empty() && (v.is_empty() || v.contains(['\n', '\r'])))
        }
        _ => true,
    });
    if !meaningful {
        return;
    }
    for a in &el.opening_element.attributes {
        let JSXAttributeItem::Attribute(a) = a else {
            continue;
        };
        let Some(n) = a.name.as_identifier() else {
            continue;
        };
        let name = n.name.as_str();
        if a.value.is_some() && matches!(name, "innerHTML" | "textContent") {
            cx.report(
                a.span,
                "KR8032",
                format!("<{}> has both {name} and children", tag.name),
                &format!(
                    "keep one: {name} replaces the element's content, so remove the children or the prop"
                ),
                Severity::Error,
            );
            return;
        }
    }
}

/// KR8361: a boolean attribute set to the empty string, which React
/// treats as false.
fn empty_boolean_attrs(cx: &mut Cx<'_>, o: &JSXOpeningElement<'_>) {
    let JSXElementName::Identifier(tag) = &o.name else {
        return;
    };
    let tag = tag.name.as_str();
    if !tag.starts_with(|c: char| c.is_ascii_lowercase()) || tag.contains('-') {
        return;
    }
    let boolean = |name: &str| {
        matches!(
            krate_ir::dom::attr_spec(tag, name),
            Some((_, krate_ir::dom::AttrRule::Boolean))
        )
    };
    let empty =
        |e: &Expression<'_>| matches!(bare(e), Expression::StringLiteral(s) if s.value.is_empty());
    for a in &o.attributes {
        let mut found: Vec<(String, Span)> = Vec::new();
        match a {
            JSXAttributeItem::Attribute(at) => {
                let Some(n) = at.name.as_identifier() else {
                    continue;
                };
                let is_empty = match &at.value {
                    Some(JSXAttributeValue::StringLiteral(s)) => s.value.is_empty(),
                    v => attr_expr(v.as_ref()).is_some_and(empty),
                };
                if is_empty && boolean(n.name.as_str()) {
                    found.push((n.name.to_string(), at.span));
                }
            }
            JSXAttributeItem::SpreadAttribute(sp) => {
                let Expression::ObjectExpression(obj) = bare(&sp.argument) else {
                    continue;
                };
                for p in &obj.properties {
                    // Plain keys only: Go skips computed keys and methods
                    // (methods are their own variant here).
                    if let ObjectPropertyKind::ObjectProperty(p) = p
                        && let PropertyKey::StaticIdentifier(key) = &p.key
                        && empty(&p.value)
                        && boolean(key.name.as_str())
                    {
                        found.push((key.name.to_string(), sp.span));
                    }
                }
            }
        }
        for (name, at) in found {
            cx.warn(
                at,
                "KR8361",
                format!(
                    "`{name}` on <{tag}> is an empty string, which a boolean attribute treats as false, so it is left out"
                ),
                &format!(
                    "write `{name}` or `{name}={{true}}` to set it, or `{name}={{false}}` to leave it out without this warning"
                ),
            );
        }
    }
}

/// Whether an array expression is fixed at build time: a literal array,
/// or a const bound to one.
fn fixed_array(e: &Expression<'_>, semantic: &Semantic<'_>) -> bool {
    match e.without_parentheses() {
        Expression::ArrayExpression(_) => true,
        Expression::Identifier(id) => id
            .reference_id
            .get()
            .and_then(|r| semantic.scoping().get_reference(r).symbol_id())
            .is_some_and(|sym| {
                let decl = semantic.scoping().symbol_declaration(sym);
                matches!(semantic.nodes().kind(decl), AstKind::VariableDeclarator(d)
                    if matches!(d.init.as_ref().map(|i| i.without_parentheses()), Some(Expression::ArrayExpression(_))))
                    && matches!(semantic.nodes().parent_kind(decl), AstKind::VariableDeclaration(v) if v.kind == VariableDeclarationKind::Const)
            }),
        _ => false,
    }
}

fn list_key(cx: &mut Cx<'_>, c: &CallExpression<'_>, semantic: &Semantic<'_>) {
    let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else {
        return;
    };
    // Rows of a list that changes (a signal read, `items().map`); lists
    // over values fixed at build time never reorder.
    let reads_signal = matches!(m.object.without_parentheses(),
        Expression::CallExpression(g) if g.arguments.is_empty() && matches!(g.callee, Expression::Identifier(_)));
    if m.property.name != "map"
        || c.arguments.len() != 1
        || fixed_array(&m.object, semantic)
        || !reads_signal
    {
        return;
    }
    let Some(Expression::ArrowFunctionExpression(f)) =
        c.arguments.first().and_then(|a| a.as_expression())
    else {
        return;
    };
    // Rows of a list with no JSX around it are not children.
    let in_jsx = semantic
        .nodes()
        .ancestor_kinds(c.node_id.get())
        .any(|k| matches!(k, AstKind::JSXExpressionContainer(_)));
    if !in_jsx {
        return;
    }
    let ret = match &f.body {
        ArrowFunctionBody::FunctionBody(b) => b.statements.iter().find_map(|s| match s {
            Statement::ReturnStatement(r) => r.argument.as_ref(),
            _ => None,
        }),
        e => e.as_expression(),
    };
    let Some(Expression::JSXElement(el)) = ret.map(|e| e.without_parentheses()) else {
        return;
    };
    let keyed = el.opening_element.attributes.iter().any(|a| match a {
        JSXAttributeItem::Attribute(a) => a.name.as_identifier().is_some_and(|n| n.name == "key"),
        JSXAttributeItem::SpreadAttribute(_) => true,
    });
    if !keyed {
        cx.warn(
            el.span,
            "KR6001",
            "each child in a list should have a unique \"key\" prop".into(),
            "add a stable key from the item, e.g. <li key={item.id}>; without one, rows are matched by index and their state (inputs, focus, component state) stays with the position when items are reordered, inserted or removed",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(src: &str, base: &str) -> Vec<String> {
        module("p.tsx", src, base)
            .iter()
            .map(|d| format!("{}:{}:{} {}", d.code.as_str(), d.line, d.col, d.message))
            .collect()
    }

    #[test]
    fn go_warnings() {
        let src = r#"import { useLayoutEffect, useState } from 'react';
export default function P(props) {
  useLayoutEffect(() => {});
  return <main id="a" id="b"><a href="/x">x</a><img src="/sub/y.png"/><NotDefined/><i>{new Intl.NumberFormat('de-DE').format(1)}</i><Link href="/z">z</Link>{props.items.map((x) => <s>{x}</s>)}{items().map((i) => <li>{i}</li>)}{[1, 2].map((i) => <b>{i}</b>)}{props.rows.map((r) => <i>{r}</i>)}</main>;
}"#;
        let got = codes(src, "/sub");
        assert!(
            got.iter()
                .any(|c| c.starts_with("KR2002:3:3 useLayoutEffect has no dependency array")),
            "{got:?}"
        );
        assert!(
            got.iter()
                .any(|c| c.starts_with("KR8359:4:23 <main> has the attribute `id`")),
            "{got:?}"
        );
        assert!(
            got.iter()
                .any(|c| c.starts_with("KR7144") && c.contains("<a href=\"/x\">")),
            "{got:?}"
        );
        assert!(!got.iter().any(|c| c.contains("y.png")), "{got:?}");
        assert!(
            got.iter()
                .any(|c| c.contains("component <NotDefined> could not be resolved")),
            "{got:?}"
        );
        assert_eq!(
            got.iter().filter(|c| c.starts_with("KR6001")).count(),
            1,
            "{got:?}"
        );
        assert!(codes(src, "").iter().all(|c| !c.starts_with("KR7144")));
    }

    // Go's checkEventsAndForms (irtree/events_diag.go): React's warnings
    // about event and form props, with the same text and hints.
    #[test]
    fn events_and_forms() {
        let src = r#"export default function P(props) {
  return <form>
    <div onClik={() => 1} onclick={() => 2} onmouseover="x()" onClickCapture={() => 3} onGotPointerCapture={() => 4} onFocusCapure={() => 5} onMouseover={() => 6}>a</div>
    <input value={props.v} />
    <input value={props.v} defaultValue="y" onChange={() => 1} />
    <input type="checkbox" checked={props.on ? true : undefined} onChange={() => 1} />
    <input type="hidden" value="x" />
    <input value={props.v} {...props.rest} />
    <input value={undefined} />
    <p contentEditable onChange={() => 1}>e</p>
    <my-el onClik={() => 1} />
    <input class="krc-h krc0-c" type="checkbox" checked />
  </form>;
}"#;
        let got = codes(src, "");
        let warn = |p: &str| got.iter().filter(|c| c.starts_with(p)).count();
        assert_eq!(warn("KR5001"), 3, "{got:#?}");
        assert!(
            got.contains(
                &"KR5001:3:10 unknown event handler `onClik` on <div>: React ignores it".to_owned()
            ),
            "{got:#?}"
        );
        let d = module("p.tsx", src, "");
        let hint = |m: &str| {
            d.iter()
                .find(|x| x.message.contains(m))
                .map(|x| x.hint.clone())
                .unwrap()
        };
        assert_eq!(hint("`onMouseover`"), "did you mean onMouseOver?");
        assert_eq!(
            hint("`onFocusCapure`"),
            "check the spelling against React's event list; to listen for a custom DOM event, call ref.current.addEventListener in an effect"
        );
        assert_eq!(warn("KR5002"), 1, "{got:#?}");
        assert!(got.iter().any(|c| c.starts_with("KR5002:3:27 invalid event handler `onclick` on <div>: React event props are camelCase")), "{got:#?}");
        assert_eq!(hint("`onclick`"), "rename it to onClick");
        assert_eq!(warn("KR5004"), 1, "{got:#?}");
        assert!(got.contains(&"KR5004:4:12 <input> has value but no onChange handler, so it renders a read-only field".to_owned()), "{got:#?}");
        assert_eq!(warn("KR5005"), 1, "{got:#?}");
        assert!(
            got.contains(
                &"KR5005:5:28 <input> has both value and defaultValue; defaultValue is ignored"
                    .to_owned()
            ),
            "{got:#?}"
        );
        assert_eq!(warn("KR5006"), 1, "{got:#?}");
        assert_eq!(
            hint("can switch"),
            "use false instead of undefined so the field stays controlled"
        );
        assert_eq!(warn("KR5007"), 1, "{got:#?}");
        assert!(
            got.contains(&"KR5007:10:24 onChange never fires on a contentEditable <p>".to_owned()),
            "{got:#?}"
        );
    }

    // Go's react_effects.go hook warnings.
    #[test]
    fn hook_dependencies() {
        let src = r#"import { useEffect, useMemo, useCallback } from 'react';
const shared = [1];
export function C(props) {
  const local = [props.a];
  useEffect(async () => {}, []);
  useEffect(() => {}, 'x');
  useMemo(() => 1);
  useCallback(() => 1);
  useCallback(() => 1, undefined);
  useEffect(() => {}, props.deps);
  useEffect(() => {}, local);
  useEffect(() => {}, shared);
  useMemo(() => 2, [props.a]);
  return null;
}"#;
        let got = codes(src, "");
        let n = |p: &str| got.iter().filter(|c| c.starts_with(p)).count();
        assert!(got.contains(&"KR2003:5:13 useEffect callback is async; the Promise it returns is not a cleanup function".to_owned()), "{got:#?}");
        assert!(
            got.contains(
                &"KR2006:6:23 useEffect dependency argument is not an array; it is ignored"
                    .to_owned()
            ),
            "{got:#?}"
        );
        assert_eq!(n("KR2002"), 1, "{got:#?}");
        assert!(got.contains(&"KR2005:7:3 useMemo has no dependency array; it recomputes when a signal it reads changes".to_owned()), "{got:#?}");
        assert_eq!(n("KR2004"), 2, "{got:#?}");
        // A binding Go cannot inline as an array literal; local and module
        // constants holding one are fine, member reads run each time.
        assert_eq!(n("KR2001"), 0, "{got:#?}");
        let src2 = "import { useEffect } from 'react';\nexport function C(props) {\n  const d = props.deps;\n  useEffect(() => {}, d);\n  return null;\n}";
        assert_eq!(
            codes(src2, ""),
            [
                "KR2001:4:23 useEffect dependency array `d` is not an array literal in this component; it is compared at run time but a captured array never changes"
            ]
        );
    }

    // Go's inner_html_prop.go (error) and jsxdupattrs.go empty booleans.
    #[test]
    fn content_props_and_empty_booleans() {
        let src = r#"export const A = (p) => <main>
  <div innerHTML={p.h}>x</div>
  <div innerHTML={p.h}>
  </div>
  <p textContent={p.t}>{p.t}</p>
  <Comp textContent={p.t}>x</Comp>
  <div inert="" hidden={""} title="" {...{ open: "" }} />
</main>;"#;
        let d = module("p.tsx", src, "");
        let errs: Vec<_> = d
            .iter()
            .filter(|d| !d.is_warning())
            .map(|d| format!("{}:{}:{} {}", d.code, d.line, d.col, d.message))
            .collect();
        assert_eq!(
            errs,
            [
                "KR8032:2:8 <div> has both innerHTML and children",
                "KR8032:5:6 <p> has both textContent and children"
            ]
        );
        let got = codes(src, "");
        let empty: Vec<_> = got.iter().filter(|c| c.starts_with("KR8361")).collect();
        assert_eq!(empty.len(), 3, "{got:#?}");
        assert!(got.contains(&"KR8361:7:8 `inert` on <div> is an empty string, which a boolean attribute treats as false, so it is left out".to_owned()), "{got:#?}");
    }

    // Go's checkUnsupportedStylesheet: the import would add no styles.
    #[test]
    fn unsupported_stylesheets() {
        let src = "import './a.css';\nimport './b.scss';\nimport s from './c.less?inline';\nexport default 1;";
        let d = module("p.tsx", src, "");
        let got: Vec<_> = d
            .iter()
            .map(|d| {
                format!(
                    "{} {}:{} {} {}",
                    d.code,
                    d.line,
                    d.col,
                    d.message,
                    d.is_warning()
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                "KR7123 2:1 Sass files are not supported: \"./b.scss\" would add no styles false",
                "KR7123 3:1 Less files are not supported: \"./c.less?inline\" would add no styles false"
            ]
        );
    }
}
