use super::*;

/// A host without a window may omit the visibility flag.
pub(super) fn page_hidden(host: &dyn Host) -> bool {
    host.viewport().get(8).is_some_and(|v| *v != 0.0)
}

fn hidden<'g>(cx: Cx<'g>, this: V<'g>) -> R<'g, bool> {
    Ok(dom(cx).hidden.get() && id_of(cx, this)? == host(cx).document())
}

fn root_of<'g>(cx: Cx<'g>, document: V<'g>) -> R<'g, Option<NodeId>> {
    let id = id_of(cx, document)?;
    Ok(if id == host(cx).document() {
        host(cx).root_element()
    } else {
        host(cx).first_child(id, true)
    })
}

pub(super) fn first_tag<'g>(cx: Cx<'g>, document: V<'g>, tag: &str) -> R<'g> {
    let host = host(cx);
    let id = root_of(cx, document)?.and_then(|root| {
        if tag == "html" {
            return Some(root);
        }
        host.children(root)
            .into_iter()
            .find(|c| host.local_name(*c) == tag)
    });
    Ok(maybe(cx, id))
}

pub(super) static DOCUMENT_PROPS: Props = props! {
    "body" |cx, this| first_tag(cx, this, "body");
    "head" |cx, this| first_tag(cx, this, "head");
    "documentElement" |cx, this| first_tag(cx, this, "html");
    "readyState" |cx, _this| Ok(cx.str(dom(cx).ready.get()));
    "currentScript" |cx, _this| Ok(dom(cx).script.get());
    "URL" |cx, _this| Ok(cx.str(&host(cx).url()));
    "hidden" |cx, this| Ok(V::Bool(hidden(cx, this)?));
    "defaultView" |cx, this| {
        let own = id_of(cx, this)? == host(cx).document();
        Ok(if own { V::Obj(cx.global()) } else { V::Null })
    };
    "visibilityState" |cx, this| Ok(cx.str(if hidden(cx, this)? { "hidden" } else { "visible" }));
    "activeElement" |cx, _this| {
        match host(cx).active() { Some(id) => Ok(node(cx, id)), None => first_tag(cx, _this, "body") }
    };
    "title" |cx, this| {
        let t = cx.call_named(this, "querySelector", &[cx.str("title")])?;
        if t.nullish() { Ok(cx.str("")) } else { cx.get_named(t, "textContent") }
    }, set |cx, this, v| {
        let t = cx.call_named(this, "querySelector", &[cx.str("title")])?;
        if !t.nullish() { cx.set_named(t, "textContent", v)?; }
        Ok(V::Undef)
    };
};

pub(super) fn create<'g>(cx: Cx<'g>, ns: &str, name: &str) -> V<'g> {
    let id = host(cx).create_element(ns, name);
    loads::made(cx, id, name);
    new_node(cx, id)
}

pub(super) static DOCUMENT: &[FnInfo] = methods! {
    "getElementById" 1 |cx, _this, args| {
        let s = cx.to_string(arg(args, 0))?;
        let this = id_of(cx, _this)?;
        let id = if this == host(cx).document() {
            host(cx).element_by_id(&s)
        } else {
            let selector = format!("[id={s:?}]");
            host(cx).query(this, &selector, 1).and_then(|l| l.first().copied())
        };
        Ok(maybe(cx, id))
    };
    "createElement" 1 |cx, _, args| {
        let n = cx.to_string(arg(args, 0))?;
        Ok(create(cx, "http://www.w3.org/1999/xhtml", &n.to_ascii_lowercase()))
    };
    "createElementNS" 2 |cx, _, args| {
        let (ns, n) = (cx.to_string(arg(args, 0))?, cx.to_string(arg(args, 1))?);
        Ok(create(cx, &ns, &n))
    };
    "createTextNode" 1 |cx, _, args| Ok(new_text(cx, &cx.to_string(arg(args, 0))?));
    "createComment" 1 |cx, _, args| {
        let s = cx.to_string(arg(args, 0))?;
        let id = host(cx).create_comment(&s);
        Ok(new_node(cx, id))
    };
    "createDocumentFragment" 0 |cx, _, _| {
        let id = host(cx).create_fragment();
        Ok(new_node(cx, id))
    };
    "importNode" 2 |cx, _, args| cx.call_named(arg(args, 0), "cloneNode", args.get(1..).unwrap_or(&[]));
    "getElementsByName" 1 |cx, this, args| {
        let s = cx.to_string(arg(args, 0))?;
        selected(cx, this, &[cx.str(&format!("[name={s:?}]"))], true)
    };
};
