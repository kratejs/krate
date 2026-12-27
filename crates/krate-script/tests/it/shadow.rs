//! Shadow trees and custom elements: what Chromium answers for the same page.

use krate_doc::control::Reply;
use krate_script::{Options, Page, Session};
use std::path::PathBuf;
use std::rc::Rc;

fn open(name: &str, body: &str) -> Page {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    // The engine has no named access on the window.
    let body = body.replacen("<script>", "<script>for (const e of document.querySelectorAll('[id]')) window[e.id] = e;\n", 1);
    let body = match body.contains("<script>") {
        true => body,
        false => format!("{body}<script>for (const e of document.querySelectorAll('[id]')) window[e.id] = e;</script>"),
    };
    let page = format!(
        "<!doctype html><html><head><style>body {{ margin: 0 }} div {{ height: 10px }}</style></head><body>{body}"
    );
    std::fs::write(root.join("index.html"), page).unwrap();
    let mut doc_options = krate_doc::Options::new(&root, "index.html");
    doc_options.viewport = (800, 600);
    let options = Options {
        virtual_time: Some(1_767_225_600_000.0),
        ..Options::default()
    };
    let session = Rc::new(Session::new(None));
    Page::open(doc_options, options, session, true, None).expect("page")
}

#[track_caller]
fn eval(page: &mut Page, source: &str) -> String {
    match page.exec(&format!("eval {source}")) {
        Reply::Ok(json) => json.trim_matches('"').to_string(),
        Reply::Err(e) => panic!("{source}: {e}"),
        Reply::Unknown => panic!("eval is not a command"),
    }
}

#[test]
fn styles_stay_inside_and_slots_show_the_children() {
    let mut page = open(
        "shadow-style",
        "<div id=h><span id=a slot=top>a</span><b id=b>b</b><i id=c slot=none>c</i></div><p id=out class=in>out</p>\
         <script>
         const root = h.attachShadow({mode: 'open'});
         root.innerHTML = '<style>:host { display: block; width: 300px; height: auto } .in { width: 100px; height: 30px; display: block }'
           + ' ::slotted(b) { display: block; height: 7px } p::after { content: \"\" }</style>'
           + '<slot name=top></slot><div class=in id=inner part=body></div><slot></slot><slot name=empty><em id=fb>fallback</em></slot>';
         window.root = root;
         </script><style>#h::part(body) { width: 120px }</style>",
    );
    let width = |page: &mut Page, what: &str| eval(page, &format!("{what}.getBoundingClientRect().width"));
    let height = |page: &mut Page, what: &str| eval(page, &format!("{what}.getBoundingClientRect().height"));
    assert_eq!(width(&mut page, "h"), "300");
    assert_eq!(width(&mut page, "root.getElementById('inner')"), "120");
    assert_eq!(height(&mut page, "root.getElementById('inner')"), "30");
    assert_eq!(height(&mut page, "b"), "7");
    // The document's sheet does not reach in, the tree's does not reach out.
    assert_eq!(eval(&mut page, "getComputedStyle(out).height === '30px'"), "false");
    // Not assigned: no box.
    assert_eq!(width(&mut page, "c"), "0");
    assert_eq!(eval(&mut page, "root.getElementById('fb').getBoundingClientRect().width > 0"), "true");
    assert_eq!(eval(&mut page, "[a.assignedSlot.name, b.assignedSlot.name, c.assignedSlot].join()"), "top,,");
    assert_eq!(eval(&mut page, "root.querySelector('slot:not([name])').assignedElements().map(e => e.id).join()"), "b");
    assert_eq!(eval(&mut page, "h.innerHTML.includes('slot=\"top\"') && !h.innerHTML.includes('<slot')"), "true");
    assert_eq!(eval(&mut page, "[document.querySelector('.in').id, document.getElementById('inner'), h.children.length].join()"), "out,,3");
    // A change of slot moves the node, and one removed gives the fallback back.
    eval(&mut page, "(a.slot = 'empty', 1)");
    assert_eq!(eval(&mut page, "[a.assignedSlot.name, root.getElementById('fb').getBoundingClientRect().width].join()"), "empty,0");
    eval(&mut page, "(a.remove(), 1)");
    assert_eq!(eval(&mut page, "root.getElementById('fb').getBoundingClientRect().width > 0"), "true");
}

