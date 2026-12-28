use crate::slot::Slot;
use super::*;

/// The parts of the address an object stands for.
pub(super) fn url_of<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, Vec<String>> {
    let page = || host(cx).parse_url(&host(cx).url(), None);
    match v {
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Url(u)),
            ..
        }) => Ok(u.borrow().clone()),
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Node(id)),
            ..
        }) => {
            let v = host(cx).attribute(*id, "href").unwrap_or_default();
            let u = host(cx).parse_url(&v, Some(&host(cx).url()));
            Ok(if u.is_empty() { page() } else { u })
        }
        // `location` is the address of the page.
        _ => Ok(page()),
    }
}
pub(super) fn url_part<'g>(cx: Cx<'g>, this: V<'g>, part: usize) -> R<'g> {
    Ok(cx.str(url_of(cx, this)?.get(part).map_or("", String::as_str)))
}
pub(super) static URL_PROPS: Props = props! {
    "href" |cx, this| url_part(cx, this, 0);
    "protocol" |cx, this| url_part(cx, this, 1);
    "host" |cx, this| url_part(cx, this, 2);
    "hostname" |cx, this| url_part(cx, this, 3);
    "port" |cx, this| url_part(cx, this, 4);
    "pathname" |cx, this| url_part(cx, this, 5);
    "search" |cx, this| url_part(cx, this, 6);
    "hash" |cx, this| url_part(cx, this, 7);
    "origin" |cx, this| url_part(cx, this, 8);
};
pub(super) static URL_METHODS: &[FnInfo] = methods! {
    "toString" 0 |cx, this, _| url_part(cx, this, 0);
};

/// A place to scroll to; one that is not given stays as it is.
fn offset<'g>(cx: Cx<'g>, v: V<'g>, now: f64) -> R<'g, f64> {
    if matches!(v, V::Undef) {
        return Ok(now);
    }
    let n = cx.to_num(v)?;
    Ok(if n.is_nan() { 0.0 } else { n })
}

/// Goes to an address; the host knows a part of this page from another page.
fn visit<'g>(cx: Cx<'g>, v: V<'g>, replace: bool) -> R<'g> {
    let text = cx.to_string(v)?;
    let to = host(cx).parse_url(&text, Some(&host(cx).url()));
    let Some(to) = to.first() else {
        let why = format!(
            "Failed to set the 'href' property on 'Location': '{text}' is not a valid URL."
        );
        return error(cx, "SyntaxError", &why);
    };
    host(cx).navigate(to, replace);
    Ok(V::Undef)
}
fn visit_part<'g>(cx: Cx<'g>, part: u32, v: V<'g>) -> R<'g> {
    let v = cx.to_string(v)?;
    let to = host(cx).set_url_part(&host(cx).url(), part, &v);
    if let Some(to) = to.first() {
        host(cx).navigate(to, false);
    }
    Ok(V::Undef)
}
static OWN_LOCATION: FnInfo =
    FnInfo::new("location", |_cx, env, _, _| Ok(env[0]), 0, FnKind::Arrow);
static SET_LOCATION: FnInfo = FnInfo::new(
    "location",
    |cx, _env, _, args| visit(cx, arg(args, 0), false),
    1,
    FnKind::Arrow,
);

/// The document has the window's `location` of its own.
pub(super) fn location_of_document<'g>(cx: Cx<'g>, document: V<'g>) {
    let a = cx.atom("location");
    if let (V::Obj(document), Some((slot, flags))) = (document, cx.global().shape.get().find(a)) {
        cx.define(document, a, cx.global().slot(slot), flags);
    }
}

