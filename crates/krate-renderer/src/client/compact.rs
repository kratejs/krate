//! What a page can do without.
//!
//! [`fits`] tells whether compiled code gets by with the compact runtime
//! (compact.js) in place of the client helpers and most of @krate/runtime.
//! It says no whenever the code could reach something compact.js does not
//! have: a helper it lacks, an element whose tag or props are only known at
//! run time, options of a signal.
//!
//! [`settle`] takes the elements out of a page's root component that never
//! change: the server rendered them, and nothing renders the root again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use rustc_hash::FxHashMap;

use super::{CLIENT_SPECIFIER, ClientModule, RUNTIME_SPECIFIER, is_runtime_api_source};

/// The compact runtime. It imports modules of @krate/runtime from
/// [`DIST_PREFIX`].
pub const COMPACT: &str = include_str!("compact.js");
/// Its specifier.
pub const COMPACT_SPECIFIER: &str = "krate:compact";

/// The one that has the table of icons.
pub const BUILT: &str = "krate:compact-built";

/// What only some pages use, in modules of its own: so each page loads the
/// ones it has.
const PARTS: &[(&str, &str)] = &[
    ("krate:compact-actions", include_str!("compact/actions.js")),
    ("krate:compact-built", include_str!("compact/built.js")),
    (
        "krate:compact-children",
        include_str!("compact/children.js"),
    ),
    ("krate:compact-context", include_str!("compact/context.js")),
    (
        "krate:compact-css",
        concat!(include_str!("compact/css.js"), include_str!("css-scope.js")),
    ),
    ("krate:compact-ids", include_str!("ids.js")),
    ("krate:compact-persist", include_str!("compact/persist.js")),
    ("krate:compact-portal", include_str!("compact/portal.js")),
    (
        "krate:compact-resource",
        include_str!("compact/resource.js"),
    ),
    ("krate:compact-spread", include_str!("compact/spread.js")),
    (
        "krate:compact-suspense",
        include_str!("compact/suspense.js"),
    ),
];

/// Stands for the runtime's dist directory in [`COMPACT`].
pub const DIST_PREFIX: &str = "krate:dist/";
/// The runtime's modules that go with the compact runtime. They import
/// `signal.js`, which is [`CLIENT_SPECIFIER`] then.
pub const COMPACT_MODULES: &[&str] = &[
    "events.js",
    "refs.js",
    "storage.js",
    "resource.js",
    "resource-options.js",
    "actions.js",
    "suspense.js",
];

/// Whether code may set a style that is not a text.
pub fn styles(code: &str) -> bool {
    code.match_indices("style").any(|(i, w)| {
        let word = |b: Option<&u8>| {
            b.is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
        };
        let (before, after) = (&code.as_bytes()[..i], &code[i + w.len()..]);
        // `style: "..."`, and the element.
        !(word(before.last())
            || word(after.as_bytes().first())
            || after.starts_with(": \"")
            || after.starts_with("\", null, \""))
    })
}

/// [`compact_module`] without a part no code uses: `STYLES` (see
/// [`styles`]), `EFFECTS` (`createEffectDeps`), `FIELDS` (form fields and
/// their values), `REFS`, `URLS` (see [`urls`]), `LINKS` (see [`links`]) or
/// `SUSPENSE` (see [`suspends`]).
pub fn without(module: &str, part: &str) -> String {
    let on = format!("const {part} = true;");
    if !module.contains(&on) {
        return module.to_owned();
    }
    module.replacen(&on, "", 1).replace(part, "false")
}

/// Whether code has links that go through the base path and the router.
pub fn links(code: &str) -> bool {
    code.contains("data-krate-") || code.contains("Link")
}

/// Whether code has reads that can wait for a promise.
pub fn suspends(code: &str) -> bool {
    code.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '$')
        .any(|w| matches!(w, "suspense" | "lazy" | "use"))
}

/// Whether code may set an attribute that holds a URL.
pub fn urls(code: &str) -> bool {
    ["href", "Href", "src", "action", "Action"]
        .iter()
        .any(|w| code.contains(w))
}

/// The modules of the compact runtime by specifier, with the one that `id`
/// gives for each of its [`COMPACT_MODULES`] and the other modules of the
/// runtime in `dist`.
pub fn compact_modules(dist: &str, id: &dyn Fn(&str) -> String) -> Vec<(String, String)> {
    std::iter::once(&(COMPACT_SPECIFIER, COMPACT))
        .chain(PARTS)
        .map(|(specifier, code)| {
            let mut out = (*code).to_owned();
            for file in COMPACT_MODULES {
                let id = serde_json::to_string(&id(file)).unwrap_or_default();
                out = out.replace(&format!("'{DIST_PREFIX}{file}'"), &id);
            }
            ((*specifier).to_owned(), with_dist(&out, dist))
        })
        .collect()
}

/// Code that imports what it uses of the runtime from the modules of the
/// compact one; `more` gives the module of a name that has none there.
pub fn with_compact(code: &str, more: &dyn Fn(&str) -> Option<String>) -> String {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
    let used = used_names(&ret.program);
    let mut edits: Vec<(Span, String)> = Vec::new();
    for s in &ret.program.body {
        let Statement::ImportDeclaration(d) = s else {
            continue;
        };
        let source = d.source.value.as_str().unwrap_or_default();
        if !matches!(source, RUNTIME_SPECIFIER | CLIENT_SPECIFIER) {
            continue;
        }
        let mut from: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for spec in d.specifiers.iter().flatten() {
            let ImportDeclarationSpecifier::ImportSpecifier(s) = spec else {
                continue;
            };
            let (name, local) = (s.imported.name(), s.local.name.as_str());
            if !used.contains(local) {
                continue;
            }
            // One that may be kept takes more than the plain one.
            let name = match name.as_str() {
                "createSignal" if code.contains("persist") => "persisted",
                name => name,
            };
            let module = exports()
                .get(name)
                .copied()
                .or((name == "persisted").then_some("krate:compact-persist"))
                .map(str::to_owned)
                .or_else(|| more(name))
                .unwrap_or_else(|| COMPACT_SPECIFIER.to_owned());
            from.entry(module)
                .or_default()
                .push(format!("{name} as {local}"));
        }
        let text: Vec<String> = from
            .iter()
            .map(|(module, names)| format!("import {{ {} }} from {module:?};", names.join(", ")))
            .collect();
        edits.push((d.span, text.join("\n")));
    }
    let mut out = code.to_owned();
    for (span, text) in edits.iter().rev() {
        out.replace_range(span.start as usize..span.end as usize, text);
    }
    out
}

