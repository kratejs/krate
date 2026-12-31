//! Lean stand-ins for runtime modules a client bundle does not use.
//!
//! Every page reaches the runtime's `dom.js`, which imports element refs
//! (`refs.js`), form-control semantics (the second half of `events.js`)
//! and, through `signal.js`, signal persistence (`storage.js`). A page that
//! attaches no ref, binds no form control and persists no signal never
//! runs that code, but the bundler cannot see it: the calls are behind
//! prop names and options known only at run time. The build can: it reads
//! every module of the client bundle. When none of them can reach a
//! feature, the feature's module is replaced by a stand-in with the same
//! exports, which throws if it is reached after all.
//!
//! The stand-ins are virtual modules at the runtime files' paths, so the
//! runtime package and its other users (the Go compiler) are unchanged.
//! Modules the build only sees once bundled (packages, modules compiled
//! while bundling) are checked afterwards; when one uses a left-out
//! feature, the bundle is made again with the whole runtime.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// A runtime feature that can be left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Feature {
    /// `createSignal(v, { persist })`: storage.js.
    Persist,
    /// Element and component refs: refs.js.
    Refs,
    /// Controlled fields and onChange/onBeforeInput: the form part of
    /// events.js.
    Controls,
    /// `createResource(source, fetcher, options)`: resource-options.js,
    /// reached from one line of resource.js.
    ResourceOptions,
    /// Events with a listener on the element (onScroll, onLoad): a part of
    /// events.js.
    ElementEvents,
    /// Capture handlers (onClickCapture): a part of events.js.
    CaptureEvents,
}

pub const ALL: [Feature; 6] = [
    Feature::Persist,
    Feature::Refs,
    Feature::Controls,
    Feature::ResourceOptions,
    Feature::ElementEvents,
    Feature::CaptureEvents,
];

/// Names of the events that get a listener on their element.
const ELEMENT_EVENTS: &[&str] = &[
    "scroll",
    "scrollend",
    "load",
    "error",
    "abort",
    "cancel",
    "close",
    "invalid",
    "toggle",
    "beforetoggle",
    "mouseenter",
    "mouseleave",
    "pointerenter",
    "pointerleave",
    "canplay",
    "canplaythrough",
    "durationchange",
    "emptied",
    "encrypted",
    "ended",
    "loadeddata",
    "loadedmetadata",
    "loadstart",
    "pause",
    "play",
    "playing",
    "progress",
    "ratechange",
    "resize",
    "seeked",
    "seeking",
    "stalled",
    "suspend",
    "timeupdate",
    "volumechange",
    "waiting",
];

fn is_element_event(prop: &str) -> bool {
    prop.get(..2)
        .is_some_and(|on| on.eq_ignore_ascii_case("on"))
        && {
            let name = prop[2..].to_ascii_lowercase();
            let name = name.strip_suffix("capture").unwrap_or(&name);
            ELEMENT_EVENTS.contains(&name)
        }
}

