use super::*;

pub(super) fn first_tag<'g>(cx: Cx<'g>, tag: &str) -> R<'g> {
    let host = host(cx);
    let id = host.root_element().and_then(|root| {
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
    "body" |cx, _this| first_tag(cx, "body");
    "head" |cx, _this| first_tag(cx, "head");
    "documentElement" |cx, _this| first_tag(cx, "html");
    "readyState" |cx, _this| Ok(cx.str(dom(cx).ready.get()));
    "URL" |cx, _this| Ok(cx.str(&host(cx).url()));
    "visibilityState" |cx, _this| Ok(cx.str("visible"));
    "activeElement" |cx, _this| {
        match host(cx).active() { Some(id) => Ok(node(cx, id)), None => first_tag(cx, "body") }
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
    new_node(cx, host(cx).create_element(ns, name))
}

pub(super) static DOCUMENT: &[FnInfo] = methods! {
    "getElementById" 1 |cx, _, args| {
        let s = cx.to_string(arg(args, 0))?;
        let id = host(cx).element_by_id(&s);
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
