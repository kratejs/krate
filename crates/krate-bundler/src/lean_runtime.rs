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
}

pub const ALL: [Feature; 3] = [Feature::Persist, Feature::Refs, Feature::Controls];

impl Feature {
    fn file(self) -> &'static str {
        match self {
            Feature::Persist => "storage.js",
            Feature::Refs => "refs.js",
            Feature::Controls => "events.js",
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
        }
    }

    /// Whether code may use the feature (conservative: a word that names
    /// it anywhere counts).
    fn used_by(self, text: &str) -> bool {
        match self {
            Feature::Persist => text.contains("persist") || text.contains("Persist"),
            Feature::Refs => {
                has_word(text, "ref")
                    || has_word(text, "refs")
                    || ends_word(text, "Ref")
                    || text.contains("withStatus")
                    || text.contains("krateSpread")
                    || text.contains("imperativeHandle")
            }
            Feature::Controls => {
                [
                    "value",
                    "checked",
                    "selected",
                    "defaultValue",
                    "defaultChecked",
                ]
                .iter()
                .any(|w| has_word(text, w))
                    || text.contains("Change")
                    || text.contains("BeforeInput")
                    || text.contains("krateControl")
                    || text.contains("krateSetControl")
            }
        }
    }
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn has_word(text: &str, word: &str) -> bool {
    let b = text.as_bytes();
    text.match_indices(word).any(|(i, _)| {
        let end = i + word.len();
        (i == 0 || !is_ident(b[i - 1])) && (end == b.len() || !is_ident(b[end]))
    })
}

/// A word that ends with `suffix` (`useRef`, `nodeRef`).
fn ends_word(text: &str, suffix: &str) -> bool {
    let b = text.as_bytes();
    text.match_indices(suffix).any(|(i, _)| {
        let end = i + suffix.len();
        end == b.len() || !is_ident(b[end])
    })
}

/// The features code uses: the words that name them, and props or
/// options the build cannot read (see [`dynamic_uses`]).
pub fn used_by(text: &str) -> BTreeSet<Feature> {
    let mut out: BTreeSet<Feature> = ALL.into_iter().filter(|f| f.used_by(text)).collect();
    if out.len() < ALL.len() {
        out.extend(dynamic_uses(text));
    }
    out
}

/// Element and signal calls whose props or options are not a literal the
/// build can read: an element's props from a variable, a spread or a
/// computed key may hold a ref or a controlled field's value, and a
/// signal's options may ask for persistence. Code that does not parse as
/// JavaScript is taken to use every feature.
pub fn dynamic_uses(text: &str) -> BTreeSet<Feature> {
    use oxc_ast::ast::{Argument, Expression, ObjectPropertyKind};
    use oxc_ast_visit::{Visit, walk};
    if !(text.contains('(')) {
        return BTreeSet::new();
    }
    struct Scan {
        out: BTreeSet<Feature>,
    }
    /// An object literal whose keys are all written out.
    fn static_object(e: &Expression<'_>) -> bool {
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
    fn callee_name<'a>(e: &'a Expression<'a>) -> Option<&'a str> {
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
    impl<'a> Visit<'a> for Scan {
        fn visit_call_expression(&mut self, c: &oxc_ast::ast::CallExpression<'a>) {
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
                    let props = arg(1).is_none_or(|p| !static_object(p));
                    if props && !component {
                        self.out.insert(Feature::Refs);
                        self.out.insert(Feature::Controls);
                    }
                }
                if base == "createSignal"
                    && c.arguments.len() >= 2
                    && arg(1).is_none_or(|o| !static_object(o))
                {
                    self.out.insert(Feature::Persist);
                }
            }
            walk::walk_call_expression(self, c);
        }
    }
    let alloc = oxc_allocator::Allocator::default();
    let ret = oxc_parser::Parser::new(&alloc, text, oxc_span::SourceType::mjs()).parse();
    if ret.diagnostics.has_errors() {
        let ret = oxc_parser::Parser::new(&alloc, text, oxc_span::SourceType::tsx()).parse();
        if ret.diagnostics.has_errors() {
            return ALL.into_iter().collect();
        }
        let mut s = Scan {
            out: BTreeSet::new(),
        };
        s.visit_program(&ret.program);
        return s.out;
    }
    let mut s = Scan {
        out: BTreeSet::new(),
    };
    s.visit_program(&ret.program);
    s.out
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
        "spreadRef" => vec![Feature::Refs, Feature::Controls],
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
        "dom.js" | "signal.js" | "slots.js" | "storage.js" | "refs.js" | "events.js"
    ) {
        return BTreeSet::new();
    }
    ALL.into_iter()
        .filter(|f| f.exports().iter().any(|e| has_word(text, e)))
        .collect()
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
    }
}

/// The virtual modules that replace `features` in the runtime at `dist`,
/// keyed by every path the runtime's files may be loaded from; None when
/// a stand-in cannot be made (an unexpected runtime layout).
pub fn virtual_modules(dist: &Path, features: &BTreeSet<Feature>) -> Option<Vec<(String, String)>> {
    let mut dirs: Vec<PathBuf> = vec![dist.to_path_buf()];
    if let Ok(c) = std::fs::canonicalize(dist)
        && c != dist
    {
        dirs.push(c);
    }
    let mut out = Vec::new();
    for &f in features {
        let original = std::fs::read_to_string(dist.join(f.file())).ok()?;
        let code = stand_in(f, &original)?;
        for d in &dirs {
            out.push((
                d.join(f.file()).to_string_lossy().into_owned(),
                code.clone(),
            ));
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
            used_by("{ onChange: f }"),
            BTreeSet::from([Feature::Controls])
        );
        assert!(used_by("const values = 1").is_empty());
        assert!(used_by("new AbortController()").is_empty());
    }

    /// Props and options the build cannot read count as using what they
    /// may hold: package code that builds an element's props, spreads them
    /// or computes a key, and signal options from a variable.
    #[test]
    fn props_the_build_cannot_read_use_refs_and_controls() {
        let both = BTreeSet::from([Feature::Refs, Feature::Controls]);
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
        assert_eq!(
            used_by_helper("spreadRef"),
            vec![Feature::Refs, Feature::Controls]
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
        for f in ALL {
            let original = std::fs::read_to_string(dist.join(f.file())).unwrap();
            let lean = stand_in(f, &original).unwrap();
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
