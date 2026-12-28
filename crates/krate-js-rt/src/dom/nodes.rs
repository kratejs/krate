use super::*;

macro_rules! tree {
    ($cx:ident, $this:ident, |$host:ident, $id:ident| $e:expr) => {{
        let ($host, $id) = (host($cx), id_of($cx, $this)?);
        Ok(maybe($cx, $e))
    }};
}

/// The address in an attribute, whole.
pub(super) fn address<'g>(cx: Cx<'g>, this: V<'g>, name: &str) -> R<'g> {
    let id = id_of(cx, this)?;
    let Some(v) = host(cx).attribute(id, name) else {
        return Ok(cx.str(""));
    };
    let whole = host(cx).parse_url(&v, Some(&host(cx).url()));
    Ok(cx.str(whole.first().unwrap_or(&v)))
}
pub(super) static LINK_PROPS: Props = props! {
    "href" |cx, this| address(cx, this, "href"), set |cx, this, v| set_attr(cx, this, "href", v);
    "src" |cx, this| address(cx, this, "src"), set |cx, this, v| set_attr(cx, this, "src", v);
};

pub(super) static NODE_PROPS: Props = props! {
    "baseURI" |cx, _this| {
        let page = host(cx).url();
        let base = host(cx).query(host(cx).document(), "base[href]", 1);
        let href = base.and_then(|l| l.first().copied()).and_then(|b| host(cx).attribute(b, "href"));
        let whole = href.map(|h| host(cx).parse_url(&h, Some(&page)));
        Ok(cx.str(whole.as_ref().and_then(|p| p.first()).unwrap_or(&page)))
    };
    "childElementCount" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(V::Num(host(cx).child_count(id, true).into()))
    };
    "isContentEditable" |cx, this| {
        let id = id_of(cx, this)?;
        let mut at = Some(id);
        while let Some(n) = at {
            match host(cx).attribute(n, "contenteditable").as_deref() {
                Some("false") => return Ok(V::Bool(false)),
                Some(_) => return Ok(V::Bool(true)),
                None => at = host(cx).parent(n),
            }
        }
        Ok(V::Bool(false))
    };
    "nodeType" |cx, this| { let id = id_of(cx, this)?; Ok(V::Num(host(cx).node_type(id) as f64)) };
    "parentNode" |cx, this| tree!(cx, this, |h, id| h.parent(id));
    "parentElement" |cx, this| tree!(cx, this, |h, id| h.parent(id).filter(|p| h.node_type(*p) == 1));
    "firstChild" |cx, this| tree!(cx, this, |h, id| h.first_child(id, false));
    "lastChild" |cx, this| tree!(cx, this, |h, id| h.last_child(id, false));
    "nextSibling" |cx, this| tree!(cx, this, |h, id| h.next_sibling(id, false));
    "previousSibling" |cx, this| tree!(cx, this, |h, id| h.previous_sibling(id, false));
    "nextElementSibling" |cx, this| tree!(cx, this, |h, id| h.next_sibling(id, true));
    "previousElementSibling" |cx, this| tree!(cx, this, |h, id| h.previous_sibling(id, true));
    "firstElementChild" |cx, this| tree!(cx, this, |h, id| h.first_child(id, true));
    "lastElementChild" |cx, this| tree!(cx, this, |h, id| h.last_child(id, true));
    "childNodes" |cx, this| Ok(V::Obj(cx.alloc(P::Host(H::List), Kind::Host(HostKind::Children(id_of(cx, this)?, false)))));
    "children" |cx, this| Ok(V::Obj(cx.alloc(P::Host(H::Collection), Kind::Host(HostKind::Children(id_of(cx, this)?, true)))));
    "ownerDocument" |cx, _this| Ok(node(cx, host(cx).document()));
    "isConnected" |cx, this| { let id = id_of(cx, this)?; Ok(V::Bool(host(cx).is_connected(id))) };
    "nodeName" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(cx.str(&match host(cx).node_type(id) {
            3 => "#text".into(),
            8 => "#comment".into(),
            9 => "#document".into(),
            11 => "#document-fragment".into(),
            _ => host(cx).local_name(id).to_uppercase(),
        }))
    };
    "nodeValue" |cx, this| { let id = id_of(cx, this)?; Ok(str_or_null(cx, host(cx).data(id))) },
        set |cx, this, v| set_data(cx, this, v);
    "data" |cx, this| { let id = id_of(cx, this)?; Ok(str_or_null(cx, host(cx).data(id))) },
        set |cx, this, v| set_data(cx, this, v);
    // `CharacterData.length`, in UTF-16 units.
    "length" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(host(cx).data(id).map_or(V::Undef, |d| V::Num(d.encode_utf16().count() as f64)))
    };
    "textContent" |cx, this| {
        let id = id_of(cx, this)?;
        Ok(cx.str(&host(cx).data(id).unwrap_or_else(|| host(cx).text(id))))
    }, set |cx, this, v| set_text(cx, id_of(cx, this)?, v);
};

