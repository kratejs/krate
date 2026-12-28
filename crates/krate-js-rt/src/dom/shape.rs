//! Members on the interfaces where a browser and the script engine have them.
//! The tables of the runtime are by what they do; this puts them in place.

use super::*;

/// Gives the members of `from` to each of `to`, and takes them from `from`
/// unless `keep`.
fn give(cx: Cx<'_>, from: H, to: &[H], keep: bool, names: &str) {
    let source = cx.proto(P::Host(from));
    for name in names.split_whitespace() {
        let a = cx.atom(name);
        let Some((slot, flags)) = source.shape.get().find(a) else {
            debug_assert!(false, "no member `{name}` to give");
            continue;
        };
        let value = source.slot(slot);
        for h in to {
            cx.define(cx.proto(P::Host(*h)), a, value, flags);
        }
        if !keep {
            let _ = cx.delete(source, a);
        }
    }
}

pub(super) fn install(cx: Cx<'_>) {
    for h in [H::Element, H::Document] {
        cx.add_methods(cx.proto(P::Host(h)), BY_NAME);
    }
    cx.add_methods(cx.proto(P::Host(H::Element)), SCROLLING);
    // `ParentNode`.
    give(
        cx,
        H::Node,
        &[H::Element, H::Document, H::Fragment],
        false,
        "children childElementCount firstElementChild lastElementChild append prepend \
         replaceChildren querySelector querySelectorAll",
    );
    // `ChildNode` and `NonDocumentTypeChildNode`.
    give(
        cx,
        H::Node,
        &[H::Element, H::CharacterData],
        false,
        "nextElementSibling previousElementSibling before after replaceWith remove",
    );
    give(
        cx,
        H::Node,
        &[H::CharacterData],
        false,
        "data length appendData insertData deleteData replaceData substringData",
    );
    give(cx, H::Node, &[H::Text], false, "splitText");
    give(cx, H::Node, &[H::HtmlElement], false, "isContentEditable");
    give(
        cx,
        H::Element,
        &[H::SvgElement],
        true,
        "blur focus dataset style tabIndex",
    );
    give(
        cx,
        H::Element,
        &[H::HtmlElement],
        false,
        "blur click focus hidden tabIndex contentEditable dataset style lang title \
         offsetLeft offsetTop offsetWidth offsetHeight offsetParent",
    );
}
