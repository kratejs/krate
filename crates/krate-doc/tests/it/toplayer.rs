//! The top layer: popovers and modal dialogs (`krate_doc::toplayer`).

use krate_doc::toplayer::{self, PopoverKind};
use krate_doc::{Doc, Options};

const PAGE: &str = r#"<!doctype html><html><head><title>t</title></head><body>
<button id="open" popovertarget="menu">Menu</button>
<div id="menu" popover><button id="sub-btn" popovertarget="sub">More</button><div id="sub" popover="auto"><a id="deep" href="/">x</a></div></div>
<div id="tip" popover="manual">tip</div>
<form><button id="submit" popovertarget="tip">in a form</button></form>
<dialog id="d"><input id="field"></dialog>
<p><button id="outside">outside</button></p>
</body></html>"#;

fn doc() -> Doc {
    let mut opts = Options::new("/nonexistent", "index.html");
    opts.viewport = (800, 600);
    opts.fonts.system = true;
    Doc::load(PAGE, &opts)
}

#[test]
fn popover_state_and_stack() {
    let mut doc = doc();
    let menu = doc.select("#menu").unwrap();
    let sub = doc.select("#sub").unwrap();
    let tip = doc.select("#tip").unwrap();
    let open = doc.select("#open").unwrap();
    let d = doc.inner();
    assert_eq!(toplayer::popover_kind(d, menu), Some(PopoverKind::Auto));
    assert_eq!(toplayer::popover_kind(d, tip), Some(PopoverKind::Manual));
    // A popovertarget button names its popover; one in a form submits.
    assert_eq!(
        toplayer::invoked(d, open),
        Some((menu, "toggle".to_string()))
    );
    let submit = doc.select("#submit").unwrap();
    assert_eq!(toplayer::invoked(doc.inner(), submit), None);

    toplayer::set_popover_open(doc.inner_mut(), menu, true, Some(open));
    toplayer::set_popover_open(doc.inner_mut(), sub, true, None);
    toplayer::set_popover_open(doc.inner_mut(), tip, true, None);
    doc.resolve();
    let d = doc.inner();
    assert!(d.matches_selector(menu, ":popover-open").unwrap());
    assert_eq!(toplayer::auto_stack(d), vec![menu, sub]);
    // A click inside the nested popover keeps both; one outside closes
    // both, topmost first; the manual popover stays.
    let deep = doc.select("#deep").unwrap();
    let outside = doc.select("#outside").unwrap();
    let d = doc.inner();
    assert!(toplayer::light_dismiss(d, deep).is_empty());
    assert_eq!(toplayer::light_dismiss(d, outside), vec![sub, menu]);
    // The invoker belongs to the popover it opened.
    assert_eq!(toplayer::popover_ancestor(d, open), Some(menu));
    assert_eq!(toplayer::hide_until(d, Some(menu)), vec![sub]);
    // A closed popover is not displayed.
    toplayer::set_popover_open(doc.inner_mut(), sub, false, None);
    doc.resolve();
    assert!(!doc.inner().matches_selector(sub, ":popover-open").unwrap());
    assert_eq!(doc.inner().resolved_style_value(sub, "display"), "none");
}

#[test]
fn modal_dialog_makes_the_page_inert() {
    let mut doc = doc();
    let dialog = doc.select("#d").unwrap();
    let field = doc.select("#field").unwrap();
    let outside = doc.select("#outside").unwrap();
    assert!(krate_doc::focusable(doc.inner(), outside).is_some());
    krate_doc::dom::set_attribute(doc.inner_mut(), dialog, "open", "");
    toplayer::set_modal(doc.inner_mut(), dialog, true);
    doc.resolve();
    let d = doc.inner();
    assert_eq!(toplayer::top_modal(d), Some(dialog));
    assert!(d.matches_selector(dialog, ":modal").unwrap());
    assert!(krate_doc::focusable(d, outside).is_none());
    assert!(krate_doc::focusable(d, field).is_some());
    assert_eq!(toplayer::dialog_focus_target(d, dialog), field);
    toplayer::set_modal(doc.inner_mut(), dialog, false);
    assert!(krate_doc::focusable(doc.inner(), outside).is_some());
}
