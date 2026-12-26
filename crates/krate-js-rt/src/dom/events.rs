use super::*;

// Listeners, event objects and dispatch.

// Events.

pub(super) fn who<'g>(cx: Cx<'g>, v: V<'g>) -> Who {
    match v {
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Node(id)),
            ..
        }) => Who::Node(*id),
        V::Obj(o) => Who::Object(std::ptr::from_ref(o) as usize),
        // A bare `addEventListener` means the window.
        _ => Who::Object(std::ptr::from_ref(cx.global()) as usize),
    }
}

pub(super) fn listen<'g>(cx: Cx<'g>, this: V<'g>, args: &[V<'g>], on: bool) -> R<'g> {
    let kind = cx.to_key(arg(args, 0))?;
    let f = arg(args, 1);
    if f.nullish() {
        return Ok(V::Undef);
    }
    let options = arg(args, 2);
    let flag = |name: &str| match options {
        V::Obj(_) => cx.get_named(options, name).map(|v| v.truthy()),
        v => Ok(name == "capture" && v.truthy()),
    };
    let (capture, once, mut passive) = (flag("capture")?, flag("once")?, flag("passive")?);
    let dm = dom(cx);
    let who = who(cx, this);
    // As in browsers, a touch listener at the root cannot prevent unless it says so.
    let unsaid = !matches!(options, V::Obj(_)) || matches!(cx.get_named(options, "passive")?, V::Undef);
    if unsaid && matches!(&*cx.atom_name(kind), "touchstart" | "touchmove") {
        passive |= match who {
            Who::Object(_) => this.strict_eq(V::Obj(cx.global())) || this.nullish(),
            Who::Node(id) => id == host(cx).document() || host(cx).local_name(id) == "body",
        };
    }
    let same = |l: &Listener<'g>| l.kind == kind && l.capture == capture && l.f.strict_eq(f);
    if !on {
        if let Some(l) = dm.listeners.borrow_mut().get_mut(&who) {
            l.retain(|l| !same(l));
        }
        return Ok(V::Undef);
    }
    if let V::Obj(_) = options {
        let signal = cx.get_named(options, "signal")?;
        if let V::Obj(Obj {
            kind: Kind::Host(HostKind::Signal(aborted, _)),
            ..
        }) = signal
        {
            if aborted.get() {
                return Ok(V::Undef);
            }
            let off = cx.func(&OFF, &[this, arg(args, 0), f, V::Bool(capture)]);
            listen(cx, signal, &[cx.str("abort"), off], true)?;
        }
    }
    if let Who::Object(at) = who {
        dm.targets
            .borrow_mut()
            .insert(at, this.obj().unwrap_or(cx.global()));
    }
    let mut all = dm.listeners.borrow_mut();
    let l = all.entry(who).or_default();
    if !l.iter().any(same) {
        l.push(Listener {
            kind,
            f,
            capture,
            once,
            passive,
            id: dm.id() as u64,
        });
    }
    Ok(V::Undef)
}
pub(super) static OFF: FnInfo = FnInfo::new(
    "",
    |cx, env, _, _| listen(cx, env[0], &env[1..], false),
    0,
    FnKind::Arrow,
);

pub(super) fn event_of<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, &'g EventData<'g>> {
    match v {
        V::Obj(Obj {
            kind: Kind::Host(HostKind::Event(e)),
            ..
        }) => Ok(e),
        _ => cx.type_error("parameter 1 is not of type 'Event'"),
    }
}

pub fn new_event<'g>(cx: Cx<'g>, h: H, kind: Atom, init: V<'g>) -> R<'g> {
    let flag = |name: &str| match init {
        V::Obj(_) => cx.get_named(init, name).map(|v| v.truthy()),
        _ => Ok(false),
    };
    make_event(cx, h, kind, flag("bubbles")?, flag("cancelable")?, init)
}

/// The prototype of an event class of the window, if `name` is one.
pub(super) fn class_proto<'g>(cx: Cx<'g>, name: &str) -> Option<&'g Obj<'g>> {
    if name.is_empty() {
        return None;
    }
    let class = cx.get_named(V::Obj(cx.global()), name).ok()?;
    match cx.get_named(class, "prototype").ok()? {
        V::Obj(o) => Some(o),
        _ => None,
    }
}