#[test]
fn events_retarget_and_closed_trees_hide() {
    let mut page = open(
        "shadow-events",
        "<div id=h><span id=light>x</span></div><div id=k></div>\
         <script>
         const root = h.attachShadow({mode: 'open'});
         root.innerHTML = '<section id=s><slot></slot><button id=go>go</button></section>';
         window.root = root;
         window.closed = k.attachShadow({mode: 'closed'});
         closed.innerHTML = '<button id=no>no</button>';
         window.seen = [];
         const name = (t) => t === window ? 'window' : t === document ? 'document' : t.nodeType === 11 ? 'root' : (t.id || t.localName);
         window.watch = (node) => node.addEventListener('ping', (e) => seen.push(name(node) + ':' + name(e.target) + ':' + e.eventPhase));
         for (const n of [document, h, root, root.getElementById('s'), root.querySelector('slot'), light]) watch(n);
         window.fire = (node, composed) => { seen.length = 0; node.dispatchEvent(new Event('ping', {bubbles: true, composed})); return seen.join(' '); };
         </script>",
    );
    assert_eq!(
        eval(&mut page, "fire(root.getElementById('go'), true)"),
        "s:go:3 root:go:3 h:h:2 document:h:3"
    );
    assert_eq!(eval(&mut page, "fire(root.getElementById('go'), false)"), "s:go:3 root:go:3");
    assert_eq!(
        eval(&mut page, "fire(light, false)"),
        "light:light:2 slot:light:3 s:light:3 root:light:3 h:light:3 document:light:3"
    );
    assert_eq!(
        eval(&mut page, "(() => { let p; const b = closed.getElementById('no'); k.addEventListener('q', e => p = e.composedPath().length + ',' + e.target.id); b.dispatchEvent(new Event('q', {composed: true, bubbles: true})); return p })()"),
        "5,k"
    );
    assert_eq!(eval(&mut page, "[k.shadowRoot, h.shadowRoot === root, root.parentNode, root.host === h, root.getElementById('go').getRootNode() === root, typeof go === 'undefined'].join()"), ",true,,true,true,true");
    assert_eq!(eval(&mut page, "(root.getElementById('go').focus(), [document.activeElement.id, root.activeElement.id].join())"), "h,go");
}

#[test]
fn custom_elements_are_upgraded_and_react() {
    let mut page = open(
        "shadow-custom",
        "<x-box id=early name=1><b>light</b></x-box>\
         <script>
         window.log = [];
         const before = document.getElementById('early').matches(':defined');
         class XBox extends HTMLElement {
           static observedAttributes = ['name'];
           count = 5;
           constructor() { super(); this.attachShadow({mode: 'open'}).innerHTML = '<style>:host { display: block; height: 40px }</style><slot></slot>'; }
           connectedCallback() { log.push('in ' + this.id); }
           disconnectedCallback() { log.push('out ' + this.id); }
           attributeChangedCallback(n, a, b) { log.push(n + ' ' + a + ' ' + b); }
         }
         customElements.define('x-box', XBox);
         window.XBox = XBox;
         window.first = [before, early.matches(':defined'), early instanceof XBox, early.count, early.getBoundingClientRect().height].join();
         </script>",
    );
    assert_eq!(eval(&mut page, "first"), "false,true,true,5,40");
    assert_eq!(eval(&mut page, "log.splice(0).join()"), "name null 1,in early");
    assert_eq!(
        eval(&mut page, "(() => { const e = new XBox(); e.id = 'n'; e.setAttribute('name', '2'); document.body.append(e); e.remove(); return log.splice(0).join() })()"),
        "name null 2,in n,out n"
    );
    assert_eq!(
        eval(&mut page, "(() => { document.body.insertAdjacentHTML('beforeend', '<x-box id=p></x-box>'); const d = document.createElement('div'); document.body.append(d); d.innerHTML = '<x-box id=q></x-box>'; d.innerHTML = ''; return log.splice(0).join() })()"),
        "in p,in q,out q"
    );
    assert_eq!(eval(&mut page, "customElements.get('x-box') === XBox && document.createElement('x-box') instanceof XBox"), "true");
}

#[test]
fn slotchange_tells_what_was_assigned() {
    let mut page = open(
        "shadow-slotchange",
        "<div id=h></div><script>
         window.got = [];
         const root = h.attachShadow({mode: 'open'});
         root.innerHTML = '<slot></slot>';
         root.firstChild.addEventListener('slotchange', (e) => got.push(e.target.assignedNodes().length));
         </script>",
    );
    eval(&mut page, "(h.append('a'), h.append(document.createElement('p')), 1)");
    assert_eq!(eval(&mut page, "got.join()"), "2");
}