pub(super) fn set_data<'g>(cx: Cx<'g>, this: V<'g>, v: V<'g>) -> R<'g> {
    let id = id_of(cx, this)?;
    let s = if matches!(v, V::Null) { cx.str("") } else { v };
    let s = cx.to_js(s)?;
    if matches!(host(cx).node_type(id), 3 | 8) {
        put_data(cx, id, &s.utf8());
    }
    Ok(V::Undef)
}

pub(super) fn before<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], after: bool) -> R<'g> {
    let id = id_of(cx, this)?;
    let Some(parent) = host(cx).parent(id) else {
        return Ok(V::Undef);
    };
    let anchor = if after {
        host(cx).next_sibling(id, false)
    } else {
        Some(id)
    };
    let anchor = maybe(cx, anchor);
    for a in args {
        let n = as_node(cx, *a)?;
        insert(cx, parent, n, anchor)?;
    }
    Ok(V::Undef)
}

fn normalize(cx: Cx<'_>, parent: NodeId) {
    let mut at = host(cx).first_child(parent, false);
    while let Some(id) = at {
        if host(cx).node_type(id) == 3 {
            let mut offset = host(cx).data(id).unwrap_or_default().encode_utf16().count();
            if offset == 0 {
                at = host(cx).next_sibling(id, false);
                detach(cx, id);
                continue;
            }
            while let Some(next) = host(cx).next_sibling(id, false)
                && host(cx).node_type(next) == 3
            {
                let more = host(cx).data(next).unwrap_or_default();
                replace_data(cx, id, usize::MAX, 0, &more);
                host(cx).editing("mergePlaces", &[next.0 as f64, id.0 as f64, offset as f64], &[]);
                offset += more.encode_utf16().count();
                detach(cx, next);
            }
            at = host(cx).next_sibling(id, false);
        } else {
            normalize(cx, id);
            at = host(cx).next_sibling(id, false);
        }
    }
}

