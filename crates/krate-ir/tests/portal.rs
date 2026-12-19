//! Portals in the server HTML (Go irtree/portal.go): the content renders in
//! an inert `<template data-krate-portal>` anchor where the portal is
//! written, the container as a selector when it is a literal one.

mod common;

use common::*;

fn html(src: &str) -> String {
    render_source(&context(), "page.tsx", src, false).expect("compile")
}

#[test]
fn portal_content_renders_in_an_anchor() {
    assert_eq!(
        html("import { createPortal } from 'react-dom';\nexport default function Page(){ return <div><p>a</p>{createPortal(<span>m</span>, document.body)}<b>x</b></div>; }"),
        "<div><p>a</p><template data-krate-portal=\"s0\"><span>m</span></template><b>x</b></div>"
    );
    // A literal container is a selector; an id is escaped for `#id`.
    assert_eq!(
        html("import { createPortal } from 'react-dom';\nexport default function Page(){ return <main>{createPortal(<i>m</i>, document.getElementById('1modal'))}{createPortal('t', document.querySelector('.x > y'))}</main>; }"),
        "<main><template data-krate-portal=\"s0\" data-krate-portal-target=\"#\\31 modal\"><i>m</i></template><template data-krate-portal=\"s1\" data-krate-portal-target=\".x &gt; y\">t</template></main>"
    );
    // Any other container is resolved by the client.
    assert_eq!(
        html("import { createPortal } from 'react-dom';\nexport default function Page({ el }){ return <main>{createPortal(<i>m</i>, el)}</main>; }"),
        "<main><template data-krate-portal=\"s0\"><i>m</i></template></main>"
    );
}

#[test]
fn conditional_portal_reads_state() {
    let src = "import { createPortal } from 'react-dom';\nimport { useState } from 'react';\nexport default function Page(){ const [o] = useState(true); const [n] = useState(1); return <div>{o && createPortal(<span>{n}</span>, document.getElementById('modal-root'))}<b>x</b></div>; }";
    assert_eq!(
        html(src),
        "<div><template data-krate-portal=\"s2\" data-krate-portal-target=\"#modal-root\"><span>1</span></template><b>x</b></div>"
    );
    let closed = src.replace("useState(true)", "useState(false)");
    assert_eq!(html(&closed), "<div><b>x</b></div>");
}
