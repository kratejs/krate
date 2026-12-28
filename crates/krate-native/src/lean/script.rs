//! The checks of components: pictures, styles, utility classes and lists.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use krate_frontend::parse::Parsed;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, ArrowFunctionExpression, BindingPattern, CallExpression,
    Expression, Function, JSXAttribute, JSXAttributeItem, JSXAttributeValue, JSXElement,
    JSXFragment, JSXOpeningElement, ObjectExpression, ObjectPropertyKind, Program, Statement,
    VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;
use regex::Regex;

use super::{
    Check, FONT_SERVICE, Found, IMAGE, LAYER, LONG_LIST, NO_BACKDROP, NO_BLUR, blurs, size_text,
};
use crate::placement::line_of;
use crate::project::{SourceFile, is_compiled, is_host_file_name, is_script, relative};

/// Smaller pictures are icons and do not matter.
const SMALL: usize = 256;

/// Packages and components that render only what is seen of a list.
static WINDOWING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)virtual|virtuoso|virtua|react-window|windowed|window-list")
        .expect("a valid pattern")
});

static BACKDROP: LazyLock<Regex> = LazyLock::new(|| utility(r"backdrop-blur(?:-([\w\[\].]+))?"));
static BLURRED: LazyLock<Regex> = LazyLock::new(|| utility(r"blur-(lg|xl|2xl|3xl)"));
static PROMOTED: LazyLock<Regex> =
    LazyLock::new(|| utility(r"will-change-(?:transform|scroll|contents|\[[^\]]+\])"));

/// A class of Tailwind, with any variants before it.
fn utility(name: &str) -> Regex {
    Regex::new(&format!(r"(?:^|\s)(?:[a-z-]+:)*{name}(?:\s|$)")).expect("a valid pattern")
}

pub fn check(check: &Check<'_>, f: &SourceFile, found: &mut Found) {
    let has = |any: &[&str]| any.iter().any(|m| f.text.contains(m));
    let service = FONT_SERVICE.find(&f.text);
    let marks = [
        "<img",
        ".map(",
        "backdrop",
        "Filter",
        "willChange",
        "className",
        "class=",
        "@fontsource",
    ];
    if service.is_none() && !has(&marks) {
        return;
    }
    f.parsed(|parsed, _| {
        if parsed.has_errors() {
            return;
        }
        let mut scan = Scan {
            check,
            f,
            found: &mut *found,
            imports: HashMap::new(),
            lengths: HashMap::new(),
            from_host: HashSet::new(),
            windowed: false,
        };
        scan.read(parsed);
    });
    if let Some(m) = service {
        let line = line_of(&f.text, m.start());
        found.font(f, line, "a font service", format!("service:{}", f.rel));
    }
}

struct Scan<'s> {
    check: &'s Check<'s>,
    f: &'s SourceFile,
    found: &'s mut Found,
    /// Local names and where they are imported from.
    imports: HashMap<String, String>,
    /// The lengths of arrays that the module writes down.
    lengths: HashMap<String, usize>,
    /// Names whose value comes from host code.
    from_host: HashSet<String>,
    /// The module knows how to render a part of a list.
    windowed: bool,
}

/// The names a pattern binds.
fn bound<'p>(pattern: &'p BindingPattern<'_>) -> Vec<&'p str> {
    let names = pattern.get_binding_identifiers();
    names.into_iter().map(|id| &*id.name).collect()
}

/// Collects the declarations of a module, inside of functions too.
#[derive(Default)]
struct Declared<'a> {
    all: Vec<(Vec<String>, &'a Expression<'a>)>,
}

impl<'a> Visit<'a> for Declared<'a> {
    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let Some(init) = &d.init {
            let names = bound(&d.id).into_iter().map(str::to_owned).collect();
            self.all.push((names, self.alloc(init)));
        }
        walk::walk_variable_declarator(self, d);
    }
}

fn number(e: &Expression<'_>) -> Option<usize> {
    match e.get_inner_expression() {
        Expression::NumericLiteral(n) if n.value >= 0.0 => Some(n.value as usize),
        _ => None,
    }
}