/// The names that code refers to, but for its imports.
fn used_names(program: &Program<'_>) -> BTreeSet<String> {
    struct Names(BTreeSet<String>);
    impl<'a> Visit<'a> for Names {
        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
            self.0.insert(id.name.to_string());
        }
        fn visit_export_named_declaration(&mut self, d: &ExportNamedDeclaration<'a>) {
            let names = d.specifiers.iter().map(|s| s.local.name().to_string());
            self.0.extend(names);
        }
    }
    let mut used = Names(BTreeSet::new());
    used.visit_program(program);
    used.0
}

/// The code of the runtime's module `file` in a copy for other signals. What it
/// keeps on nodes has other names there, which start with `mark`: pages before
/// and after this one may have the whole runtime, and each only sees its own.
pub fn runtime_module(file: &str, code: &str, mark: &str) -> String {
    match file {
        "events.js" => code.replace("__k", mark),
        "actions.js" => ["ActionBound", "FormAction"].iter().fold(
            code.to_owned(),
            // The names it exports stay.
            |code, n| code.replace(&format!(".__krate{n}"), &format!(".{mark}{n}")),
        ),
        "resource.js" | "suspense.js" => {
            code.replace("__krateSuspenseHook", &format!("{mark}SuspenseHook"))
        }
        _ => code.to_owned(),
    }
}

/// A module with the runtime modules it imports in `dist`.
pub(super) fn with_dist(module: &str, dist: &str) -> String {
    let dist = serde_json::to_string(&format!("{dist}/")).unwrap_or_default();
    module.replace(
        &format!("'{DIST_PREFIX}"),
        &format!("'{}", dist.trim_matches('"').replace('\'', "\\'")),
    )
}

/// The names the modules of the compact runtime export, with those.
fn exports() -> &'static BTreeMap<String, &'static str> {
    static NAMES: OnceLock<BTreeMap<String, &'static str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut out = BTreeMap::new();
        for (specifier, code) in PARTS.iter().chain([&(COMPACT_SPECIFIER, COMPACT)]) {
            let alloc = Allocator::default();
            let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
            assert!(!ret.diagnostics.has_errors(), "{specifier} does not parse");
            let mut names: Vec<String> = Vec::new();
            for s in &ret.program.body {
                if let Statement::ExportFromDeclaration(d) = s {
                    names.extend(d.specifiers.iter().map(|s| s.exported.name().to_string()));
                }
                let Statement::ExportDeclaration(e) = s else {
                    continue;
                };
                match &e.declaration {
                    Declaration::FunctionDeclaration(f) => {
                        names.extend(f.id.iter().map(|i| i.name.to_string()));
                    }
                    Declaration::VariableDeclaration(v) => {
                        for d in &v.declarations {
                            if let BindingPattern::BindingIdentifier(i) = &d.id {
                                names.push(i.name.to_string());
                            }
                        }
                    }
                    _ => {}
                }
            }
            out.extend(names.into_iter().map(|n| (n, *specifier)));
        }
        // What the modules have for each other only.
        for own in INTERNAL {
            out.remove(*own);
        }
        out
    })
}

/// Exports of compact.js that are no names of the runtime.
const INTERNAL: &[&str] = &[
    "bag",
    "edit",
    "element",
    "end",
    "hide",
    "iconAssets",
    "insertAt",
    "marked",
    "own",
    "part",
    "persisted",
    "place",
    "region",
    "removeRest",
    "setAttr",
    "setLink",
    "skip",
    "suspending",
    "within",
];

/// The names `module` imports that the compact runtime does not have.
pub fn lacks(module: &ClientModule) -> Vec<&str> {
    let names = module.client.iter().chain(&module.runtime);
    names
        .filter(|n| !exports().contains_key(*n))
        .map(String::as_str)
        .collect()
}

/// Whether the compact runtime has a name of the whole one.
pub fn has(name: &str) -> bool {
    exports().contains_key(name)
}

/// Whether the compact runtime has all that `module` uses.
pub fn fits(module: &ClientModule) -> bool {
    lacks(module).is_empty() && !module.globals.iter().any(|n| has(n)) && fits_code(&module.code)
}

/// [`fits`] for code whose imports were not collected (a page's entry).
pub fn fits_code(code: &str) -> bool {
    why_not(code).is_none()
}

/// What code has that the compact runtime does not do.
pub fn why_not(code: &str) -> Option<String> {
    why_not_with(code, &|_| false)
}

/// [`why_not`] with other names of the runtime that it gets by with.
pub fn why_not_with(code: &str, more: &dyn Fn(&str) -> bool) -> Option<String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
    if ret.diagnostics.has_errors() {
        return Some("it does not parse".into());
    }
    let mut v = Fits {
        locals: runtime_names(&ret.program),
        why: None,
        calls: FxHashMap::default(),
        mentions: FxHashMap::default(),
    };
    v.visit_program(&ret.program);
    // An import nothing uses is not bundled.
    let lacks = |(local, n): &(&String, &String)| {
        v.mentions.contains_key(*local) && !exports().contains_key(*n) && !more(n)
    };
    // Calls are read; any other use of these is not.
    let passed = |(local, n): &(&String, &String)| {
        matches!(n.as_str(), "h" | "field" | "createSignal")
            && v.calls.get(*local) != v.mentions.get(*local)
    };
    let name = v.locals.iter().filter(lacks).map(|(_, n)| n).min().cloned();
    name.or_else(|| v.why.clone()).or_else(|| {
        let n = v.locals.iter().find(passed)?.1;
        Some(format!("{n} as a value"))
    })
}

