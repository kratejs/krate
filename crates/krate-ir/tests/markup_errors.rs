//! Markup React rejects is a build error with Go's wording
//! (irtree/htmlemit.go CheckElementMarkup, renderer/ssreval.go renderValue),
//! not a silent drop.

mod common;

use common::*;
use krate_ir::{Module, compile_page};
use oxc_allocator::Allocator;

/// The page's diagnostics as `line:col message | hint`.
fn errors(src: &str) -> Vec<String> {
    let ctx = context();
    let alloc = Allocator::default();
    let module = Module::parse(&alloc, "page.tsx", src, &ctx.tiers).expect("parse");
    let ir = compile_page(&ctx, &alloc, &module, &[]).expect("compile");
    ir.diagnostics
        .iter()
        .map(|d| format!("{}:{} {} | {}", d.line, d.col, d.message, d.hint))
        .collect()
}

#[test]
fn void_element_with_children() {
    let e = errors("export default function Page(){ return <div><img src=\"a.png\">x</img><br>\n</br></div>; }");
    assert_eq!(
        e,
        vec![
            "1:45 <img> is a void element and cannot have children | write it self-closing as <img />; move the content next to it"
        ],
        "a newline-only child is not content"
    );
}

#[test]
fn invalid_attribute_name() {
    let e = errors("export default function Page(){ return <div {...{}} a$b=\"x\" data-ok=\"1\" onClick={() => 1} htmlFor=\"a\" />; }");
    assert_eq!(
        e,
        vec![
            "1:53 invalid attribute name \"a$b\" on <div> | attribute names may contain letters, digits, '-', '_', '.' and ':' and must not start with a digit, '-' or '.'"
        ]
    );
}

#[test]
fn invalid_element_name() {
    // A string tag held in a variable reaches the HTML as written.
    let e = errors("export default function Page(){ const T = \"1bad\"; return <section><T /></section>; }");
    assert_eq!(
        e,
        vec![
            "1:67 invalid element name \"1bad\" | element names must start with a letter and contain only letters, digits, '-', '_', '.' or ':'"
        ]
    );
}

#[test]
fn server_action_used_as_a_tag_names_the_binding() {
    let e = errors(
        r#"const LocaleProvider = "/app/__krate/action/a123456789012345678";
export default function Page(){ return <LocaleProvider><p>Home</p></LocaleProvider>; }"#,
    );
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(
        e[0].contains("<LocaleProvider> resolves to a server action"),
        "{e:?}"
    );
    assert!(e[0].contains(".server.tsx"));
    assert!(!e[0].contains("__krate/action") && !e[0].contains("a123456789012345678"));
    assert!(
        errors(
            r#"const save = "/app/__krate/action/a123456789012345678";
export default function Page(){ return <form action={save}><button>Save</button></form>; }"#
        )
        .is_empty()
    );
}

#[test]
fn object_child() {
    let e = errors("export default function Page(){ const user = { name: \"a\" }; return <p>{user}</p>; }");
    assert_eq!(
        e,
        vec![
            "1:72 objects are not valid as a JSX child (found `user`) | render a property of the object, or map it to elements"
        ]
    );
    // Functions, promises and markup are not errors.
    assert!(errors("export default function Page(){ const f = () => 1; return <p>{f}{[<b key=\"1\" />, 2]}</p>; }").is_empty());
    assert!(errors("export default function Page(){ const p = { then(r) { r(1); } }; return <p>{p}</p>; }").is_empty());
}

#[test]
fn valid_markup_has_no_errors() {
    assert!(errors("export default function Page(){ return <svg viewBox=\"0 0 1 1\"><foreignObject><x-el data-a=\"1\" xlinkHref=\"#a\" /></foreignObject></svg>; }").is_empty());
    let html = render_source(&context(), "page.tsx", "export default function Page(){ return <input value=\"a\" />; }", false).unwrap();
    assert_eq!(html, "<input value=\"a\"/>");
}
