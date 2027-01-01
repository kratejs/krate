//! Components as code that works on the document itself.
//!
//! [`Direct::module`] takes a compiled client module and writes its markup as
//! calls that walk the nodes the server sent and bind what changes
//! (direct.js), in place of descriptions a runtime reads. What never changes
//! gives no code. HTML is only written for markup that can be made later:
//! the branches of a condition and the rows of a list.
//!
//! It gives up, with a reason, on anything it does not know to do exactly as
//! the runtime does; the page then gets the runtime.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use rustc_hash::FxHashMap;

use super::compact::{arrow_result, returned, runtime_names};
use super::{CLIENT_SPECIFIER, RUNTIME_SPECIFIER};

/// The helpers the code calls.
pub const DIRECT: &str = include_str!("direct.js");
/// The specifier of [`DIRECT`].
pub const DIRECT_SPECIFIER: &str = "krate:direct";

/// The entry of a page that has only direct modules, from that of one that
/// hydrates with the runtime.
pub fn entry(source: &str) -> String {
    source
        .replace(
            &format!("\"{CLIENT_SPECIFIER}\""),
            &format!("\"{DIRECT_SPECIFIER}\""),
        )
        .replace(
            &format!("'{CLIENT_SPECIFIER}'"),
            &format!("'{DIRECT_SPECIFIER}'"),
        )
        .replace(
            &format!("\"{RUNTIME_SPECIFIER}\""),
            &format!("\"{DIRECT_SPECIFIER}\""),
        )
        .replace(
            &format!("'{RUNTIME_SPECIFIER}'"),
            &format!("'{DIRECT_SPECIFIER}'"),
        )
}

type Fail<T> = Result<T, String>;

fn no<T>(why: impl Into<String>) -> Fail<T> {
    Err(why.into())
}

/// What a module's markup needs to know of a component it renders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Component {
    /// Its HTML without what changes.
    html: String,
    /// It is one element.
    single: bool,
    /// It takes data from the server's render, and cannot be made without.
    reads: bool,
}

/// A module written by [`Direct::module`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirectModule {
    pub code: String,
    /// The components it exports, by exported name.
    pub exports: BTreeMap<String, Component>,
    /// The state of the module itself would be another one in a copy of it.
    pub stateful: bool,
    /// The markup it takes data from: the document has to have all of it.
    pub reads: Vec<String>,
    /// An element with a handler has others in it, or may have.
    nested: bool,
    /// The values in its constant arrays.
    data: usize,
}

/// The helpers for the direct modules of a site, without what they do not
/// use.
pub fn helpers<'m>(modules: impl IntoIterator<Item = &'m DirectModule>) -> String {
    let all: Vec<&DirectModule> = modules.into_iter().collect();
    let calls = |name: &str| {
        let call = format!("k${name}(");
        all.iter()
            .map(|m| m.code.matches(&call).count())
            .sum::<usize>()
    };
    let effects = calls("effects") > 0;
    // What a change looks at stays little: no rows of their own, few bindings
    // and short arrays. And nothing has an end of its own.
    let bindings = [
        "text", "only", "attr", "words", "url", "cls", "style", "value", "checked", "region",
        "sift", "pick",
    ];
    let track = effects
        || ["list", "ref", "onMount", "onCleanup", "callback"]
            .iter()
            .any(|n| calls(n) > 0)
        || bindings.iter().map(|n| calls(n)).sum::<usize>() > 60
        || all.iter().map(|m| m.data).sum::<usize>() > 1000;
    let mut out = DIRECT.to_owned();
    for (part, used) in [
        ("EFFECTS", effects),
        ("TRACK", track),
        // An effect can add listeners, which run before React's.
        ("NESTED", effects || all.iter().any(|m| m.nested)),
    ] {
        if !used {
            out = super::compact::without(&out, part);
        }
    }
    out
}

/// Gives the components of other modules.
trait Modules {
    /// The id to import what `specifier` names from, and its components.
    fn import(&self, specifier: &str) -> Fail<(String, BTreeMap<String, Component>)>;
    /// Its exports that differ between the server and the browser.
    fn unstable(&self, specifier: &str) -> BTreeSet<String>;
    /// Whether that is a module that uses the runtime.
    fn direct(&self, specifier: &str) -> Fail<bool>;
}

/// The modules of a page, as the build has them.
pub trait Sources {
    /// The module that `specifier` in `importer` names.
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String>;
    /// The compiled code of a module. None for one that is bundled as it is,
    /// when that does not use the runtime.
    fn code(&self, path: &str) -> Result<Option<&str>, String>;
    /// Whether what a module exports gives the same in the server's render and
    /// the browser's, whatever it reads.
    fn stable(&self, _path: &str) -> bool {
        false
    }
    /// Whether a module may take data from the document in place of its own.
    fn reads(&self, _path: &str) -> bool {
        false
    }
    /// The specifier for a module: `direct` when it is one of those written.
    fn specifier(&self, written: &str, path: &str, direct: bool) -> String;
}

/// The modules that `entries` reach as direct code, by path. The ones that
/// stay as they are are not among them. An error is the reason why not.
pub fn modules<'e>(
    entries: impl IntoIterator<Item = &'e str>,
    sources: &dyn Sources,
) -> Result<BTreeMap<String, DirectModule>, String> {
    let site = Site {
        sources,
        done: RefCell::default(),
        open: RefCell::default(),
    };
    for path in entries {
        site.module(path)?;
    }
    let done = site.done.into_inner();
    Ok(done
        .into_iter()
        .filter_map(|(k, m)| Some((k, m?)))
        .collect())
}

struct Site<'s> {
    sources: &'s dyn Sources,
    done: RefCell<BTreeMap<String, Option<DirectModule>>>,
    open: RefCell<Vec<String>>,
}

impl Site<'_> {
    fn module(&self, path: &str) -> Fail<bool> {
        if let Some(m) = self.done.borrow().get(path) {
            return Ok(m.is_some());
        }
        if self.open.borrow().iter().any(|p| p == path) {
            return no(format!("{path} imports itself"));
        }
        self.open.borrow_mut().push(path.to_owned());
        let at = At { site: self, path };
        let m = match self.sources.code(path)? {
            Some(code) => Direct {
                modules: &at,
                reads: self.sources.reads(path),
            }
            .module(code)
            .map_err(|e| format!("{path}: {e}"))?,
            None => None,
        };
        self.open.borrow_mut().pop();
        let direct = m.is_some();
        self.done.borrow_mut().insert(path.to_owned(), m);
        Ok(direct)
    }
}

/// The imports of one module.
struct At<'s> {
    site: &'s Site<'s>,
    path: &'s str,
}

impl Modules for At<'_> {
    fn unstable(&self, specifier: &str) -> BTreeSet<String> {
        unstable_in(self.site.sources, self.path, specifier, 0)
    }
    fn direct(&self, specifier: &str) -> Fail<bool> {
        match self.site.sources.resolve(self.path, specifier) {
            Some(path) => self.site.module(&path),
            None => no(format!("{specifier} is not found")),
        }
    }
    fn import(&self, specifier: &str) -> Fail<(String, BTreeMap<String, Component>)> {
        let Some(path) = self.site.sources.resolve(self.path, specifier) else {
            return no(format!("{specifier} is not found"));
        };
        let direct = self.site.module(&path)?;
        let components = match self.site.done.borrow().get(&path) {
            Some(Some(m)) => m.exports.clone(),
            _ => BTreeMap::new(),
        };
        Ok((
            self.site.sources.specifier(specifier, &path, direct),
            components,
        ))
    }
}

/// Names of the runtime that direct.js has under another name, and that are
/// used as values or calls without markup.
const SAME: &[(&str, &str)] = &[
    ("untrack", "untrack"),
    ("krateDerived", "derived"),
    ("createMemo", "derived"),
    ("createMemoDeps", "memo"),
    ("createReducer", "reducer"),
    ("krateDepsOf", "propsOf"),
    ("krateHook", "hook"),
    ("init", "init"),
    ("dflt", "dflt"),
    ("once", "once"),
    ("useRef", "box"),
    ("dispatch", "late"),
    ("callbackDeps", "callback"),
    ("createEffectDeps", "effects"),
    ("guard", "same"),
    ("layoutEffect", "same"),
    ("onMount", "onMount"),
    ("onCleanup", "onCleanup"),
];

/// Members of React's events that the browser's own do not have.
const EVENT_MEMBERS: &[&str] = &[
    "nativeEvent",
    "isDefaultPrevented",
    "isPropagationStopped",
    "isPersistent",
    "persist",
];

/// Events that are listened to on the root, by React's name.
const ROOT_EVENTS: &[&str] = &[
    "click",
    "doubleclick",
    "input",
    "submit",
    "reset",
    "focus",
    "blur",
    "keydown",
    "keyup",
    "keypress",
    "mousedown",
    "mouseup",
    "mousemove",
    "mouseover",
    "mouseout",
    "contextmenu",
    "pointerdown",
    "pointerup",
    "pointermove",
    "pointerover",
    "pointerout",
    "pointercancel",
    "touchstart",
    "touchend",
    "touchmove",
    "touchcancel",
    "wheel",
    "copy",
    "cut",
    "paste",
    "dragstart",
    "dragend",
    "drop",
    "dragover",
];

/// Those whose updates can wait for the next task.
const LATER_EVENTS: &[&str] = &[
    "mousemove",
    "mouseover",
    "mouseout",
    "pointermove",
    "pointerover",
    "pointerout",
    "touchmove",
    "wheel",
    "dragover",
];

/// What differs between the server and the browser, so that a render can
/// show something else than the HTML has.
const UNSTABLE: &[&str] = &[
    "window",
    "document",
    "navigator",
    "location",
    "localStorage",
    "sessionStorage",
    "history",
    "globalThis",
    "self",
    "Date",
    "Intl",
    "crypto",
    "performance",
    "matchMedia",
    "innerWidth",
];

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// Elements with rules of their own that are not written here.
const SPECIAL: &[&str] = &[
    "textarea", "select", "option", "optgroup", "noscript", "script", "template", "iframe", "html",
    "head", "body", "title", "meta", "link", "base", "math", "slot", "video", "audio", "object",
    "pre", "listing", "dialog",
];

const PHRASING: &[&str] = &[
    "a", "abbr", "b", "bdi", "bdo", "br", "button", "cite", "code", "data", "del", "dfn", "em",
    "i", "img", "input", "ins", "kbd", "label", "mark", "meter", "output", "progress", "q", "s",
    "samp", "small", "span", "strong", "sub", "sup", "svg", "time", "u", "var", "wbr",
];