#[test]
fn declared_roots_tab_order_and_reuse() {
    let mut page = open(
        "shadow-declared",
        "<div id=h><template shadowrootmode=open><style>p { height: 25px; margin: 0 }</style><p id=p>in</p><button id=first>1</button><slot></slot></template><button id=second>2</button></div>\
         <button id=third>3</button>",
    );
    assert_eq!(eval(&mut page, "[h.shadowRoot.getElementById('p').getBoundingClientRect().height, h.querySelector('template'), h.shadowRoot.children.length].join()"), "25,,4");
    let mut order = Vec::new();
    for _ in 0..3 {
        page.exec("key Tab");
        order.push(eval(&mut page, "(() => { let a = document.activeElement; return a.shadowRoot ? a.shadowRoot.activeElement.id : a.id })()"));
    }
    assert_eq!(order, ["first", "second", "third"]);
    assert_eq!(eval(&mut page, "(() => { const r = h.attachShadow({mode: 'open'}); return r === h.shadowRoot && r.childNodes.length === 0 })()"), "true");
}

#[test]
fn a_node_moves_between_slots_and_back() {
    let mut page = open(
        "shadow-move",
        "<div id=h><h3 id=t slot=title>title</h3><p id=p>text</p></div><script>
         h.attachShadow({mode: 'open'}).innerHTML = '<style>header { display: flex; min-height: 24px } ::slotted(h3) { font-size: 20px; margin: 0 }</style>'
           + '<header><slot name=title>Untitled</slot><span>x</span></header><slot><em>empty</em></slot>';
         </script>",
    );
    let at = "[t.getBoundingClientRect().height > 0, t.getBoundingClientRect().y < p.getBoundingClientRect().y].join()";
    assert_eq!(eval(&mut page, at), "true,true");
    eval(&mut page, "(t.removeAttribute('slot'), 1)");
    assert_eq!(eval(&mut page, at), "true,true");
    assert_eq!(eval(&mut page, "t.getBoundingClientRect().y >= 24"), "true");
    eval(&mut page, "(t.slot = 'title', 1)");
    assert_eq!(eval(&mut page, "[t.getBoundingClientRect().y < 10, getComputedStyle(t).fontSize].join()"), "true,20px");
}

#[test]
fn what_changes_under_a_host_is_seen_in_its_tree() {
    let mut page = open(
        "shadow-changes",
        "<div id=h><div id=one>one</div><div id=two hidden>two</div></div><span id=s></span><script>
         const root = h.attachShadow({mode: 'open'});
         root.innerHTML = '<style>::slotted(div) { height: 10px } button { width: 90px; height: 28px; display: block } button:hover { width: 120px } .tall { height: 41px }</style>'
           + '<section><slot></slot></section><button id=go>+</button>';
         window.go = root.getElementById('go');
         </script>",
    );
    assert_eq!(
        eval(&mut page, "[document.querySelectorAll('button, section, slot').length, document.querySelector('section'), document.body.querySelectorAll('*').length].join()"),
        "0,,5"
    );
    eval(&mut page, "(one.hidden = true, two.hidden = false, 1)");
    assert_eq!(eval(&mut page, "[one.getBoundingClientRect().height, two.getBoundingClientRect().height, two.getBoundingClientRect().width].join()"), "0,10,800");
    page.exec("hover #s");
    assert_eq!(eval(&mut page, "go.getBoundingClientRect().width"), "90");
    let xy = eval(&mut page, "(() => { const r = go.getBoundingClientRect(); return (r.x + 5) + ' ' + (r.y + 5) })()");
    page.exec(&format!("move {xy}"));
    assert_eq!(eval(&mut page, "[go.matches(':hover'), h.matches(':hover'), go.getBoundingClientRect().width].join()"), "true,true,120");
    eval(&mut page, "(go.className = 'tall', 1)");
    assert_eq!(eval(&mut page, "go.getBoundingClientRect().height"), "41");
}

