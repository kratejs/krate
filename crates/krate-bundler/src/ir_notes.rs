//! What krate-ir could not render, reported as Go reports it: an element
//! type the build cannot resolve (KR8320, KR8321), a lazy module without
//! a default component (KR4007), a child with no build-time value
//! (KR8011) and a component the build could not run (KR8352).
//!
//! What a runtime component leaves out is filled in per request. What a
//! component that hydrates leaves out is filled in by the browser: crawlers
//! and visitors without JavaScript miss it and others see it appear, so
//! the page's HTML must not lack it silently (KR8011). Go fails the build
//! for most of these; krate-ir renders what it can, so they are warnings.

use krate_diag::{Diagnostic, Severity};
use krate_ir::ModuleSet;
use krate_ir::ir::PageIr;
use oxc_span::Span;

/// Go's hint for a value a build-time render needs (KR8352).
const UNKNOWN_HINT: &str = "signal-less components are rendered to static HTML at build time, so every value they render must be a prop, a local, or a module constant; if it changes after load, give the component state (createSignal or useState) so it hydrates, or use a *.runtime.tsx component for a per-request value";

fn at(set: &ModuleSet<'_>, module: &str, span: Span) -> Option<(i64, i64, String)> {
    let m = set.get(set.index_of(module)?);
    let text = m
        .source
        .get(span.start as usize..span.end as usize)?
        .to_owned();
    // A tag name is reported at its element's `<`, as Go reports it.
    let span = if span.start > 0 && m.source.as_bytes()[span.start as usize - 1] == b'<' {
        Span::new(span.start - 1, span.end)
    } else {
        span
    };
    Some((
        m.line_of(span.start) as i64,
        m.col_of(span.start) as i64,
        text,
    ))
}

fn warn(module: &str, (line, col): (i64, i64), code: &str, msg: String, hint: &str) -> Diagnostic {
    let d = Diagnostic::error(msg)
        .with_span(module, line, col)
        .with_hint(hint)
        .with_severity(Severity::Warning);
    if code.is_empty() {
        d
    } else {
        d.with_code(code)
    }
}

/// The warnings for a page rendered at build time.
pub fn page(ir: &PageIr<'_>, set: &ModuleSet<'_>, native: bool) -> Vec<Diagnostic> {
    let mut out: Vec<Diagnostic> = Vec::new();
    for u in ir.unsupported.iter().filter(|u| !u.client) {
        let Some((line, col, text)) = at(set, &u.module, u.span) else {
            continue;
        };
        let pos = (line, col);
        let r = u.reason.as_str();
        let tag = r
            .strip_prefix('<')
            .and_then(|r| r.split_once('>'))
            .map(|(t, _)| t);
        let d = match (tag, r) {
            // The tag names nothing: the source lint reports it.
            (_, r) if r.ends_with("is not defined") => continue,
            // Markup errors are krate-ir's own diagnostics.
            (_, r) if r.starts_with("invalid tag") => continue,
            (Some(t), _) if t.contains('.') => warn(
                &u.module,
                pos,
                "KR8321",
                format!("<{t}> does not resolve to a component"),
                &format!(
                    "check that the module exports `{}` as a function component (a namespace import follows `export {{ X }} from` and `export *` barrels), or import it by name",
                    t.rsplit('.').next().unwrap_or(t)
                ),
            ),
            (Some(t), _) => warn(
                &u.module,
                pos,
                "KR8320",
                format!(
                    "<{t}> is an element type held in a variable the build cannot resolve to one tag"
                ),
                "pass the tag as a string the build can see (a const, a prop or its default), render each case as its own element, or choose the tag per request in a *.runtime.tsx component",
            ),
            (None, r) if r.starts_with("lazy module default") => warn(
                &u.module,
                pos,
                "KR4007",
                format!(
                    "lazy() component {text}: its module has no default export that is a component"
                ),
                "export the component with `export default function Name()`, or map a named export with .then((m) => ({ default: m.Name }))",
            ),
            (None, "value cannot be rendered as a child") => warn(
                &u.module,
                pos,
                "KR8011",
                format!(
                    "`{{{text}}}` has no value at build time and no client code fills it in: it renders as empty text"
                ),
                "compute it from values the build can see, keep it in state or an effect, or make the component interactive",
            ),
            (None, r) => warn(
                &u.module,
                pos,
                "",
                format!("`{text}` is left out of the page: {r}"),
                "compute it from values the build can see, keep it in state or an effect, or make the component interactive",
            ),
        };
        if !out.contains(&d) {
            out.push(d);
        }
    }
    let content = ir
        .left_out
        .iter()
        .map(|(module, span)| (module, span, None));
    let attrs = ir
        .left_out_attrs
        .iter()
        .map(|(module, span, name)| (module, span, Some(name.as_str())));
    // Nothing reads the files of an app but its own windows, and what they get
    // from the host is never there at build time.
    for (module, span, attr) in content.chain(attrs).filter(|_| !native) {
        let Some((line, col, text)) = at(set, module, *span) else {
            continue;
        };
        // A package's component is not the project's to change, and the
        // reasons above say more.
        if krate_frontend::resolve::in_node_modules(module)
            || ir
                .unsupported
                .iter()
                .any(|u| !u.client && u.module == *module && u.span == *span)
        {
            continue;
        }
        let mut short: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if short.chars().count() > 60 {
            short = short.chars().take(57).collect::<String>() + "...";
        }
        let what = match attr {
            None => format!("`{short}` is missing from the page's HTML: it has"),
            Some("...") => {
                format!("the attributes of `{short}` are missing from the page's HTML: it has")
            }
            Some(name) => {
                format!("the `{name}` attribute is missing from the page's HTML: `{short}` has")
            }
        };
        let w = warn(
            module,
            (line, col),
            "KR8011",
            format!(
                "{what} no value at build time, so it only appears once the browser has run the page's script"
            ),
            "compute it from values the build can run (constants, props, project functions that read no browser globals), or start from a value and read the browser's in an effect",
        );
        if !out.contains(&w) {
            out.push(w);
        }
    }
    for d in ir.declined.iter().filter(|d| !d.client) {
        let Some((line, col, _)) = at(set, &d.module, d.span) else {
            continue;
        };
        let w = warn(
            &d.module,
            (line, col),
            "KR8352",
            format!(
                "cannot evaluate <{}> at build time: {} (in its render); the page has only the part the build could render",
                d.component, d.reason
            ),
            UNKNOWN_HINT,
        );
        if !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_locations_require_valid_source_boundaries() {
        let alloc = oxc_allocator::Allocator::default();
        let mut set = ModuleSet::new();
        let file = "child.tsx";
        set.add_entry(&alloc, file, "/*é*/<Tag/>", &Default::default())
            .unwrap();
        assert_eq!(at(&set, file, Span::new(23938, 23943)), None);
        assert_eq!(at(&set, file, Span::new(3, 5)), None);
        assert_eq!(at(&set, file, Span::new(7, 10)).unwrap().2, "Tag");
    }
}