/// Which of several keys with one name it is.
fn key_location(code: &str) -> f64 {
    let side = ["Shift", "Control", "Alt", "Meta"]
        .iter()
        .find_map(|k| code.strip_prefix(k));
    match side {
        Some("Left") => 1.0,
        Some("Right") => 2.0,
        _ if code.starts_with("Numpad") => 3.0,
        _ => 0.0,
    }
}

/// The class of an event the runtime raises, by its name.
fn class_of(name: &str, edit: bool) -> &'static str {
    match name {
        "click" | "auxclick" | "contextmenu" => "PointerEvent",
        "dblclick" => "MouseEvent",
        "focus" | "blur" | "focusin" | "focusout" => "FocusEvent",
        "input" | "beforeinput" if edit => "InputEvent",
        "wheel" => "WheelEvent",
        _ if name.starts_with("touch") => "TouchEvent",
        _ if name.starts_with("animation") => "AnimationEvent",
        _ if name.starts_with("transition") => "TransitionEvent",
        _ if name.starts_with("pointer") => "PointerEvent",
        _ if name.starts_with("mouse") => "MouseEvent",
        _ if name.starts_with("key") => "KeyboardEvent",
        _ => "",
    }
}

/// An event the runtime raises: of the class its name says.
pub(super) fn make_event<'g>(
    cx: Cx<'g>,
    h: H,
    kind: Atom,
    bubbles: bool,
    cancelable: bool,
    init: V<'g>,
) -> R<'g> {
    let class = (h == H::UiEvent).then(|| {
        let edit = matches!(init, V::Obj(o) if o.shape.get().find(cx.atom("inputType")).is_some());
        class_proto(cx, class_of(&cx.atom_name(kind), edit))
    });
    event_object(cx, h, kind, bubbles, cancelable, init, class.flatten())
}

/// What `new` of an event class with the prototype `class` makes, or of a
/// class that extends it.
pub(super) fn construct<'g>(cx: Cx<'g>, class: &'g Obj<'g>, kind: Atom, init: V<'g>) -> R<'g> {
    let flag = |name: &str| match init {
        V::Obj(_) => cx.get_named(init, name).map(|v| v.truthy()),
        _ => Ok(false),
    };
    let (bubbles, cancelable) = (flag("bubbles")?, flag("cancelable")?);
    // An object is the class of a `super` call.
    let own = (!matches!(cx.new_target.get(), V::Obj(_))).then_some(class);
    event_object(cx, H::UiEvent, kind, bubbles, cancelable, init, own)
}

fn event_object<'g>(
    cx: Cx<'g>,
    h: H,
    kind: Atom,
    bubbles: bool,
    cancelable: bool,
    init: V<'g>,
    class: Option<&'g Obj<'g>>,
) -> R<'g> {
    let e = EventData {
        kind: Cell::new(kind),
        bubbles: Cell::new(bubbles),
        cancelable: Cell::new(cancelable),
        prevented: Cell::new(false),
        trusted: Cell::new(false),
        stop: Cell::new(0),
        phase: Cell::new(0),
        passive: Cell::new(false),
        target: Cell::new(V::Null),
        current: Cell::new(V::Null),
        time: dom(cx).time(),
    };
    let kind = Kind::Host(HostKind::Event(Box::new(e)));
    let o = match class {
        Some(proto) => cx.alloc_with(proto, kind),
        None => cx.alloc_new(P::Host(h), kind)?,
    };
    // What the constructor was given and `Event` does not have, as members
    // of the object: `detail`, `key`, `inputType`.
    if dom(cx).hooks.fields.get() {
        // The classes of the part read the dictionary under `_i`.
        let init = match init {
            V::Obj(_) => init,
            _ => V::Obj(cx.object()),
        };
        cx.define(o, cx.atom("_i"), init, C | crate::object::W);
    } else if let V::Obj(init) = init {
        for a in cx.own_keys(init)? {
            if cx.proto(P::Host(H::Event)).shape().find(a).is_none() {
                cx.define(o, a, cx.get_atom(V::Obj(init), a)?, E | C);
            }
        }
    }
    Ok(V::Obj(o))
}