/// The JavaScript of a string.
fn js(s: &str) -> String {
    serde_json::to_string(s)
        .unwrap_or_default()
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn is_call<'p, 'a>(e: &'p Expression<'a>) -> Option<(&'p str, &'p CallExpression<'a>)> {
    match e.without_parentheses() {
        Expression::CallExpression(c) => match &c.callee {
            Expression::Identifier(id) => Some((id.name.as_str(), c)),
            _ => None,
        },
        _ => None,
    }
}

/// The names of helpers that give markup.
const MARKUP: &[&str] = &[
    "h", "el", "field", "dyn", "cond", "and", "or", "nullish", "list", "still", "root",
];

/// What a walk over one module collects first.
#[derive(Default)]
struct Scan {
    names: FxHashMap<String, String>,
    /// What `el` renders.
    rendered: BTreeSet<String>,
    members: BTreeSet<String>,
    refs: BTreeSet<String>,
    mentions: FxHashMap<String, u32>,
    allowed: FxHashMap<String, u32>,
}

impl<'a> Visit<'a> for Scan {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        *self.mentions.entry(id.name.to_string()).or_default() += 1;
    }
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        self.members.insert(m.property.name.to_string());
        walk::walk_static_member_expression(self, m);
    }
    fn visit_binding_property(&mut self, p: &BindingProperty<'a>) {
        if let Some(n) = p
            .key
            .static_name()
            .and_then(|n| n.as_str().map(str::to_owned))
        {
            self.members.insert(n);
        }
        walk::walk_binding_property(self, p);
    }
    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(id), Some(e)) = (&d.id, &d.init)
            && (is_call(e).is_some_and(|(n, _)| self.names.get(n).is_some_and(|n| n == "useRef"))
                // What useRef() compiles to.
                || matches!(e, Expression::ObjectExpression(o) if matches!(&o.properties[..],
                    [ObjectPropertyKind::ObjectProperty(p)] if p.key.is_specific_static_name("current"))))
        {
            self.refs.insert(id.name.to_string());
        }
        walk::walk_variable_declarator(self, d);
    }
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Expression::Identifier(f) = &c.callee
            && let Some(name) = self.names.get(f.name.as_str())
            && matches!(name.as_str(), "el" | "named")
            && let Some(Argument::Identifier(id)) = c.arguments.first()
        {
            if name == "el" {
                self.rendered.insert(id.name.to_string());
            }
            *self.allowed.entry(id.name.to_string()).or_default() += 1;
        }
        walk::walk_call_expression(self, c);
    }
}

/// The function of a component: its name here, parameters and body.
struct Function<'p, 'a> {
    body: Option<&'p FunctionBody<'a>>,
    /// An arrow function with an expression.
    value: Option<&'p Expression<'a>>,
}

/// Writes modules as direct code.
struct Direct<'m> {
    modules: &'m dyn Modules,
    reads: bool,
}

/// An item of a constant array: a string, or an object of strings and
/// numbers (`true`).
#[derive(Clone, Debug, PartialEq)]
enum Item {
    Text(String),
    Fields(Vec<(String, String, bool)>),
}

/// Where a row shows a part of its item.
#[derive(Clone, Debug)]
struct Spot {
    /// The offset of the text in the row's HTML.
    html: usize,
    /// The places of its element among the elements of each parent.
    path: Vec<u32>,
    /// The field of an object.
    field: Option<String>,
}

struct Gen<'s> {
    src: &'s str,
    names: &'s FxHashMap<String, String>,
    scan: &'s Scan,
    /// The components this module renders, by local name.
    known: RefCell<BTreeMap<String, Component>>,
    /// Constant arrays of plain values.
    constants: &'s BTreeSet<String>,
    used: BTreeSet<&'static str>,
    count: u32,
    /// Writes rows that cannot change.
    fixed: bool,
    /// Writes markup that can be made without the server's.
    made: u32,
    /// The constant arrays that are only used once, when rows may be read.
    items: BTreeMap<String, Vec<Item>>,
    /// Those that are read from the document.
    dropped: BTreeSet<String>,
    reads: Vec<String>,
    /// For a row: the place of the next element, and the texts.
    place: Vec<u32>,
    spots: Option<Vec<Spot>>,
    handlers: u32,
    opaque: u32,
    nested: bool,
}

/// Markup in the order it is in.
enum Child<'p, 'a> {
    Literal(String),
    /// Text, or a getter of it.
    Text(&'p Expression<'a>),
    /// A getter, which is made once.
    Getter(&'p Expression<'a>),
    Element(&'p CallExpression<'a>, String),
    Component(&'p CallExpression<'a>),
    Region(&'p CallExpression<'a>),
    List(&'p CallExpression<'a>),
    Still(u32),
}

/// The elements around.
type Path = Vec<String>;

/// Code under way for the nodes of one cursor.
struct Level {
    cursor: String,
    /// Elements passed without code.
    passed: u32,
    /// Text passed without code since.
    literal: String,
    /// The cursor goes on after this markup.
    shared: bool,
}

/// Whether a value is text: all but `children` is, in a module without
/// markup as a value.
fn is_text(c: &Child<'_, '_>) -> bool {
    struct Children(bool);
    impl<'a> Visit<'a> for Children {
        fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
            self.0 |= m.property.name == "children";
            walk::walk_static_member_expression(self, m);
        }
        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
            self.0 |= id.name.contains("children");
        }
    }
    match c {
        Child::Literal(_) => true,
        Child::Text(e) | Child::Getter(e) => {
            let mut c = Children(false);
            c.visit_expression(e);
            !c.0
        }
        _ => false,
    }
}

/// An edit: what is at a span becomes this.
type Edits = Vec<(Span, String)>;

fn apply(src: &str, span: Span, mut edits: Edits) -> String {
    edits.sort_by_key(|(s, _)| (s.start, std::cmp::Reverse(s.end)));
    let mut out = String::new();
    let mut at = span.start;
    for (s, with) in edits {
        if s.start < at {
            continue;
        }
        out.push_str(&src[at as usize..s.start as usize]);
        out.push_str(&with);
        at = s.end;
    }
    out.push_str(&src[at as usize..span.end as usize]);
    out
}

/// Finds the outermost markup and the calls that change in an expression.
struct Rewrite<'g, 's> {
    g: &'g mut Gen<'s>,
    edits: Edits,
    failed: Option<String>,
}

impl<'a> Visit<'a> for Rewrite<'_, '_> {
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if self.failed.is_some() {
            return;
        }
        if let Expression::Identifier(id) = &c.callee
            && let Some(name) = self.g.names.get(id.name.as_str())
        {
            if MARKUP.contains(&name.as_str()) {
                match self.g.value(c) {
                    Ok(code) => self.edits.push((c.span, code)),
                    Err(e) => self.failed = Some(e),
                }
                return;
            }
            if name == "createSignal" {
                let hook = match c.arguments.get(1) {
                    None => false,
                    Some(Argument::Identifier(o))
                        if self
                            .g
                            .names
                            .get(o.name.as_str())
                            .is_some_and(|n| n == "krateHookState") =>
                    {
                        true
                    }
                    _ => {
                        self.failed = Some("a signal with options".into());
                        return;
                    }
                };
                let arg = match c.arguments.first().map(Argument::as_expression) {
                    None => String::new(),
                    Some(Some(e)) => match self.g.code(e) {
                        Ok(s) => s,
                        Err(e) => {
                            self.failed = Some(e);
                            return;
                        }
                    },
                    Some(None) => {
                        self.failed = Some("a spread".into());
                        return;
                    }
                };
                let f = self.g.use_(if hook { "state" } else { "signal" });
                self.edits.push((c.span, format!("{f}({arg})")));
                return;
            }
        }
        walk::walk_call_expression(self, c);
    }
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if let Some(name) = self.g.names.get(id.name.as_str()) {
            // The last argument of a reducer.
            if name == "krateHookState" {
                self.edits.push((id.span, "undefined".into()));
                return;
            }
            match SAME.iter().find(|(n, _)| n == name) {
                Some((_, to)) => {
                    let to = self.g.use_(to);
                    self.edits.push((id.span, to));
                }
                None => self.failed = Some(format!("{name} is not written directly")),
            }
        }
    }
    // `{ h }` would change its key.
    fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
        if p.shorthand
            && let Expression::Identifier(id) = &p.value
            && self.g.names.contains_key(id.name.as_str())
        {
            self.failed = Some("a helper as a value".into());
            return;
        }
        walk::walk_object_property(self, p);
    }
}

impl<'s> Gen<'s> {
    fn use_(&mut self, name: &'static str) -> String {
        self.used.insert(name);
        format!("k${name}")
    }

    fn fresh(&mut self, of: &str) -> String {
        self.count += 1;
        format!("{of}${}", self.count)
    }