/// What a module imports from the runtime and the helpers, by local name.
pub(super) fn runtime_names(program: &Program<'_>) -> FxHashMap<String, String> {
    let mut out = FxHashMap::default();
    for s in &program.body {
        let Statement::ImportDeclaration(d) = s else {
            continue;
        };
        let source = d.source.value.as_str().unwrap_or_default();
        // What other API modules give is not here ("react" as a value).
        let ours = matches!(
            source,
            RUNTIME_SPECIFIER | CLIENT_SPECIFIER | "@krate/runtime"
        );
        if !ours && !is_runtime_api_source(source) {
            continue;
        }
        for spec in d.specifiers.iter().flatten() {
            let imported = match spec {
                ImportDeclarationSpecifier::ImportSpecifier(s) if ours => {
                    s.imported.name().to_string()
                }
                _ => "*".to_owned(),
            };
            out.insert(spec.local().name.to_string(), imported);
        }
    }
    out
}

struct Fits {
    locals: FxHashMap<String, String>,
    why: Option<String>,
    calls: FxHashMap<String, u32>,
    mentions: FxHashMap<String, u32>,
}

impl<'a> Visit<'a> for Fits {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.locals.contains_key(id.name.as_str()) {
            *self.mentions.entry(id.name.to_string()).or_default() += 1;
        }
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Expression::Identifier(id) = c.callee.without_parentheses()
            && let Some(name) = self.locals.get(id.name.as_str())
        {
            *self.calls.entry(id.name.to_string()).or_default() += 1;
            let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
            let read = match name.as_str() {
                // A custom element sets properties.
                "h" | "field" | "moduleElement" => {
                    matches!(arg(0).map(Expression::without_parentheses),
                        Some(Expression::StringLiteral(s)) if !s.value.as_str().unwrap_or("-").contains('-'))
                        && !c.arguments.iter().take(2).any(Argument::is_spread)
                }
                "createSignal" => match c.arguments.get(1) {
                    None => !c.arguments.first().is_some_and(Argument::is_spread),
                    Some(Argument::Identifier(o)) => self
                        .locals
                        .get(o.name.as_str())
                        .is_some_and(|n| n == "krateHookState"),
                    Some(Argument::ObjectExpression(o)) => o.properties.iter().all(|p| {
                        matches!(p, ObjectPropertyKind::ObjectProperty(p)
                            if p.key.is_specific_static_name("persist"))
                    }),
                    Some(_) => false,
                },
                _ => true,
            };
            if !read {
                self.why.get_or_insert_with(|| match arg(0) {
                    Some(Expression::StringLiteral(s)) => {
                        format!("the props of a <{}>", s.value.as_str().unwrap_or_default())
                    }
                    _ => format!("the arguments of {name}"),
                });
            }
        }
        walk::walk_call_expression(self, c);
    }
}

/// Client code without the imports from the runtime that it does not use: each
/// keeps the runtime in the scripts of a page. None when it has none.
pub fn without_unused(code: &str) -> Option<String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
    if ret.diagnostics.has_errors() {
        return None;
    }
    let used = used_names(&ret.program);
    let mut edits: Vec<(Span, String)> = Vec::new();
    for s in &ret.program.body {
        let Statement::ImportDeclaration(d) = s else {
            continue;
        };
        let source = d.source.value.as_str().unwrap_or_default();
        let Some(all) = &d.specifiers else {
            continue;
        };
        if !matches!(source, RUNTIME_SPECIFIER | CLIENT_SPECIFIER) {
            continue;
        }
        let kept: Vec<&str> = all
            .iter()
            .filter(|s| used.contains(s.local().name.as_str()))
            .map(|s| &code[s.span().start as usize..s.span().end as usize])
            .collect();
        let named = all
            .iter()
            .all(|s| matches!(s, ImportDeclarationSpecifier::ImportSpecifier(_)));
        if kept.is_empty() {
            edits.push((d.span, String::new()));
        } else if named && kept.len() < all.len() {
            let text = format!("import {{ {} }} from {source:?};", kept.join(", "));
            edits.push((d.span, text));
        }
    }
    let mut out = code.to_owned();
    for (span, text) in edits.iter().rev() {
        out.replace_range(span.start as usize..span.end as usize, text);
    }
    (!edits.is_empty()).then_some(out)
}

/// Client code without its `<Head>` elements: the build put what is in them
/// in the document, and in the browser they render nothing. None when it
/// has none.
pub fn without_heads(code: &str) -> Option<String> {
    struct Heads {
        el: String,
        head: String,
        found: Vec<Span>,
    }
    impl<'a> Visit<'a> for Heads {
        fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
            let named = |e: Option<&Expression<'a>>, name: &str| matches!(e, Some(Expression::Identifier(id)) if id.name == name);
            if named(Some(&c.callee), &self.el)
                && named(
                    c.arguments.first().and_then(Argument::as_expression),
                    &self.head,
                )
            {
                self.found.push(c.span);
                return;
            }
            walk::walk_call_expression(self, c);
        }
    }
    if !code.contains("Head") {
        return None;
    }
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
    if ret.diagnostics.has_errors() {
        return None;
    }
    let names = runtime_names(&ret.program);
    let local = |name: &str| {
        names
            .iter()
            .find(|(_, n)| *n == name)
            .map(|(l, _)| l.clone())
    };
    let mut v = Heads {
        el: local("el")?,
        head: local("Head")?,
        found: Vec::new(),
    };
    v.visit_program(&ret.program);
    let mut out = code.to_owned();
    for span in v.found.iter().rev() {
        out.replace_range(span.start as usize..span.end as usize, "null");
    }
    (!v.found.is_empty()).then_some(out)
}