/// Calls the listeners of one target for a phase: 1 capture, 2 target, 3 bubble.
pub(super) fn invoke<'g>(cx: Cx<'g>, w: Who, ev: V<'g>, e: &EventData<'g>, phase: u8) {
    let dm = dom(cx);
    let on = match w {
        Who::Object(_) => true,
        // A handler property (`onclick`) is on the object of the node.
        Who::Node(id) => dm
            .wrappers
            .borrow()
            .get(&id)
            .is_some_and(|o| !o.is_bare()),
    };
    let mut run: SmallVec<[Listener<'g>; 2]> = SmallVec::new();
    if let Some(l) = dm.listeners.borrow().get(&w) {
        run.extend(l.iter().filter(|l| l.kind == e.kind.get()).cloned());
    }
    if run.is_empty() && !on {
        return;
    }
    let target = match w {
        Who::Node(id) => node(cx, id),
        Who::Object(at) => match dm.targets.borrow().get(&at) {
            Some(o) => V::Obj(o),
            None => V::Obj(cx.global()),
        },
    };
    // `window.onerror` and its like listen in their own place.
    let on = on && !(matches!(w, Who::Object(_)) && super::errors::listens_itself(cx, e.kind.get()));
    if on && phase != 1 {
        let kind = e.kind.get();
        let known = dm.on.borrow().get(&kind).copied();
        let a = known.unwrap_or_else(|| {
            let a = cx.atom(&format!("on{}", cx.atom_name(kind)));
            dm.on.borrow_mut().insert(kind, a);
            a
        });
        if let Ok(f @ V::Obj(_)) = cx.get_atom(target, a) {
            run.push(Listener {
                kind: e.kind.get(),
                f,
                capture: false,
                once: false,
                passive: false,
                id: 0,
            });
        }
    }
    e.current.set(target);
    e.phase.set(phase);
    let outer = dm.event.replace(ev);
    for pass in [true, false] {
        for l in run.iter().filter(|l| l.capture == pass) {
            if (phase == 1 && !pass) || (phase == 3 && pass) {
                continue;
            }
            if l.id != 0 {
                let mut all = dm.listeners.borrow_mut();
                let Some(at) = all
                    .get_mut(&w)
                    .and_then(|x| x.iter().position(|x| x.id == l.id).map(|i| (x, i)))
                else {
                    continue;
                };
                if l.once {
                    at.0.remove(at.1);
                }
            }
            e.passive.set(l.passive);
            let r = match l.f {
                V::Obj(f) if f.func().is_some() => cx.call(l.f, target, &[ev]),
                f => cx.call_named(f, "handleEvent", &[ev]),
            };
            if r.is_err() {
                cx.report();
            }
            e.passive.set(false);
            if e.stop.get() == 2 {
                break;
            }
        }
    }
    dm.event.set(outer);
}

/// Sends an event along its path; false when a listener prevented it.
pub fn dispatch<'g>(cx: Cx<'g>, target: V<'g>, ev: V<'g>) -> R<'g, bool> {
    let e = event_of(cx, ev)?;
    let mut path: SmallVec<[Who; 16]> = SmallVec::new();
    path.push(who(cx, target));
    if let Who::Node(id) = path[0] {
        let up = host(cx).ancestors(id);
        let whole = up.last().copied().unwrap_or(id) == host(cx).document();
        path.extend(up.into_iter().map(Who::Node));
        if whole && e.kind.get() != cx.atom("load") {
            path.push(Who::Object(std::ptr::from_ref(cx.global()) as usize));
        }
    }
    e.target.set(target);
    e.stop.set(0);
    for w in path[1..].iter().rev() {
        if e.stop.get() == 0 {
            invoke(cx, *w, ev, e, 1);
        }
    }
    if e.stop.get() == 0 {
        invoke(cx, path[0], ev, e, 2);
    }
    if e.bubbles.get() {
        for w in &path[1..] {
            if e.stop.get() == 0 {
                invoke(cx, *w, ev, e, 3);
            }
        }
    }
    e.phase.set(0);
    e.current.set(V::Null);
    Ok(!e.prevented.get())
}