    fn text(&self, span: Span) -> &'s str {
        &self.src[span.start as usize..span.end as usize]
    }

    /// The code of an expression, its markup written as parts.
    fn code(&mut self, e: &Expression<'_>) -> Fail<String> {
        let span = e.span();
        let mut r = Rewrite {
            g: self,
            edits: Vec::new(),
            failed: None,
        };
        r.visit_expression(e);
        let (edits, failed) = (r.edits, r.failed);
        match failed {
            Some(e) => Err(e),
            None => Ok(apply(self.src, span, edits)),
        }
    }

    fn statement(&mut self, s: &Statement<'_>) -> Fail<String> {
        let span = s.span();
        let mut r = Rewrite {
            g: self,
            edits: Vec::new(),
            failed: None,
        };
        r.visit_statement(s);
        let (edits, failed) = (r.edits, r.failed);
        match failed {
            Some(e) => Err(e),
            None => Ok(apply(self.src, span, edits)),
        }
    }

    fn name_of(&self, e: &Expression<'_>) -> Option<&'s str> {
        let (local, _) = is_call(e)?;
        self.names.get(local).map(String::as_str)
    }

    /// A call of a function without parameters: its value.
    fn value_of(&mut self, e: &Expression<'_>) -> Fail<String> {
        if let Expression::ArrowFunctionExpression(f) = e.without_parentheses()
            && !f.r#async
            && f.params.items.is_empty()
            && let Some(v) = f.body.as_expression()
        {
            let code = self.code(v)?;
            return Ok(format!("({code})"));
        }
        Ok(format!("({})()", self.code(e)?))
    }

    /// A getter. What is not written as one is a value, or a getter that is
    /// made once: the helpers take both.
    fn getter(&mut self, e: &Expression<'_>, out: &mut String) -> Fail<String> {
        match e.without_parentheses() {
            Expression::ArrowFunctionExpression(_) => self.code(e),
            _ => Ok(format!("() => {}", self.hoisted(e, out)?)),
        }
    }

    fn hoisted(&mut self, e: &Expression<'_>, out: &mut String) -> Fail<String> {
        let code = self.code(e)?;
        let v = self.fresh("v");
        out.push_str(&format!("const {v} = {code};\n"));
        Ok(v)
    }

    /// Markup as a value: a part.
    fn value(&mut self, c: &CallExpression<'_>) -> Fail<String> {
        if self.fixed {
            return no("markup as a value in a row");
        }
        let mut children = Vec::new();
        self.child_call(c, &mut children)?;
        self.part(children, &[])
    }

    fn part(&mut self, children: Vec<Child<'_, '_>>, lead: &[String]) -> Fail<String> {
        self.made += 1;
        let made = self.function(children, &Vec::new(), lead);
        self.made -= 1;
        let (html, f, _) = made?;
        let part = self.use_("part");
        Ok(format!("{part}({}, {f})", js(&html)))
    }

    /// A function of a cursor for markup, its HTML, and whether that is one
    /// element.
    fn function(
        &mut self,
        children: Vec<Child<'_, '_>>,
        path: &Path,
        lead: &[String],
    ) -> Fail<(String, String, bool)> {
        let single = match &children[..] {
            [Child::Element(..)] => true,
            [Child::Component(c)] => self.component(c)?.1.single,
            _ => false,
        };
        let cursor = self.fresh("c");
        let mut level = Level {
            cursor: cursor.clone(),
            passed: 0,
            literal: String::new(),
            shared: true,
        };
        let mut out = lead.concat();
        let mut html = String::new();
        self.children(children, &mut level, path, &mut out, &mut html)?;
        Ok((html, format!("({cursor}) => {{\n{out}}}"), single))
    }

    fn gather<'p, 'a>(&mut self, e: &'p Expression<'a>, out: &mut Vec<Child<'p, 'a>>) -> Fail<()> {
        match e.without_parentheses() {
            Expression::NullLiteral(_) | Expression::BooleanLiteral(_) => {}
            Expression::Identifier(id) if id.name == "undefined" => {}
            Expression::StringLiteral(s) => {
                let Some(s) = s.value.as_str() else {
                    return no("a lone surrogate");
                };
                out.push(Child::Literal(s.to_owned()));
            }
            Expression::NumericLiteral(n) => out.push(Child::Literal(
                self.text(n.span)
                    .parse::<u64>()
                    .map(|n| n.to_string())
                    .or_else(|_| no("a number"))?,
            )),
            Expression::ArrayExpression(a) => {
                for e in &a.elements {
                    let Some(e) = e.as_expression() else {
                        return no("a spread in markup");
                    };
                    self.gather(e, out)?;
                }
            }
            Expression::CallExpression(c)
                if self.name_of(e).is_some_and(|n| MARKUP.contains(&n)) =>
            {
                self.child_call(c, out)?;
            }
            e => out.push(Child::Text(e)),
        }
        Ok(())
    }

    fn child_call<'p, 'a>(
        &mut self,
        c: &'p CallExpression<'a>,
        out: &mut Vec<Child<'p, 'a>>,
    ) -> Fail<()> {
        let Expression::Identifier(f) = &c.callee else {
            return no("a call");
        };
        if c.arguments.iter().any(Argument::is_spread) {
            return no("a spread in markup");
        }
        let first = c.arguments.first().and_then(Argument::as_expression);
        match (self.names.get(f.name.as_str()).map(String::as_str), first) {
            (Some("h" | "field"), Some(Expression::StringLiteral(tag))) => {
                let tag = tag.value.as_str().unwrap_or("-").to_owned();
                if tag.contains('-') || SPECIAL.contains(&tag.as_str()) {
                    return no(format!("<{tag}>"));
                }
                out.push(Child::Element(c, tag));
            }
            (Some("el"), _) => out.push(Child::Component(c)),
            (Some("root"), Some(e)) => self.gather(e, out)?,
            (Some("dyn"), Some(e)) => {
                // `dyn(() => cond(...))`
                if let Expression::ArrowFunctionExpression(a) = e.without_parentheses()
                    && let Some(v) = a.body.as_expression()
                    && self.name_of(v).is_some_and(|n| MARKUP.contains(&n))
                {
                    return self.gather(v, out);
                }
                out.push(Child::Getter(e));
            }
            (Some("cond" | "and" | "or" | "nullish"), Some(_)) => out.push(Child::Region(c)),
            (Some("list"), Some(_)) => out.push(Child::List(c)),
            (Some("still"), Some(Expression::NumericLiteral(n))) => {
                out.push(Child::Still(n.value as u32))
            }
            _ => return no("markup that is made elsewhere"),
        }
        Ok(())
    }

    fn component(&self, c: &CallExpression<'_>) -> Fail<(String, Component)> {
        let Some(Argument::Identifier(id)) = c.arguments.first() else {
            return no("a component known at run time");
        };
        match self.known.borrow().get(id.name.as_str()) {
            Some(k) => Ok((id.name.to_string(), k.clone())),
            None => no(format!("<{}>", id.name)),
        }
    }

    /// Moves the cursor past what gave no code.
    fn flush(&mut self, level: &mut Level, text: bool, out: &mut String) {
        if level.passed > 0 {
            let f = self.use_("skip");
            out.push_str(&format!("{f}({}, {});\n", level.cursor, level.passed));
            level.passed = 0;
        }
        if text && !level.literal.is_empty() {
            let f = self.use_("literal");
            out.push_str(&format!("{f}({}, {});\n", level.cursor, js(&level.literal)));
        }
        level.literal.clear();
    }

    fn children(
        &mut self,
        children: Vec<Child<'_, '_>>,
        level: &mut Level,
        path: &Path,
        out: &mut String,
        html: &mut String,
    ) -> Fail<()> {
        let mut all = children.into_iter().peekable();
        while let Some(child) = all.next() {
            match child {
                Child::Text(e) | Child::Getter(e) if !is_text(&child) => {
                    self.flush(level, true, out);
                    self.opaque += 1;
                    let get = self.getter(e, out)?;
                    let f = self.use_("region");
                    out.push_str(&format!("{f}({}, {get});\n", level.cursor));
                }
                Child::Literal(_) | Child::Text(_) | Child::Getter(_) => {
                    // Text that is next to other text is one node.
                    let mut run = vec![child];
                    while let Some(c) = all.next_if(is_text) {
                        run.push(c);
                    }
                    self.text_run(run, level, out, html)?;
                }
                Child::Element(c, tag) => {
                    let mut el = String::new();
                    self.element(c, &tag, level, path, &mut el, html)?;
                    if let Some(at) = self.place.last_mut() {
                        *at += 1;
                    }
                    if el.is_empty() {
                        level.passed += 1;
                        level.literal.clear();
                    } else {
                        out.push_str(&el);
                    }
                }
                Child::Still(n) => {
                    level.passed += n;
                    level.literal.clear();
                }
                Child::Component(c) => {
                    self.flush(level, true, out);
                    let (name, known) = self.component(c)?;
                    if known.reads && self.made > 0 {
                        return no(format!("{name} reads the server's markup"));
                    }
                    self.opaque += 1;
                    let props = match c.arguments.get(1).and_then(Argument::as_expression) {
                        None | Some(Expression::NullLiteral(_)) => "{}".to_owned(),
                        Some(e) => self.code(e)?,
                    };
                    html.push_str(&known.html);
                    out.push_str(&format!("{name}({props})({});\n", level.cursor));
                }
                Child::Region(c) => {
                    self.flush(level, true, out);
                    self.region(c, level, path, out)?;
                }
                Child::List(c) => {
                    self.flush(level, true, out);
                    self.list(c, level, path, out)?;
                }
            }
        }
        if level.shared {
            self.flush(level, true, out);
        }
        Ok(())
    }

    fn text_run(
        &mut self,
        run: Vec<Child<'_, '_>>,
        level: &mut Level,
        out: &mut String,
        html: &mut String,
    ) -> Fail<()> {
        if run.iter().all(|c| matches!(c, Child::Literal(_))) {
            for c in run {
                if let Child::Literal(s) = c {
                    html.push_str(&escape(&s));
                    level.literal.push_str(&s);
                }
            }
            return Ok(());
        }
        let get = self.joined(run, out)?;
        self.flush(level, false, out);
        let f = self.use_("text");
        out.push_str(&format!("{f}({}, {get});\n", level.cursor));
        Ok(())
    }

    /// A getter of the text of a run.
    fn joined(&mut self, run: Vec<Child<'_, '_>>, out: &mut String) -> Fail<String> {
        if let [Child::Text(e) | Child::Getter(e)] = &run[..] {
            return self.getter(e, out);
        }
        let mut parts = Vec::new();
        for c in run {
            match c {
                Child::Literal(s) => parts.push(js(&s)),
                Child::Text(e) | Child::Getter(e) => parts.push(match e.without_parentheses() {
                    Expression::ArrowFunctionExpression(_) => self.value_of(e)?,
                    _ => self.hoisted(e, out)?,
                }),
                _ => return no("text"),
            }
        }
        Ok(format!("() => [{}]", parts.join(", ")))
    }

    fn element(
        &mut self,
        c: &CallExpression<'_>,
        tag: &str,
        level: &mut Level,
        path: &Path,
        out: &mut String,
        html: &mut String,
    ) -> Fail<()> {
        // What the parser would put elsewhere.
        let svg = path.iter().any(|p| p == "svg");
        let parent = path.last().map(String::as_str);
        let inside = |names: &[&str]| path.iter().any(|p| names.contains(&p.as_str()));
        if (!PHRASING.contains(&tag)
            && !svg
            && inside(&["p", "button", "a", "span"])
            && tag != "div")
            || (tag == "div" && inside(&["p"]))
            || (matches!(tag, "a" | "button" | "form" | "label") && inside(&[tag]))
            || (tag == "tr" && !matches!(parent, None | Some("tbody" | "thead" | "tfoot")))
            || (tag == "foreignObject" || (svg && parent.is_none()))
        {
            return no(format!("<{tag}> in <{}>", parent.unwrap_or_default()));
        }
        let svg_only = matches!(
            tag,
            "path"
                | "circle"
                | "g"
                | "rect"
                | "line"
                | "polyline"
                | "polygon"
                | "ellipse"
                | "defs"
                | "use"
        );
        if svg_only && !svg {
            return no(format!("<{tag}> without its <svg>"));
        }
        let n = self.fresh("n");
        let mut code = String::new();
        html.push_str(&format!("<{tag}"));
        let before = self.handlers;
        self.props(c, tag, &n, &mut code, html)?;
        let inside = (self.handlers > before).then_some((self.handlers, self.opaque));
        html.push('>');
        if !VOID.contains(&tag) {
            let mut children = Vec::new();
            for a in c.arguments.iter().skip(2) {
                let Some(e) = a.as_expression() else {
                    return no("a spread");
                };
                self.gather(e, &mut children)?;
            }
            if tag == "style" {
                for c in children {
                    match c {
                        Child::Literal(s) if !s.contains("</") => html.push_str(&s),
                        _ => return no("a <style> that changes"),
                    }
                }
            } else {
                self.inner(children, tag, &n, level, path, &mut code, html)?;
            }
            html.push_str(&format!("</{tag}>"));
        } else if c.arguments.len() > 2 {
            return no("children of a void element");
        }
        self.nested |= inside.is_some_and(|i| i != (self.handlers, self.opaque));
        if !code.is_empty() {
            self.flush(level, false, out);
            let f = self.use_("next");
            out.push_str(&format!("const {n} = {f}({});\n{code}", level.cursor));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn inner(
        &mut self,
        children: Vec<Child<'_, '_>>,
        tag: &str,
        n: &str,
        level: &Level,
        path: &Path,
        code: &mut String,
        html: &mut String,
    ) -> Fail<()> {
        if let Some(spots) = &mut self.spots {
            if let [Child::Text(e) | Child::Getter(e)] = &children[..]
                && let Some(field) = shown(e)
            {
                spots.push(Spot {
                    html: html.len(),
                    path: self.place[..self.place.len()].to_vec(),
                    field,
                });
            } else if !children
                .iter()
                .all(|c| matches!(c, Child::Literal(_) | Child::Element(..)))
            {
                self.spots = None;
            }
        }
        if let [Child::List(c)] = &children[..]
            && let Some(code_) = self.sift(c, n)?
        {
            code.push_str(&code_);
            return Ok(());
        }
        let only = children.iter().all(is_text);
        if only && !children.iter().all(|c| matches!(c, Child::Literal(_))) {
            let get = self.joined(children, code)?;
            if self.fixed {
                let f = self.use_("fill");
                code.push_str(&format!("{f}({n}, ({get})());\n"));
            } else {
                let f = self.use_("only");
                code.push_str(&format!("{f}({n}, {get});\n"));
            }
            return Ok(());
        }
        let mut path = path.clone();
        path.push(tag.to_owned());
        let cursor = self.fresh("c");
        let mut inner = Level {
            cursor: cursor.clone(),
            passed: 0,
            literal: String::new(),
            shared: false,
        };
        let mut inside = String::new();
        self.place.push(0);
        let done = self.children(children, &mut inner, &path, &mut inside, html);
        self.place.pop();
        done?;
        if !inside.is_empty() {
            let f = self.use_("into");
            code.push_str(&format!(
                "const {cursor} = {f}({}, {n});\n{inside}",
                level.cursor
            ));
        }
        Ok(())
    }

    fn props(
        &mut self,
        c: &CallExpression<'_>,
        tag: &str,
        n: &str,
        code: &mut String,
        html: &mut String,
    ) -> Fail<()> {
        let props = match c.arguments.get(1).and_then(Argument::as_expression) {
            None | Some(Expression::NullLiteral(_)) => return Ok(()),
            Some(Expression::ObjectExpression(o)) => o,
            _ => return no("props known at run time"),
        };
        let mut all: Vec<(String, &Expression<'_>)> = Vec::new();
        for p in &props.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return no("props with a spread or getter");
            };
            let Some(key) = p
                .key
                .static_name()
                .and_then(|n| n.as_str().map(str::to_owned))
            else {
                return no("a computed prop");
            };
            all.push((key, p.value.without_parentheses()));
        }
        let literal = |key: &str| {
            all.iter().find(|(k, _)| k == key).map(|(_, v)| match v {
                Expression::StringLiteral(s) => s.value.as_str(),
                _ => None,
            })
        };
        let kind = match literal("type") {
            None => "text",
            Some(Some(t)) => t,
            Some(None) if tag == "input" => return no("an input of any type"),
            Some(None) => "",
        };
        let kind = kind.to_owned();
        let has = |key: &str| all.iter().any(|(k, _)| k == key);
        if has("onInput") && has("onChange") || has("onClick") && has("onChange") {
            return no("onChange with another handler");
        }
        // The value comes before its handler.
        let mut order: Vec<&(String, &Expression<'_>)> = all.iter().collect();
        order.sort_by_key(|(k, _)| k.starts_with("on"));
        for (key, v) in order {
            let key = key.as_str();
            if self.fixed && !matches!(v, Expression::StringLiteral(_)) {
                return no("an attribute in a row that cannot change");
            }
            match key {
                "key" => continue,
                "children"
                | "dangerouslySetInnerHTML"
                | "autoFocus"
                | "autofocus"
                | "is"
                | "slot"
                | "suppressHydrationWarning"
                | "muted"
                | "selected" => return no(key),
                "ref" => {
                    let r = match v {
                        Expression::Identifier(id) => Some(id.name.as_str()),
                        e => is_call(e)
                            .filter(|(n, _)| self.names.get(*n).is_some_and(|n| n == "ref"))
                            .and_then(|(_, c)| match c.arguments.first() {
                                Some(Argument::Identifier(id)) => Some(id.name.as_str()),
                                _ => None,
                            }),
                    };
                    let Some(r) = r.filter(|r| self.scan.refs.contains(*r)) else {
                        return no("a ref that is not a useRef()");
                    };
                    let f = self.use_("ref");
                    code.push_str(&format!("{f}({n}, {r});\n"));
                    continue;
                }
                "value" | "checked" if tag == "input" => {
                    if (key == "checked") != (kind == "checkbox")
                        || matches!(
                            kind.as_str(),
                            "radio" | "file" | "submit" | "button" | "reset" | "hidden"
                        )
                    {
                        return no(format!("{key} of an input of type {kind}"));
                    }
                    let get = self.getter(v, code)?;
                    let f = self.use_(if key == "value" { "value" } else { "checked" });
                    code.push_str(&format!("{f}({n}, {get});\n"));
                    if !has("onChange") {
                        let f = self.use_("change");
                        let of = if key == "value" { "" } else { ", \"checked\"" };
                        code.push_str(&format!("{f}({n}, () => {{}}{of});\n"));
                        self.handlers += 1;
                    }
                    continue;
                }
                "defaultValue" | "defaultChecked" if tag == "input" => {
                    match v {
                        Expression::StringLiteral(s) if key == "defaultValue" => {
                            html.push_str(&format!(
                                " value=\"{}\"",
                                escape(s.value.as_str().unwrap_or_default())
                            ));
                            if !s.value.is_empty() {
                                let f = self.use_("caret");
                                code.push_str(&format!("{f}({n});\n"));
                            }
                        }
                        Expression::BooleanLiteral(b) if key == "defaultChecked" => {
                            if b.value {
                                html.push_str(" checked=\"\"");
                            }
                        }
                        _ => return no(key),
                    }
                    continue;
                }
                "value" if matches!(tag, "meter" | "progress" | "li" | "button" | "data") => {}
                "defaultValue" | "defaultChecked" | "value" | "checked" => return no(key),
                _ => {}
            }
            if let Some(event) = key
                .strip_prefix("on")
                .filter(|e| e.starts_with(|c: char| c.is_ascii_uppercase() || tag.is_empty()))
            {
                let event = event.to_ascii_lowercase();
                if event == "change" {
                    let of = match (tag, kind.as_str()) {
                        ("input", "checkbox") => ", \"checked\"",
                        (
                            "input",
                            "text" | "search" | "email" | "password" | "tel" | "url" | "number"
                            | "date" | "time" | "range" | "color",
                        ) => "",
                        _ => return no("onChange of this element"),
                    };
                    let handler = self.handler(v)?;
                    let f = self.use_("change");
                    code.push_str(&format!("{f}({n}, {handler}{of});\n"));
                    continue;
                }
                if !ROOT_EVENTS.contains(&event.as_str()) {
                    return no(key);
                }
                let handler = self.handler(v)?;
                let later = if LATER_EVENTS.contains(&event.as_str()) {
                    ", true"
                } else {
                    ""
                };
                let native = match event.as_str() {
                    "doubleclick" => "dblclick",
                    "focus" => "focusin",
                    "blur" => "focusout",
                    e => e,
                };
                if native != event && self.scan.members.contains("type") {
                    return no("the type of an event");
                }
                let f = self.use_("on");
                code.push_str(&format!("{f}({n}, {}, {handler}{later});\n", js(native)));
                continue;
            }
            if key.to_ascii_lowercase().starts_with("on") {
                return no(key);
            }
            let name = match key {
                "className" => "class",
                "htmlFor" => "for",
                k => k,
            };
            if name.starts_with("data-krate") {
                return no(name);
            }
            let words = name.starts_with("aria-") || name.starts_with("data-");
            let fixed = match v {
                Expression::StringLiteral(s) => s.value.as_str().map(str::to_owned),
                Expression::NumericLiteral(x) => Some(self.text(x.span).to_owned()),
                Expression::BooleanLiteral(b) if words => Some(b.value.to_string()),
                Expression::BooleanLiteral(b) if b.value => Some(String::new()),
                Expression::BooleanLiteral(_) | Expression::NullLiteral(_) => continue,
                _ => None,
            };
            let url = matches!(
                name.to_ascii_lowercase().as_str(),
                "href" | "src" | "action" | "formaction" | "xlink:href"
            );
            match fixed {
                Some(s) if url && s.to_ascii_lowercase().contains("script") => {
                    return no("a script URL");
                }
                Some(s) => html.push_str(&format!(" {name}=\"{}\"", escape(&s))),
                None => {
                    let get = self.getter(v, code)?;
                    let call = match name {
                        "class" => format!("{}({n}, {get})", self.use_("cls")),
                        "style" => format!("{}({n}, {get})", self.use_("style")),
                        _ => {
                            let f = self.use_(if url {
                                "url"
                            } else if words {
                                "words"
                            } else {
                                "attr"
                            });
                            format!("{f}({n}, {}, {get})", js(name))
                        }
                    };
                    code.push_str(&format!("{call};\n"));
                }
            }
        }
        Ok(())
    }

    fn handler(&mut self, v: &Expression<'_>) -> Fail<String> {
        if self.fixed {
            return no("a handler in a row that cannot change");
        }
        self.handlers += 1;
        // `dispatch(() => () => ...)`
        if self.name_of(v) == Some("dispatch")
            && let Some((_, c)) = is_call(v)
            && let Some(Argument::ArrowFunctionExpression(a)) = c.arguments.first()
            && matches!(&a.body, ArrowFunctionBody::FunctionBody(b) if b.statements.len() == 1)
                | a.body.as_expression().is_some()
            && let Some(f) = arrow_result(a)
            && matches!(
                f.without_parentheses(),
                Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
            )
        {
            return self.code(f);
        }
        self.code(v)
    }

    /// A branch: null, or a part that is declared before.
    fn branch(
        &mut self,
        e: Option<&Expression<'_>>,
        path: &Path,
        out: &mut String,
    ) -> Fail<String> {
        let Some(e) = e else {
            return Ok("null".into());
        };
        let Expression::ArrowFunctionExpression(f) = e.without_parentheses() else {
            return match e.without_parentheses() {
                Expression::NullLiteral(_) => Ok("null".into()),
                _ => no("a branch made elsewhere"),
            };
        };
        if !f.params.items.is_empty() {
            return no("a branch with parameters");
        }
        let (lead, value) = self.body(f)?;
        let mut children = Vec::new();
        self.gather(value, &mut children)?;
        if children.is_empty() && lead.is_empty() {
            return Ok("null".into());
        }
        if path.iter().any(|p| p == "svg") {
            return no("a condition in an <svg>");
        }
        self.made += 1;
        let made = self.function(children, path, &lead);
        self.made -= 1;
        let (html, f, _) = made?;
        let name = self.fresh("p");
        let part = self.use_("part");
        out.push_str(&format!("const {name} = {part}({}, {f});\n", js(&html)));
        Ok(name)
    }

    /// The statements of an arrow function, and what it returns.
    fn body<'p, 'a>(
        &mut self,
        f: &'p ArrowFunctionExpression<'a>,
    ) -> Fail<(Vec<String>, &'p Expression<'a>)> {
        let Some(value) = arrow_result(f) else {
            return no("markup with more than one return");
        };
        let mut lead = Vec::new();
        if let ArrowFunctionBody::FunctionBody(b) = &f.body {
            for s in &b.statements[..b.statements.len() - 1] {
                lead.push(self.statement(s)? + "\n");
            }
        }
        Ok((lead, value))
    }

    fn region(
        &mut self,
        c: &CallExpression<'_>,
        level: &Level,
        path: &Path,
        out: &mut String,
    ) -> Fail<()> {
        if self.fixed {
            return no("a condition in a row that cannot change");
        }
        let name = match &c.callee {
            Expression::Identifier(id) => self.names[id.name.as_str()].clone(),
            _ => return no("a call"),
        };
        let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
        let Some(test) = arg(0) else {
            return no("a condition");
        };
        let test = self.value_of(test)?;
        let a = self.branch(arg(1), path, out)?;
        let get = match name.as_str() {
            "cond" => {
                let b = self.branch(arg(2), path, out)?;
                format!("{test} ? {a} : {b}")
            }
            "and" => format!("{test} && {a}"),
            "or" => format!("{test} || {a}"),
            _ => format!("{test} ?? {a}"),
        };
        let f = self.use_("region");
        out.push_str(&format!("{f}({}, () => {get});\n", level.cursor));
        Ok(())
    }

    fn list(
        &mut self,
        c: &CallExpression<'_>,
        level: &Level,
        path: &Path,
        out: &mut String,
    ) -> Fail<()> {
        if self.fixed {
            return no("a list in a row that cannot change");
        }
        let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
        let (Some(items), Some(key), Some(Expression::ArrowFunctionExpression(row))) =
            (arg(0), arg(1), arg(2))
        else {
            return no("rows made elsewhere");
        };
        if !matches!(arg(3), Some(Expression::NumericLiteral(n)) if n.value == 1.0) {
            return no("rows made elsewhere");
        }
        if path.iter().any(|p| p == "svg") {
            return no("a list in an <svg>");
        }
        let mut params = Vec::new();
        for p in &row.params.items {
            let BindingPattern::BindingIdentifier(id) = &p.pattern else {
                return no("a row's parameters");
            };
            params.push(id.name.to_string());
        }
        let still = !matches!(key, Expression::NullLiteral(_))
            && params.len() < 2
            && self.never_changes(items, row, &params);
        let (lead, value) = self.body(row)?;
        let items = self.code(items)?;
        let key = self.code(key)?;
        let mut children = Vec::new();
        self.gather(value, &mut children)?;
        let saved = (self.count, self.used.clone());
        self.fixed = still && lead.is_empty();
        self.made += 1;
        let mut made = self.function(children, path, &[]);
        let mut helper = "pick";
        if !self.fixed || made.is_err() {
            self.fixed = false;
            (self.count, self.used) = saved;
            helper = "list";
            let mut children = Vec::new();
            self.gather(value, &mut children)?;
            made = self.function(children, path, &[]);
        }
        self.made -= 1;
        self.fixed = false;
        let (html, f, single) = made?;
        if !single {
            return no("a row that is not one element");
        }
        let params = params.join(", ");
        let f = if lead.is_empty() {
            format!("({params}) => {f}")
        } else {
            format!("({params}) => {{\n{}return {f};\n}}", lead.concat())
        };
        let list = self.use_(helper);
        out.push_str(&format!(
            "{list}({}, {items}, {key}, {}, {f});\n",
            level.cursor,
            js(&html)
        ));
        Ok(())
    }

    /// The list of an element that has nothing else, when the document shows
    /// all of a constant array: its items are read from the rows.
    fn sift(&mut self, c: &CallExpression<'_>, n: &str) -> Fail<Option<String>> {
        let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
        let (
            Some(Expression::ArrowFunctionExpression(items)),
            Some(Expression::ArrowFunctionExpression(_)),
            Some(Expression::ArrowFunctionExpression(row)),
        ) = (arg(0), arg(1), arg(2))
        else {
            return Ok(None);
        };
        let Some(value) = row.body.as_expression() else {
            return Ok(None);
        };
        let params: Vec<String> = row
            .params
            .items
            .iter()
            .filter_map(|p| match &p.pattern {
                BindingPattern::BindingIdentifier(id) => Some(id.name.to_string()),
                _ => None,
            })
            .collect();
        let Some(array) = items.body.as_expression().and_then(source_of) else {
            return Ok(None);
        };
        if self.made > 0
            || self.fixed
            || params.len() != 1
            || row.params.items.len() != 1
            || !self.items.contains_key(array)
            || !self.never_changes(arg(0).expect("items"), row, &params)
        {
            return Ok(None);
        }
        // The row's HTML, and where it shows what.
        let mut children = Vec::new();
        self.gather(value, &mut children)?;
        let saved = (self.count, self.used.clone());
        let place = std::mem::take(&mut self.place);
        self.fixed = true;
        self.spots = Some(Vec::new());
        let made = self.function(children, &Vec::new(), &[]);
        self.fixed = false;
        self.place = place;
        let spots = self.spots.take();
        (self.count, self.used) = saved;
        let (Ok((html, _, true)), Some(spots)) = (made, spots) else {
            return Ok(None);
        };
        let all = &self.items[array];
        let Some(rows) = rows_of(all, &html, &spots) else {
            return Ok(None);
        };
        let read = |s: &Spot| {
            let path: String = s.path.iter().map(|i| format!(".children[{i}]")).collect();
            format!("r{path}.textContent")
        };
        let read = match &all[0] {
            Item::Text(_) => read(&spots[0]),
            Item::Fields(f) => {
                let fields: Vec<String> = f
                    .iter()
                    .filter_map(|(name, _, number)| {
                        let s = spots.iter().find(|s| s.field.as_ref() == Some(name))?;
                        let sign = if *number { "+" } else { "" };
                        Some(format!("{}: {sign}{}", js(name), read(s)))
                    })
                    .collect();
                format!("({{ {} }})", fields.join(", "))
            }
        };
        let array = array.to_owned();
        let Some(items) = items.body.as_expression() else {
            return Ok(None);
        };
        let items = self.code(items)?;
        self.reads.push(rows);
        let f = self.use_("sift");
        let out = format!("{f}({n}, (r) => {read}, ({array}) => {items});\n");
        self.dropped.insert(array);
        Ok(Some(out))
    }

    /// Whether the items are some of a constant array's, and a row depends on
    /// nothing else.
    fn never_changes(
        &self,
        items: &Expression<'_>,
        row: &ArrowFunctionExpression<'_>,
        params: &[String],
    ) -> bool {
        let Expression::ArrowFunctionExpression(get) = items.without_parentheses() else {
            return false;
        };
        let Some(mut of) = get
            .body
            .as_expression()
            .map(Expression::without_parentheses)
        else {
            return false;
        };
        loop {
            match of {
                Expression::Identifier(id) if self.constants.contains(id.name.as_str()) => break,
                Expression::CallExpression(c) => match &c.callee {
                    Expression::StaticMemberExpression(m)
                        if matches!(
                            m.property.name.as_str(),
                            "filter" | "slice" | "toSorted" | "toReversed"
                        ) =>
                    {
                        of = m.object.without_parentheses();
                    }
                    _ => return false,
                },
                _ => return false,
            }
        }
        struct Names<'n> {
            ok: bool,
            may: &'n dyn Fn(&str) -> bool,
        }
        impl<'a> Visit<'a> for Names<'_> {
            fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
                self.ok &= (self.may)(id.name.as_str());
            }
        }
        let may = |n: &str| {
            params.iter().any(|p| p == n)
                || self.constants.contains(n)
                || self
                    .names
                    .get(n)
                    .is_some_and(|n| matches!(n.as_str(), "h" | "dyn" | "root"))
                || matches!(n, "String" | "Number" | "Math")
        };
        let mut names = Names {
            ok: true,
            may: &may,
        };
        names.visit_arrow_function_expression(row);
        names.ok
    }
}

