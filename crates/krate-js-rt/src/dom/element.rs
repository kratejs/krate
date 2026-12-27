use super::exotic::{declarations, value_of};
use super::events::{class_proto, dispatch, make_event};
use super::*;

pub(super) fn click<'g>(cx: Cx<'g>, this: V<'g>, trusted_detail: Option<f64>) -> R<'g> {
    let id = id_of(cx, this)?;
    if host(cx).attribute(id, "disabled").is_some() {
        return Ok(V::Undef);
    }
    // Labels forward the click count. Keyboard activation has a count of zero.
    let init = if let Some(detail) = trusted_detail {
        let init = cx.object();
        cx.define(init, cx.atom("detail"), V::Num(detail), 7);
        V::Obj(init)
    } else {
        V::Undef
    };
    let click = make_event(cx, H::UiEvent, cx.atom("click"), true, true, init)?;
    if trusted_detail.is_some() {
        super::events::trust(cx, click)?;
    }
    deliver_click(cx, this, id, click)?;
    Ok(V::Undef)
}

/// A click event of the mouse's kind with what it does: a checkbox changes
/// before the listeners run, and the rest follows when none prevented it.
/// False when one did.
pub(super) fn deliver_click<'g>(
    cx: Cx<'g>,
    this: V<'g>,
    id: NodeId,
    click: V<'g>,
) -> R<'g, bool> {
    let checked = host(cx).checked(id);
    if let Some(on) = checked {
        host(cx).set_checked(id, !on);
    }
    let go = dispatch(cx, this, click)?;
    if go && checked.is_none() {
        // The dialog of a file input, which pages often hide behind a button.
        host(cx).editing("pickFiles", &[id.0 as f64], &[]);
        let detail = match cx.get_named(click, "detail")? {
            V::Num(n) => n,
            _ => 0.0,
        };
        cx.activate(id, detail);
    }
    if let Some(on) = checked {
        if go {
            fire(cx, this, H::UiEvent, "input", true)?;
            fire(cx, this, H::Event, "change", true)?;
        } else {
            host(cx).set_checked(id, on);
        }
    }
    Ok(go)
}

fn capture<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], on: bool) -> R<'g> {
    let pointer = cx.to_num(arg(args, 0))?;
    host(cx).capture_pointer(id_of(cx, this)?, pointer as u32, on);
    Ok(V::Undef)
}

/// Remembers what a text control holds as it gets the focus.
pub(super) fn hold(cx: Cx<'_>, id: NodeId) {
    let text = match host(cx).local_name(id).as_str() {
        "textarea" => true,
        "input" => !matches!(
            host(cx).attribute(id, "type").unwrap_or_default().to_ascii_lowercase().as_str(),
            "checkbox" | "radio" | "button" | "submit" | "reset" | "file" | "image" | "hidden" | "range" | "color"
        ),
        _ => false,
    };
    let held = text.then(|| (id, host(cx).value(id).unwrap_or_default()));
    dom(cx).held.replace(held);
}

/// Sets the value of a control for a script. `change` is measured from what a
/// script sets, unless the user has typed since.
pub(crate) fn set_value(cx: Cx<'_>, id: NodeId, text: &str) {
    let unedited = matches!(
        &*dom(cx).held.borrow(),
        Some((held, was)) if *held == id && host(cx).value(id).as_ref() == Some(was)
    );
    host(cx).set_value(id, text);
    if unedited {
        hold(cx, id);
    }
}

/// `change` for a control that a script takes the focus from with another
/// value than it had; the renderer says it for what the user does.
pub(super) fn changed<'g>(cx: Cx<'g>, this: V<'g>, id: NodeId) -> R<'g, ()> {
    let now = host(cx).value(id).unwrap_or_default();
    let due = matches!(&*dom(cx).held.borrow(), Some((held, was)) if *held == id && *was != now);
    if due {
        dom(cx).held.replace(None);
        let change = make_event(cx, H::Event, cx.atom("change"), true, false, V::Undef)?;
        let change = super::events::trust(cx, change)?;
        dispatch(cx, this, change)?;
    }
    Ok(())
}

pub(super) fn focus<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g> {
    let id = id_of(cx, this)?;
    flush(cx);
    let old = host(cx).active();
    if host(cx).focus(id) == 1 {
        if let Some(old) = old {
            let was = old;
            let old = node(cx, old);
            changed(cx, old, was)?;
            fire_focus(cx, old, "blur", Some(id))?;
            fire_focus(cx, old, "focusout", Some(id))?;
        }
        hold(cx, id);
        fire_focus(cx, this, "focus", old)?;
        fire_focus(cx, this, "focusin", old)?;
    }
    Ok(V::Undef)
}