/// Says that the page raised this event, not a script.
pub(super) fn trust<'g>(cx: Cx<'g>, ev: V<'g>) -> R<'g, V<'g>> {
    event_of(cx, ev)?.trusted.set(true);
    Ok(ev)
}

/// A trusted event of the page itself.
/// A focus event, which says the other node in `relatedTarget`.
pub(super) fn fire_focus<'g>(
    cx: Cx<'g>,
    target: V<'g>,
    name: &str,
    other: Option<NodeId>,
) -> R<'g, bool> {
    let init = cx.object();
    let other = other.map_or(V::Null, |n| node(cx, n));
    cx.define(init, cx.atom("relatedTarget"), other, 7);
    let bubbles = name.starts_with("focusin") || name.starts_with("focusout");
    let ev = make_event(cx, H::UiEvent, cx.atom(name), bubbles, false, V::Obj(init))?;
    dispatch(cx, target, trust(cx, ev)?)
}

pub fn fire<'g>(cx: Cx<'g>, target: V<'g>, h: H, name: &str, bubbles: bool) -> R<'g, bool> {
    let ev = make_event(cx, h, cx.atom(name), bubbles, bubbles, V::Undef)?;
    dispatch(cx, target, trust(cx, ev)?)
}

impl<'g> Ctx<'g> {
    /// An event of the user, as `Logic::event` gets it. Answers with the bits
    /// of `krate_logic_abi::outcome`.
    pub fn user_event(
        &'g self,
        kind: &str,
        target: NodeId,
        cancelable: bool,
        data: &[f64],
        text: &str,
    ) -> u32 {
        // Not an event of the page: the renderer says it after `keydown` and
        // `change` of an Enter in a field.
        if kind == "besideran" {
            loads::ran_beside(self, text);
            return 0;
        }
        if kind == "implicitsubmit" {
            self.submit_implicitly(target);
            self.run_jobs();
            return 0;
        }
        let init = self.object();
        let set = |n: &str, v: V<'g>| self.define(init, self.atom(n), v, 7);
        set("view", V::Obj(self.global()));
        set("composed", V::Bool(true));
        if kind.starts_with("pointer") || matches!(kind, "click" | "contextmenu" | "auxclick") {
            set("pointerId", V::Num(1.0));
            set("pointerType", self.str("mouse"));
            set("isPrimary", V::Bool(true));
        }
        if matches!(kind, "focus" | "blur" | "focusin" | "focusout") {
            let other = data.first().copied().unwrap_or(0.0);
            let other = if other == 0.0 { V::Null } else { node(self, NodeId(other as u64)) };
            set("relatedTarget", other);
        }
        if let [x, y, ..] = *data {
            set("screenX", V::Num(x));
            set("screenY", V::Num(y));
        }
        for (n, v) in [
            "clientX",
            "clientY",
            "button",
            "buttons",
            "krateMods",
            "detail",
            "deltaX",
            "deltaY",
        ]
        .iter()
        .zip(data)
        {
            set(n, V::Num(*v));
        }
        let mods = data.get(4).copied().unwrap_or(0.0) as u32;
        // Bit order of krate_doc::Payload::mods, shared by keys and pointers.
        for (i, n) in ["shiftKey", "ctrlKey", "altKey", "metaKey"]
            .iter()
            .enumerate()
        {
            set(n, V::Bool(mods >> i & 1 != 0));
        }
        // A key has its code after it, and says when it repeats.
        let (text, code) = text.split_once('\u{1}').unwrap_or((text, ""));
        if kind.starts_with("key") {
            set("code", self.str(code));
            set("location", V::Num(key_location(code)));
            set("repeat", V::Bool(mods >> 4 & 1 != 0));
            if kind == "keypress" {
                let unit = if text == "Enter" { 13 } else { text.chars().next().map_or(0, u32::from) };
                set("keyCode", V::Num(unit.into()));
                set("charCode", V::Num(unit.into()));
            }
        }
        if !text.is_empty() {
            set(
                if kind.starts_with("key") {
                    "key"
                } else {
                    "data"
                },
                self.str(text),
            );
        }
        if kind.starts_with("pointer") || matches!(kind, "click" | "contextmenu") {
            let code = host(self).viewport().get(7).copied().unwrap_or(0.0) as u64;
            let mouse = if data.get(3).is_some_and(|b| *b > 0.0) { 0.5 } else { 0.0 };
            let (id, name, pressure) = match code {
                0 => (1, "mouse", mouse),
                c => (
                    c / 10 % 10_000,
                    if c % 2 == 0 { "pen" } else { "touch" },
                    (c / 100_000) as f64 / 1000.0,
                ),
            };
            set("pointerId", V::Num(id as f64));
            set("pointerType", self.str(name));
            set("pressure", V::Num(pressure));
            set("isPrimary", V::Bool(code == 0 || code % 10 < 3));
        }
        if kind.starts_with("touch") {
            self.touches(init, kind, target, data);
        }
        let still = matches!(
            kind,
            "focus"
                | "blur"
                | "mouseenter"
                | "mouseleave"
                | "pointerenter"
                | "pointerleave"
                | "load"
                | "scroll"
        );
        match kind {
            "focus" => super::element::hold(self, target),
            // Said: not again when a script takes the focus.
            "change" if matches!(&*dom(self).held.borrow(), Some((id, _)) if *id == target) => {
                super::element::hold(self, target);
            }
            _ => {}
        }
        // A click takes the third state of a checkbox away, unless prevented.
        let third = (kind == "click" && self.third_state(target, None)).then_some(target);
        if let Some(box_) = third {
            self.third_state(box_, Some(false));
        }
        let ev = make_event(
            self,
            H::UiEvent,
            self.atom(kind),
            !still,
            cancelable,
            V::Obj(init),
        );
        let r = ev.and_then(|ev| dispatch(self, node(self, target), trust(self, ev)?));
        if let (Some(box_), Ok(false)) = (third, &r) {
            self.third_state(box_, Some(true));
        }
        self.run_jobs();
        // Light dismiss of popovers, which nothing prevents.
        if matches!(kind, "pointerdown" | "pointerup") {
            self.popover(kind, Some(target));
            self.run_jobs();
        }
        match r {
            Ok(true) if kind == "click" && self.activate(target, data.get(5).copied().unwrap_or_default()) => {
                self.run_jobs();
                krate_logic_abi::outcome::HANDLED
            }
            Ok(true)
                if kind == "keydown"
                    && text == "Escape"
                    && (self.popover("escape", None) || self.close_dialog(target)) =>
            {
                self.run_jobs();
                krate_logic_abi::outcome::HANDLED
            }
            Ok(true) => 0,
            Ok(false) => krate_logic_abi::outcome::PREVENTED,
            Err(_) => {
                self.report();
                0
            }
        }
    }