fn only_number(arguments: &[Argument<'_>]) -> Option<usize> {
    match arguments {
        [one] => number(one.as_expression()?),
        _ => None,
    }
}

/// The length of an array that is written in the code.
fn length(e: &Expression<'_>) -> Option<usize> {
    match e.get_inner_expression() {
        Expression::ArrayExpression(a) => {
            let each = |e: &ArrayExpressionElement<'_>| match e {
                ArrayExpressionElement::SpreadElement(s) => length(&s.argument).unwrap_or(1),
                _ => 1,
            };
            Some(a.elements.iter().map(each).sum())
        }
        Expression::NewExpression(n) if n.callee.is_specific_id("Array") => {
            only_number(&n.arguments)
        }
        Expression::CallExpression(c) if c.callee.is_specific_id("Array") => {
            only_number(&c.arguments)
        }
        Expression::CallExpression(c) => {
            let Expression::StaticMemberExpression(m) = c.callee.get_inner_expression() else {
                return None;
            };
            match &*m.property.name {
                "from" if m.object.is_specific_id("Array") => {
                    let first = c.arguments.first()?.as_expression()?;
                    match first.get_inner_expression() {
                        Expression::ObjectExpression(o) => number(property(o, "length")?),
                        other => length(other),
                    }
                }
                "fill" | "keys" => length(&m.object),
                _ => None,
            }
        }
        _ => None,
    }
}

fn property<'o, 'a>(o: &'o ObjectExpression<'a>, name: &str) -> Option<&'o Expression<'a>> {
    o.properties.iter().find_map(|p| match p {
        ObjectPropertyKind::ObjectProperty(p) if p.key.is_specific_static_name(name) => {
            Some(&p.value)
        }
        _ => None,
    })
}

/// A text that is written in the code. The holes of a template are spaces.
fn text<'e>(e: &'e Expression<'_>) -> Option<Cow<'e, str>> {
    match e.get_inner_expression() {
        Expression::StringLiteral(s) => s.value.as_str().map(Cow::Borrowed),
        Expression::TemplateLiteral(t) => {
            let parts: Vec<&str> = t.quasis.iter().map(|q| &*q.value.raw).collect();
            Some(Cow::Owned(parts.join(" ")))
        }
        _ => None,
    }
}

fn attribute_text<'e>(a: &'e JSXAttribute<'_>) -> Option<Cow<'e, str>> {
    match a.value.as_ref()? {
        JSXAttributeValue::StringLiteral(s) => s.value.as_str().map(Cow::Borrowed),
        _ => text(expression(a)?),
    }
}

fn expression<'e, 'a>(a: &'e JSXAttribute<'a>) -> Option<&'e Expression<'a>> {
    match a.value.as_ref()? {
        JSXAttributeValue::ExpressionContainer(c) => c.expression.as_expression(),
        _ => None,
    }
}

fn style<'e, 'a>(a: &'e JSXAttribute<'a>) -> Option<&'e ObjectExpression<'a>> {
    match expression(a)?.get_inner_expression() {
        Expression::ObjectExpression(o) => Some(o),
        _ => None,
    }
}

/// A length in pixels, with or without the unit.
fn size_in(value: &str) -> Option<f64> {
    let n = value.trim();
    let n = n.strip_suffix("px").unwrap_or(n).trim_end();
    n.parse().ok().filter(|n: &f64| *n > 0.0)
}

fn size_of(e: &Expression<'_>) -> Option<f64> {
    match e.get_inner_expression() {
        Expression::NumericLiteral(n) => Some(n.value).filter(|n| *n > 0.0),
        other => size_in(&text(other)?),
    }
}

/// Whether a function makes JSX.
struct MakesJsx(bool);

impl<'a> Visit<'a> for MakesJsx {
    fn visit_jsx_element(&mut self, _: &JSXElement<'a>) {
        self.0 = true;
    }

    fn visit_jsx_fragment(&mut self, _: &JSXFragment<'a>) {
        self.0 = true;
    }
}