/// The name of an attribute as an element of HTML keeps it.
pub(super) fn attr_name<'g>(cx: Cx<'g>, id: NodeId, v: V<'g>) -> R<'g, String> {
    let s = cx.to_js(v)?;
    let upper = s
        .ascii()
        .is_none_or(|s| s.bytes().any(|b| b.is_ascii_uppercase()));
    let html = || host(cx).node_type(id) == 1 && host(cx).namespace(id) == HTML;
    Ok(if upper && html() {
        s.utf8().to_ascii_lowercase()
    } else {
        s.utf8().into_owned()
    })
}

pub(super) fn attr<'g>(cx: Cx<'g>, this: V<'g>, name: &str) -> R<'g> {
    let id = id_of(cx, this)?;
    let v = host(cx).attribute(id, name);
    Ok(cx.str(&v.unwrap_or_default()))
}
pub(super) fn set_attr<'g>(cx: Cx<'g>, this: V<'g>, name: &str, v: V<'g>) -> R<'g> {
    let (id, s) = (id_of(cx, this)?, cx.to_js(v)?);
    put_attribute(cx, id, name, Some(&s.utf8()));
    Ok(V::Undef)
}
pub(super) fn flag<'g>(cx: Cx<'g>, this: V<'g>, name: &str) -> R<'g> {
    let id = id_of(cx, this)?;
    Ok(V::Bool(host(cx).attribute(id, name).is_some()))
}
pub(super) fn set_flag<'g>(cx: Cx<'g>, this: V<'g>, name: &str, v: V<'g>) -> R<'g> {
    let id = id_of(cx, this)?;
    put_attribute(cx, id, name, v.truthy().then_some(""));
    Ok(V::Undef)
}
macro_rules! reflect {
    ($($name:literal = $attr:literal)* ; $($flag:literal = $fattr:literal)*) => {
        props! {
            $($name |cx, this| attr(cx, this, $attr), set |cx, this, v| set_attr(cx, this, $attr, v);)*
            $($flag |cx, this| flag(cx, this, $fattr), set |cx, this, v| set_flag(cx, this, $fattr, v);)*
        }
    };
}
pub(super) static REFLECTED: Props = reflect! {
    "id" = "id" "className" = "class" "title" = "title" "name" = "name" "type" = "type"
    "rel" = "rel" "lang" = "lang" "defaultValue" = "value" "htmlFor" = "for" "download" = "download" "placeholder" = "placeholder";
    "disabled" = "disabled" "hidden" = "hidden" "multiple" = "multiple" "open" = "open" "defaultChecked" = "checked"
    "defaultSelected" = "selected" "required" = "required" "readOnly" = "readonly"
};