    /// The lists of a touch event: every finger that is down, those that went down
    /// on the same node, and the one it is about.
    fn touches(&'g self, init: &'g crate::object::Obj<'g>, kind: &str, target: NodeId, data: &[f64]) {
        let view = host(self).viewport();
        let code = view.get(7).copied().unwrap_or(0.0) as u64;
        let id = code / 10 % 10_000;
        let (x, y) = (data.first().copied(), data.get(1).copied());
        let mut fingers = dom(self).fingers.borrow().clone();
        let at = fingers.iter().position(|f| f.0 == id);
        let on = at.filter(|_| kind != "touchstart").map_or(target, |i| fingers[i].1);
        let finger = (id, on, x.unwrap_or(0.0), y.unwrap_or(0.0), (code / 100_000) as f64 / 1000.0);
        match at {
            Some(i) => fingers[i] = finger,
            None => fingers.push(finger),
        }
        if matches!(kind, "touchend" | "touchcancel") {
            fingers.retain(|f| f.0 != id);
        }
        dom(self).fingers.borrow_mut().clone_from(&fingers);
        let scroll = (view.get(2).copied().unwrap_or(0.0), view.get(3).copied().unwrap_or(0.0));
        let touch = |f: &(u64, NodeId, f64, f64, f64)| {
            let o = self.object();
            let set = |n: &str, v: V<'g>| self.define(o, self.atom(n), v, 7);
            set("identifier", V::Num(f.0 as f64));
            set("target", node(self, f.1));
            for (name, value) in [
                ("clientX", f.2),
                ("clientY", f.3),
                ("screenX", f.2),
                ("screenY", f.3),
                ("pageX", f.2 + scroll.0),
                ("pageY", f.3 + scroll.1),
                ("force", f.4),
            ] {
                set(name, V::Num(value));
            }
            V::Obj(o)
        };
        // The one it is about is one object in every list it is in.
        let about = touch(&finger);
        let mut all = Vec::new();
        let mut same = Vec::new();
        for f in &fingers {
            let object = if f.0 == id { about } else { touch(f) };
            all.push(object);
            if f.1 == on {
                same.push(object);
            }
        }
        let set = |n: &str, v: V<'g>| self.define(init, self.atom(n), v, 7);
        set("touches", self.array(all));
        set("targetTouches", self.array(same));
        set("changedTouches", self.array(vec![about]));
    }