pub(super) static LOCATION: &[FnInfo] = methods! {
    "assign" 1 |cx, _, args| visit(cx, arg(args, 0), false);
    "replace" 1 |cx, _, args| visit(cx, arg(args, 0), true);
    "reload" 0 |cx, _, _| { host(cx).history_go(0); Ok(V::Undef) };
};
pub(super) static LOCATION_PROPS: Props = props! {
    "href" |cx, this| url_part(cx, this, 0), set |cx, _this, v| visit(cx, v, false);
    "protocol" |cx, this| url_part(cx, this, 1), set |cx, _this, v| visit_part(cx, 1, v);
    "host" |cx, this| url_part(cx, this, 2), set |cx, _this, v| visit_part(cx, 2, v);
    "hostname" |cx, this| url_part(cx, this, 3), set |cx, _this, v| visit_part(cx, 3, v);
    "port" |cx, this| url_part(cx, this, 4), set |cx, _this, v| visit_part(cx, 4, v);
    "pathname" |cx, this| url_part(cx, this, 5), set |cx, _this, v| visit_part(cx, 5, v);
    "search" |cx, this| url_part(cx, this, 6), set |cx, _this, v| visit_part(cx, 6, v);
    "hash" |cx, this| url_part(cx, this, 7), set |cx, _this, v| visit_part(cx, 7, v);
};

pub(super) static HISTORY: &[FnInfo] = methods! {
    "pushState" 3 |cx, _, args| go(cx, args, false);
    "replaceState" 3 |cx, _, args| go(cx, args, true);
    "back" 0 |cx, _, _| { host(cx).history_go(-1); Ok(V::Undef) };
    "forward" 0 |cx, _, _| { host(cx).history_go(1); Ok(V::Undef) };
    "go" 1 |cx, _, args| {
        let by = cx.to_num(arg(args, 0))?;
        host(cx).history_go(if by.is_nan() { 0 } else { by as i32 });
        Ok(V::Undef)
    };
};
pub(super) static HISTORY_PROPS: Props = props! {
    "length" |cx, _this| Ok(V::Num(host(cx).history_length().into()));
    "scrollRestoration" |cx, _this| Ok(cx.str(if dom(cx).manual.get() { "manual" } else { "auto" })),
        set |cx, _this, v| {
            let v = cx.to_string(v)?;
            if matches!(v.as_str(), "auto" | "manual") {
                dom(cx).manual.set(v == "manual");
                host(cx).scroll_restoration(v == "manual");
            }
            Ok(V::Undef)
        };
    "state" |cx, _this| Ok(match dom(cx).state.get() { V::Undef => V::Null, v => v });
};
pub(super) fn go<'g>(cx: Cx<'g>, args: &[V<'g>], replace: bool) -> R<'g> {
    dom(cx).state.set(arg(args, 0));
    let to = if arg(args, 2).nullish() {
        host(cx).url()
    } else {
        cx.to_string(args[2])?
    };
    let to = host(cx).parse_url(&to, Some(&host(cx).url()));
    // What `popstate` gives after a reload; not every state is JSON.
    let state = match crate::builtins::json_text(cx, &[arg(args, 0)])? {
        V::Str(s) => s.utf8().into_owned(),
        _ => "null".into(),
    };
    if let Some(to) = to.first() {
        host(cx).push_state(to, &state, replace);
        loads::enter(cx, to);
    }
    Ok(V::Undef)
}

pub(super) static SIGNAL: &[FnInfo] = methods! {
    "throwIfAborted" 0 |cx, this, _| {
        if cx.get_named(this, "aborted")?.truthy() {
            return cx.throw(cx.get_named(this, "reason")?);
        }
        Ok(V::Undef)
    };
};
pub(super) static CONTROLLER_PROPS: Props = props! {
    "signal" |cx, this| cx.get_named(this, "@@signal");
};
pub(super) static SIGNAL_PROPS: Props = props! {
    "aborted" |_cx, this| Ok(V::Bool(matches!(this, V::Obj(Obj { kind: Kind::Host(HostKind::Signal(a, _)), .. }) if a.get())));
    "reason" |_cx, this| Ok(match this { V::Obj(Obj { kind: Kind::Host(HostKind::Signal(_, r)), .. }) => r.get(), _ => V::Undef });
};
fn signal<'g>(cx: Cx<'g>) -> V<'g> {
    let kind = Kind::Host(HostKind::Signal(Cell::new(false), Slot::default()));
    V::Obj(cx.alloc(P::Host(H::Signal), kind))
}