/// Elements a root component can leave to the server's render. The others
/// have state of their own, are moved by the browser or the runtime (head
/// tags), or are repaired by the parser where they are.
const PLAIN_TAGS: &[&str] = &[
    "abbr",
    "address",
    "article",
    "aside",
    "b",
    "bdi",
    "bdo",
    "blockquote",
    "br",
    "cite",
    "code",
    "data",
    "dd",
    "del",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "main",
    "mark",
    "nav",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "samp",
    "section",
    "small",
    "span",
    "strong",
    "style",
    "sub",
    "sup",
    "time",
    "u",
    "ul",
    "var",
    "wbr",
    "a",
];

/// The elements of a picture.
const DRAWINGS: &[&str] = &[
    "svg", "g", "path", "circle", "ellipse", "line", "polygon", "polyline", "rect",
];

/// Content the parser closes an open element for: only phrasing may be in
/// a paragraph or heading.
const PHRASING: &[&str] = &[
    "abbr", "b", "bdi", "bdo", "br", "cite", "code", "data", "del", "dfn", "em", "i", "img", "ins",
    "kbd", "mark", "q", "s", "samp", "small", "span", "strong", "sub", "sup", "time", "u", "var",
    "wbr", "a",
];

/// Elements a skipped one may be directly in.
const PARENTS: &[&str] = &[
    "article",
    "aside",
    "blockquote",
    "dd",
    "div",
    "dl",
    "figcaption",
    "figure",
    "footer",
    "header",
    "li",
    "main",
    "nav",
    "ol",
    "section",
    "ul",
];

/// See [`settle`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settled {
    pub code: String,
    /// The texts and start tags (`<h1`) left out. A document that lacks one
    /// was not rendered by the server, and needs the code as it was.
    pub shown: BTreeSet<String>,
}

struct Settle<'s> {
    h: String,
    /// The local names of `el` and `Link`, for links.
    link: Option<(String, String)>,
    once: Option<String>,
    client: Option<String>,
    source: &'s str,
    edits: Vec<(Span, String)>,
    shown: BTreeSet<String>,
    /// Also those of a picture.
    drawings: bool,
}

/// The code of a page or layout that is only ever the root of a hydrated
/// document, with the elements that never change left to the server's
/// render. None when there are none, or it is not certain.
pub fn settle(code: &str) -> Option<Settled> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
    if ret.diagnostics.has_errors() {
        return None;
    }
    let names = runtime_names(&ret.program);
    let local = |name: &str| {
        names
            .iter()
            .find(|(_, n)| *n == name)
            .map(|(l, _)| l.clone())
    };
    let h = local("h")?;
    // One that suspends or recovers renders again without the server's nodes.
    let mut used = Fits {
        locals: names.clone(),
        why: None,
        calls: FxHashMap::default(),
        mentions: FxHashMap::default(),
    };
    used.visit_program(&ret.program);
    if used.mentions.keys().any(|l| {
        matches!(
            names[l].as_str(),
            "use" | "lazy" | "suspense" | "classInstance" | "hoist" | "portal" | "createResource"
        )
    }) {
        return None;
    }
    let root = root_function(&ret.program)?;
    // The markup of a component that is used again in its module can render
    // without the server's.
    if let Some(name) = &root.name {
        let mut uses = Uses {
            name,
            count: 0,
            named: 0,
            set: &names,
        };
        uses.visit_program(&ret.program);
        if uses.count != uses.named {
            return None;
        }
    }
    let out = markup(root.body, &names)?;
    let mut s = Settle {
        h,
        link: local("el").zip(local("Link")),
        once: local("once"),
        client: local("still"),
        source: code,
        edits: Vec::new(),
        shown: BTreeSet::new(),
        drawings: false,
    };
    match out {
        // A fragment.
        Expression::ArrayExpression(a) => {
            s.children(a.elements.iter().map(ArrayExpressionElement::as_expression));
        }
        e => s.element(e),
    }
    if s.edits.is_empty() {
        return None;
    }
    let mut text = String::with_capacity(code.len());
    if s.client.is_none() {
        text.push_str(&format!(
            "import {{ still as $$still }} from {CLIENT_SPECIFIER:?};\n"
        ));
    }
    let mut at = 0;
    for (span, with) in &s.edits {
        text.push_str(&code[at..span.start as usize]);
        text.push_str(with);
        at = span.end as usize;
    }
    text.push_str(&code[at..]);
    Some(Settled {
        code: text,
        shown: s.shown,
    })
}