pub(super) static ELEMENT_PROPS: Props = props! {
    "localName" |cx, this| { let id = id_of(cx, this)?; Ok(cx.atom_value(cx.atom(&host(cx).local_name(id)))) };
    "tagName" |cx, this| {
        let id = id_of(cx, this)?;
        let tag = host(cx).local_name(id);
        Ok(cx.atom_value(cx.atom(&tag.to_uppercase())))
    };
    "namespaceURI" |cx, this| {
        let id = id_of(cx, this)?;
        let ns = Some(host(cx).namespace(id)).filter(|n| !n.is_empty());
        Ok(str_or_null(cx, ns))
    };
    "attributes" |cx, this| {
        let id = id_of(cx, this)?;
        let all = host(cx).attributes(id);
        Ok(cx.array(all.as_chunks::<2>().0.iter().map(|a| {
            let o = cx.object();
            cx.define(o, cx.names.name, cx.str(&a[0]), 7);
            cx.define(o, cx.names.value, cx.str(&a[1]), 7);
            V::Obj(o)
        }).collect()))
    };
    "innerHTML" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(cx.str(&host(cx).inner_html(host(cx).template_contents(id).unwrap_or(id))))
    }, set |cx, this, v| {
        let id = id_of(cx, this)?;
        let html = if v.nullish() { String::new() } else { cx.to_string(v)? };
        let to = host(cx).template_contents(id).unwrap_or(id);
        // One record with what left and what came.
        let removed = observed(cx).then(|| host(cx).children(to));
        remove_kids_silently(cx, to);
        if !html.is_empty() {
            let f = host(cx).parse_fragment(Some(id), &html);
            host(cx).insert(to, f, None);
            host(cx).drop_tree(f);
        }
        if let Some(removed) = removed {
            let added = host(cx).children(to);
            if !added.is_empty() || !removed.is_empty() {
                record(cx, Change::Children(to, &added, &removed, None, None));
            }
        }
        Ok(V::Undef)
    };
    "outerHTML" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(cx.str(&host(cx).outer_html(id)))
    }, set |cx, this, v| {
        let id = id_of(cx, this)?;
        let Some(parent) = host(cx).parent(id) else {
            return Ok(V::Undef);
        };
        let context = (host(cx).node_type(parent) == 1).then_some(parent);
        let html = cx.to_string(v)?;
        let fragment = new_node(cx, host(cx).parse_fragment(context, &html));
        cx.call_named(this, "replaceWith", &[fragment])?;
        Ok(V::Undef)
    };
    "content" |cx, this| {
        let id = id_of(cx, this)?;
        if let Some(c) = host(cx).template_contents(id) {
            dom(cx).templates.set(true);
            return Ok(node(cx, c));
        }
        attr(cx, this, "content")
    }, set |cx, this, v| set_attr(cx, this, "content", v);
    "dataset" |cx, this| Ok(V::Obj(cx.alloc(P::Host(H::Dataset), Kind::Host(HostKind::Dataset(id_of(cx, this)?)))));
    "style" |cx, this| Ok(V::Obj(cx.alloc(P::Host(H::Style), Kind::Host(HostKind::Style(id_of(cx, this)?))))),
        set |cx, this, v| set_attr(cx, this, "style", v);
    "contentEditable" |cx, this| {
        let id = id_of(cx, this)?;
        let value = host(cx).attribute(id, "contenteditable").map(|v| v.to_ascii_lowercase());
        Ok(cx.str(match value.as_deref() {
            Some("" | "true") => "true",
            Some("false") => "false",
            Some("plaintext-only") => "plaintext-only",
            _ => "inherit",
        }))
    }, set |cx, this, v| {
        let value = cx.to_string(v)?.to_ascii_lowercase();
        match value.as_str() {
            "inherit" => {
                put_attribute(cx, id_of(cx, this)?, "contenteditable", None);
                Ok(V::Undef)
            }
            "true" | "false" | "plaintext-only" => set_attr(cx, this, "contenteditable", cx.str(&value)),
            _ => error(cx, "SyntaxError", "contentEditable is 'true', 'false', 'plaintext-only' or 'inherit'"),
        }
    };
    "classList" |cx, this| Ok(V::Obj(cx.alloc(P::Host(H::ClassList), Kind::Host(HostKind::ClassList(id_of(cx, this)?, Tokens::Class))))),
        set |cx, this, v| set_attr(cx, this, "class", v);
    "relList" |cx, this| {
        let id = id_of(cx, this)?;
        if !matches!(host(cx).local_name(id).as_str(), "a" | "area" | "form" | "link") {
            return Ok(V::Undef);
        }
        let list = Kind::Host(HostKind::ClassList(id, Tokens::Rel));
        Ok(V::Obj(cx.alloc(P::Host(H::ClassList), list)))
    }, set |cx, this, v| set_attr(cx, this, "rel", v);
    "value" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(host(cx).value(id).map_or(V::Undef, |v| cx.str(&v)))
    }, set |cx, this, v| {
        let (id, s) = (id_of(cx, this)?, if v.nullish() { cx.str("") } else { v });
        let s = cx.to_js(s)?;
        set_value(cx, id, &s.utf8());
        Ok(V::Undef)
    };
    "checked" |cx, this| {
        let id = id_of(cx, this)?;
        let on = host(cx).checked(id).unwrap_or_else(|| host(cx).attribute(id, "checked").is_some());
        Ok(V::Bool(on))
    }, set |cx, this, v| { let id = id_of(cx, this)?; host(cx).set_checked(id, v.truthy()); Ok(V::Undef) };
    "selected" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(V::Bool(host(cx).option_selected(id).unwrap_or(false)))
    }, set |cx, this, v| {
        let id = id_of(cx, this)?;
        host(cx).set_option_selected(id, v.truthy());
        Ok(V::Undef)
    };
    "elements" |cx, this| {
        let controls = cx.str("button, fieldset, input, object, output, select, textarea");
        selected(cx, this, &[controls], true)
    };
    "form" |cx, this| cx.call_named(this, "closest", &[cx.str("form")]);
    "tabIndex" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(V::Num(host(cx).tab_index(id).unwrap_or(-1) as f64))
    }, set |cx, this, v| set_attr(cx, this, "tabindex", v);
    "selectionStart" |cx, this| selection(cx, this, 0);
    "selectionEnd" |cx, this| selection(cx, this, 1);
    "selectionDirection" |cx, _this| Ok(cx.str("none"));
    "offsetLeft" |cx, this| measure(cx, this, |h, id| h.offsets(id), 0);
    "offsetTop" |cx, this| measure(cx, this, |h, id| h.offsets(id), 1);
    "offsetWidth" |cx, this| measure(cx, this, |h, id| h.offsets(id), 2);
    "offsetHeight" |cx, this| measure(cx, this, |h, id| h.offsets(id), 3);
    "offsetParent" |cx, this| {
        let id = id_of(cx, this)?;
        // A fifth number is the offset parent.
        let parent = host(cx).offsets(id).get(4).map(|n| NodeId(*n as u64));
        Ok(maybe(cx, parent))
    };
    "clientLeft" |cx, this| measure(cx, this, |h, id| h.client(id), 0);
    "clientTop" |cx, this| measure(cx, this, |h, id| h.client(id), 1);
    "clientWidth" |cx, this| measure(cx, this, |h, id| h.client(id), 2).map(round);
    "clientHeight" |cx, this| measure(cx, this, |h, id| h.client(id), 3).map(round);
    "scrollLeft" |cx, this| measure(cx, this, |h, id| h.scroll(id), 0),
        set |cx, this, v| scroll_one(cx, this, v, 0);
    "scrollTop" |cx, this| measure(cx, this, |h, id| h.scroll(id), 1),
        set |cx, this, v| scroll_one(cx, this, v, 1);
    "scrollWidth" |cx, this| measure(cx, this, |h, id| h.scroll(id), 2);
    "scrollHeight" |cx, this| measure(cx, this, |h, id| h.scroll(id), 3);
};