impl Feature {
    fn file(self) -> &'static str {
        match self {
            Feature::Persist => "storage.js",
            Feature::Refs => "refs.js",
            Feature::Controls | Feature::ElementEvents | Feature::CaptureEvents => "events.js",
            Feature::ResourceOptions => "resource.js",
        }
    }

    /// Runtime exports whose use means the feature is used.
    fn exports(self) -> &'static [&'static str] {
        match self {
            Feature::Persist => &[
                "resolvePersist",
                "readDurableState",
                "readPersisted",
                "writePersisted",
                "clearPersisted",
                "subscribePersist",
            ],
            Feature::Refs => &[
                "krateSetRef",
                "krateAttachRef",
                "krateBindRef",
                "krateSpread",
                "forwardRef",
                "useRef",
                "createRef",
                "useImperativeHandle",
            ],
            Feature::Controls => &["krateControl", "krateSetControl"],
            Feature::ResourceOptions => &["optionResource", "invalidateResources"],
            Feature::ElementEvents | Feature::CaptureEvents => &[],
        }
    }

    /// Whether code that has these names may use the feature. Only names
    /// of the parsed code count (property keys, JSX attribute and member
    /// names, identifiers), never comments or string contents.
    fn used_by_names(self, n: &Names) -> bool {
        let ident = |f: &dyn Fn(&str) -> bool| n.idents.iter().any(|s| f(s));
        let key = |f: &dyn Fn(&str) -> bool| n.keys.iter().any(|s| f(s));
        let named = |f: &dyn Fn(&str) -> bool| ident(f) || key(f) || n.members.iter().any(|s| f(s));
        match self {
            Feature::Persist => {
                named(&|s| s.contains("persist") || s.contains("Persist"))
                    || ident(&|s| self.exports().contains(&s))
            }
            Feature::Refs => {
                key(&|s| s == "ref" || s == "refs")
                    || n.members.iter().any(|s| s == "ref" || s == "refs")
                    || named(&|s| s.ends_with("Ref"))
                    || ident(&|s| {
                        self.exports().contains(&s)
                            || matches!(s, "withStatus" | "imperativeHandle" | "krateSpread")
                    })
            }
            // `field.value` is the element's own property: props that are put
            // together elsewhere count where they are given to an element.
            Feature::Controls => {
                key(&|s| {
                    matches!(
                        s,
                        "value" | "checked" | "selected" | "defaultValue" | "defaultChecked"
                    )
                }) || named(&|s| s.contains("Change") || s.contains("BeforeInput"))
                    || ident(&|s| self.exports().contains(&s))
            }
            // Under any name: props can be put together from others.
            Feature::ElementEvents => named(&|s| is_element_event(s)),
            Feature::CaptureEvents => named(&|s| s.starts_with("on") && s.ends_with("Capture")),
            // Calls with options are found by the scan.
            Feature::ResourceOptions => named(&|s| self.exports().contains(&s)),
        }
    }
}

/// The names a module's code uses (see [`Feature::used_by_names`]).
#[derive(Default)]
struct Names {
    /// Property keys and JSX attribute names.
    keys: BTreeSet<String>,
    /// Member property names.
    members: BTreeSet<String>,
    /// Identifier references and imported names.
    idents: BTreeSet<String>,
}

/// An object literal whose keys are all written out (null and undefined
/// are no props).
fn static_object(e: &oxc_ast::ast::Expression<'_>) -> bool {
    use oxc_ast::ast::{Expression, ObjectPropertyKind};
    match e.without_parentheses() {
        Expression::ObjectExpression(o) => o.properties.iter().all(|p| match p {
            ObjectPropertyKind::ObjectProperty(p) => p.key.static_name().is_some(),
            ObjectPropertyKind::MethodProperty(p) => p.key.static_name().is_some(),
            ObjectPropertyKind::SpreadProperty(_) => false,
        }),
        Expression::NullLiteral(_) => true,
        Expression::Identifier(id) => id.name == "undefined",
        _ => false,
    }
}

/// The options compiled code gives the signal of a `useState`, by the name
/// it imports them under: a constant of the runtime, without persistence.
fn is_hook_state(e: &oxc_ast::ast::Expression<'_>) -> bool {
    matches!(
        e.without_parentheses(),
        oxc_ast::ast::Expression::Identifier(id) if id.name == "$krateHookState"
    )
}

fn callee_name<'a>(e: &'a oxc_ast::ast::Expression<'a>) -> Option<&'a str> {
    use oxc_ast::ast::Expression;
    match e.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        Expression::StaticMemberExpression(m) => Some(m.property.name.as_str()),
        _ => None,
    }
}

fn is_element_call(name: &str) -> bool {
    let base = name.trim_start_matches('$').trim_start_matches('_');
    matches!(
        base,
        "h" | "jsx" | "jsxs" | "jsxDEV" | "createElement" | "field" | "applyProps"
    )
}

/// Collects the names of a module and the features its calls reach
/// through props or options the build cannot read.
struct Scan {
    names: Names,
    dynamic: BTreeSet<Feature>,
    /// Mentions of createResource less its calls without options: more
    /// than none means a call with options, or a use the build cannot read.
    resources: i32,
}