fn makes_jsx(callback: &Argument<'_>) -> bool {
    let mut seen = MakesJsx(false);
    match callback {
        Argument::ArrowFunctionExpression(f) => {
            let f: &ArrowFunctionExpression<'_> = f;
            seen.visit_arrow_function_expression(f);
        }
        Argument::FunctionExpression(f) => {
            let f: &Function<'_> = f;
            seen.visit_function(f, ScopeFlags::Function);
        }
        _ => {}
    }
    seen.0
}

impl Scan<'_> {
    fn warn(&mut self, at: u32, code: &str, message: String, hint: &str) {
        let warning = self.f.at(at, code, message, hint);
        self.found.warnings.push(warning);
    }

    fn read(&mut self, parsed: &Parsed<'_>) {
        self.read_imports(parsed.program);
        let mut declared = Declared::default();
        declared.visit_program(parsed.program);
        let imported = self.imports.iter();
        let host = imported.filter(|(name, from)| self.is_host_import(from, name));
        self.from_host = host.map(|(name, _)| name.clone()).collect();
        // A value may go through some names before it is used.
        loop {
            let known = self.from_host.len();
            for (names, init) in &declared.all {
                if self.is_from_host(init) {
                    self.from_host.extend(names.iter().cloned());
                }
            }
            if self.from_host.len() == known {
                break;
            }
        }
        for (names, init) in declared.all {
            if let ([name], Some(n)) = (&names[..], length(init)) {
                self.lengths.insert(name.clone(), n);
            }
        }
        self.visit_program(parsed.program);
    }

    fn read_imports(&mut self, program: &Program<'_>) {
        for statement in &program.body {
            let Statement::ImportDeclaration(import) = statement else {
                continue;
            };
            let Some(from) = import.source.value.as_str() else {
                continue;
            };
            if from.starts_with("@fontsource") {
                let line = line_of(&self.f.text, import.span.start as usize);
                self.found
                    .font(self.f, line, &format!("`{from}`"), from.to_owned());
            }
            self.windowed |= WINDOWING.is_match(from);
            for s in import.specifiers.iter().flatten() {
                self.imports.insert(s.local().name.to_string(), from.into());
            }
        }
    }

    fn is_host_import(&self, from: &str, name: &str) -> bool {
        if from == "@krate/app" || from.starts_with("@krate/app/") {
            return ["signal", "hostSignal", "call", "stream"].contains(&name);
        }
        let Some(file) = self.imported_file(from) else {
            return false;
        };
        if is_compiled(&file) || is_host_file_name(&file) {
            return true;
        }
        let module = self.check.placement.module(&file);
        module.is_some_and(|m| m.whole.is_some() || m.funcs.iter().any(|f| f.name == name))
    }

    /// The file behind a relative import.
    fn imported_file(&self, from: &str) -> Option<PathBuf> {
        if !from.starts_with('.') {
            return None;
        }
        let base = self.beside(from);
        let endings = ["ts", "tsx", "js", "jsx", "mjs", "mts", "go", "rs"];
        let with = |e: &&str| PathBuf::from(format!("{}.{e}", base.display()));
        let index = |e: &&str| base.join(format!("index.{e}"));
        let mut all = [base.clone()]
            .into_iter()
            .chain(endings.iter().map(with))
            .chain(endings.iter().map(index));
        all.find(|p| (is_script(p) || is_compiled(p)) && p.is_file())
    }

    /// A path relative to this file, without its dots.
    fn beside(&self, relative: &str) -> PathBuf {
        let mut out = self.f.path.parent().unwrap_or(Path::new("")).to_owned();
        for part in relative.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    out.pop();
                }
                part => out.push(part),
            }
        }
        out
    }

    /// Whether a value is read from host code.
    fn is_from_host(&self, e: &Expression<'_>) -> bool {
        match e.get_inner_expression() {
            Expression::Identifier(id) => self.from_host.contains(&*id.name),
            Expression::CallExpression(c) => self.is_from_host(&c.callee),
            Expression::AwaitExpression(a) => self.is_from_host(&a.argument),
            Expression::ChainExpression(c) => match &c.expression {
                oxc_ast::ast::ChainElement::CallExpression(c) => self.is_from_host(&c.callee),
                other => other
                    .as_member_expression()
                    .is_some_and(|m| self.is_from_host(m.object())),
            },
            other => other
                .as_member_expression()
                .is_some_and(|m| self.is_from_host(m.object())),
        }
    }

    fn picture(&mut self, el: &JSXOpeningElement<'_>) {
        let (mut from, mut width, mut height) = (None, None, None);
        for item in &el.attributes {
            let JSXAttributeItem::Attribute(a) = item else {
                continue;
            };
            let size = || match a.value.as_ref()? {
                JSXAttributeValue::StringLiteral(s) => size_in(s.value.as_str()?),
                _ => size_of(expression(a)?),
            };
            match a.name.as_identifier().map(|n| &*n.name) {
                Some("src") => {
                    let imported = expression(a).and_then(|e| match e.get_inner_expression() {
                        Expression::Identifier(id) => self.imports.get(&*id.name).cloned(),
                        _ => None,
                    });
                    from = imported.or_else(|| attribute_text(a).map(Cow::into_owned));
                }
                Some("width") => width = size(),
                Some("height") => height = size(),
                Some("style") => {
                    if let Some(o) = style(a) {
                        width = width.or_else(|| size_of(property(o, "width")?));
                        height = height.or_else(|| size_of(property(o, "height")?));
                    }
                }
                _ => {}
            }
        }
        if width.is_none() && height.is_none() {
            return;
        }
        let Some(file) = from.and_then(|f| self.picture_file(&f)) else {
            return;
        };
        let read = image::ImageReader::open(&file).and_then(|r| r.with_guessed_format());
        let Some((w, h)) = read.ok().and_then(|r| r.into_dimensions().ok()) else {
            return;
        };
        let (w, h) = (w as usize, h as usize);
        let ratio = self.check.limits.image_ratio;
        let too_large = |has: usize, shown: Option<f64>| {
            has >= SMALL && shown.is_some_and(|shown| has as f64 > ratio * shown)
        };
        if !too_large(w, width) && !too_large(h, height) {
            return;
        }
        let side = |n: Option<f64>| n.map_or("auto".into(), |n| (n as i64).to_string());
        let message = format!(
            "{} is {w}x{h} px but is shown at {}x{}; the webview decodes the full bitmap (about {} of pixels)",
            relative(self.check.project.root, &file),
            side(width),
            side(height),
            size_text(w * h * 4)
        );
        let hint = format!(
            "resize the file to at most {ratio}x its rendered size (native.lean.imageRatio sets the factor)"
        );
        self.warn(el.span.start, IMAGE, message, &hint);
    }

    /// The file of the project that a picture shows.
    fn picture_file(&self, from: &str) -> Option<PathBuf> {
        let root = self.check.project.root;
        let path = from.split(['?', '#']).next()?;
        let ending = path.rsplit_once('.')?.1.to_ascii_lowercase();
        let known = ["png", "jpg", "jpeg", "gif", "webp"].contains(&&*ending);
        if !known || from.contains("://") || from.starts_with("data:") {
            return None;
        }
        let file = if let Some(path) = path.strip_prefix('/') {
            let public = match &*self.check.project.config.public_dir {
                "" => "public",
                dir => dir,
            };
            krate_diag::paths::native(root.join(public).join(path))
        } else if path.starts_with('.') {
            self.beside(path)
        } else {
            return None;
        };
        (file.starts_with(root) && !path.contains("/../") && file.is_file()).then_some(file)
    }

    fn classes(&mut self, a: &JSXAttribute<'_>) {
        let Some(classes) = attribute_text(a) else {
            return;
        };
        let at = a.span.start;
        let backdrop = BACKDROP.captures(&classes);
        if backdrop.is_some_and(|c| c.get(1).is_none_or(|size| size.as_str() != "none")) {
            let message = "the backdrop-blur utility is a backdrop-filter: the element gets its own compositing layer and re-renders what is behind it";
            self.warn(at, LAYER, message.into(), NO_BACKDROP);
        }
        if let Some(c) = BLURRED.captures(&classes) {
            let message = format!(
                "the blur-{} utility is a large blur (16px or more); the element is rasterised into a separate layer",
                &c[1]
            );
            self.warn(at, LAYER, message, NO_BLUR);
        }
        if PROMOTED.is_match(&classes) {
            self.found.layers.push(line_of(&self.f.text, at as usize));
        }
    }

    fn styles(&mut self, o: &ObjectExpression<'_>, at: u32) {
        let set = |names: [&str; 2]| {
            let mut values = names.into_iter().filter_map(|n| text(property(o, n)?));
            values.find(|v| !["", "none", "auto"].contains(&&*v.to_ascii_lowercase()))
        };
        if set(["backdropFilter", "WebkitBackdropFilter"]).is_some() {
            let message = "backdropFilter gives the element its own compositing layer and re-renders what is behind it";
            self.warn(at, LAYER, message.into(), NO_BACKDROP);
        }
        let filter = set(["filter", "WebkitFilter"]);
        let blur = filter.and_then(|f| blurs(&f).find(|(_, size)| *size >= 16.0));
        if let Some((written, _)) = blur {
            let message = format!(
                "filter: blur({written}) is a large blur; the element is rasterised into a separate layer"
            );
            self.warn(at, LAYER, message, NO_BLUR);
        }
        if set(["willChange", "willChange"]).is_some() {
            self.found.layers.push(line_of(&self.f.text, at as usize));
        }
    }

    /// A list that is rendered whole.
    fn list(&mut self, c: &CallExpression<'_>) {
        let Expression::StaticMemberExpression(map) = c.callee.get_inner_expression() else {
            return;
        };
        let renders = c.arguments.first().is_some_and(makes_jsx);
        if self.windowed || map.property.name != "map" || !renders {
            return;
        }
        // The list below what only changes its order or takes things out.
        let mut list = map.object.get_inner_expression();
        while let Expression::CallExpression(call) = list
            && let Expression::StaticMemberExpression(m) = call.callee.get_inner_expression()
        {
            match &*m.property.name {
                // The app shows a part.
                "slice" | "splice" | "toSpliced" | "with" => return,
                "filter" | "sort" | "toSorted" | "reverse" | "toReversed" | "concat" | "flat"
                | "flatMap" | "map" => list = m.object.get_inner_expression(),
                _ => break,
            }
        }
        let written = match list {
            Expression::Identifier(id) => self.lengths.get(&*id.name).copied(),
            other => length(other),
        };
        let limit = self.check.limits.list_items;
        if let Some(n) = written {
            if n > limit {
                let message = format!(
                    "this .map() renders {n} items into the DOM with no windowing; all of them stay in memory"
                );
                let hint = format!(
                    "render only the visible window with a virtual list, page the data with .slice(), or lower the list (native.lean.listItems is {limit})"
                );
                self.warn(c.span.start, LONG_LIST, message, &hint);
            }
        } else if self.is_from_host(list) {
            let message = "this .map() renders every item host code returns into the DOM, and the UI does not bound the length";
            let hint = "have host code return one page at a time, .slice() the list to a page, or render it with a virtual list";
            self.warn(c.span.start, LONG_LIST, message.into(), hint);
        }
    }
}

impl<'a> Visit<'a> for Scan<'_> {
    fn visit_jsx_opening_element(&mut self, el: &JSXOpeningElement<'a>) {
        let name = el.name.to_string();
        let windowing = ["Virtual", "Windowed", "Virtuoso"];
        self.windowed |= windowing.iter().any(|w| name.starts_with(w));
        if name == "img" {
            self.picture(el);
        }
        for item in &el.attributes {
            let JSXAttributeItem::Attribute(a) = item else {
                continue;
            };
            match a.name.as_identifier().map(|n| &*n.name) {
                Some("class" | "className") => self.classes(a),
                Some("style") => {
                    if let Some(o) = style(a) {
                        self.styles(o, a.span.start);
                    }
                }
                _ => {}
            }
        }
        walk::walk_jsx_opening_element(self, el);
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        self.list(c);
        walk::walk_call_expression(self, c);
    }
}