pub(super) fn selection<'g>(cx: Cx<'g>, this: V<'g>, end: usize) -> R<'g> {
    let id = id_of(cx, this)?;
    Ok(host(cx)
        .selection(id)
        .get(end)
        .map_or(V::Null, |n| V::Num(*n)))
}

pub(super) fn measure<'g>(
    cx: Cx<'g>,
    this: V<'g>,
    of: fn(&dyn Host, NodeId) -> Vec<f64>,
    at: usize,
) -> R<'g> {
    let id = id_of(cx, this)?;
    Ok(V::Num(of(host(cx), id).get(at).copied().unwrap_or(0.0)))
}
fn round(v: V<'_>) -> V<'_> {
    match v {
        V::Num(n) => V::Num(n.round()),
        v => v,
    }
}
fn scroll_one<'g>(cx: Cx<'g>, this: V<'g>, v: V<'g>, axis: usize) -> R<'g> {
    let id = id_of(cx, this)?;
    let to = cx.to_num(v)?;
    let to = if to.is_nan() { 0.0 } else { to };
    let at = host(cx).scroll(id);
    let at = |i: usize| at.get(i).copied().unwrap_or(0.0);
    let (x, y) = if axis == 0 { (to, at(1)) } else { (at(0), to) };
    host(cx).set_scroll(id, x, y);
    Ok(V::Undef)
}

fn rect<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g, [f64; 4]> {
    let id = id_of(cx, this)?;
    let r = host(cx).rect(id);
    Ok(<[f64; 4]>::try_from(r).unwrap_or_default())
}

/// Where `insertAdjacent*` puts a node: the parent and what it goes before.
/// None outside an element that has no parent.
fn adjacent<'g>(cx: Cx<'g>, id: NodeId, position: V<'g>) -> R<'g, Option<(NodeId, V<'g>)>> {
    let position = cx.to_string(position)?.to_ascii_lowercase();
    let h = host(cx);
    let found = match position.as_str() {
        "beforebegin" => h.parent(id).map(|p| (p, Some(id))),
        "afterbegin" => Some((id, h.first_child(id, false))),
        "beforeend" => Some((id, None)),
        "afterend" => h.parent(id).map(|p| (p, h.next_sibling(id, false))),
        _ => {
            return error(
                cx,
                "SyntaxError",
                &format!("'{position}' is not one of the positions"),
            );
        }
    };
    Ok(found.map(|(p, before)| (p, maybe(cx, before))))
}