fn is_resource(name: &str) -> bool {
    name.trim_start_matches('$') == "createResource"
}

impl<'a> oxc_ast_visit::Visit<'a> for Scan {
    fn visit_property_key(&mut self, k: &oxc_ast::ast::PropertyKey<'a>) {
        if let Some(n) = k.static_name().as_ref().and_then(|n| n.as_str()) {
            self.names.keys.insert(n.to_owned());
        }
        oxc_ast_visit::walk::walk_property_key(self, k);
    }

    fn visit_jsx_attribute_name(&mut self, n: &oxc_ast::ast::JSXAttributeName<'a>) {
        let name = match n {
            oxc_ast::ast::JSXAttributeName::Identifier(i) => i.name.to_string(),
            oxc_ast::ast::JSXAttributeName::NamespacedName(n) => n.name.name.to_string(),
        };
        self.names.keys.insert(name);
    }

    fn visit_static_member_expression(&mut self, m: &oxc_ast::ast::StaticMemberExpression<'a>) {
        self.names.members.insert(m.property.name.to_string());
        self.resources += i32::from(is_resource(&m.property.name));
        oxc_ast_visit::walk::walk_static_member_expression(self, m);
    }

    fn visit_computed_member_expression(&mut self, m: &oxc_ast::ast::ComputedMemberExpression<'a>) {
        if let Some(n) = m.static_property_name().and_then(|n| n.as_str()) {
            self.names.members.insert(n.to_owned());
            self.resources += i32::from(is_resource(n));
        }
        oxc_ast_visit::walk::walk_computed_member_expression(self, m);
    }

    fn visit_identifier_reference(&mut self, id: &oxc_ast::ast::IdentifierReference<'a>) {
        self.names.idents.insert(id.name.to_string());
        self.resources += i32::from(is_resource(&id.name));
    }

    fn visit_import_specifier(&mut self, s: &oxc_ast::ast::ImportSpecifier<'a>) {
        self.names.idents.insert(s.imported.name().to_string());
        self.names.idents.insert(s.local.name.to_string());
        // Under another name its calls are not recognised.
        self.resources += i32::from(is_resource(&s.imported.name()) && !is_resource(&s.local.name));
    }

    fn visit_call_expression(&mut self, c: &oxc_ast::ast::CallExpression<'a>) {
        use oxc_ast::ast::{Argument, Expression};
        if let Some(name) = callee_name(&c.callee) {
            let base = name.trim_start_matches('$');
            let arg = |i: usize| c.arguments.get(i).and_then(Argument::as_expression);
            if is_element_call(name) && c.arguments.len() >= 2 {
                // A component's props are its own business: only an
                // element (a tag name, or a tag not known here) counts.
                let component = matches!(
                    arg(0).map(Expression::without_parentheses),
                    Some(Expression::Identifier(id)) if id.name.starts_with(|ch: char| ch.is_ascii_uppercase())
                );
                if !component && arg(1).is_none_or(|p| !static_object(p)) {
                    self.dynamic.extend([
                        Feature::Refs,
                        Feature::Controls,
                        Feature::ElementEvents,
                        Feature::CaptureEvents,
                    ]);
                }
            }
            if base == "createSignal"
                && c.arguments.len() >= 2
                && arg(1).is_none_or(|o| !static_object(o) && !is_hook_state(o))
            {
                self.dynamic.insert(Feature::Persist);
            }
            if is_resource(name)
                && c.arguments.len() <= 2
                && !c.arguments.iter().any(Argument::is_spread)
            {
                self.resources -= 1;
            }
        }
        oxc_ast_visit::walk::walk_call_expression(self, c);
    }
}

/// Parses `text` (as a module, else as TSX) and scans it; None when it
/// does not parse.
fn scan(text: &str) -> Option<Scan> {
    use oxc_ast_visit::Visit;
    krate_frontend::with_allocator(|alloc| {
        for st in [oxc_span::SourceType::mjs(), oxc_span::SourceType::tsx()] {
            let ret = oxc_parser::Parser::new(alloc, text, st).parse();
            if ret.diagnostics.has_errors() {
                continue;
            }
            let mut s = Scan {
                names: Names::default(),
                dynamic: BTreeSet::new(),
                resources: 0,
            };
            s.visit_program(&ret.program);
            if s.resources > 0 {
                s.dynamic.insert(Feature::ResourceOptions);
            }
            return Some(s);
        }
        None
    })
}