/// Client code whose elements that never change are only made when the document
/// does not have them: each is `fixed(tag, count, () => h(...))`, with the
/// number of elements in it. None when there are none.
pub fn with_fixed(code: &str) -> Option<String> {
    struct Find<'s> {
        settle: Settle<'s>,
        names: &'s FxHashMap<String, String>,
    }
    impl<'a> Visit<'a> for Find<'_> {
        fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
            let name = match &c.callee {
                Expression::Identifier(f) => self.names.get(f.name.as_str()).map(String::as_str),
                _ => None,
            };
            // The children of elements: code may look into what others get.
            let first = match name {
                Some("h" | "field") => 2,
                Some("spreadEl") => 3,
                _ => return walk::walk_call_expression(self, c),
            };
            for (i, a) in c.arguments.iter().enumerate() {
                let Some(e) = a.as_expression() else {
                    self.visit_argument(a);
                    continue;
                };
                let mut shown = Vec::new();
                if i >= first
                    && let Some((tag, _)) = self.settle.call(e)
                    && self.settle.fixed(e, &[], &mut shown)
                {
                    let count = shown.iter().filter(|s| s.starts_with('<')).count();
                    // One or two are as soon bound as they are counted.
                    if count > 2 {
                        let at = e.span();
                        let text = &self.settle.source[at.start as usize..at.end as usize];
                        let with = format!("$$fixed({tag:?}, {}, () => {text})", count - 1);
                        self.settle.edits.push((at, with));
                    }
                    continue;
                }
                self.visit_expression(e);
            }
        }
    }
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
    if ret.diagnostics.has_errors() || code.contains("$$fixed") {
        return None;
    }
    let names = runtime_names(&ret.program);
    let local = |name: &str| {
        let mut all = names.iter();
        all.find(|(_, n)| *n == name).map(|(l, _)| l.clone())
    };
    let mut find = Find {
        settle: Settle {
            h: local("h")?,
            link: None,
            once: None,
            client: None,
            source: code,
            edits: Vec::new(),
            shown: BTreeSet::new(),
            drawings: true,
        },
        names: &names,
    };
    find.visit_program(&ret.program);
    if find.settle.edits.is_empty() {
        return None;
    }
    let mut out = code.to_owned();
    find.settle.edits.sort_by_key(|(span, _)| span.start);
    for (span, with) in find.settle.edits.iter().rev() {
        out.replace_range(span.start as usize..span.end as usize, with);
    }
    Some(format!(
        "import {{ fixed as $$fixed }} from {CLIENT_SPECIFIER:?};\n{out}"
    ))
}

/// What a root component returns, without the compiler's wrappers.
pub(super) fn markup<'p, 'a>(
    body: &'p FunctionBody<'a>,
    names: &FxHashMap<String, String>,
) -> Option<&'p Expression<'a>> {
    let calls = |c: &CallExpression<'a>, name: &str| matches!(&c.callee, Expression::Identifier(id) if names.get(id.name.as_str()).is_some_and(|n| n == name));
    let mut out = returned(body)?;
    // `return $untrack(() => { ...; return markup; })`
    if let Expression::CallExpression(c) = out
        && calls(c, "untrack")
        && let Some(Argument::ArrowFunctionExpression(f)) = c.arguments.first()
    {
        out = arrow_result(f)?;
    }
    if let Expression::CallExpression(c) = out
        && calls(c, "root")
    {
        out = c.arguments.first()?.as_expression()?;
    }
    Some(out)
}

/// Whether a layout always shows its children, once and in its own markup.
/// What another component or a condition is given can go and come back,
/// without the server's render of it.
pub fn shows_children(code: &str) -> bool {
    struct Children(u32);
    impl<'a> Visit<'a> for Children {
        fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
            self.0 += u32::from(m.property.name == "children");
            walk::walk_static_member_expression(self, m);
        }
    }
    fn placed<'a>(e: &Expression<'a>, names: &FxHashMap<String, String>) -> bool {
        match e.without_parentheses() {
            Expression::ArrayExpression(a) => a
                .elements
                .iter()
                .filter_map(ArrayExpressionElement::as_expression)
                .any(|e| placed(e, names)),
            Expression::CallExpression(c) => {
                let Expression::Identifier(id) = &c.callee else {
                    return false;
                };
                match names.get(id.name.as_str()).map(String::as_str) {
                    Some("h") => c
                        .arguments
                        .iter()
                        .skip(2)
                        .filter_map(Argument::as_expression)
                        .any(|e| placed(e, names)),
                    Some("dyn") => {
                        matches!(c.arguments.first(), Some(Argument::ArrowFunctionExpression(f))
                            if arrow_result(f).is_some_and(|e| placed(e, names)))
                    }
                    _ => false,
                }
            }
            Expression::StaticMemberExpression(m) => {
                m.property.name == "children" && matches!(m.object, Expression::Identifier(_))
            }
            _ => false,
        }
    }
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
    let names = runtime_names(&ret.program);
    let mut all = Children(0);
    all.visit_program(&ret.program);
    all.0 == 1
        && !ret.diagnostics.has_errors()
        && root_function(&ret.program)
            .and_then(|r| markup(r.body, &names))
            .is_some_and(|e| placed(e, &names))
}

struct Root<'p, 'a> {
    name: Option<String>,
    body: &'p FunctionBody<'a>,
}

fn root_function<'p, 'a>(program: &'p Program<'a>) -> Option<Root<'p, 'a>> {
    let mut wanted = None;
    for s in &program.body {
        match s {
            Statement::ExportDefaultDeclaration(d) => match &d.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) if !f.r#async => {
                    return Some(Root {
                        name: f.id.as_ref().map(|i| i.name.to_string()),
                        body: f.body.as_deref()?,
                    });
                }
                ExportDefaultDeclarationKind::Identifier(i) => wanted = Some(i.name.to_string()),
                _ => return None,
            },
            // `export { Page as default }`
            Statement::ExportNamedDeclaration(d) => {
                for s in &d.specifiers {
                    if s.exported.name() == "default" {
                        wanted = Some(s.local.name().to_string());
                    }
                }
            }
            _ => {}
        }
    }
    let wanted = wanted?;
    program.body.iter().find_map(|s| match s {
        Statement::FunctionDeclaration(f)
            if !f.r#async && f.id.as_ref().is_some_and(|i| i.name == wanted.as_str()) =>
        {
            Some(Root {
                name: Some(wanted.clone()),
                body: f.body.as_deref()?,
            })
        }
        _ => None,
    })
}

/// Counts what mentions the component, and the mentions that only name or
/// export it.
struct Uses<'n> {
    name: &'n str,
    count: u32,
    named: u32,
    set: &'n FxHashMap<String, String>,
}