pub(super) static ELEMENT: &[FnInfo] = methods! {
    "moveBefore" 2 |cx, this, args| {
        let parent = id_of(cx, this)?;
        let child = arg(args, 0);
        let id = id_of(cx, child)?;
        let anchor = arg(args, 1);
        let anchor = if anchor.nullish() { None } else { Some(id_of(cx, anchor)?) };
        // An atomic move keeps focus without another pair of focus events.
        let active = host(cx).active().filter(|a| host(cx).contains(id, *a));
        insert_validated(cx, parent, id, child, anchor)?;
        if let Some(active) = active && host(cx).active().is_none() {
            host(cx).focus(active);
        }
        Ok(V::Undef)
    };
    "insertAdjacentElement" 2 |cx, this, args| {
        let element = arg(args, 1);
        id_of(cx, element)?;
        match adjacent(cx, id_of(cx, this)?, arg(args, 0))? {
            Some((parent, before)) => { insert(cx, parent, element, before)?; Ok(element) }
            None => Ok(V::Null),
        }
    };
    "insertAdjacentText" 2 |cx, this, args| {
        let text = cx.to_string(arg(args, 1))?;
        if let Some((parent, before)) = adjacent(cx, id_of(cx, this)?, arg(args, 0))? {
            insert(cx, parent, new_text(cx, &text), before)?;
        }
        Ok(V::Undef)
    };
    "insertAdjacentHTML" 2 |cx, this, args| {
        let id = id_of(cx, this)?;
        let html = cx.to_string(arg(args, 1))?;
        let Some((parent, before)) = adjacent(cx, id, arg(args, 0))? else {
            return error(cx, "NoModificationAllowedError", "The element has no parent.");
        };
        let fragment = host(cx).parse_fragment(Some(parent), &html);
        insert(cx, parent, new_node(cx, fragment), before)?;
        Ok(V::Undef)
    };
    "hasAttributes" 0 |cx, this, _| {
        let id = id_of(cx, this)?;
        Ok(V::Bool(!host(cx).attributes(id).is_empty()))
    };
    "getAttributeNames" 0 |cx, this, _| {
        let id = id_of(cx, this)?;
        let all = host(cx).attributes(id);
        let names = all.as_chunks::<2>().0.iter().map(|a| cx.str(&a[0])).collect();
        Ok(cx.array(names))
    };
    // Pointers are not captured, as on the script engine.
    "setPointerCapture" 1 |cx, this, args| capture(cx, this, args, true);
    "releasePointerCapture" 1 |cx, this, args| capture(cx, this, args, false);
    "hasPointerCapture" 1 |cx, this, args| {
        let pointer = cx.to_num(arg(args, 0))?;
        Ok(V::Bool(host(cx).has_pointer_capture(id_of(cx, this)?, pointer as u32)))
    };
    "getAttribute" 1 |cx, this, args| {
        let id = id_of(cx, this)?;
        let n = attr_name(cx, id, arg(args, 0))?;
        Ok(str_or_null(cx, host(cx).attribute(id, &n)))
    };
    "hasAttribute" 1 |cx, this, args| {
        let id = id_of(cx, this)?;
        let n = attr_name(cx, id, arg(args, 0))?;
        Ok(V::Bool(host(cx).attribute(id, &n).is_some()))
    };
    "setAttribute" 2 |cx, this, args| {
        let n = attr_name(cx, id_of(cx, this)?, arg(args, 0))?;
        set_attr(cx, this, &n, arg(args, 1))
    };
    "setAttributeNS" 3 |cx, this, args| {
        let n = cx.to_string(arg(args, 1))?;
        set_attr(cx, this, &n, arg(args, 2))
    };
    "removeAttribute" 1 |cx, this, args| {
        let id = id_of(cx, this)?;
        let n = attr_name(cx, id, arg(args, 0))?;
        put_attribute(cx, id, &n, None);
        Ok(V::Undef)
    };
    "toggleAttribute" 1 |cx, this, args| {
        let id = id_of(cx, this)?;
        let n = attr_name(cx, id, arg(args, 0))?;
        let has = host(cx).attribute(id, &n).is_some();
        let on = args.get(1).map_or(!has, |v| v.truthy());
        set_flag(cx, this, &n, V::Bool(on))?;
        Ok(V::Bool(on))
    };
    "matches" 1 |cx, this, args| {
        let (id, s) = (id_of(cx, this)?, cx.to_string(arg(args, 0))?);
        Ok(V::Bool(matches(cx, id, &s)?))
    };
    "closest" 1 |cx, this, args| {
        let (id, s) = (id_of(cx, this)?, cx.to_string(arg(args, 0))?);
        match host(cx).closest(id, &s) {
            Some(found) => Ok(maybe(cx, found.first().copied())),
            None => error(cx, "SyntaxError", &format!("'{s}' is not a valid selector")),
        }
    };
    "click" 0 |cx, this, _| click(cx, this, None);
    "focus" 0 |cx, this, _| focus(cx, this);
    "blur" 0 |cx, this, _| {
        let id = id_of(cx, this)?;
        let had = host(cx).active() == Some(id);
        if had {
            host(cx).blur();
        }
        if had {
            changed(cx, this, id)?;
            fire_focus(cx, this, "blur", None)?;
            fire_focus(cx, this, "focusout", None)?;
        }
        Ok(V::Undef)
    };
    "setSelectionRange" 2 |_cx, _, _| Ok(V::Undef);
    "scrollIntoView" 0 |cx, this, _| {
        let id = id_of(cx, this)?;
        host(cx).scroll_into_view(id, "start", "nearest");
        Ok(V::Undef)
    };
    "getBoundingClientRect" 0 |cx, this, _| {
        let r = rect(cx, this)?;
        // With the part that has `DOMRect` it is one, which works out the rest.
        let class = class_proto(cx, "DOMRect");
        let o = match class {
            Some(proto) => cx.alloc_with(proto, Kind::Plain),
            None => cx.alloc(P::Host(H::Rect), Kind::Plain),
        };
        let edges = [("left", r[0]), ("top", r[1]), ("right", r[0] + r[2]), ("bottom", r[1] + r[3])];
        let edges = if class.is_some() { &edges[..0] } else { &edges[..] };
        for (n, v) in [("x", r[0]), ("y", r[1]), ("width", r[2]), ("height", r[3])].iter().chain(edges) {
            cx.define(o, cx.atom(n), V::Num(*v), 7);
        }
        Ok(V::Obj(o))
    };
    "getClientRects" 0 |cx, this, _| {
        if host(cx).rendered(id_of(cx, this)?) != 1 {
            return Ok(cx.array(Vec::new()));
        }
        let r = cx.call_named(this, "getBoundingClientRect", &[])?;
        Ok(cx.array(vec![r]))
    };
    "showModal" 0 |cx, this, _| {
        let id = id_of(cx, this)?;
        if host(cx).attribute(id, "open").is_some() {
            return error(cx, "InvalidStateError", "The element already has an 'open' attribute.");
        }
        let previous = host(cx).active();
        put_attribute(cx, id, "open", Some(""));
        host(cx).set_modal(id, true);
        host(cx).set_previous_focus(id, previous);
        let target = host(cx).dialog_focus(id);
        focus(cx, node(cx, target))
    };
    "requestClose" 0 |cx, this, _| {
        let id = id_of(cx, this)?;
        if host(cx).attribute(id, "open").is_some() {
            let cancel = make_event(cx, H::Event, cx.atom("cancel"), false, true, V::Undef)?;
            let cancel = super::events::trust(cx, cancel)?;
            if dispatch(cx, this, cancel)? {
                cx.call_named(this, "close", &[])?;
            }
        }
        Ok(V::Undef)
    };
    "close" 0 |cx, this, _| {
        let id = id_of(cx, this)?;
        let previous = host(cx).attribute(id, "open").map(|_| {
            put_attribute(cx, id, "open", None);
            host(cx).set_modal(id, false);
            host(cx).take_previous_focus(id)
        });
        if let Some(p) = previous {
            if let Some(p) = p {
                focus(cx, node(cx, p))?;
            }
            let f = cx.func(&CLOSED, &[this]);
            dom(cx).tasks.borrow_mut().push_back((f, V::Undef, Vec::new()));
        }
        Ok(V::Undef)
    };
};
pub(super) static CLOSED: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| fire(cx, env[0], H::Event, "close", false).map(V::Bool),
    0,
    FnKind::Arrow,
);