    /// Reads or writes `indeterminate` of a checkbox, where the part with
    /// the controls keeps it.
    fn third_state(&'g self, target: NodeId, to: Option<bool>) -> bool {
        if !dom(self).hooks.tags.borrow().contains_key("input")
            || host(self).local_name(target) != "input"
        {
            return false;
        }
        let control = node(self, target);
        let name = self.atom("indeterminate");
        match to {
            Some(on) => self.set_atom(control, name, V::Bool(on)).is_ok(),
            None => self.get_atom(control, name).is_ok_and(|v| v.truthy()),
        }
    }

    /// What a click does when nothing prevented it: a submit or reset button
    /// acts on its form. Whether that was done here.
    pub fn activate(&'g self, target: NodeId, detail: f64) -> bool {
        if self.activate_outside_forms(target, detail) {
            return true;
        }
        // Without the part that has forms nothing listens for them, and every
        // click would pay for the look around.
        let forms = dom(self).hooks.tags.borrow().contains_key("form");
        let popovers = matches!(dom(self).hooks.popover.get(), V::Obj(_));
        if !forms && !popovers {
            return false;
        }
        let h = host(self);
        // `closest("button, input")`, for every click.
        let is = |id: &NodeId| matches!(&*h.local_name(*id), "button" | "input");
        let around = || h.ancestors(target).into_iter().find(is);
        let Some(button) = Some(target).filter(is).or_else(around) else {
            return false;
        };
        let on = h.attribute(button, "disabled").is_none();
        if popovers && on && self.popover("invoke", Some(button)) {
            return true;
        }
        if !forms {
            return false;
        }
        let kind = h
            .attribute(button, "type")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let input = h.local_name(button) == "input";
        let method = match kind.as_str() {
            "reset" => "reset",
            "submit" | "image" => "requestSubmit",
            "" if !input => "requestSubmit",
            _ => return false,
        };
        if !on {
            return false;
        }
        let this = node(self, button);
        let Ok(form @ V::Obj(_)) = self.get_named(this, "form") else {
            return false;
        };
        if self.get_named(form, method).map_or(true, |f| f.nullish()) {
            return false;
        }
        let args: &[V<'g>] = if method == "reset" { &[] } else { &[this] };
        if self.call_named(form, method, args).is_err() {
            self.report();
        }
        true
    }

    /// The activation behaviour of a label, and of a link with `download`,
    /// which the renderer does not have. Whether the click was one of them.
    fn activate_outside_forms(&'g self, target: NodeId, detail: f64) -> bool {
        let h = host(self);
        for id in std::iter::once(target).chain(h.ancestors(target)) {
            match &*h.local_name(id) {
                // A control, and a click inside it, is its own affair.
                "input" | "button" | "select" | "textarea" => return false,
                "label" => return self.click_control(id, target, detail),
                "a" | "area" if h.attribute(id, "href").is_some() => return self.download(id),
                _ => {}
            }
        }
        false
    }

    /// A click on a label clicks and focuses its control.
    fn click_control(&'g self, label: NodeId, target: NodeId, detail: f64) -> bool {
        let h = host(self);
        let control = match h.attribute(label, "for") {
            Some(of) => {
                let document = node(self, h.document());
                let of = self.str(&of);
                let found = self.call_named(document, "getElementById", &[of]);
                found.ok().and_then(|v| super::id_of(self, v).ok())
            }
            None => {
                let labelable = "button, input:not([type=hidden]), meter, output, progress, \
                                 select, textarea";
                h.query(label, labelable, 1)
                    .and_then(|l| l.first().copied())
            }
        };
        self.caught();
        let Some(control) = control else {
            return false;
        };
        let labelable = matches!(
            &*h.local_name(control),
            "button" | "input" | "meter" | "output" | "progress" | "select" | "textarea"
        );
        let inside = target == control || h.ancestors(target).contains(&control);
        if !labelable || inside || h.attribute(control, "disabled").is_some() {
            return false;
        }
        let this = node(self, control);
        if super::element::focus(self, this).is_err()
            || super::element::click(self, this, Some(detail)).is_err()
        {
            self.report();
        }
        true
    }

    /// Saves what a link with `download` leads to, of this site or made by it.
    fn download(&'g self, link: NodeId) -> bool {
        let h = host(self);
        let Some(name) = h.attribute(link, "download") else {
            return false;
        };
        let here = h.url();
        let href = h.attribute(link, "href").unwrap_or_default();
        let url = h.parse_url(&href, Some(&here));
        let origin = h.parse_url(&here, None).pop().unwrap_or_default();
        let Some(whole) = url.first() else {
            return false;
        };
        let made = whole.starts_with("blob:") || whole.starts_with("data:");
        if !made && url.last() != Some(&origin) {
            return false;
        }
        h.download(whole, &name);
        true
    }

    /// Escape asks the modal dialog the key was in, or the last one, to
    /// close. Whether there was one.
    fn close_dialog(&'g self, target: NodeId) -> bool {
        let h = host(self);
        let around = h.closest(target, "dialog[open]").unwrap_or_default();
        let open = h.query(h.document(), "dialog[open]", 0).unwrap_or_default();
        let found = around
            .into_iter()
            .chain(open.into_iter().rev())
            .find(|d| h.is_modal(*d));
        let Some(dialog) = found else {
            return false;
        };
        if self
            .call_named(node(self, dialog), "requestClose", &[])
            .is_err()
        {
            self.report();
        }
        true
    }

    /// Enter in a field of a form: the click of its default button, or, with
    /// one text field and no button, the form is submitted.
    pub(super) fn submit_implicitly(&'g self, target: NodeId) {
        let h = host(self);
        let this = node(self, target);
        let Ok(form @ V::Obj(_)) = self.get_named(this, "form") else {
            return;
        };
        let Ok(form_id) = id_of(self, form) else {
            self.caught();
            return;
        };
        let text = "input:not([type]), input[type=text], input[type=search], input[type=url], \
                    input[type=tel], input[type=email], input[type=password], input[type=number]";
        let buttons = "button:not([type]), button[type=submit], input[type=submit], \
                       input[type=image]";
        let button = h.query(form_id, buttons, 1).unwrap_or_default();
        if let Some(button) = button.first().copied() {
            if h.attribute(button, "disabled").is_none()
                && super::element::click(self, node(self, button), Some(0.0)).is_err()
            {
                self.report();
            }
            return;
        }
        let fields = h.query(form_id, text, 0).unwrap_or_default();
        if fields.len() == 1
            && self
                .get_named(form, "requestSubmit")
                .is_ok_and(|f| !f.nullish())
            && self.call_named(form, "requestSubmit", &[]).is_err()
        {
            self.report();
        }
    }

    /// Calls a method of the object at `Symbol.for(object)`, if there is one.
    pub fn tell(&'g self, object: &str, method: &str, arguments: &str) -> R<'g, bool> {
        let of = self.get_atom(V::Obj(self.global()), self.symbol_for(object.to_string()))?;
        if of.nullish() {
            return Ok(false);
        }
        let list = crate::builtins::json_parse(self, arguments)?;
        let list = self.list(list)?;
        self.call_named(of, method, &list)?;
        Ok(true)
    }
}

pub(super) static TARGET: &[FnInfo] = methods! {
    "addEventListener" 2 |cx, this, args| listen(cx, this, args, true);
    "removeEventListener" 2 |cx, this, args| listen(cx, this, args, false);
    "dispatchEvent" 1 |cx, this, args| {
        event_of(cx, arg(args, 0))?.trusted.set(false);
        let target = if this.nullish() { V::Obj(cx.global()) } else { this };
        dispatch_of_script(cx, target, arg(args, 0)).map(V::Bool)
    };
};

/// `dispatchEvent`: a `MouseEvent` named `click` activates what it is
/// dispatched at, as `click()` does.
fn dispatch_of_script<'g>(cx: Cx<'g>, target: V<'g>, event: V<'g>) -> R<'g, bool> {
    if event_of(cx, event)?.kind.get() == cx.atom("click")
        && let Ok(id) = super::id_of(cx, target)
        && of_the_mouse(cx, event)
        && host(cx).attribute(id, "disabled").is_none()
    {
        return super::element::deliver_click(cx, target, id, event);
    }
    cx.caught();
    dispatch(cx, target, event)
}