#[test]
fn leaving_the_document_by_tab_commits_the_edit_once() {
    let mut page = open(
        "tab-out",
        "<button id=first>First</button><textarea id=last></textarea>\
         <script>window.changes = []; last.onchange = () => changes.push(last.value);\
         window.selections = 0; document.addEventListener('selectionchange', () => selections++);</script>",
    );
    for command in ["key Tab", "key Tab", "key x", "key Tab"] {
        page.exec(command);
    }
    assert_eq!(eval(&mut page, "document.activeElement.localName"), "body");
    assert_eq!(eval(&mut page, "changes.join()"), "x");
    page.exec("idle");
    eval(&mut page, "selections = 0");
    page.exec("key Shift+Tab");
    page.exec("idle");
    assert_eq!(eval(&mut page, "document.activeElement.id"), "last");
    assert_eq!(eval(&mut page, "[last.selectionStart, selections].join()"), "1,0");
    page.exec("key Tab");
    assert_eq!(eval(&mut page, "document.activeElement.localName"), "body");
    assert_eq!(eval(&mut page, "changes.join()"), "x");
}

#[test]
fn date_and_time_fields_are_typed_segment_by_segment() {
    let mut page = open(
        "date-fields",
        "<input id=d type=date><input id=t type=time><input id=m type=month value=2026-03><input id=next>\
         <script>window.seen = []; for (const e of [d, t, m]) for (const n of ['input', 'change']) e.addEventListener(n, () => seen.push(n + ' ' + e.id + ' ' + e.value));</script>",
    );
    let keys = |page: &mut Page, keys: &[&str]| {
        for key in keys {
            page.exec(&format!("key {key}"));
        }
    };
    assert_eq!(eval(&mut page, "[d.getBoundingClientRect().width > 100, d.childNodes.length, d.shadowRoot, t.getBoundingClientRect().width > 60].join()"), "true,0,,true");
    keys(&mut page, &["Tab", "0", "3", "7", "2", "0", "2"]);
    assert_eq!(eval(&mut page, "[document.activeElement.id, d.value].join()"), "d,0202-03-07");
    keys(&mut page, &["6"]);
    assert_eq!(eval(&mut page, "[d.value, seen.slice(-2).join()].join()"), "2026-03-07,input d 2026-03-07,change d 2026-03-07");
    keys(&mut page, &["ArrowLeft", "ArrowUp"]);
    assert_eq!(eval(&mut page, "d.value"), "2026-03-08");
    keys(&mut page, &["Backspace"]);
    assert_eq!(eval(&mut page, "[d.value, seen.at(-1)].join()"), ",change d ");
    keys(&mut page, &["9", "Tab", "Tab", "0", "9", "4", "5", "p"]);
    assert_eq!(eval(&mut page, "[d.value, document.activeElement.id, t.value].join()"), "2026-03-09,t,21:45");
    // The button of the picker is a stop of its own.
    keys(&mut page, &["Tab", "Tab"]);
    assert_eq!(eval(&mut page, "document.activeElement.id"), "m");
    keys(&mut page, &["ArrowDown", "ArrowDown", "ArrowDown"]);
    assert_eq!(eval(&mut page, "m.value"), "2026-12");
    keys(&mut page, &["Tab", "Tab", "Tab"]);
    assert_eq!(eval(&mut page, "document.activeElement.id"), "next");
    assert_eq!(eval(&mut page, "(d.value = '2027-11-30', d.getBoundingClientRect(), d.value)"), "2027-11-30");
    page.exec("click #d");
    keys(&mut page, &["ArrowUp"]);
    assert_eq!(eval(&mut page, "document.activeElement.id"), "d");
    assert_ne!(eval(&mut page, "d.value"), "2027-11-30");
}

#[test]
fn date_fields_keep_to_min_max_step_and_readonly() {
    let mut page = open(
        "date-limits",
        "<input id=d type=date value=2026-06-10 min=2026-03-01 max=2026-06-30><input id=t type=time value=10:05 step=900>\
         <input id=s type=time step=15 value=10:00:10><input id=r type=date value=2026-03-07 readonly><input id=h type=time value=23:59><input id=next>",
    );
    let keys = |page: &mut Page, keys: &str| {
        for key in keys.split(' ') {
            page.exec(&format!("key {key}"));
        }
    };
    let value = |page: &mut Page, id: &str| eval(page, &format!("{id}.value"));
    // The month turns around between the ends, the year cannot change.
    keys(&mut page, "Tab ArrowUp ArrowUp");
    assert_eq!(value(&mut page, "d"), "2026-04-10");
    keys(&mut page, "Tab Tab ArrowUp Tab Tab");
    assert_eq!(value(&mut page, "d"), "2026-04-10");
    // A step of a quarter hour: minutes go by 15.
    keys(&mut page, "Tab ArrowUp");
    assert_eq!(value(&mut page, "t"), "10:15");
    keys(&mut page, "ArrowDown ArrowDown");
    assert_eq!(value(&mut page, "t"), "10:45");
    keys(&mut page, "Tab Tab Tab Tab Tab ArrowUp");
    assert_eq!(value(&mut page, "s"), "10:00:15");
    // A field that cannot be changed has no picker to stop at.
    keys(&mut page, "Tab Tab Tab");
    assert_eq!(eval(&mut page, "document.activeElement.id"), "r");
    keys(&mut page, "ArrowUp 5 Backspace Tab Tab Tab");
    assert_eq!(eval(&mut page, "[r.value, document.activeElement.id].join()"), "2026-03-07,h");
    // A zero is noon or midnight, and 13 is one in the afternoon.
    keys(&mut page, "0 0");
    assert_eq!(value(&mut page, "h"), "12:59");
    keys(&mut page, "Shift+Tab");
    keys(&mut page, "Tab ArrowLeft 1 5 0 9");
    assert_eq!(value(&mut page, "h"), "15:09");
}