pub(super) fn matches<'g>(cx: Cx<'g>, id: NodeId, s: &str) -> R<'g, bool> {
    match host(cx).matches(id, s) {
        0 => Ok(false),
        1 => Ok(true),
        _ => error(cx, "SyntaxError", &format!("'{s}' is not a valid selector")),
    }
}

/// An element and the attribute that has its tokens.
type List = (NodeId, &'static str);

pub(super) fn class_names<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g, (List, Vec<String>)> {
    let V::Obj(Obj {
        kind: Kind::Host(HostKind::ClassList(id, name)),
        ..
    }) = this
    else {
        return cx.type_error("not a DOMTokenList");
    };
    Ok(((*id, name.name()), tokens(cx, *id, name.name())))
}
fn put_class<'g>(cx: Cx<'g>, (id, name): List, names: &[String]) -> R<'g> {
    // Removing from nothing leaves no empty attribute.
    if !names.is_empty() || host(cx).attribute(id, name).is_some() {
        put_attribute(cx, id, name, Some(&names.join(" ")));
    }
    Ok(V::Undef)
}
/// The tokens, each once, in the order they first come.
pub(super) fn tokens<'g>(cx: Cx<'g>, id: NodeId, name: &str) -> Vec<String> {
    let c = host(cx).attribute(id, name).unwrap_or_default();
    let mut all: Vec<String> = Vec::new();
    for t in c.split_ascii_whitespace() {
        if !all.iter().any(|a| a == t) {
            all.push(t.to_string());
        }
    }
    all
}

fn token_array<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g, V<'g>> {
    let (_, names) = class_names(cx, this)?;
    Ok(cx.array(names.iter().map(|n| cx.str(n)).collect()))
}

pub(super) static CLASS_PROPS: Props = props! {
    "length" |cx, this| Ok(V::Num(class_names(cx, this)?.1.len() as f64));
    "value" |cx, this| {
        let ((id, name), _) = class_names(cx, this)?;
        Ok(cx.str(&host(cx).attribute(id, name).unwrap_or_default()))
    }, set |cx, this, v| {
        let ((id, name), _) = class_names(cx, this)?;
        let v = cx.to_string(v)?;
        put_attribute(cx, id, name, Some(&v));
        Ok(V::Undef)
    };
};