/// Aborts a signal once, with a reason or the error of the given name.
fn abort_signal<'g>(cx: Cx<'g>, s: V<'g>, reason: V<'g>, name: &str, message: &str) -> R<'g> {
    if let V::Obj(Obj {
        kind: Kind::Host(HostKind::Signal(a, r)),
        ..
    }) = s
        && !a.replace(true)
    {
        r.set(if matches!(reason, V::Undef) {
            let e = cx.error(P::Error, message);
            if let V::Obj(o) = e {
                cx.define(o, cx.names.name, cx.str(name), C);
            }
            e
        } else {
            reason
        });
        fire(cx, s, H::Event, "abort", false)?;
    }
    Ok(V::Undef)
}

static TIMED_OUT: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| abort_signal(cx, env[0], V::Undef, "TimeoutError", "signal timed out"),
    0,
    FnKind::Arrow,
);
static FOLLOW: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| {
        let reason = cx.get_named(env[1], "reason")?;
        abort_signal(cx, env[0], reason, "AbortError", "")
    },
    0,
    FnKind::Arrow,
);

static SIGNAL_STATICS: &[FnInfo] = methods! {
    "abort" 0 |cx, _, args| {
        let s = signal(cx);
        abort_signal(cx, s, arg(args, 0), "AbortError", "signal is aborted without reason")?;
        Ok(s)
    };
    "timeout" 1 |cx, _, args| {
        let s = signal(cx);
        let f = cx.func(&TIMED_OUT, &[s]);
        timer(cx, &[f, arg(args, 0)], false)?;
        Ok(s)
    };
    "any" 1 |cx, _, args| {
        let s = signal(cx);
        for other in cx.array_like(arg(args, 0))? {
            if cx.get_named(other, "aborted")?.truthy() {
                let reason = cx.get_named(other, "reason")?;
                abort_signal(cx, s, reason, "AbortError", "")?;
                break;
            }
            let f = cx.func(&FOLLOW, &[s, other]);
            listen(cx, other, &[cx.str("abort"), f], true)?;
        }
        Ok(s)
    };
};

pub(super) static CONTROLLER: &[FnInfo] = methods! {
    "abort" 0 |cx, this, args| {
        let s = cx.get_named(this, "signal")?;
        if let V::Obj(Obj { kind: Kind::Host(HostKind::Signal(a, r)), .. }) = s
            && !a.replace(true) {
                r.set(if args.first().is_none_or(|a| matches!(a, V::Undef)) {
                    let e = cx.error(P::Error, "signal is aborted without reason");
                    if let V::Obj(o) = e {
                        cx.define(o, cx.names.name, cx.str("AbortError"), C);
                    }
                    e
                } else {
                    args[0]
                });
                fire(cx, s, H::Event, "abort", false)?;
            }
        Ok(V::Undef)
    };
};