/// The array that a chain of calls starts with.
fn source_of<'p>(e: &'p Expression<'_>) -> Option<&'p str> {
    match e.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        Expression::CallExpression(c) => match &c.callee {
            Expression::StaticMemberExpression(m) => source_of(&m.object),
            _ => None,
        },
        _ => None,
    }
}

/// What of its item a row's text is: `item()` (None) or `item().field`.
fn shown(e: &Expression<'_>) -> Option<Option<String>> {
    let Expression::ArrowFunctionExpression(f) = e.without_parentheses() else {
        return None;
    };
    let item = |e: &Expression<'_>| is_call(e).is_some_and(|(_, c)| c.arguments.is_empty());
    match f.body.as_expression()?.without_parentheses() {
        Expression::StaticMemberExpression(m) if item(&m.object) => {
            Some(Some(m.property.name.to_string()))
        }
        e if item(e) => Some(None),
        _ => None,
    }
}

/// The HTML of the rows for all items, when it has every value of them as a
/// text that reads back the same.
fn rows_of(all: &[Item], html: &str, spots: &[Spot]) -> Option<String> {
    let mut seen = BTreeSet::new();
    let mut out = String::new();
    for item in all {
        let value = |field: &Option<String>| match (item, field) {
            (Item::Text(s), None) => Some(s.as_str()),
            (Item::Fields(f), Some(n)) => {
                f.iter().find(|(k, ..)| k == n).map(|(_, v, _)| v.as_str())
            }
            _ => None,
        };
        if let Item::Fields(f) = item
            && !f
                .iter()
                .all(|(k, ..)| spots.iter().any(|s| s.field.as_ref() == Some(k)))
        {
            return None;
        }
        // Strings find their row by what they are.
        if let Item::Text(s) = item
            && !seen.insert(s)
        {
            return None;
        }
        let mut at = 0;
        for s in spots {
            let v = value(&s.field)?;
            let same = !v.is_empty()
                && v.split(' ').all(|w| !w.is_empty())
                && !v.contains(['&', '<', '>', '"', '\'', '\n', '\t', '\r', '\u{a0}']);
            if !same {
                return None;
            }
            out.push_str(&html[at..s.html]);
            out.push_str(v);
            at = s.html;
        }
        out.push_str(&html[at..]);
    }
    (!spots.is_empty() && !all.is_empty()).then_some(out)
}