#[test]
fn a_date_field_keeps_its_default_beside_its_value() {
    let mut page = open("date-default", "<form id=f><input id=d type=date value=2026-03-07></form>");
    page.exec("key Tab");
    page.exec("key ArrowUp");
    assert_eq!(eval(&mut page, "[d.value, d.defaultValue, d.getAttribute('value')].join()"), "2026-04-07,2026-03-07,2026-03-07");
    assert_eq!(eval(&mut page, "(f.reset(), d.value)"), "2026-03-07");
    page.exec("key ArrowUp");
    assert_eq!(eval(&mut page, "d.value"), "2026-04-07");
}

#[test]
fn constructed_sheets_are_adopted_and_follow_changes() {
    let mut page = open(
        "adopted",
        "<div id=h></div><p id=p>out</p><script>\
         const root = h.attachShadow({ mode: 'open' }); root.innerHTML = '<div id=in>a</div>';\
         window.one = new CSSStyleSheet(); one.replaceSync('#in, p { height: 40px; }');\
         window.two = new CSSStyleSheet(); root.adoptedStyleSheets = [one];</script>",
    );
    let heights = "[h.shadowRoot.getElementById('in').offsetHeight, p.offsetHeight > 30].join()";
    assert_eq!(eval(&mut page, heights), "40,false");
    assert_eq!(eval(&mut page, "(two.replaceSync('#in { height: 50px }'), h.shadowRoot.adoptedStyleSheets.push(two), h.shadowRoot.getElementById('in').offsetHeight)"), "50");
    assert_eq!(eval(&mut page, "(two.insertRule('#in { height: 60px }', 1), h.shadowRoot.getElementById('in').offsetHeight)"), "60");
    assert_eq!(eval(&mut page, "(document.adoptedStyleSheets = [one], p.offsetHeight)"), "40");
    assert_eq!(eval(&mut page, "(document.adoptedStyleSheets = [], h.shadowRoot.adoptedStyleSheets = [], [p.offsetHeight > 30, h.shadowRoot.getElementById('in').offsetHeight > 30].join())"), "false,false");
}

#[test]
fn forms_and_animations_that_web_components_use() {
    let mut page = open(
        "wc-forms",
        "<div id=h></div><form id=f><input name=a value=1></form>\
         <div id=ib style=display:inline-block><a id=a style='display:inline-flex;width:100%'>text</a></div><script>\
         window.seen = []; const root = h.attachShadow({ mode: 'open' });\
         root.innerHTML = '<form><input id=i><button>go</button></form>';\
         root.querySelector('form').addEventListener('submit', (e) => { e.preventDefault(); seen.push('submit ' + e.submitter.textContent); });\
         f.addEventListener('formdata', (e) => e.formData.append('b', '2'));\
         const an = ib.animate([{ opacity: 0 }, { opacity: 1 }], 20); an.onfinish = () => seen.push('finish');\
         an.finished.then(() => seen.push('finished'));\
         root.getElementById('i').focus();</script>",
    );
    page.exec("key Enter");
    page.exec("advance 100");
    assert_eq!(eval(&mut page, "seen.sort().join()"), "finish,finished,submit go");
    assert_eq!(eval(&mut page, "[...new FormData(f)].join(';')"), "a,1;b,2");
    assert_eq!(eval(&mut page, "[ib.offsetWidth < 100, a.offsetWidth === ib.offsetWidth].join()"), "true,true");
}
