//! What nobody caught, told to the window: the `error` event, `onerror`,
//! `reportError` and `unhandledrejection`.

use super::events::class_proto;
use super::*;
use crate::object::{HIDDEN, W};

fn member<'g>(cx: Cx<'g>, o: &'g Obj<'g>, name: &str, v: V<'g>) {
    cx.define(o, cx.atom(name), v, E | C);
}

/// An event of the class `h` with `fields`, each as `init` says or else as
/// given here.
fn with_fields<'g>(
    cx: Cx<'g>,
    h: H,
    kind: Atom,
    init: V<'g>,
    fields: &[(&str, V<'g>)],
) -> R<'g> {
    let ev = new_event(cx, h, kind, init)?;
    let V::Obj(o) = ev else {
        return Ok(ev);
    };
    for (name, fallback) in fields {
        let a = cx.atom(name);
        let given = match init {
            V::Obj(_) => cx.get_atom(init, a)?,
            _ => V::Undef,
        };
        let v = if matches!(given, V::Undef) {
            *fallback
        } else {
            given
        };
        member(cx, o, name, v);
    }
    Ok(ev)
}

/// The event of the class the parts have under `name`, when they are there:
/// its members are on the prototype.
fn of_part<'g>(cx: Cx<'g>, name: &str, kind: Atom, init: V<'g>) -> Option<R<'g>> {
    // Asking for the class runs a part that waits, which sets the flag.
    let class = class_proto(cx, name)?;
    if !dom(cx).hooks.fields.get() {
        return None;
    }
    Some(super::events::construct(cx, class, kind, init))
}

fn error_event<'g>(cx: Cx<'g>, kind: Atom, init: V<'g>) -> R<'g> {
    if let Some(ev) = of_part(cx, "ErrorEvent", kind, init) {
        return ev;
    }
    with_fields(
        cx,
        H::ErrorEvent,
        kind,
        init,
        &[
            ("message", cx.str("")),
            ("filename", cx.str("")),
            ("lineno", V::Num(0.0)),
            ("colno", V::Num(0.0)),
            ("error", V::Undef),
        ],
    )
}

fn rejection_event<'g>(cx: Cx<'g>, kind: Atom, init: V<'g>) -> R<'g> {
    if let Some(ev) = of_part(cx, "PromiseRejectionEvent", kind, init) {
        return ev;
    }
    with_fields(
        cx,
        H::RejectionEvent,
        kind,
        init,
        &[("promise", V::Undef), ("reason", V::Undef)],
    )
}

/// An event with what it has to say, as the page itself sends it.
fn init<'g>(cx: Cx<'g>, fields: &[(&str, V<'g>)]) -> V<'g> {
    let o = cx.object();
    cx.define(o, cx.atom("cancelable"), V::Bool(true), 7);
    for (name, v) in fields {
        cx.define(o, cx.atom(name), *v, 7);
    }
    V::Obj(o)
}

/// The `error` event of an exception nobody caught.
pub(crate) fn uncaught<'g>(
    cx: Cx<'g>,
    e: V<'g>,
    message: &str,
    at: Option<(&str, u32, u32)>,
) {
    // What a listener of this event throws is only logged.
    if cx.dom.get().is_none() || cx.reporting.replace(true) {
        return;
    }
    let message = cx.str(&format!("Uncaught {message}"));
    let mut fields = vec![("message", message), ("error", e)];
    if let Some((script, line, column)) = at {
        let here = host(cx).url();
        let url = host(cx).parse_url(script, Some(&here));
        if let Some(url) = url.first() {
            fields.push(("filename", cx.str(url)));
        }
        fields.push(("lineno", V::Num(line.into())));
        fields.push(("colno", V::Num(column.into())));
    }
    let fields = init(cx, &fields);
    let sent = error_event(cx, cx.atom("error"), fields)
        .and_then(|ev| dispatch(cx, V::Obj(cx.global()), ev));
    if sent.is_err() {
        cx.caught();
    }
    cx.reporting.set(false);
}

/// `unhandledrejection`; whether the console still has to say it.
pub(crate) fn unhandled<'g>(cx: Cx<'g>, promise: V<'g>, reason: V<'g>) -> bool {
    if cx.dom.get().is_none() {
        return true;
    }
    let fields = init(cx, &[("promise", promise), ("reason", reason)]);
    let sent = rejection_event(cx, cx.atom("unhandledrejection"), fields)
        .and_then(|ev| dispatch(cx, V::Obj(cx.global()), ev));
    sent.unwrap_or_else(|_| {
        cx.caught();
        true
    })
}