/// The items of the constant arrays that are mentioned once: in their list.
fn items_of(
    program: &Program<'_>,
    constants: &BTreeSet<String>,
    scan: &Scan,
) -> BTreeMap<String, Vec<Item>> {
    let text = |e: &Expression<'_>| match e.without_parentheses() {
        Expression::StringLiteral(s) => Some((s.value.as_str()?.to_owned(), false)),
        Expression::NumericLiteral(n) if n.value.fract() == 0.0 && n.value.abs() < 1e15 => {
            Some((format!("{}", n.value as i64), true))
        }
        _ => None,
    };
    let item = |e: &Expression<'_>| match e.without_parentheses() {
        Expression::StringLiteral(s) => Some(Item::Text(s.value.as_str()?.to_owned())),
        Expression::ObjectExpression(o) => o
            .properties
            .iter()
            .map(|p| match p {
                ObjectPropertyKind::ObjectProperty(p) => {
                    let (v, number) = text(&p.value)?;
                    Some((p.key.static_name()?.as_str()?.to_owned(), v, number))
                }
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(Item::Fields),
        _ => None,
    };
    let shape = |i: &Item| match i {
        Item::Text(_) => Vec::new(),
        Item::Fields(f) => f.iter().map(|(k, _, n)| (k.clone(), *n)).collect(),
    };
    let mut out = BTreeMap::new();
    for s in &program.body {
        let Statement::VariableDeclaration(v) = s else {
            continue;
        };
        let [d] = &v.declarations[..] else { continue };
        let (BindingPattern::BindingIdentifier(id), Some(Expression::ArrayExpression(a))) =
            (&d.id, &d.init)
        else {
            continue;
        };
        if !constants.contains(id.name.as_str()) || scan.mentions.get(id.name.as_str()) != Some(&1)
        {
            continue;
        }
        let all: Option<Vec<Item>> = a
            .elements
            .iter()
            .map(|e| e.as_expression().and_then(item))
            .collect();
        if let Some(all) = all
            && let Some(first) = all.first().map(shape)
            && all.iter().all(|i| shape(i) == first)
        {
            out.insert(id.name.to_string(), all);
        }
    }
    out
}

/// What each function and variable of a module reads when a render reaches it:
/// other names, and what differs between the server and the browser.
struct Reads<'n> {
    names: &'n FxHashMap<String, String>,
    at: Vec<String>,
    refs: BTreeMap<String, BTreeSet<String>>,
}

impl Reads<'_> {
    fn add(&mut self, name: &str) {
        let at = self.at.last().cloned().unwrap_or_default();
        self.refs.entry(at).or_default().insert(name.to_owned());
    }

    /// What of `names` a render of `of` reaches.
    fn finds(&self, of: &str, names: &dyn Fn(&str) -> bool) -> Option<String> {
        let mut seen = BTreeSet::new();
        let mut queue = vec![of.to_owned()];
        while let Some(n) = queue.pop() {
            for r in self.refs.get(&n).into_iter().flatten() {
                if !self.refs.contains_key(r) && names(r) {
                    return Some(r.clone());
                }
                if seen.insert(r.clone()) {
                    queue.push(r.clone());
                }
            }
        }
        None
    }
}