pub(super) static CLASS_LIST: &[FnInfo] = methods! {
    "keys" 0 |cx, this, _| cx.call_named(token_array(cx, this)?, "keys", &[]);
    "values" 0 |cx, this, _| cx.call_named(token_array(cx, this)?, "values", &[]);
    "entries" 0 |cx, this, _| cx.call_named(token_array(cx, this)?, "entries", &[]);
    "item" 1 |cx, this, args| {
        let i = cx.to_num(arg(args, 0))?;
        let (_, names) = class_names(cx, this)?;
        let found = (i >= 0.0).then(|| names.get(i as usize)).flatten();
        Ok(found.map_or(V::Null, |n| cx.str(n)))
    };
    "toString" 0 |cx, this, _| {
        let ((id, name), _) = class_names(cx, this)?;
        Ok(cx.str(&host(cx).attribute(id, name).unwrap_or_default()))
    };
    "forEach" 1 |cx, this, args| {
        let (_, names) = class_names(cx, this)?;
        for (i, n) in names.iter().enumerate() {
            cx.call(arg(args, 0), arg(args, 1), &[cx.str(n), V::Num(i as f64), this])?;
        }
        Ok(V::Undef)
    };
    "@@iterator" 0 |cx, this, _| match token_array(cx, this)? {
        V::Obj(o) => Ok(cx.iter_object(IterState::Array(o, 0, 1))),
        _ => Ok(V::Undef),
    };
    "replace" 2 |cx, this, args| {
        let (a, b) = (cx.to_string(arg(args, 0))?, cx.to_string(arg(args, 1))?);
        let (id, mut names) = class_names(cx, this)?;
        let Some(at) = names.iter().position(|n| *n == a) else {
            return Ok(V::Bool(false));
        };
        if names.contains(&b) {
            names.remove(at);
        } else {
            names[at] = b;
        }
        put_class(cx, id, &names)?;
        Ok(V::Bool(true))
    };
    "supports" 1 |_cx, _, _| Ok(V::Bool(true));
    "add" 1 |cx, this, args| {
        let (id, mut names) = class_names(cx, this)?;
        for a in args {
            let s = cx.to_string(*a)?;
            if !names.contains(&s) { names.push(s); }
        }
        put_class(cx, id, &names)
    };
    "remove" 1 |cx, this, args| {
        let (id, mut names) = class_names(cx, this)?;
        for a in args {
            let s = cx.to_string(*a)?;
            names.retain(|n| *n != s);
        }
        put_class(cx, id, &names)
    };
    "contains" 1 |cx, this, args| {
        let s = cx.to_string(arg(args, 0))?;
        Ok(V::Bool(class_names(cx, this)?.1.contains(&s)))
    };
    "toggle" 1 |cx, this, args| {
        let s = cx.to_string(arg(args, 0))?;
        let (id, mut names) = class_names(cx, this)?;
        let has = names.contains(&s);
        let on = args.get(1).map_or(!has, |v| v.truthy());
        // A token that stays keeps its place, and nothing is written.
        if on != has {
            if on { names.push(s); } else { names.retain(|n| *n != s); }
            put_class(cx, id, &names)?;
        }
        Ok(V::Bool(on))
    };
};

pub(super) fn style_id<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g, NodeId> {
    match this {
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Style(id)),
            ..
        }) => Ok(*id),
        _ => cx.type_error("not a CSSStyleDeclaration"),
    }
}
pub(super) static STYLE: &[FnInfo] = methods! {
    "setProperty" 2 |cx, this, args| {
        let (id, n) = (style_id(cx, this)?, cx.to_string(arg(args, 0))?);
        let v = if arg(args, 1).nullish() { String::new() } else { cx.to_string(args[1])? };
        put_style(cx, id, &n, &v);
        Ok(V::Undef)
    };
    "removeProperty" 1 |cx, this, args| {
        let (id, n) = (style_id(cx, this)?, cx.to_string(arg(args, 0))?);
        let old = value_of(&host(cx).attribute(id, "style").unwrap_or_default(), &n);
        put_style(cx, id, &n, "");
        Ok(cx.str(&old))
    };
    "getPropertyValue" 1 |cx, this, args| {
        let n = cx.to_string(arg(args, 0))?;
        match this {
            V::Obj(Obj { kind: Kind::Host(HostKind::Computed(id)), .. }) => {
                Ok(cx.str(&host(cx).style(*id, &n)))
            }
            _ => {
                let id = style_id(cx, this)?;
                Ok(cx.str(&value_of(&host(cx).attribute(id, "style").unwrap_or_default(), &n)))
            }
        }
    };
    "getPropertyPriority" 1 |cx, this, args| {
        let (id, n) = (style_id(cx, this)?, cx.to_string(arg(args, 0))?);
        let text = host(cx).attribute(id, "style").unwrap_or_default();
        let important = declarations(&text).iter().rev().find(|d| d.0 == n).is_some_and(|d| d.2);
        Ok(cx.str(if important { "important" } else { "" }))
    };
    "item" 1 |cx, this, args| {
        let (id, i) = (style_id(cx, this)?, cx.to_num(arg(args, 0))? as usize);
        let text = host(cx).attribute(id, "style").unwrap_or_default();
        Ok(cx.str(declarations(&text).get(i).map_or("", |d| d.0)))
    };
};

fn listed<'g>(cx: Cx<'g>, this: V<'g>, method: &str) -> R<'g> {
    let all = cx.array_like(this)?;
    cx.call_named(cx.array(all.into_iter().collect()), method, &[])
}

fn length<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g> {
    cx.get_named(this, "length")
}
pub(super) static LIST_PROPS: Props = props! {
    "length" |cx, this| length(cx, this);
};

/// The elements under a node that `selector` finds, as they are now.
fn live<'g>(cx: Cx<'g>, id: NodeId, selector: &str) -> V<'g> {
    let kind = HostKind::Select(Box::new((id, selector.into())));
    V::Obj(cx.alloc(P::Host(H::Collection), Kind::Host(kind)))
}