pub(super) fn timer<'g>(cx: Cx<'g>, args: &[V<'g>], every: bool) -> R<'g> {
    let ms = cx.to_num(arg(args, 1))?;
    let ms = if ms.is_nan() { 0.0 } else { ms.max(0.0) };
    let dm = dom(cx);
    let id = dm.id();
    dm.timers.borrow_mut().push(Timer {
        id,
        at: dm.time() + ms,
        every: every.then_some(ms.max(4.0)),
        f: arg(args, 0),
        args: args.get(2..).unwrap_or(&[]).to_vec(),
    });
    Ok(V::Num(id as f64))
}
pub(super) fn clear<'g>(cx: Cx<'g>, args: &[V<'g>]) -> R<'g> {
    if let V::Num(n) = arg(args, 0) {
        dom(cx).timers.borrow_mut().retain(|t| t.id as f64 != n);
        dom(cx).frames.borrow_mut().retain(|t| t.0 as f64 != n);
    }
    Ok(V::Undef)
}

pub(super) static WINDOW: &[FnInfo] = methods! {
    "setTimeout" 2 |cx, _, args| timer(cx, args, false);
    "setInterval" 2 |cx, _, args| timer(cx, args, true);
    "clearTimeout" 1 |cx, _, args| clear(cx, args);
    "clearInterval" 1 |cx, _, args| clear(cx, args);
    "cancelAnimationFrame" 1 |cx, _, args| clear(cx, args);
    "cancelIdleCallback" 1 |cx, _, args| clear(cx, args);
    "requestAnimationFrame" 1 |cx, _, args| {
        let id = dom(cx).id();
        dom(cx).frames.borrow_mut().push((id, arg(args, 0)));
        host(cx).request_frame();
        Ok(V::Num(id as f64))
    };
    "requestIdleCallback" 1 |cx, _, args| timer(cx, &[arg(args, 0), V::Num(1.0)], false);
    "getComputedStyle" 1 |cx, _, args| {
        flush(cx);
        Ok(V::Obj(cx.alloc(P::Host(H::Style), Kind::Host(HostKind::Computed(id_of(cx, arg(args, 0))?)))))
    };
    "scrollTo" 2 |cx, _, args| {
        let (x, y) = match arg(args, 0) {
            o @ V::Obj(_) => (cx.get_named(o, "left")?, cx.get_named(o, "top")?),
            x => (x, arg(args, 1)),
        };
        // How far it goes is known once what was put in has its layout.
        host(cx).flush();
        let now = host(cx).viewport();
        let now = |at: usize| now.get(at).copied().unwrap_or(0.0);
        let (x, y) = (offset(cx, x, now(2))?, offset(cx, y, now(3))?);
        host(cx).scroll_to(x, y);
        Ok(V::Undef)
    };
};
pub(super) static WINDOW_PROPS: Props = props! {
    "event" |cx, _this| Ok(dom(cx).event.get());
    "innerWidth" |cx, _this| Ok(V::Num(host(cx).viewport().first().copied().unwrap_or(0.0)));
    "innerHeight" |cx, _this| Ok(V::Num(host(cx).viewport().get(1).copied().unwrap_or(0.0)));
    "scrollX" |cx, _this| Ok(V::Num(host(cx).viewport().get(2).copied().unwrap_or(0.0)));
    "scrollY" |cx, _this| Ok(V::Num(host(cx).viewport().get(3).copied().unwrap_or(0.0)));
};
pub(super) static CSS: &[FnInfo] = methods! {
    "escape" 1 |cx, _, args| {
        let mut out = String::new();
        for (i, c) in cx.to_string(arg(args, 0))?.chars().enumerate() {
            if c.is_ascii_digit() && i == 0 {
                out.push_str(&format!("\\{:x} ", c as u32));
            } else {
                if c.is_ascii() && !c.is_ascii_alphanumeric() && c != '-' && c != '_' {
                    out.push('\\');
                }
                out.push(c);
            }
        }
        Ok(cx.str(&out))
    };
    "supports" 1 |_cx, _, _| Ok(V::Bool(false));
};

pub(super) static PERFORMANCE: &[FnInfo] = methods! {
    "now" 0 |cx, _, _| Ok(V::Num(dom(cx).time()));
};

macro_rules! class {
    ($cx:ident, $name:literal, $h:expr, |$c:ident, $args:ident| $make:expr) => {{
        static F: FnInfo = FnInfo::new($name, |$c, _env, _this, $args| $make, 1, FnKind::Ctor);
        $cx.add_class(&F, P::Host($h), &[])
    }};
}

/// `HANDLER_NAMES` of the script engine.
const HANDLERS: &str = "abort blur cancel change click close contextmenu copy cut dblclick drag \
    dragend dragenter dragleave dragover dragstart drop error focus focusin focusout input invalid \
    keydown keypress keyup load mousedown mouseenter mouseleave mousemove mouseout mouseover \
    mouseup paste pointercancel pointerdown pointerenter pointerleave pointermove pointerout \
    pointerover pointerup reset resize scroll scrollend select submit toggle touchcancel touchend \
    touchmove touchstart transitionend animationend animationstart animationiteration \
    animationcancel transitionrun transitionstart transitioncancel wheel beforeinput";

/// The time of the page starts with its document, not with the realm.
pub(super) fn begin<'g>(cx: Cx<'g>) {
    if let Ok(V::Obj(performance)) = cx.get_named(V::Obj(cx.global()), "performance") {
        cx.define(performance, cx.atom("timeOrigin"), V::Num(now()), 7);
    }
    // As the engine says it: scripts look for systems and browsers in it.
    if let Ok(V::Obj(navigator)) = cx.get_named(V::Obj(cx.global()), "navigator") {
        let agent = host(cx).user_agent();
        cx.define(navigator, cx.atom("userAgent"), cx.str(&agent), 7);
    }
}

pub(crate) fn install<'g>(cx: Cx<'g>) {
    let p = |h: H| cx.proto(P::Host(h));
    for (h, up) in [
        (H::Node, H::EventTarget),
        (H::Element, H::Node),
        (H::HtmlElement, H::Element),
        (H::SvgElement, H::Element),
        (H::CharacterData, H::Node),
        (H::Text, H::CharacterData),
        (H::Comment, H::CharacterData),
        (H::Document, H::Node),
        (H::Fragment, H::Node),
        (H::UiEvent, H::Event),
        (H::CustomEvent, H::Event),
        (H::Signal, H::EventTarget),
    ] {
        cx.set_proto(p(h), Some(p(up)));
    }
    fn no<'g>(cx: Cx<'g>) -> R<'g> {
        cx.type_error("Illegal constructor")
    }
    super::errors::install(cx);
    // Handler properties are there before a script sets one: a library asks
    // `'onclick' in element` for the name of an event.
    for name in HANDLERS.split(' ') {
        let a = cx.atom(&format!("on{name}"));
        for o in [p(H::HtmlElement), p(H::SvgElement), p(H::Document), cx.global()] {
            let touch = name.starts_with("touch") && std::ptr::eq(o, cx.global());
            if !touch && o.shape.get().find(a).is_none() {
                cx.define(o, a, V::Null, 7);
            }
        }
    }
    // What only the window and only the document are told.
    let window = "popstate hashchange beforeunload unload pagehide pageshow message storage \
                  unhandledrejection rejectionhandled online offline languagechange DOMContentLoaded";
    let document = "readystatechange visibilitychange selectionchange DOMContentLoaded";
    for (o, names) in [(cx.global(), window), (p(H::Document), document)] {
        for name in names.split_whitespace() {
            let a = cx.atom(&format!("on{name}"));
            if o.shape.get().find(a).is_none() {
                cx.define(o, a, V::Null, 7);
            }
        }
    }
    class!(cx, "Node", H::Node, |cx, _a| no(cx));
    class!(cx, "Element", H::Element, |cx, _a| no(cx));
    class!(cx, "HTMLElement", H::HtmlElement, |cx, _a| no(cx));
    class!(cx, "SVGElement", H::SvgElement, |cx, _a| no(cx));
    class!(cx, "CharacterData", H::CharacterData, |cx, _a| no(cx));
    class!(cx, "Text", H::Text, |cx, a| Ok(new_text(
        cx,
        &cx.to_string(arg(a, 0))?
    )));
    class!(cx, "Comment", H::Comment, |cx, _a| no(cx));
    class!(cx, "Document", H::Document, |cx, _a| no(cx));
    class!(cx, "DocumentFragment", H::Fragment, |cx, _a| {
        let id = host(cx).create_fragment();
        Ok(new_node(cx, id))
    });
    class!(cx, "EventTarget", H::EventTarget, |cx, _a| Ok(V::Obj(
        cx.alloc_new(P::Host(H::EventTarget), Kind::Plain)?
    )));
    class!(cx, "Event", H::Event, |cx, a| new_event(
        cx,
        H::Event,
        cx.to_key(arg(a, 0))?,
        arg(a, 1)
    ));
    class!(cx, "CustomEvent", H::CustomEvent, |cx, a| new_event(
        cx,
        H::CustomEvent,
        cx.to_key(arg(a, 0))?,
        arg(a, 1)
    ));
    for (at, name) in ["NONE", "CAPTURING_PHASE", "AT_TARGET", "BUBBLING_PHASE"].iter().enumerate() {
        let (a, v) = (cx.atom(name), V::Num(at as f64));
        cx.define(p(H::Event), a, v, E);
        if let Ok(V::Obj(class)) = cx.get_named(V::Obj(p(H::Event)), "constructor") {
            cx.define(class, a, v, E);
        }
    }
    let node_constants = [
        "ELEMENT_NODE=1",
        "ATTRIBUTE_NODE=2",
        "TEXT_NODE=3",
        "CDATA_SECTION_NODE=4",
        "PROCESSING_INSTRUCTION_NODE=7",
        "COMMENT_NODE=8",
        "DOCUMENT_NODE=9",
        "DOCUMENT_TYPE_NODE=10",
        "DOCUMENT_FRAGMENT_NODE=11",
        "DOCUMENT_POSITION_DISCONNECTED=1",
        "DOCUMENT_POSITION_PRECEDING=2",
        "DOCUMENT_POSITION_FOLLOWING=4",
        "DOCUMENT_POSITION_CONTAINS=8",
        "DOCUMENT_POSITION_CONTAINED_BY=16",
        "DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC=32",
    ];
    let constructor = cx.get_named(V::Obj(p(H::Node)), "constructor");
    for (name, value) in node_constants.iter().filter_map(|c| c.split_once('=')) {
        let (a, v) = (cx.atom(name), V::Num(value.parse().unwrap_or_default()));
        cx.define(p(H::Node), a, v, E);
        if let Ok(V::Obj(class)) = constructor {
            cx.define(class, a, v, E);
        }
    }
    // Each has its own prototype, so that `instanceof` tells them apart.
    for (name, parent) in [
        ("UIEvent", ""),
        ("MouseEvent", "UIEvent"),
        ("PointerEvent", "MouseEvent"),
        ("KeyboardEvent", "UIEvent"),
        ("InputEvent", "UIEvent"),
        ("FocusEvent", "UIEvent"),
    ] {
        static F: FnInfo = FnInfo::new(
            "UIEvent",
            |cx, env, _, a| match env[0] {
                V::Obj(class) => {
                    super::events::construct(cx, class, cx.to_key(arg(a, 0))?, arg(a, 1))
                }
                _ => no(cx),
            },
            1,
            FnKind::Ctor,
        );
        let proto = match super::events::class_proto(cx, parent) {
            Some(up) => cx.alloc_with(up, Kind::Plain),
            None => p(H::UiEvent),
        };
        let f = cx.func(&F, &[V::Obj(proto)]);
        if let V::Obj(o) = f {
            cx.add(o, cx.names.prototype, V::Obj(proto), 0);
            cx.define(proto, cx.names.constructor, f, crate::object::W | C);
        }
        cx.set_global(name, f);
    }
    class!(cx, "URL", H::Url, |cx, a| {
        let s = cx.to_string(arg(a, 0))?;
        let base = if a.len() > 1 {
            Some(cx.to_string(a[1])?)
        } else {
            None
        };
        let u = host(cx).parse_url(&s, base.as_deref());
        if u.is_empty() {
            return cx.type_error("Failed to construct 'URL': Invalid URL");
        }
        let kind = Kind::Host(HostKind::Url(Box::new(RefCell::new(u))));
        Ok(V::Obj(cx.alloc(P::Host(H::Url), kind)))
    });
    class!(cx, "AbortSignal", H::Signal, |cx, _a| no(cx));
    if let Ok(V::Obj(f)) = cx.get_named(V::Obj(cx.global()), "AbortSignal") {
        cx.add_methods(f, SIGNAL_STATICS);
    }
    class!(cx, "AbortController", H::Controller, |cx, _a| {
        let o = cx.alloc(P::Host(H::Controller), Kind::Plain);
        let s = cx.alloc(
            P::Host(H::Signal),
            Kind::Host(HostKind::Signal(Cell::new(false), Slot::default())),
        );
        cx.define(o, cx.atom("@@signal"), V::Obj(s), 0);
        Ok(V::Obj(o))
    });

    class!(cx, "NodeList", H::List, |cx, _a| no(cx));
    class!(cx, "HTMLCollection", H::Collection, |cx, _a| no(cx));
    class!(cx, "DOMTokenList", H::ClassList, |cx, _a| no(cx));
    class!(cx, "CSSStyleDeclaration", H::Style, |cx, _a| no(cx));

    cx.add_methods(p(H::EventTarget), TARGET);
    cx.add_methods(p(H::Node), NODE);
    add_props(cx, p(H::Node), NODE_PROPS);
    cx.add_methods(p(H::Element), ELEMENT);
    add_props(cx, p(H::Element), ELEMENT_PROPS);
    add_props(cx, p(H::Element), REFLECTED);
    // The parts of a link; `href` of an element is not the address of the page.
    add_props(cx, p(H::Element), &URL_PROPS[1..]);
    add_props(cx, p(H::Element), LINK_PROPS);
    cx.add_methods(p(H::Document), DOCUMENT);
    add_props(cx, p(H::Document), DOCUMENT_PROPS);
    cx.add_methods(p(H::Event), EVENT);
    add_props(cx, p(H::Event), EVENT_PROPS);
    cx.add_methods(p(H::ClassList), CLASS_LIST);
    add_props(cx, p(H::ClassList), CLASS_PROPS);
    cx.add_methods(p(H::Style), STYLE);
    cx.add_methods(p(H::List), LIST);
    add_props(cx, p(H::List), LIST_PROPS);
    cx.add_methods(p(H::Collection), COLLECTION);
    add_props(cx, p(H::Collection), LIST_PROPS);
    cx.add_methods(p(H::Url), URL_METHODS);
    add_props(cx, p(H::Url), URL_PROPS);
    cx.add_methods(p(H::Controller), CONTROLLER);
    add_props(cx, p(H::Signal), SIGNAL_PROPS);
    cx.add_methods(p(H::Signal), SIGNAL);
    add_props(cx, p(H::Controller), CONTROLLER_PROPS);
    let g = cx.global();
    cx.add_methods(g, TARGET);
    cx.add_methods(g, WINDOW);
    add_props(cx, g, WINDOW_PROPS);
    for n in ["window", "self", "top", "parent"] {
        cx.set_global(n, V::Obj(g));
    }
    let location = cx.object();
    cx.add_methods(location, URL_METHODS);
    add_props(cx, location, URL_PROPS);
    cx.add_methods(location, LOCATION);
    cx.define(location, cx.atom("ancestorOrigins"), cx.array(Vec::new()), E);
    add_props(cx, location, LOCATION_PROPS);
    // A write to `window.location` navigates too.
    let get = cx.func(&OWN_LOCATION, &[V::Obj(location)]);
    let set = cx.func(&SET_LOCATION, &[]);
    cx.define_acc(cx.global(), cx.atom("location"), Some(get), Some(set), C | E);
    let history = cx.object();
    cx.add_methods(history, HISTORY);
    add_props(cx, history, HISTORY_PROPS);
    cx.set_global("history", V::Obj(history));
    let css = cx.object();
    cx.add_methods(css, CSS);
    cx.set_global("CSS", V::Obj(css));
    let performance = cx.object();
    cx.add_methods(performance, PERFORMANCE);
    cx.set_global("performance", V::Obj(performance));
    let navigator = cx.object();
    for (n, v) in [
        ("userAgent", ""),
        ("language", "en-US"),
        #[cfg(feature = "doc")]
        ("platform", krate_doc::navigator_platform()),
        #[cfg(not(feature = "doc"))]
        ("platform", if cfg!(windows) { "Win32" } else { "Linux x86_64" }),
    ] {
        cx.define(navigator, cx.atom(n), cx.str(v), 7);
    }
    cx.define(navigator, cx.atom("onLine"), V::Bool(true), 7);
    cx.set_global("navigator", V::Obj(navigator));
    super::shape::install(cx);
}