impl<'a> Visit<'a> for Reads<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.add(id.name.as_str());
    }
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        if matches!(&m.object, Expression::Identifier(o) if o.name == "Math")
            && m.property.name == "random"
        {
            self.add("Math.random");
        }
        walk::walk_static_member_expression(self, m);
    }
    // Handlers and effects run later.
    fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
        let handler = p
            .key
            .static_name()
            .is_some_and(|n| n.as_str().is_some_and(|n| n.starts_with("on")));
        if !handler {
            walk::walk_object_property(self, p);
        }
    }
    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        let later = matches!(&c.callee, Expression::Identifier(id) if self.names.get(id.name.as_str())
            .is_some_and(|n| matches!(n.as_str(), "dispatch" | "onMount" | "onCleanup" | "callbackDeps")));
        let effect = matches!(&c.callee, Expression::Identifier(id) if self.names.get(id.name.as_str())
            .is_some_and(|n| n == "createEffectDeps"));
        if effect {
            for a in c.arguments.iter().skip(1) {
                self.visit_argument(a);
            }
        } else if !later {
            walk::walk_call_expression(self, c);
        }
    }
    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        let function = matches!(
            d.init,
            Some(Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))
        );
        match &d.id {
            BindingPattern::BindingIdentifier(id) if function || self.at.is_empty() => {
                self.at.push(id.name.to_string());
                self.refs.entry(id.name.to_string()).or_default();
                walk::walk_variable_declarator(self, d);
                self.at.pop();
            }
            _ => walk::walk_variable_declarator(self, d),
        }
    }
    fn visit_function(
        &mut self,
        f: &oxc_ast::ast::Function<'a>,
        flags: oxc_syntax::scope::ScopeFlags,
    ) {
        let name = f.id.as_ref().map(|i| i.name.to_string());
        let name = name.or_else(|| self.at.is_empty().then(|| "default".to_owned()));
        if let Some(name) = &name {
            self.at.push(name.clone());
            self.refs.entry(name.clone()).or_default();
        }
        walk::walk_function(self, f, flags);
        if name.is_some() {
            self.at.pop();
        }
    }
}

/// The names a module exports that read what differs in the browser, also
/// those it passes on. What it imports for itself is checked with it.
fn unstable_in(
    sources: &dyn Sources,
    importer: &str,
    specifier: &str,
    depth: u32,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Some(path) = sources.resolve(importer, specifier) else {
        return out;
    };
    let Ok(Some(code)) = sources.code(&path) else {
        return out;
    };
    if depth > 8 || sources.stable(&path) {
        return out;
    }
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
    let names = runtime_names(&ret.program);
    let mut reads = Reads {
        names: &names,
        at: Vec::new(),
        refs: BTreeMap::new(),
    };
    reads.visit_program(&ret.program);
    let from = |source: &StringLiteral<'_>| {
        unstable_in(
            sources,
            &path,
            source.value.as_str().unwrap_or_default(),
            depth + 1,
        )
    };
    let mut imported = BTreeSet::new();
    for s in &ret.program.body {
        match s {
            Statement::ImportDeclaration(d) => {
                let differs = from(&d.source);
                for s in d.specifiers.iter().flatten() {
                    let name = match s {
                        ImportDeclarationSpecifier::ImportSpecifier(s) => {
                            s.imported.name().to_string()
                        }
                        _ => "default".into(),
                    };
                    if differs.contains(&name) {
                        imported.insert(s.local().name.to_string());
                    }
                }
            }
            Statement::ExportAllDeclaration(d) => out.extend(from(&d.source)),
            Statement::ExportFromDeclaration(d) => {
                let differs = from(&d.source);
                out.extend(
                    d.specifiers
                        .iter()
                        .filter(|s| differs.contains(s.local.name().as_str()))
                        .map(|s| s.exported.name().to_string()),
                );
            }
            _ => {}
        }
    }
    let unstable = |n: &str| UNSTABLE.contains(&n) || n == "Math.random" || imported.contains(n);
    let found: Vec<String> = reads
        .refs
        .keys()
        .filter(|n| reads.finds(n, &unstable).is_some())
        .cloned()
        .collect();
    for s in &ret.program.body {
        match s {
            Statement::ExportNamedDeclaration(d) => out.extend(
                d.specifiers
                    .iter()
                    .filter(|s| found.iter().any(|f| s.local.name() == f.as_str()))
                    .map(|s| s.exported.name().to_string()),
            ),
            Statement::ExportDefaultDeclaration(d) => {
                let local = match &d.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        f.id.as_ref().map_or("default", |i| i.name.as_str())
                    }
                    ExportDefaultDeclarationKind::Identifier(i) => i.name.as_str(),
                    _ => continue,
                };
                if found.iter().any(|f| f == local) {
                    out.insert("default".into());
                }
            }
            _ => {}
        }
    }
    out.extend(found);
    out
}

/// Whether a component calls an effect itself.
fn has_effects(f: &Function<'_, '_>, names: &FxHashMap<String, String>) -> bool {
    struct V<'n>(&'n FxHashMap<String, String>, bool);
    impl<'a> Visit<'a> for V<'_> {
        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
            self.1 |= self
                .0
                .get(id.name.as_str())
                .is_some_and(|n| n == "createEffectDeps");
        }
    }
    let mut v = V(names, false);
    if let Some(b) = f.body {
        v.visit_function_body(b);
    }
    v.1
}

/// A literal made of literals.
fn plain(e: &Expression<'_>) -> bool {
    match e.without_parentheses() {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_) => true,
        Expression::UnaryExpression(u) => plain(&u.argument),
        Expression::ArrayExpression(a) => a.elements.iter().all(|e| e.as_expression().is_some_and(plain)),
        Expression::ObjectExpression(o) => o.properties.iter().all(
            |p| matches!(p, ObjectPropertyKind::ObjectProperty(p) if p.key.static_name().is_some() && plain(&p.value)),
        ),
        _ => false,
    }
}

/// Uses of a constant array that may change it or its items.
struct Uses<'n> {
    arrays: &'n BTreeSet<String>,
    left: FxHashMap<String, i32>,
}

impl<'a> Visit<'a> for Uses<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.arrays.contains(id.name.as_str()) {
            *self.left.entry(id.name.to_string()).or_default() += 1;
        }
    }
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        if let Expression::Identifier(id) = &m.object
            && matches!(
                m.property.name.as_str(),
                "filter"
                    | "slice"
                    | "map"
                    | "length"
                    | "toSorted"
                    | "toReversed"
                    | "some"
                    | "every"
                    | "includes"
            )
        {
            *self.left.entry(id.name.to_string()).or_default() -= 1;
        }
        walk::walk_static_member_expression(self, m);
    }
}