fn by_tag<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>]) -> R<'g> {
    let id = id_of(cx, this)?;
    let name = cx.to_string(arg(args, 0))?;
    let plain = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    let selector = match &*name {
        "*" => "*".to_string(),
        n if !n.is_empty() && n.chars().all(plain) => n.to_string(),
        _ => ":not(*)".to_string(),
    };
    Ok(live(cx, id, &selector))
}

fn by_class<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>]) -> R<'g> {
    let id = id_of(cx, this)?;
    let names = cx.to_string(arg(args, 0))?;
    let mut selector = String::new();
    for name in names.split_ascii_whitespace() {
        selector.push('.');
        for c in name.chars() {
            if !(c.is_alphanumeric() || c == '-' || c == '_') || !c.is_ascii() {
                selector.push_str(&format!("\\{:x} ", c as u32));
            } else {
                selector.push(c);
            }
        }
    }
    if selector.is_empty() {
        selector.push_str(":not(*)");
    }
    Ok(live(cx, id, &selector))
}

/// `getElementsByTagName` and `getElementsByClassName`, on elements and the
/// document.
pub(super) static BY_NAME: &[FnInfo] = methods! {
    "getElementsByTagName" 1 |cx, this, args| by_tag(cx, this, args);
    "getElementsByClassName" 1 |cx, this, args| by_class(cx, this, args);
};

/// `scrollTo` of an element, or `scrollBy` from where it is.
fn scroll_element<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], by: bool) -> R<'g> {
    let id = id_of(cx, this)?;
    flush(cx);
    let now = host(cx).scroll(id);
    let now = [
        now.first().copied().unwrap_or(0.0),
        now.get(1).copied().unwrap_or(0.0),
    ];
    let (x, y) = match arg(args, 0) {
        o @ V::Obj(_) => (cx.get_named(o, "left")?, cx.get_named(o, "top")?),
        x => (x, arg(args, 1)),
    };
    let at = |v: V<'g>, i: usize| -> R<'g, f64> {
        if matches!(v, V::Undef) {
            return Ok(now[i]);
        }
        let n = cx.to_num(v)?;
        let n = if n.is_nan() { 0.0 } else { n };
        Ok(if by { now[i] + n } else { n })
    };
    let (x, y) = (at(x, 0)?, at(y, 1)?);
    host(cx).set_scroll(id, x, y);
    Ok(V::Undef)
}

pub(super) static SCROLLING: &[FnInfo] = methods! {
    "scrollTo" 2 |cx, this, args| scroll_element(cx, this, args, false);
    "scroll" 2 |cx, this, args| scroll_element(cx, this, args, false);
    "scrollBy" 2 |cx, this, args| scroll_element(cx, this, args, true);
    "scrollIntoViewIfNeeded" 0 |cx, this, _| {
        let id = id_of(cx, this)?;
        flush(cx);
        let box_of = host(cx).visible_rect(id);
        // Nothing of it in view: brought to the middle.
        if box_of.get(3).is_none_or(|h| *h <= 0.0) {
            host(cx).scroll_into_view(id, "center", "nearest");
        }
        Ok(V::Undef)
    };
};

/// What `HTMLCollection` has.
pub(super) static COLLECTION: &[FnInfo] = methods! {
    "item" 1 |cx, this, args| { let v = cx.index(this, arg(args, 0))?; Ok(if v.nullish() { V::Null } else { v }) };
    "namedItem" 1 |cx, this, args| {
        let name = cx.to_string(arg(args, 0))?;
        for el in cx.array_like(this)? {
            let id = id_of(cx, el)?;
            let has = |a: &str| host(cx).attribute(id, a).is_some_and(|v| v == name);
            if has("id") || has("name") {
                return Ok(el);
            }
        }
        Ok(V::Null)
    };
    "@@iterator" 0 |cx, this, _| match this {
        V::Obj(o) => Ok(cx.iter_object(IterState::Array(o, 0, 1))),
        _ => cx.type_error("not a collection"),
    };
};

pub(super) static LIST: &[FnInfo] = methods! {
    "keys" 0 |cx, this, _| listed(cx, this, "keys");
    "values" 0 |cx, this, _| listed(cx, this, "values");
    "entries" 0 |cx, this, _| listed(cx, this, "entries");
    "item" 1 |cx, this, args| { let v = cx.index(this, arg(args, 0))?; Ok(if v.nullish() { V::Null } else { v }) };
    "forEach" 1 |cx, this, args| {
        for (i, v) in cx.array_like(this)?.into_iter().enumerate() {
            cx.call(arg(args, 0), arg(args, 1), &[v, V::Num(i as f64), this])?;
        }
        Ok(V::Undef)
    };
    "@@iterator" 0 |cx, this, _| match this {
        V::Obj(o) => Ok(cx.iter_object(IterState::Array(o, 0, 1))),
        _ => cx.type_error("not a NodeList"),
    };
};