/// The listener that `onerror` and `onunhandledrejection` stand for. `env`:
/// the function, whether it takes the parts of an error.
fn handler<'g>(cx: Cx<'g>, env: &[V<'g>], this: V<'g>, args: &[V<'g>]) -> R<'g> {
    let ev = arg(args, 0);
    let (out, cancels) = if env[1].truthy() {
        let mut parts = Vec::new();
        for name in ["message", "filename", "lineno", "colno", "error"] {
            parts.push(cx.get_named(ev, name)?);
        }
        let out = cx.call(env[0], V::Obj(cx.global()), &parts)?;
        (out, true)
    } else {
        (cx.call(env[0], this, &[ev])?, false)
    };
    if matches!(out, V::Bool(b) if b == cancels) {
        cx.call_named(ev, "preventDefault", &[])?;
    }
    Ok(V::Undef)
}
static HANDLER: FnInfo = FnInfo::new("", handler, 1, FnKind::Arrow);

/// `env`: the event's name, a cell of the function, a cell of its listener.
fn get_on<'g>(_: Cx<'g>, env: &[V<'g>], _: V<'g>, _: &[V<'g>]) -> R<'g> {
    let V::Cell(f) = env[1] else {
        return Ok(V::Null);
    };
    Ok(f.v.get())
}

/// As the engine: the handler listens from where it was last set.
fn set_on<'g>(cx: Cx<'g>, env: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    let (V::Cell(f), V::Cell(listener)) = (env[1], env[2]) else {
        return Ok(V::Undef);
    };
    let window = V::Obj(cx.global());
    if listener.v.get().obj().is_some() {
        listen(cx, window, &[env[0], listener.v.get()], false)?;
    }
    let v = arg(args, 0);
    if v.obj().and_then(Obj::func).is_some() {
        let errors = cx.to_string(env[0])? == "error";
        let l = cx.func(&HANDLER, &[v, V::Bool(errors)]);
        f.v.set(v);
        listener.v.set(l);
        listen(cx, window, &[env[0], l], true)?;
    } else {
        f.v.set(V::Null);
        listener.v.set(V::Undef);
    }
    Ok(V::Undef)
}
static GET_ON: FnInfo = FnInfo::new("", get_on, 0, FnKind::Arrow);
static SET_ON: FnInfo = FnInfo::new("", set_on, 1, FnKind::Arrow);

fn report_error<'g>(cx: Cx<'g>, _: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if args.is_empty() {
        return cx.type_error("reportError needs a value");
    }
    cx.exc.set(args[0]);
    cx.report();
    Ok(V::Undef)
}
static REPORT_ERROR: FnInfo = FnInfo::new("reportError", report_error, 1, FnKind::Arrow);

/// Whether `window.on<kind>` is a listener of its own already.
pub(super) fn listens_itself<'g>(cx: Cx<'g>, kind: Atom) -> bool {
    let name = cx.atom_name(kind);
    name == "error" || name == "unhandledrejection"
}

static ERROR_EVENT: FnInfo = FnInfo::new(
    "ErrorEvent",
    |cx, _, _, a| error_event(cx, cx.to_key(arg(a, 0))?, arg(a, 1)),
    1,
    FnKind::Ctor,
);
static REJECTION_EVENT: FnInfo = FnInfo::new(
    "PromiseRejectionEvent",
    |cx, _, _, a| rejection_event(cx, cx.to_key(arg(a, 0))?, arg(a, 1)),
    2,
    FnKind::Ctor,
);

pub(super) fn install<'g>(cx: Cx<'g>) {
    for (h, info) in [
        (H::ErrorEvent, &ERROR_EVENT),
        (H::RejectionEvent, &REJECTION_EVENT),
    ] {
        cx.set_proto(cx.proto(P::Host(h)), Some(cx.proto(P::Host(H::Event))));
        cx.add_class(info, P::Host(h), &[]);
    }
    cx.define(
        cx.global(),
        cx.atom("reportError"),
        cx.func(&REPORT_ERROR, &[]),
        HIDDEN,
    );
    for kind in ["error", "unhandledrejection"] {
        let env = [cx.str(kind), cx.var(V::Null), cx.var(V::Undef)];
        let (get, set) = (cx.func(&GET_ON, &env), cx.func(&SET_ON, &env));
        let name = cx.atom(&format!("on{kind}"));
        cx.define_acc(cx.global(), name, Some(get), Some(set), W | C);
    }
}