impl Direct<'_> {
    fn import_of(&self, source: &StringLiteral<'_>) -> Fail<(String, BTreeMap<String, Component>)> {
        let source = source.value.as_str().unwrap_or_default();
        if matches!(source, RUNTIME_SPECIFIER | CLIENT_SPECIFIER) {
            return no("a module that exports the runtime's");
        }
        self.modules.import(source)
    }

    /// `code`, a compiled client module, as direct code. None when it has
    /// nothing of the runtime: it is imported as it is.
    fn module(&self, code: &str) -> Fail<Option<DirectModule>> {
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, code, SourceType::mjs()).parse();
        if ret.diagnostics.has_errors() {
            return no("it does not parse");
        }
        let program = &ret.program;
        let names = runtime_names(program);
        let mut scan = Scan {
            names: names.clone(),
            ..Scan::default()
        };
        scan.visit_program(program);
        if let Some(m) = EVENT_MEMBERS.iter().find(|m| scan.members.contains(**m)) {
            return no(format!("{m} of an event"));
        }
        let imports = program.body.iter().filter_map(|s| match s {
            Statement::ImportDeclaration(d) => d.source.value.as_str(),
            Statement::ExportFromDeclaration(d) => d.source.value.as_str(),
            Statement::ExportAllDeclaration(d) => d.source.value.as_str(),
            _ => None,
        });
        // One that only imports others that do not use the runtime, too.
        if !names.keys().any(|n| scan.mentions.contains_key(n)) {
            let mut uses = false;
            for s in imports.filter(|s| !matches!(*s, RUNTIME_SPECIFIER | CLIENT_SPECIFIER)) {
                uses |= self.modules.direct(s)?;
            }
            if !uses {
                return Ok(None);
            }
        }

        // The declarations of the module.
        let mut top = BTreeSet::new();
        let mut functions: Vec<(String, Function<'_, '_>)> = Vec::new();
        let mut arrays = BTreeSet::new();
        let mut stateful = false;
        let mut default = None;
        let mut exported: BTreeMap<String, String> = BTreeMap::new();
        for s in &program.body {
            let (decl, export) = match s {
                Statement::ImportDeclaration(_) => continue,
                Statement::ExportDeclaration(e) => (Some(&e.declaration), true),
                Statement::ExportDefaultDeclaration(d) => {
                    match &d.declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                            let name =
                                f.id.as_ref()
                                    .map_or_else(|| "default".into(), |i| i.name.to_string());
                            top.insert(name.clone());
                            exported.insert("default".into(), name.clone());
                            default = Some(name.clone());
                            functions.push((
                                name,
                                Function {
                                    body: f.body.as_deref(),
                                    value: None,
                                },
                            ));
                        }
                        ExportDefaultDeclarationKind::Identifier(id) => {
                            exported.insert("default".into(), id.name.to_string());
                            default = Some(id.name.to_string());
                            *scan.allowed.entry(id.name.to_string()).or_default() += 1;
                        }
                        _ => {}
                    }
                    continue;
                }
                Statement::ExportNamedDeclaration(d) => {
                    for s in &d.specifiers {
                        let local = s.local.name().to_string();
                        if s.exported.name() == "default" {
                            default = Some(local.clone());
                        }
                        exported.insert(s.exported.name().to_string(), local);
                    }
                    continue;
                }
                // What another module exports: below.
                Statement::ExportAllDeclaration(_) | Statement::ExportFromDeclaration(_) => {
                    continue;
                }
                Statement::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        top.insert(id.name.to_string());
                        functions.push((
                            id.name.to_string(),
                            Function {
                                body: f.body.as_deref(),
                                value: None,
                            },
                        ));
                    }
                    continue;
                }
                Statement::VariableDeclaration(_) => (None, false),
                Statement::ExpressionStatement(e)
                    if is_call(&e.expression)
                        .is_some_and(|(n, _)| names.get(n).is_some_and(|n| n == "named")) =>
                {
                    continue;
                }
                _ => {
                    stateful = true;
                    continue;
                }
            };
            let vars = match (decl, s) {
                (Some(Declaration::VariableDeclaration(v)), _) => v,
                (Some(Declaration::FunctionDeclaration(f)), _) => {
                    if let Some(id) = &f.id {
                        let name = id.name.to_string();
                        top.insert(name.clone());
                        exported.insert(name.clone(), name.clone());
                        functions.push((
                            name,
                            Function {
                                body: f.body.as_deref(),
                                value: None,
                            },
                        ));
                    }
                    continue;
                }
                (None, Statement::VariableDeclaration(v)) => v,
                _ => {
                    stateful = true;
                    continue;
                }
            };
            for d in &vars.declarations {
                let BindingPattern::BindingIdentifier(id) = &d.id else {
                    stateful = true;
                    continue;
                };
                let name = id.name.to_string();
                top.insert(name.clone());
                if export {
                    exported.insert(name.clone(), name.clone());
                }
                let fixed = vars.kind == VariableDeclarationKind::Const;
                match d.init.as_ref().map(Expression::without_parentheses) {
                    Some(Expression::ArrowFunctionExpression(f)) if fixed => {
                        let (body, value) = match &f.body {
                            ArrowFunctionBody::FunctionBody(b) => (Some(&**b), None),
                            b => (None, b.as_expression()),
                        };
                        functions.push((name, Function { body, value }));
                    }
                    Some(e) if fixed && plain(e) => {
                        if matches!(e, Expression::ArrayExpression(_)) && !export {
                            arrays.insert(name);
                        }
                    }
                    _ => stateful = true,
                }
            }
        }
        let data = program
            .body
            .iter()
            .filter_map(|s| match s {
                Statement::VariableDeclaration(v) => Some(&v.declarations),
                _ => None,
            })
            .flatten()
            .filter_map(|d| match &d.init {
                Some(Expression::ArrayExpression(a)) => Some(a.elements.len()),
                _ => None,
            })
            .sum();
        let mut uses = Uses {
            arrays: &arrays,
            left: FxHashMap::default(),
        };
        uses.visit_program(program);
        let constants: BTreeSet<String> = arrays
            .iter()
            .filter(|a| {
                !exported.values().any(|e| e == *a) && uses.left.get(*a).is_none_or(|n| *n <= 0)
            })
            .cloned()
            .collect();

        // The components, which are only rendered.
        let is_component = |name: &str| {
            scan.rendered.contains(name)
                || default.as_deref() == Some(name)
                || (exported.values().any(|e| e == name)
                    && name.starts_with(|c: char| c.is_ascii_uppercase()))
        };
        for (name, _) in functions.iter().filter(|(n, _)| is_component(n)) {
            if scan.mentions.get(name).copied().unwrap_or_default()
                > scan.allowed.get(name).copied().unwrap_or_default()
                && !exported.iter().any(|(k, v)| v == name && k != "default")
            {
                return no(format!("{name} is used as a value"));
            }
        }
        if markup_values(program, &names, &|n| is_component(n)) {
            return no("markup as a value");
        }

        let mut g = Gen {
            src: code,
            names: &names,
            scan: &scan,
            known: RefCell::default(),
            constants: &constants,
            used: BTreeSet::new(),
            count: 0,
            fixed: false,
            made: 0,
            items: if self.reads {
                items_of(program, &constants, &scan)
            } else {
                BTreeMap::new()
            },
            dropped: BTreeSet::new(),
            reads: Vec::new(),
            place: Vec::new(),
            spots: None,
            handlers: 0,
            opaque: 0,
            nested: false,
        };
        let mut edits: Edits = Vec::new();
        // What is imported and differs in the browser.
        let mut imported_unstable: BTreeSet<String> = BTreeSet::new();

        // The imports.
        let mut passed: BTreeMap<String, Component> = BTreeMap::new();
        for s in &program.body {
            match s {
                Statement::ExportFromDeclaration(d) => {
                    let (id, components) = self.import_of(&d.source)?;
                    edits.push((d.source.span, js(&id)));
                    for s in &d.specifiers {
                        if let Some(c) = components.get(s.local.name().as_str()) {
                            passed.insert(s.exported.name().to_string(), c.clone());
                        }
                    }
                }
                Statement::ExportAllDeclaration(d) => {
                    let (id, components) = self.import_of(&d.source)?;
                    edits.push((d.source.span, js(&id)));
                    if d.exported.is_none() {
                        passed.extend(components.into_iter().filter(|(n, _)| n != "default"));
                    }
                }
                _ => {}
            }
            let Statement::ImportDeclaration(d) = s else {
                continue;
            };
            let source = d.source.value.as_str().unwrap_or_default();
            if matches!(source, RUNTIME_SPECIFIER | CLIENT_SPECIFIER) {
                edits.push((d.span, String::new()));
                continue;
            }
            if d.specifiers.iter().flatten().any(|s| {
                names.contains_key(s.local().name.as_str())
                    && scan.mentions.contains_key(s.local().name.as_str())
            }) {
                return no(format!("{source} as a value"));
            }
            let (id, components) = self.modules.import(source)?;
            let differs = self.modules.unstable(source);
            edits.push((d.source.span, js(&id)));
            for s in d.specifiers.iter().flatten() {
                let imported = match s {
                    ImportDeclarationSpecifier::ImportSpecifier(s) => s.imported.name().to_string(),
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => "default".into(),
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => continue,
                };
                if differs.contains(&imported) {
                    imported_unstable.insert(s.local().name.to_string());
                }
                if let Some(c) = components.get(&imported) {
                    g.known
                        .borrow_mut()
                        .insert(s.local().name.to_string(), c.clone());
                }
            }
        }

        let mut reads = Reads {
            names: &names,
            at: Vec::new(),
            refs: BTreeMap::new(),
        };
        reads.visit_program(program);
        let imported = imported_unstable;
        let unstable =
            |n: &str| UNSTABLE.contains(&n) || n == "Math.random" || imported.contains(n);

        // Those without others first, so that their HTML is known.
        let mut left: Vec<&(String, Function<'_, '_>)> =
            functions.iter().filter(|(n, _)| is_component(n)).collect();
        while !left.is_empty() {
            let before = left.len();
            let mut failed = None;
            let mut next = Vec::new();
            for f in left {
                let waits = functions
                    .iter()
                    .find(|(n, _)| {
                        is_component(n)
                            && !g.known.borrow().contains_key(n)
                            && n != &f.0
                            && renders(&f.1, n, &names)
                    })
                    .map(|(n, _)| n.clone());
                if waits.is_some() {
                    failed = waits;
                    next.push(f);
                    continue;
                }
                if let Some(n) = reads.finds(&f.0, &unstable) {
                    return no(format!("{}: {n} in a render", f.0));
                }
                let effects = reads.finds(&f.0, &|n| {
                    names
                        .get(n)
                        .is_some_and(|n| matches!(n.as_str(), "krateHook"))
                });
                let effects = effects.is_some() || has_effects(&f.1, &names);
                let (edit, component) =
                    component(&mut g, &f.1, effects).map_err(|e| format!("{}: {e}", f.0))?;
                edits.extend(edit);
                g.known.borrow_mut().insert(f.0.clone(), component);
            }
            if next.len() == before {
                return no(format!(
                    "components that render each other: {}",
                    failed.unwrap_or_default()
                ));
            }
            left = next;
        }

        // The rest: hooks, functions, state.
        for s in &program.body {
            if matches!(
                s,
                Statement::ImportDeclaration(_)
                    | Statement::ExportAllDeclaration(_)
                    | Statement::ExportFromDeclaration(_)
            ) {
                continue;
            }
            if let Statement::ExpressionStatement(e) = s
                && is_call(&e.expression)
                    .is_some_and(|(n, _)| names.get(n).is_some_and(|n| n == "named"))
            {
                edits.push((s.span(), String::new()));
                continue;
            }
            if let Statement::VariableDeclaration(v) = s
                && let [d] = &v.declarations[..]
                && matches!(&d.id, BindingPattern::BindingIdentifier(id) if g.dropped.contains(id.name.as_str()))
            {
                edits.push((s.span(), String::new()));
                continue;
            }
            let mut r = Rest {
                done: edits.iter().map(|(s, _)| *s).collect(),
                r: Rewrite {
                    g: &mut g,
                    edits: Vec::new(),
                    failed: None,
                },
            };
            r.visit_statement(s);
            if let Some(e) = r.r.failed {
                return Err(e);
            }
            edits.extend(r.r.edits);
        }
        let body = apply(code, Span::new(0, code.len() as u32), edits);
        let helpers: Vec<String> = g.used.iter().map(|n| format!("{n} as k${n}")).collect();
        let head = if helpers.is_empty() {
            String::new()
        } else {
            format!(
                "import {{ {} }} from {DIRECT_SPECIFIER:?};\n",
                helpers.join(", ")
            )
        };
        let known = g.known.into_inner();
        Ok(Some(DirectModule {
            code: head + body.trim_start(),
            exports: exported
                .into_iter()
                .filter_map(|(name, local)| Some((name, known.get(&local)?.clone())))
                .chain(passed)
                .collect(),
            stateful,
            reads: g.reads,
            nested: g.nested,
            data,
        }))
    }
}

/// Rewrites what the components left.
struct Rest<'g, 's> {
    done: Vec<Span>,
    r: Rewrite<'g, 's>,
}

impl<'a> Visit<'a> for Rest<'_, '_> {
    fn visit_statement(&mut self, s: &Statement<'a>) {
        // Nothing of a component's function is left.
        let span = s.span();
        if self
            .done
            .iter()
            .any(|d| d.start >= span.start && d.end <= span.end)
        {
            return;
        }
        self.r.visit_statement(s);
    }
}

fn renders(f: &Function<'_, '_>, name: &str, names: &FxHashMap<String, String>) -> bool {
    struct V<'n> {
        name: &'n str,
        names: &'n FxHashMap<String, String>,
        found: bool,
    }
    impl<'a> Visit<'a> for V<'_> {
        fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
            self.found |= matches!(&c.callee, Expression::Identifier(f) if self.names.get(f.name.as_str()).is_some_and(|n| n == "el"))
                && matches!(c.arguments.first(), Some(Argument::Identifier(id)) if id.name == self.name);
            walk::walk_call_expression(self, c);
        }
    }
    let mut v = V {
        name,
        names,
        found: false,
    };
    if let Some(b) = f.body {
        v.visit_function_body(b);
    }
    if let Some(e) = f.value {
        v.visit_expression(e);
    }
    v.found
}

/// The edits that make a function one of a cursor, and its HTML.
fn component(g: &mut Gen<'_>, f: &Function<'_, '_>, effects: bool) -> Fail<(Edits, Component)> {
    let mut edits = Edits::new();
    let calls = |g: &Gen<'_>, e: &Expression<'_>, name: &str| g.name_of(e) == Some(name);
    let mut out = match (f.body, f.value) {
        (Some(b), _) => {
            let Some(out) = returned(b) else {
                return no("more than one return");
            };
            for s in &b.statements[..b.statements.len() - 1] {
                let code = g.statement(s)?;
                edits.push((s.span(), code));
            }
            out
        }
        (None, Some(e)) => e.without_parentheses(),
        _ => return no("no body"),
    };
    // `return untrack(() => { ...; return markup; })`
    if calls(g, out, "untrack")
        && let Some((_, c)) = is_call(out)
        && let Some(Argument::ArrowFunctionExpression(a)) = c.arguments.first()
    {
        let untrack = g.use_("untrack");
        edits.push((c.callee.span(), untrack));
        if let ArrowFunctionBody::FunctionBody(b) = &a.body {
            let Some(inner) = returned(b) else {
                return no("more than one return");
            };
            for s in &b.statements[..b.statements.len() - 1] {
                let code = g.statement(s)?;
                edits.push((s.span(), code));
            }
            out = inner;
        } else if let Some(inner) = a.body.as_expression() {
            out = inner.without_parentheses();
        }
    }
    let mut children = Vec::new();
    g.gather(out, &mut children)?;
    let (html, mut code, single) = g.function(children, &Vec::new(), &[])?;
    if effects {
        let Some(b) = f.body else {
            return no("no body");
        };
        let (enter, leave) = (g.use_("enter"), g.use_("leave"));
        let start = b.span.start + 1;
        edits.push((Span::new(start, start), format!("\n{enter}();")));
        code = format!("{leave}({code})");
    }
    edits.push((out.span(), code));
    let reads = !g.reads.is_empty()
        || g.known
            .borrow()
            .iter()
            .any(|(n, k)| k.reads && renders(f, n, g.names));
    Ok((
        edits,
        Component {
            html,
            single,
            reads,
        },
    ))
}