/// The features code uses: the names of its parsed code that name them,
/// and element or signal calls whose props or options the build cannot
/// read: props from a variable, a spread or a computed key may hold a ref
/// or a controlled field's value, and a signal's options may ask for
/// persistence.
/// Code that does not parse is taken to use every feature.
pub fn used_by(text: &str) -> BTreeSet<Feature> {
    let Some(s) = scan(text) else {
        return ALL.into_iter().collect();
    };
    let mut out: BTreeSet<Feature> = ALL
        .into_iter()
        .filter(|f| f.used_by_names(&s.names))
        .collect();
    out.extend(s.dynamic);
    out
}

/// The features runtime names use.
pub fn used_by_names<'a>(names: impl IntoIterator<Item = &'a String>) -> BTreeSet<Feature> {
    let names: Vec<&String> = names.into_iter().collect();
    ALL.into_iter()
        .filter(|f| f.exports().iter().any(|e| names.iter().any(|n| n == e)))
        .collect()
}

/// The features client helpers (`krate:client`) use at run time: their
/// own code builds the props (a CSS scope's hidden inputs) or refs.
pub fn used_by_helper(helper: &str) -> Vec<Feature> {
    match helper {
        // A spread on an element applies props only known at run time.
        "spreadRef" => vec![
            Feature::Refs,
            Feature::Controls,
            Feature::ElementEvents,
            Feature::CaptureEvents,
        ],
        h => used_by_one_helper(h).into_iter().collect(),
    }
}

fn used_by_one_helper(helper: &str) -> Option<Feature> {
    match helper {
        "cssScope" | "field" | "selectValue" => Some(Feature::Controls),
        "ref" | "refs" | "bindRef" | "withStatus" | "formStatus" | "imperativeHandle"
        | "createRef" | "classInstance" => Some(Feature::Refs),
        _ => None,
    }
}

/// The features a runtime module in the bundle uses itself, whatever the
/// app does: its code calls a feature's exports. The modules that only
/// pass an app's props and options on (dom.js, signal.js, slots.js) and
/// the feature modules themselves do not count.
pub fn used_by_runtime_module(file: &str, text: &str) -> BTreeSet<Feature> {
    if matches!(
        file,
        "dom.js"
            | "signal.js"
            | "slots.js"
            | "storage.js"
            | "refs.js"
            | "events.js"
            | "resource.js"
            | "resource-options.js"
    ) {
        return BTreeSet::new();
    }
    let Some(s) = scan(text) else {
        return ALL.into_iter().collect();
    };
    ALL.into_iter()
        .filter(|&f| match f {
            // The listeners it adds itself.
            Feature::ElementEvents | Feature::CaptureEvents => f.used_by_names(&s.names),
            f => f.exports().iter().any(|e| s.names.idents.contains(*e)),
        })
        .collect()
}

/// Whether the runtime's own source has `word` as a whole word (a check
/// that a runtime file still has the layout a stand-in is cut from).
fn has_word(text: &str, word: &str) -> bool {
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    let b = text.as_bytes();
    text.match_indices(word).any(|(i, _)| {
        let end = i + word.len();
        (i == 0 || !ident(b[i - 1])) && (end == b.len() || !ident(b[end]))
    })
}