impl<'a> Visit<'a> for Uses<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.count += u32::from(id.name == self.name);
    }
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Expression::Identifier(f) = &c.callee
            && self
                .set
                .get(f.name.as_str())
                .is_some_and(|n| n == "named" || n == "plain")
            && let Some(Argument::Identifier(id)) = c.arguments.first()
        {
            self.named += u32::from(id.name == self.name);
        }
        walk::walk_call_expression(self, c);
    }
    fn visit_export_default_declaration(&mut self, d: &ExportDefaultDeclaration<'a>) {
        if let ExportDefaultDeclarationKind::Identifier(id) = &d.declaration {
            self.named += u32::from(id.name == self.name);
        }
        walk::walk_export_default_declaration(self, d);
    }
    fn visit_export_named_declaration(&mut self, d: &ExportNamedDeclaration<'a>) {
        for s in &d.specifiers {
            if s.local.name() == self.name {
                // Exported under another name, others can render it.
                let own = u32::from(s.exported.name() == "default");
                self.named += own;
                self.count += 1;
            }
        }
    }
}

/// What a function returns, when that is its only `return`.
pub(super) fn returned<'p, 'a>(body: &'p FunctionBody<'a>) -> Option<&'p Expression<'a>> {
    struct Returns(u32);
    impl<'a> Visit<'a> for Returns {
        fn visit_return_statement(&mut self, _: &ReturnStatement<'a>) {
            self.0 += 1;
        }
        fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    }
    let mut r = Returns(0);
    r.visit_function_body(body);
    let Some(Statement::ReturnStatement(last)) = body.statements.last() else {
        return None;
    };
    (r.0 == 1)
        .then(|| last.argument.as_ref().map(Expression::without_parentheses))
        .flatten()
}

pub(super) fn arrow_result<'p, 'a>(
    f: &'p ArrowFunctionExpression<'a>,
) -> Option<&'p Expression<'a>> {
    match &f.body {
        ArrowFunctionBody::FunctionBody(b) => returned(b),
        b => b.as_expression().map(Expression::without_parentheses),
    }
}

impl Settle<'_> {
    /// The tag and arguments of an element of the root's own markup.
    fn call<'p, 'a>(&self, e: &'p Expression<'a>) -> Option<(String, &'p [Argument<'a>])> {
        let Expression::CallExpression(c) = e.without_parentheses() else {
            return None;
        };
        let Expression::Identifier(id) = &c.callee else {
            return None;
        };
        let Some(Argument::StringLiteral(tag)) = c.arguments.first() else {
            return None;
        };
        let tag = tag.value.as_str()?;
        (id.name == self.h.as_str() && !c.arguments.iter().any(Argument::is_spread))
            .then(|| (tag.to_owned(), &c.arguments[1..]))
    }

    fn element(&mut self, e: &Expression<'_>) {
        let Some((tag, args)) = self.call(e) else {
            return;
        };
        if !PARENTS.contains(&tag.as_str()) || args.len() < 2 {
            return;
        }
        self.children(args[1..].iter().map(Argument::as_expression));
    }

    fn children<'p, 'a: 'p>(&mut self, all: impl Iterator<Item = Option<&'p Expression<'a>>>) {
        let mut run: Option<(Span, u32)> = None;
        for child in all {
            // A spread: what comes after it is still in order.
            let Some(child) = child else {
                self.flush(run.take());
                continue;
            };
            let mut shown = Vec::new();
            if self.fixed(child, &[], &mut shown) {
                self.shown.extend(shown);
                run = Some(match run {
                    Some((span, n)) => (span.merge(child.span()), n + 1),
                    None => (child.span(), 1),
                });
                continue;
            }
            self.flush(run.take());
            self.element(child);
        }
        self.flush(run);
    }

    fn flush(&mut self, run: Option<(Span, u32)>) {
        let Some((span, n)) = run else { return };
        let name = self.client.as_deref().unwrap_or("$$still");
        let with = format!("{name}({n})");
        if with.len() < (span.end - span.start) as usize {
            debug_assert!(span.end as usize <= self.source.len());
            self.edits.push((span, with));
        }
    }

    /// Whether an element is made of literals only, and the parser leaves it
    /// where it is written.
    fn fixed(&self, e: &Expression<'_>, inside: &[String], shown: &mut Vec<String>) -> bool {
        if let Some((props, children)) = self.link(e) {
            // The server wrote its anchor, which the router finds there.
            let mut path = inside.to_vec();
            path.push("a".to_owned());
            shown.push("<a".to_owned());
            return !inside.iter().any(|p| p == "a")
                && props
                && match children {
                    None => true,
                    Some(Expression::ArrayExpression(a)) => a
                        .elements
                        .iter()
                        .all(|e| self.fixed_child(e.as_expression(), &path, shown)),
                    e => self.fixed_child(e, &path, shown),
                };
        }
        let Some((tag, args)) = self.call(e) else {
            return false;
        };
        let t = tag.as_str();
        let drawn = self.drawings && DRAWINGS.contains(&t);
        // They are only parsed as such in one.
        if drawn && t != "svg" && !inside.iter().any(|p| p == "svg") {
            return false;
        }
        let phrasing = drawn || PHRASING.contains(&t);
        if !(drawn || PLAIN_TAGS.contains(&t))
            || (t == "a" && inside.iter().any(|p| p == "a"))
            || (!phrasing
                && inside.iter().any(|p| {
                    p == "p"
                        || p == "a"
                        || PHRASING.contains(&p.as_str())
                        || p.starts_with('h') && p.len() == 2
                }))
            || (t == "li" && !matches!(inside.last().map(String::as_str), None | Some("ul" | "ol")))
            || (matches!(t, "dd" | "dt")
                && !matches!(inside.last().map(String::as_str), None | Some("dl" | "div")))
        {
            return false;
        }
        match args.first().map(Argument::to_expression) {
            None | Some(Expression::NullLiteral(_)) => {}
            Some(Expression::ObjectExpression(o)) => {
                let literal = o.properties.iter().all(|p| match p {
                    ObjectPropertyKind::ObjectProperty(p) => literal_prop(p),
                    _ => false,
                });
                // React moves a style with a key to the head.
                if !literal || (t == "style" && !o.properties.is_empty()) {
                    return false;
                }
            }
            _ => return false,
        }
        shown.push(format!("<{t}"));
        let style = t == "style";
        let mut path = inside.to_vec();
        path.push(tag);
        // Minified styles differ from what was written.
        let mut unread = Vec::new();
        let shown = if style { &mut unread } else { shown };
        args.iter()
            .skip(1)
            .all(|a| self.fixed_child(a.as_expression(), &path, shown))
    }

    fn fixed_child(
        &self,
        e: Option<&Expression<'_>>,
        inside: &[String],
        shown: &mut Vec<String>,
    ) -> bool {
        match e {
            Some(Expression::StringLiteral(s)) => {
                shown.extend(s.value.as_str().map(|t| t.trim().to_owned()));
                s.value.as_str().is_some()
            }
            Some(Expression::NumericLiteral(_)) => true,
            Some(e) => self.fixed(e, inside, shown),
            None => false,
        }
    }

    /// For a `<Link>`: whether its attributes are literals, and its children.
    fn link<'p, 'a>(&self, e: &'p Expression<'a>) -> Option<(bool, Option<&'p Expression<'a>>)> {
        let (el, link) = self.link.as_ref()?;
        let Expression::CallExpression(c) = e.without_parentheses() else {
            return None;
        };
        let named = |e: Option<&Expression<'a>>, name: &str| matches!(e, Some(Expression::Identifier(id)) if id.name == name);
        if !named(Some(&c.callee), el)
            || !named(c.arguments.first().and_then(Argument::as_expression), link)
        {
            return None;
        }
        let Some(Argument::ObjectExpression(o)) = c.arguments.get(1) else {
            return Some((false, None));
        };
        let mut children = None;
        let is_children = |k: &PropertyKey<'_>| {
            k.static_name()
                .is_some_and(|n| n.as_str() == Some("children"))
        };
        let literal = o.properties.iter().all(|p| {
            children = match p {
                ObjectPropertyKind::ObjectProperty(p) if is_children(&p.key) => Some(&p.value),
                ObjectPropertyKind::ObjectProperty(p) => return literal_prop(p),
                // `get children() { return $$once(this, "children", () => ...); }`
                ObjectPropertyKind::MethodProperty(p) if is_children(&p.key) => {
                    match p.value.body.as_deref().and_then(returned) {
                        Some(Expression::CallExpression(c))
                            if self
                                .once
                                .as_ref()
                                .is_some_and(|o| named(Some(&c.callee), o)) =>
                        {
                            match c.arguments.get(2) {
                                Some(Argument::ArrowFunctionExpression(f)) => arrow_result(f),
                                _ => None,
                            }
                        }
                        _ => None,
                    }
                }
                _ => None,
            };
            children.is_some()
        });
        Some((literal, children))
    }
}