/// Whether markup is a value somewhere: given to a prop (but `children`, which
/// is known to be markup), a variable or a function.
fn markup_values(
    program: &Program<'_>,
    names: &FxHashMap<String, String>,
    component: &dyn Fn(&str) -> bool,
) -> bool {
    struct V<'n> {
        names: &'n FxHashMap<String, String>,
        component: &'n dyn Fn(&str) -> bool,
        found: bool,
    }
    impl V<'_> {
        fn markup(&self, e: &Expression<'_>) -> bool {
            match e.without_parentheses() {
                Expression::ConditionalExpression(c) => {
                    self.markup(&c.consequent) || self.markup(&c.alternate)
                }
                Expression::LogicalExpression(l) => self.markup(&l.left) || self.markup(&l.right),
                Expression::ArrayExpression(a) => a
                    .elements
                    .iter()
                    .filter_map(ArrayExpressionElement::as_expression)
                    .any(|e| self.markup(e)),
                Expression::ArrowFunctionExpression(f) => {
                    arrow_result(f).is_some_and(|e| self.markup(e))
                }
                e => is_call(e).is_some_and(|(n, _)| {
                    self.names
                        .get(n)
                        .is_some_and(|n| MARKUP.contains(&n.as_str()) || n == "once")
                }),
            }
        }
    }
    impl<'a> Visit<'a> for V<'_> {
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            let own = matches!(&d.id, BindingPattern::BindingIdentifier(id) if (self.component)(id.name.as_str()));
            self.found |= !own && d.init.as_ref().is_some_and(|e| self.markup(e));
            walk::walk_variable_declarator(self, d);
        }
        fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
            self.found |= self.markup(&a.right);
            walk::walk_assignment_expression(self, a);
        }
        fn visit_object_property(&mut self, p: &ObjectProperty<'a>) {
            let children = p
                .key
                .static_name()
                .is_some_and(|n| n.as_str() == Some("children"));
            let given = matches!(
                p.value.without_parentheses(),
                Expression::ArrowFunctionExpression(_)
            );
            self.found |= (!children || given) && self.markup(&p.value);
            walk::walk_object_property(self, p);
        }
        fn visit_method_definition(&mut self, _: &MethodDefinition<'a>) {
            self.found = true;
        }
        fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
            let helper = matches!(&c.callee, Expression::Identifier(id) if self.names.contains_key(id.name.as_str()));
            // `once(this, "title", () => markup)`: a prop.
            let once = is_once(c, self.names);
            if once {
                let children = matches!(c.arguments.get(1), Some(Argument::StringLiteral(s)) if s.value.as_str() == Some("children"));
                self.found |= !children
                    && c.arguments
                        .get(2)
                        .and_then(Argument::as_expression)
                        .is_some_and(|e| self.markup(e));
            } else if !helper {
                self.found |= c
                    .arguments
                    .iter()
                    .filter_map(Argument::as_expression)
                    .any(|e| self.markup(e));
            }
            walk::walk_call_expression(self, c);
        }
        fn visit_function(
            &mut self,
            f: &oxc_ast::ast::Function<'a>,
            flags: oxc_syntax::scope::ScopeFlags,
        ) {
            // A function that gives markup and is called.
            if let Some(id) = &f.id
                && !(self.component)(id.name.as_str())
                && let Some(b) = &f.body
            {
                struct Returns<'v, 'n>(&'v V<'n>, bool);
                impl<'a> Visit<'a> for Returns<'_, '_> {
                    fn visit_return_statement(&mut self, r: &ReturnStatement<'a>) {
                        self.1 |= r.argument.as_ref().is_some_and(|e| self.0.markup(e));
                    }
                }
                let mut r = Returns(self, false);
                r.visit_function_body(b);
                self.found |= r.1;
            }
            walk::walk_function(self, f, flags);
        }
    }
    fn is_once(c: &CallExpression<'_>, names: &FxHashMap<String, String>) -> bool {
        matches!(&c.callee, Expression::Identifier(id) if names.get(id.name.as_str()).is_some_and(|n| n == "once"))
    }
    let mut v = V {
        names,
        component,
        found: false,
    };
    v.visit_program(program);
    v.found
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Alone;
    impl Modules for Alone {
        fn import(&self, s: &str) -> Fail<(String, BTreeMap<String, Component>)> {
            Ok((s.to_owned(), BTreeMap::new()))
        }
        fn unstable(&self, _: &str) -> BTreeSet<String> {
            BTreeSet::new()
        }
        fn direct(&self, _: &str) -> Fail<bool> {
            Ok(false)
        }
    }

    fn direct(src: &str) -> Fail<String> {
        let m = super::super::compile_module("a.tsx", src).expect("compile");
        let out = Direct {
            modules: &Alone,
            reads: true,
        }
        .module(&m.code)?;
        let code = out.expect("markup").code;
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, &code, SourceType::mjs()).parse();
        assert!(!ret.diagnostics.has_errors(), "{code}");
        Ok(code)
    }

    #[test]
    fn what_never_changes_gives_no_code() {
        let out = direct(
            "import { useState } from 'react';
            export default function A() { const [n, set] = useState(0); return <main><h1>Fixed</h1><p>Also <b>this</b></p><button onClick={() => set(n + 1)}>{n}</button><footer>End</footer></main>; }",
        )
        .expect("direct");
        for gone in ["Fixed", "Also", "End"] {
            assert!(!out.contains(gone), "{out}");
        }
        assert!(out.contains("k$skip(") && out.contains("k$on("), "{out}");
    }

    #[test]
    fn rows_of_a_constant_array_are_picked() {
        let page = |row: &str| {
            direct(&format!(
                "import {{ useState }} from 'react';
                const all = ['a', 'b'];
                export default function A() {{ const [q, set] = useState(''); return <div><input value={{q}} onChange={{(e) => set(e.target.value)}} /><ul>{{all.filter((x) => x.includes(q)).map((x) => {row})}}</ul></div>; }}"
            ))
            .expect("direct")
        };
        // The document has all of them, and the items are read from it.
        let out = page("<li key={x}>{x}</li>");
        assert!(
            out.contains("k$sift(") && !out.contains("[\"a\"") && !out.contains("const all"),
            "{out}"
        );
        // Not when a row shows more than its item.
        assert!(page("<li key={x}>Item {x}</li>").contains("k$pick("));
        // These read state, or have no key.
        for row in [
            "<li key={x}>{x}{q}</li>",
            "<li>{x}</li>",
            "<li key={x} onClick={() => set(x)}>{x}</li>",
        ] {
            let out = page(row);
            assert!(out.contains("k$list("), "{out}");
        }
    }

    #[test]
    fn items_are_read_from_rows_that_show_them() {
        let page = |items: &str, row: &str, around: [&str; 2]| {
            let src = format!(
                "import {{ useState }} from 'react';
                const all = {items};
                export default function A() {{ const [q, set] = useState(''); return <div><input value={{q}} onChange={{(e) => set(e.target.value)}} />{}<ul>{{all.filter((x) => x.name.includes(q)).map((x) => {row})}}</ul>{}</div>; }}",
                around[0], around[1]
            );
            let m = super::super::compile_module("a.tsx", &src).expect("compile");
            Direct {
                modules: &Alone,
                reads: true,
            }
            .module(&m.code)
            .expect("direct")
            .expect("markup")
        };
        let items = "[{ name: 'One', n: 1 }, { name: 'Two', n: 20 }]";
        let row = "<li key={x.name}><b>{x.name}</b><i>No.</i><span class=\"n\">{x.n}</span></li>";
        let m = page(items, row, ["", ""]);
        assert!(
            m.code.contains(
                "{ \"name\": r.children[0].textContent, \"n\": +r.children[2].textContent }"
            ),
            "{}",
            m.code
        );
        assert_eq!(
            m.reads,
            [
                "<li><b>One</b><i>No.</i><span class=\"n\">1</span></li><li><b>Two</b><i>No.</i><span class=\"n\">20</span></li>"
            ]
        );
        for (items, row, around) in [
            // A field that is not shown, a text that reads back as another,
            // and rows that are made later.
            (items, "<li key={x.name}>{x.name}</li>", ["", ""]),
            (
                "[{ name: 'One  two' }]",
                "<li key={x.name}>{x.name}</li>",
                ["", ""],
            ),
            ("[{ name: '' }]", "<li key={x.name}>{x.name}</li>", ["", ""]),
            (
                "[{ name: 'One' }]",
                "<li key={x.name}>{x.name}</li>",
                ["{q !== 'a' && ", "}"],
            ),
        ] {
            let m = page(items, row, around);
            assert!(
                m.reads.is_empty() && m.code.contains("k$pick("),
                "{}",
                m.code
            );
        }
    }

    #[test]
    fn a_small_page_gets_small_helpers() {
        let of = |src: &str| {
            let m = super::super::compile_module("a.tsx", src).expect("compile");
            let d = Direct {
                modules: &Alone,
                reads: false,
            };
            let m = d.module(&m.code).expect("direct").expect("markup");
            let out = helpers([&m]);
            ["EFFECTS", "TRACK", "NESTED"].map(|p| out.contains(&format!("const {p} = true")))
        };
        let page = |jsx: &str, body: &str| {
            of(&format!(
                "import {{ useEffect, useState }} from 'react';
                export default function A({{ children }}: any) {{ const [n, set] = useState(0); {body} return <div>{jsx}</div>; }}"
            ))
        };
        let button = "<button onClick={() => set(n + 1)}><b>{n}</b></button>";
        assert_eq!(page(button, ""), [false, false, false]);
        assert_eq!(
            page(&format!("<p onClick={{() => set(0)}}>{button}</p>"), ""),
            [false, false, true]
        );
        assert_eq!(
            page("<p onClick={() => set(0)}>{n}{children}</p>", ""),
            [false, false, true]
        );
        assert_eq!(page(button, "useEffect(() => { set(1); }, []);"), [true; 3]);
        let rows = "{Array.from({ length: n }, (_, i) => i).map((i) => <p key={i}>{i}</p>)}";
        assert_eq!(page(&format!("{button}{rows}"), ""), [false, true, false]);
    }

    #[test]
    fn branches_bring_their_html() {
        let out = direct(
            "import { useState } from 'react';
            function Note({ text }: any) { return <em class=\"n\">Note: {text}</em>; }
            export default function A() { const [on, set] = useState(false); return <div><button onClick={() => set(!on)}>Flip</button>{on ? <Note text=\"a\" /> : <p>Off & <b>on</b></p>}</div>; }",
        )
        .expect("direct");
        assert!(out.contains(r#""<em class=\"n\"></em>""#), "{out}");
        assert!(out.contains(r#""<p>Off &amp; <b>on</b></p>""#), "{out}");
    }

    #[test]
    fn what_is_not_known_is_left_to_the_runtime() {
        for (jsx, body) in [
            ("<p {...p} onClick={() => set(1)} />", ""),
            (
                "<select value={n} onChange={() => set(1)}><option>1</option></select>",
                "",
            ),
            ("<p onScroll={() => set(1)}>{n}</p>", ""),
            ("<p onClickCapture={() => set(1)}>{n}</p>", ""),
            ("<p onClick={(e) => set(e.nativeEvent.detail)}>{n}</p>", ""),
            ("<p onClick={() => set(1)}>{n}{Date.now()}</p>", ""),
            (
                "<p onClick={() => set(1)}>{n}{now()}</p>",
                "const now = () => Date.now();",
            ),
            ("<x-a onClick={() => set(1)}>{n}</x-a>", ""),
        ] {
            let out = direct(&format!(
                "import {{ useState, useEffect }} from 'react';
                export default function A(p: any) {{ const [n, set] = useState(0); {body} return {jsx}; }}"
            ));
            assert!(out.is_err(), "{jsx}: {out:?}");
        }
    }
}