fn stand_in(f: Feature, original: &str) -> Option<String> {
    let fail = |what: &str| {
        format!(
            "throw new Error(\"[krate] {what} was left out of this build: the build found no code that uses it\");"
        )
    };
    match f {
        Feature::Persist => Some(format!(
            "// Signal persistence, left out (see the build's lean runtime).\nexport function resolvePersist() {{ {} }}\nexport function readDurableState() {{ return {{ found: false }}; }}\nexport function readPersisted() {{ return {{ found: false }}; }}\nexport function writePersisted() {{}}\nexport function clearPersisted() {{}}\nexport function subscribePersist() {{ return () => {{}}; }}\n",
            fail("signal persistence")
        )),
        Feature::Refs => {
            let attach = format!(
                "if (ref != null || assign) {{ {} }} return () => {{}};",
                fail("ref support")
            );
            Some(format!(
                "// Refs, left out (see the build's lean runtime).\nexport function krateRefsBatch(fn) {{ return fn(); }}\nexport function krateRefsCommit() {{}}\nexport function krateRefsHold() {{}}\nexport function krateRefsFlush() {{}}\nexport function krateRefsLeave() {{}}\nexport function krateRefsEnter() {{}}\nexport function krateSetRef(ref) {{ const assign = false; {attach} }}\nexport function krateAttachRef(el, ref, assign) {{ {attach} }}\n"
            ))
        }
        Feature::Controls => {
            // The event system stays; the form part goes. krateMountFields
            // (in the kept part) reads TEXT_TYPES, which is kept too.
            let cut = original.find("\n// value tracking and onChange\n")?;
            let text_types = original[cut..]
                .lines()
                .find(|l| l.starts_with("const TEXT_TYPES = "))?;
            let head = &original[..cut];
            // The kept part calls these only for onChange, onBeforeInput
            // and controlled fields.
            for name in ["changePlugin", "beforeInputPlugin", "track", "TEXT_TYPES"] {
                if !has_word(head, name) {
                    return None;
                }
            }
            Some(format!(
                "{head}\n// Form-control semantics, left out (see the build's lean runtime).\n{text_types}\nfunction track() {{}}\nfunction changePlugin() {{}}\nfunction beforeInputPlugin() {{}}\nexport function krateSetControl() {{ {fail} }}\nexport function krateControl() {{ {fail} }}\n",
                fail = fail("form-control support")
            ))
        }
        Feature::ElementEvents | Feature::CaptureEvents => {
            let flag = if f == Feature::ElementEvents {
                "ELEMENT_EVENTS"
            } else {
                "CAPTURE_EVENTS"
            };
            let on = format!("const {flag} = true;");
            // An older runtime keeps them.
            Some(original.replacen(&on, "", 1).replace(
                flag,
                if original.contains(&on) {
                    "false"
                } else {
                    flag
                },
            ))
        }
        Feature::ResourceOptions => {
            // An older runtime has no options.
            if !has_word(original, "optionResource") {
                return Some(original.to_owned());
            }
            let head = "createResource(source, fetcher, options)";
            let test = "if (options)";
            let call = "return optionResource(source, fetcher, options);";
            let at = original.find(call)?;
            let from = original[..at].trim_end().strip_suffix(test)?.len();
            let code = format!("{}{}", &original[..from], &original[at + call.len()..]);
            let code: String = code
                .lines()
                .filter(|l| !(l.starts_with("import ") && l.contains("optionResource")))
                .flat_map(|l| [l, "\n"])
                .collect();
            (code.contains(head) && !has_word(&code, "optionResource"))
                .then(|| code.replace(head, "createResource(source, fetcher)"))
        }
    }
}