pub(super) static NODE: &[FnInfo] = methods! {
    "appendChild" 1 |cx, this, args| insert(cx, id_of(cx, this)?, arg(args, 0), V::Null);
    "insertBefore" 2 |cx, this, args| insert(cx, id_of(cx, this)?, arg(args, 0), arg(args, 1));
    "removeChild" 1 |cx, this, args| {
        let (p, c) = (id_of(cx, this)?, id_of(cx, arg(args, 0))?);
        if host(cx).parent(c) != Some(p) {
            return error(cx, "NotFoundError", "The node to be removed is not a child of this node.");
        }
        detach(cx, c);
        Ok(args[0])
    };
    "replaceChild" 2 |cx, this, args| {
        let (p, old) = (id_of(cx, this)?, id_of(cx, arg(args, 1))?);
        insert(cx, p, arg(args, 0), arg(args, 1))?;
        detach(cx, old);
        Ok(args[1])
    };
    "remove" 0 |cx, this, _| { detach(cx, id_of(cx, this)?); Ok(V::Undef) };
    "replaceWith" 0 |cx, this, args| { before(cx, this, args, false)?; detach(cx, id_of(cx, this)?); Ok(V::Undef) };
    "before" 0 |cx, this, args| before(cx, this, args, false);
    "after" 0 |cx, this, args| before(cx, this, args, true);
    "append" 0 |cx, this, args| {
        for a in args {
            let n = as_node(cx, *a)?;
            insert(cx, id_of(cx, this)?, n, V::Null)?;
        }
        Ok(V::Undef)
    };
    "prepend" 0 |cx, this, args| {
        let id = id_of(cx, this)?;
        let first = maybe(cx, host(cx).first_child(id, false));
        for a in args {
            let n = as_node(cx, *a)?;
            insert(cx, id, n, first)?;
        }
        Ok(V::Undef)
    };
    "replaceChildren" 0 |cx, this, args| {
        remove_kids(cx, id_of(cx, this)?);
        cx.call_named(this, "append", args)
    };
    "contains" 1 |cx, this, args| {
        if arg(args, 0).nullish() { return Ok(V::Bool(false)); }
        let (a, b) = (id_of(cx, this)?, id_of(cx, args[0])?);
        Ok(V::Bool(host(cx).contains(a, b)))
    };
    "compareDocumentPosition" 1 |cx, this, args| {
        let (a, b) = (id_of(cx, this)?, id_of(cx, arg(args, 0))?);
        Ok(V::Num(host(cx).compare(a, b).into()))
    };
    "isSameNode" 1 |_cx, this, args| Ok(V::Bool(this.strict_eq(arg(args, 0))));
    "hasChildNodes" 0 |cx, this, _| { let id = id_of(cx, this)?; Ok(V::Bool(host(cx).child_count(id, false) > 0)) };
    "cloneNode" 1 |cx, this, args| {
        let id = id_of(cx, this)?;
        let deep = arg(args, 0).truthy();
        let new = host(cx).clone_node(id, deep);
        loads::copied(cx, id, new);
        Ok(new_node(cx, new))
    };
    "isEqualNode" 1 |cx, this, args| {
        let (a, b) = (id_of(cx, this)?, id_of(cx, arg(args, 0))?);
        Ok(V::Bool(host(cx).outer_html(a) == host(cx).outer_html(b)))
    };
    // Joins text that is beside text and drops what is empty.
    "normalize" 0 |cx, this, _| {
        normalize(cx, id_of(cx, this)?);
        Ok(V::Undef)
    };
    "splitText" 1 |cx, this, args| {
        let id = id_of(cx, this)?;
        let at = cx.to_num(arg(args, 0))? as usize;
        let text: Vec<u16> = host(cx).data(id).unwrap_or_default().encode_utf16().collect();
        let at = at.min(text.len());
        let rest = new_text(cx, &String::from_utf16_lossy(&text[at..]));
        before(cx, this, &[rest], true)?;
        // Ranges and the selection go with the text to its new node.
        let other = id_of(cx, rest)?;
        host(cx).editing("splitPlaces", &[id.0 as f64, at as f64, other.0 as f64], &[]);
        replace_data(cx, id, at, text.len() - at, "");
        Ok(rest)
    };
    "getRootNode" 0 |cx, this, _| {
        let id = id_of(cx, this)?;
        let top = host(cx).ancestors(id).last().copied().unwrap_or(id);
        Ok(node(cx, top))
    };
    "appendData" 1 |cx, this, args| {
        let id = id_of(cx, this)?;
        let text = cx.to_string(arg(args, 0))?;
        replace_data(cx, id, usize::MAX, 0, &text);
        Ok(V::Undef)
    };
    "insertData" 2 |cx, this, args| {
        let id = id_of(cx, this)?;
        let at = cx.to_num(arg(args, 0))? as usize;
        let text = cx.to_string(arg(args, 1))?;
        replace_data(cx, id, at, 0, &text);
        Ok(V::Undef)
    };
    "deleteData" 2 |cx, this, args| {
        let id = id_of(cx, this)?;
        let at = cx.to_num(arg(args, 0))? as usize;
        let count = cx.to_num(arg(args, 1))? as usize;
        replace_data(cx, id, at, count, "");
        Ok(V::Undef)
    };
    "replaceData" 3 |cx, this, args| {
        let id = id_of(cx, this)?;
        let at = cx.to_num(arg(args, 0))? as usize;
        let count = cx.to_num(arg(args, 1))? as usize;
        let text = cx.to_string(arg(args, 2))?;
        replace_data(cx, id, at, count, &text);
        Ok(V::Undef)
    };
    "substringData" 2 |cx, this, args| {
        let id = id_of(cx, this)?;
        let at = cx.to_num(arg(args, 0))? as usize;
        let count = cx.to_num(arg(args, 1))? as usize;
        let data = host(cx).data(id).unwrap_or_default();
        let part: Vec<u16> = data.encode_utf16().skip(at).take(count).collect();
        Ok(cx.str(&String::from_utf16_lossy(&part)))
    };
    "querySelector" 1 |cx, this, args| selected(cx, this, args, false);
    "querySelectorAll" 1 |cx, this, args| selected(cx, this, args, true);
};