fn literal_prop(p: &ObjectProperty<'_>) -> bool {
    matches!(
        p.value,
        Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
    ) && p
        .key
        .static_name()
        .as_ref()
        .and_then(|n| n.as_str())
        .is_some_and(|n| !n.starts_with("on") && !n.eq_ignore_ascii_case("autofocus"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compiled(src: &str) -> ClientModule {
        super::super::compile_module("a.tsx", src).expect("compile")
    }

    #[test]
    fn code_fits_when_the_compact_runtime_has_all_it_uses() {
        for src in [
            "import { createSignal } from '@krate/runtime';
            export default function A() { const [q, set] = createSignal(''); return <ul onClick={() => set('a')}>{['a'].filter((x) => x.includes(q())).map((x) => <li key={x}>{x}</li>)}</ul>; }",
            "import { useState } from 'react';
            export default function A() { const [q, set] = useState(''); return <p class={q ? 'a' : 'b'}><input value={q} onChange={(e) => set(e.target.value)} />{q && <b>{q}</b>}</p>; }",
            "import { useState, useEffect } from 'react';
            export default function A() { const [q, set] = useState(''); useEffect(() => set('a')); return <p>{q}</p>; }",
            "import { createSignal } from '@krate/runtime';
            export default function A() { const [q, set] = createSignal('', { persist: 'q' }); return <p onClick={() => set('a')}>{q()}</p>; }",
            "export default function A(p: any) { return <p {...p} onClick={p.go} />; }",
        ] {
            let m = compiled(src);
            assert!(fits(&m), "{:?} {:?}\n{}", m.runtime, m.client, m.code);
        }
        for src in [
            // No other options, unknown signals, class components or custom
            // elements.
            "import { createSignal } from '@krate/runtime';
            export default function A() { const [q, set] = createSignal('', { equals: false }); return <p onClick={() => set('a')}>{q()}</p>; }",
            "import { Component } from 'react';
            export default class A extends Component { render() { return <p>a</p>; } }",
            "import { createSignal } from '@krate/runtime';
            const make = createSignal; export default function A() { const [q, set] = make('', { persist: 'q' }); return <p onClick={() => set('a')}>{q()}</p>; }",

            "import { useState } from 'react';
            export default function A() { const [q, set] = useState(''); return <x-a title={q} onClick={() => set('a')} />; }",
        ] {
            let m = compiled(src);
            assert!(!fits(&m), "{}", m.code);
        }
    }

    #[test]
    fn a_page_loads_the_parts_it_uses() {
        let m = compiled(
            "import { createSignal } from '@krate/runtime';
            import { createContext, useContext, useState } from 'react';
            const C = createContext(1);
            export default function A() { const [q] = createSignal('', { persist: 'q' }); const [n, set] = useState(0); return <p onClick={() => set(n + 1)}>{q()}{useContext(C)}{n}</p>; }",
        );
        let code = with_compact(&m.code, &|_| None);
        for part in ["-context", "-persist", ""] {
            assert!(
                code.contains(&format!("from \"krate:compact{part}\"")),
                "{code}"
            );
        }
        for part in ["-spread", "-actions", "-portal"] {
            assert!(!code.contains(part), "{code}");
        }
        for (name, module) in compact_modules("/dist", &|f| format!("copy/{f}")) {
            assert!(!module.contains("krate:dist"), "{name}");
        }
        // The switches a build turns off are there.
        for part in ["STYLES", "EFFECTS", "FIELDS", "REFS", "URLS", "LINKS"] {
            assert!(!without(COMPACT, part).contains(part), "{part}");
            assert!(COMPACT.contains(&format!("const {part} = true;")), "{part}");
        }
    }

    #[test]
    fn an_element_that_never_changes_is_made_when_it_is_not_there() {
        let m = compiled(
            "import { useState } from 'react';
            export default function A() { const [n, set] = useState(0); return <p onClick={() => set(n + 1)}><b><i>a</i><u>b</u></b><em>c</em>{n}</p>; }",
        );
        let code = with_fixed(&m.code).expect("one");
        assert_eq!(code.matches("$$fixed(\"b\", 2, () =>").count(), 1, "{code}");
        assert_eq!(code.matches("$$fixed(").count(), 1, "{code}");
        assert!(with_fixed(&code).is_none());
    }

    #[test]
    fn what_never_changes_is_left_to_the_server() {
        let page = |jsx: &str| {
            let src = format!(
                "import {{ useState }} from 'react';
                function C() {{ const [n, set] = useState(0); return <button onClick={{() => set(n + 1)}}>{{n}}</button>; }}
                export default function A() {{ return {jsx}; }}"
            );
            settle(&compiled(&src).code).map_or_else(String::new, |s| s.code)
        };
        let out = page(
            "<main><h1>One</h1><p class=\"a\">Two <b>three</b></p><C /><footer>Four</footer></main>",
        );
        assert!(
            out.contains("$$still(2)") && out.contains("$$still(1)"),
            "{out}"
        );
        assert!(
            !out.contains("One") && !out.contains("three") && !out.contains("Four"),
            "{out}"
        );
        // Inside an element that stays, too.
        let out = page("<main><section><h2>In</h2><C /></section></main>");
        assert!(out.contains("$h(\"section\", null, $$still(1)"), "{out}");
        // Not what the parser moves, has state or is under a component.
        for jsx in [
            "<main><p>One<div>Two</div></p><C /></main>",
            "<main><input name=\"a\" /><C /></main>",
            "<table><tr><td>One</td></tr></table>",
            "<main><a href=\"/\">One <a href=\"/b\">Two</a></a><C /></main>",
            "<main onClick={() => alert(1)}><p onClick={() => alert(2)}>One</p></main>",
        ] {
            assert_eq!(page(jsx), "", "{jsx}");
        }
    }

    #[test]
    fn links_that_never_change_are_anchors_of_the_document() {
        let nav = |link: &str| {
            let src = format!(
                "import {{ Link }} from '@krate/runtime';
                export default function L({{ children, to }}: any) {{ return <><nav>{link}</nav>{{children}}</>; }}"
            );
            settle(&compiled(&src).code)
        };
        let out = nav("<Link href=\"/\">Home</Link><Link href=\"/b/\" replace scroll={false}>B <b>c</b></Link>")
            .expect("links");
        assert!(
            out.code.contains("[$$still(1)") && fits_code(&out.code),
            "{}",
            out.code
        );
        for link in [
            "<Link href={to}>Home</Link>",
            "<Link href=\"/\" onClick={to}>Home</Link>",
            "<Link href=\"/\">{to}</Link>",
            "<Link href=\"/\"><Link href=\"/b/\">Home</Link></Link>",
        ] {
            let code = nav(link).map(|s| s.code).unwrap_or_default();
            assert!(!code.contains("$$still"), "{link}: {code}");
        }
    }

    #[test]
    fn a_layout_shows_its_children_or_may_not() {
        let shows = |jsx: &str| {
            let src = format!(
                "import {{ useState }} from 'react';
                import {{ Box }} from './box';
                export default function L({{ children }}: any) {{ const [on, set] = useState(true); return {jsx}; }}"
            );
            shows_children(&compiled(&src).code)
        };
        assert!(shows(
            "<><header onClick={() => set(!on)}>One</header>{children}</>"
        ));
        assert!(shows("<div><main>{children}</main></div>"));
        for jsx in [
            "<div onClick={() => set(!on)}>{on && children}</div>",
            "<div onClick={() => set(!on)}>{on ? children : <p>Off</p>}</div>",
            "<div onClick={() => set(!on)} key={String(on)}>{children}</div>",
            "<Box>{children}</Box>",
            "<div>{children}{on && children}</div>",
            "<div>One</div>",
        ] {
            assert!(!shows(jsx), "{jsx}");
        }
    }

    #[test]
    fn heads_are_left_out_of_client_code() {
        let m = compiled(
            "import { Head } from '@krate/runtime';
            export default function Layout({ children }: any) { return <><Head><link rel=\"icon\" href=\"/i.svg\" /></Head><h1>One</h1>{children}</>; }",
        );
        let code = without_heads(&m.code).expect("a head");
        assert!(!code.contains("i.svg"), "{code}");
        assert!(fits_code(&code), "{code}");
        let settled = settle(&code).expect("a heading");
        assert!(settled.code.contains("$$still(1)"), "{}", settled.code);
        // Another component of that name.
        let own = compiled(
            "import { Head } from './head'; export default function A() { return <Head><b>One</b></Head>; }",
        );
        assert_eq!(without_heads(&own.code), None);
    }

    #[test]
    fn a_page_rendered_elsewhere_keeps_its_markup() {
        let again = "export default function A(p: any) { return <main onClick={p.go}><h1>One</h1>{p.n ? <A n={p.n - 1} /> : null}</main>; }";
        assert_eq!(settle(&compiled(again).code), None);
        let two = "export default function A(p: any) { if (p.a) return <p>One</p>; return <main onClick={p.go}><h1>One</h1></main>; }";
        assert_eq!(settle(&compiled(two).code), None);
    }
}