/// The virtual modules that replace `features` in the runtime at `dist`,
/// keyed by every path the runtime's files may be loaded from; None when
/// a stand-in cannot be made (an unexpected runtime layout).
pub fn virtual_modules(dist: &Path, features: &BTreeSet<Feature>) -> Option<Vec<(String, String)>> {
    let mut dirs: Vec<PathBuf> = vec![dist.to_path_buf()];
    if let Ok(c) = krate_diag::paths::canonicalize(dist)
        && c != dist
    {
        dirs.push(c);
    }
    // Several features can be of one file.
    let mut files: std::collections::BTreeMap<&str, String> = Default::default();
    for &f in features {
        let original = match files.remove(f.file()) {
            Some(code) => code,
            None => std::fs::read_to_string(dist.join(f.file())).ok()?,
        };
        files.insert(f.file(), stand_in(f, &original)?);
    }
    let mut out = Vec::new();
    for (file, code) in files {
        for d in &dirs {
            let path = krate_diag::paths::native(d.join(file));
            out.push((path.to_string_lossy().into_owned(), code.clone()));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_that_names_a_feature_uses_it() {
        let counter =
            r#"h("button", { class: "btn", onClick: () => setCount((c) => c + 1) }, "+")"#;
        assert!(used_by(counter).is_empty());
        assert_eq!(
            used_by("createSignal(0, { persist: 'k' })"),
            BTreeSet::from([Feature::Persist])
        );
        assert_eq!(
            used_by(r#"h("div", { ref: el })"#),
            BTreeSet::from([Feature::Refs])
        );
        assert_eq!(
            used_by("const r = useRef(null)"),
            BTreeSet::from([Feature::Refs])
        );
        assert!(used_by(r#"h("a", { href: "/" })"#).is_empty());
        assert_eq!(
            used_by(r#"h("input", { value: () => v() })"#),
            BTreeSet::from([Feature::Controls])
        );
        assert_eq!(
            used_by("({ onChange: f })"),
            BTreeSet::from([Feature::Controls])
        );
        // The value of an element read or set by a handler is no prop.
        assert!(used_by("({ onInput: (e) => set(e.currentTarget.value) })").is_empty());
        assert_eq!(
            used_by("({ onScroll: f })"),
            BTreeSet::from([Feature::ElementEvents])
        );
        assert_eq!(
            used_by("({ onClickCapture: f })"),
            BTreeSet::from([Feature::CaptureEvents])
        );
        assert!(used_by("const values = 1").is_empty());
        assert!(used_by("new AbortController()").is_empty());
    }

    /// Only the parsed code counts: comments and the contents of strings
    /// that name a feature do not keep it; real uses do.
    #[test]
    fn comments_and_strings_do_not_count() {
        let quiet = r#"// the value of a ref, checked and persisted: onChange
/* defaultValue, selected, useRef, BeforeInput, persist */
const label = "set a ref, a value, persist it, onChange";
h("p", { title: "value checked ref persist onChange" }, label);"#;
        assert!(used_by(quiet).is_empty(), "{:?}", used_by(quiet));
        // Template text too.
        assert!(used_by("h('p', null, `value ${1} ref`)").is_empty());
        // The same names as code are uses.
        assert_eq!(
            used_by("h('input', { value: v })"),
            BTreeSet::from([Feature::Controls])
        );
        assert_eq!(
            used_by("h('input', { checked: c })"),
            BTreeSet::from([Feature::Controls])
        );
        assert_eq!(
            used_by("h('div', { ref: r })"),
            BTreeSet::from([Feature::Refs])
        );
        assert_eq!(
            used_by("const box = useRef(null)"),
            BTreeSet::from([Feature::Refs])
        );
        assert_eq!(
            used_by("el.onChange = f"),
            BTreeSet::from([Feature::Controls])
        );
        assert_eq!(
            used_by("<input value={v} />"),
            BTreeSet::from([Feature::Controls])
        );
        assert_eq!(used_by("<div ref={r} />"), BTreeSet::from([Feature::Refs]));
        assert_eq!(
            used_by("createSignal(0, { persist: 'k' })"),
            BTreeSet::from([Feature::Persist])
        );
        assert_eq!(
            used_by("import { readPersisted } from 'x'; readPersisted('k')"),
            BTreeSet::from([Feature::Persist])
        );
        // A computed key that is a written-out string is a name too.
        assert_eq!(
            used_by("h('input', { ['value']: v })"),
            BTreeSet::from([Feature::Controls])
        );
        // Code that does not parse keeps everything.
        assert_eq!(used_by("h('input', {"), BTreeSet::from(ALL));
    }

    /// Props and options the build cannot read count as using what they
    /// may hold: package code that builds an element's props, spreads them
    /// or computes a key, and signal options from a variable.
    #[test]
    fn props_the_build_cannot_read_use_refs_and_controls() {
        let both = BTreeSet::from([
            Feature::Refs,
            Feature::Controls,
            Feature::ElementEvents,
            Feature::CaptureEvents,
        ]);
        assert_eq!(
            used_by("import { h } from 'k'; export const f = (attrs) => h('input', attrs);"),
            both
        );
        assert_eq!(
            used_by("const k = 'val' + 'ue'; h('input', { [k]: 'x' });"),
            both
        );
        assert_eq!(used_by("h('input', { ...rest, type: 'text' });"), both);
        assert_eq!(used_by("jsx(tag, props)"), both);
        assert_eq!(used_by("React.createElement('input', p)"), both);
        // The compiled form of a computed key.
        assert_eq!(used_by(r#"$$field("input", $$spread({ [k]: "x" }))"#), both);
        // A literal is read word by word; a component's props are its own.
        assert!(used_by("h('div', { class: 'x', id: 'y' }, 'text')").is_empty());
        assert!(used_by("h('div', null)").is_empty());
        assert!(used_by("h(Card, props)").is_empty());
        assert_eq!(
            used_by("createSignal(0, opts)"),
            BTreeSet::from([Feature::Persist])
        );
        assert!(used_by("createSignal(0, { equals: false })").is_empty());
        // The state of a hook, but not a variable that is only called that.
        assert!(used_by("$createSignal(0, $krateHookState)").is_empty());
        assert_eq!(
            used_by("createSignal(0, krateHookState)"),
            BTreeSet::from([Feature::Persist])
        );
        assert_eq!(
            used_by_helper("spreadRef")
                .into_iter()
                .collect::<BTreeSet<_>>(),
            both
        );
    }

    #[test]
    fn resources_with_options_keep_the_options_module() {
        let options = BTreeSet::from([Feature::ResourceOptions]);
        assert!(used_by("const [u] = createResource(id, load);").is_empty());
        assert!(
            used_by("const [u] = $$createResource(id, load); K.createResource(id, load)")
                .is_empty()
        );
        assert!(used_by("import { createResource } from 'k'; createResource(id, load)").is_empty());
        for code in [
            "createResource(id, load, { key: 'user' })",
            "createResource(id, load, opts)",
            "createResource(...args)",
            "K.createResource(id, load, opts)",
            "const make = createResource; make(id, load, opts)",
            "const make = K['createResource'];",
            "import { createResource as make } from 'k'; make(id, load, opts)",
            "createResource(a, b); createResource(a, b, c)",
            "invalidateResources('user')",
        ] {
            assert_eq!(used_by(code), options, "{code}");
        }
        let old = "export function createResource(source, fetcher) {}\n";
        assert_eq!(
            stand_in(Feature::ResourceOptions, old).as_deref(),
            Some(old)
        );
    }

    #[test]
    fn the_event_system_keeps_everything_but_form_controls() {
        let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/runtime/dist");
        let Ok(events) = std::fs::read_to_string(dist.join("events.js")) else {
            eprintln!("skipped: packages/runtime is not built");
            return;
        };
        let lean = stand_in(Feature::Controls, &events).expect("events.js has the form part");
        assert!(lean.contains("export function krateOn(") && lean.contains("const TEXT_TYPES = "));
        assert!(!lean.contains("function radioGroup(") && !lean.contains("function setSelect("));
        let resource = std::fs::read_to_string(dist.join("resource.js")).unwrap();
        let lean = stand_in(Feature::ResourceOptions, &resource).unwrap();
        assert!(!lean.contains("resource-options.js") && !lean.contains("(options)"));
        for f in ALL {
            let original = std::fs::read_to_string(dist.join(f.file())).unwrap();
            let lean = stand_in(f, &original).unwrap();
            assert!(scan(&lean).is_some(), "{f:?} does not parse");
            // Every export of the runtime module is still exported.
            for line in original.lines() {
                if let Some(rest) = line.strip_prefix("export function ") {
                    let name = &rest[..rest.find('(').unwrap()];
                    assert!(
                        lean.contains(&format!("export function {name}(")),
                        "{name} in {f:?}"
                    );
                }
            }
        }
    }
}