fn of_the_mouse<'g>(cx: Cx<'g>, event: V<'g>) -> bool {
    let V::Obj(o) = event else { return false };
    let Some(mouse) = class_proto(cx, "MouseEvent") else {
        return false;
    };
    let mut at = o.proto();
    while let Some(p) = at {
        if std::ptr::eq(p, mouse) {
            return true;
        }
        at = p.proto();
    }
    false
}

pub(super) static EVENT_PROPS: Props = props! {
    "isTrusted" |cx, this| Ok(V::Bool(event_of(cx, this)?.trusted.get()));
    "type" |cx, this| Ok(cx.atom_value(event_of(cx, this)?.kind.get()));
    "target" |cx, this| Ok(event_of(cx, this)?.target.get());
    "srcElement" |cx, this| Ok(event_of(cx, this)?.target.get());
    "currentTarget" |cx, this| Ok(event_of(cx, this)?.current.get());
    "eventPhase" |cx, this| Ok(V::Num(event_of(cx, this)?.phase.get() as f64));
    "bubbles" |cx, this| Ok(V::Bool(event_of(cx, this)?.bubbles.get()));
    "cancelable" |cx, this| Ok(V::Bool(event_of(cx, this)?.cancelable.get()));
    "defaultPrevented" |cx, this| Ok(V::Bool(event_of(cx, this)?.prevented.get()));
    "timeStamp" |cx, this| Ok(V::Num(event_of(cx, this)?.time));
    "cancelBubble" |cx, this| Ok(V::Bool(event_of(cx, this)?.stop.get() > 0)), set |cx, this, v| {
        let e = event_of(cx, this)?;
        if v.truthy() { e.stop.set(e.stop.get().max(1)); }
        Ok(V::Undef)
    };
};
pub(super) static EVENT: &[FnInfo] = methods! {
    "preventDefault" 0 |cx, this, _| {
        let e = event_of(cx, this)?;
        if e.cancelable.get() && !e.passive.get() { e.prevented.set(true); }
        Ok(V::Undef)
    };
    "stopPropagation" 0 |cx, this, _| {
        let e = event_of(cx, this)?;
        e.stop.set(e.stop.get().max(1));
        Ok(V::Undef)
    };
    "stopImmediatePropagation" 0 |cx, this, _| { event_of(cx, this)?.stop.set(2); Ok(V::Undef) };
    "composedPath" 0 |cx, this, _| {
        let mut out = Vec::new();
        let mut at = event_of(cx, this)?.target.get();
        while !at.nullish() && id_of(cx, at).is_ok() {
            out.push(at);
            at = cx.get_named(at, "parentNode")?;
        }
        cx.caught();
        out.push(V::Obj(cx.global()));
        Ok(cx.array(out))
    };
};
