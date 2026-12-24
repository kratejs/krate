//! `WeakRef` and `FinalizationRegistry`. Both only change when the heap is
//! collected, which is between tasks.

use crate::slot::Slot;
use crate::builtins::methods;
use crate::heap::Tracer;
use crate::object::Kind;
use crate::rt::{Ctx, Cx, FnInfo, FnKind, Job, P, arg};
use crate::value::{R, V};
use std::cell::RefCell;

pub struct Registry<'g> {
    cleanup: V<'g>,
    /// Target (weak), what the callback is given, and the token (weak).
    cells: RefCell<Vec<(V<'g>, V<'g>, V<'g>)>>,
}

impl<'g> Registry<'g> {
    pub(crate) fn trace(&self, t: &mut Tracer<'g>) {
        t.value(self.cleanup);
        self.cells.borrow().iter().for_each(|c| t.value(c.1));
    }

    /// After marking: forgets dead targets and queues their callbacks.
    pub(crate) fn sweep(&self, cx: &Ctx<'g>) {
        self.cells.borrow_mut().retain_mut(|(target, held, token)| {
            if !alive(*token) {
                *token = V::Empty;
            }
            if alive(*target) {
                return true;
            }
            let job = Job::Call(self.cleanup, vec![*held]);
            cx.jobs.borrow_mut().push_back(job);
            false
        });
    }
}

/// Whether the marking reached a value that may be held weakly.
pub(crate) fn alive(v: V<'_>) -> bool {
    match v {
        V::Obj(o) => o.marked(),
        _ => true,
    }
}

/// Objects and symbols nobody registered can be held weakly.
pub(crate) fn can_be_weak<'g>(cx: Cx<'g>, v: V<'g>) -> bool {
    match v {
        V::Obj(_) => true,
        V::Sym(a) => !cx.is_registered(a),
        _ => false,
    }
}

static WEAK_REF: &[FnInfo] = methods! {
    "deref" 0 |cx, this, _| match this.obj().map(|o| &o.kind) {
        Some(Kind::WeakRef(target)) => Ok(target.get()),
        _ => cx.type_error("this is not a WeakRef"),
    };
};

fn registry<'g>(cx: Cx<'g>, v: V<'g>) -> R<'g, &'g Registry<'g>> {
    match v.obj().map(|o| &o.kind) {
        Some(Kind::Registry(r)) => Ok(r),
        _ => cx.type_error("this is not a FinalizationRegistry"),
    }
}

static REGISTRY: &[FnInfo] = methods! {
    "register" 2 |cx, this, args| {
        let r = registry(cx, this)?;
        let (target, held, token) = (arg(args, 0), arg(args, 1), arg(args, 2));
        if !can_be_weak(cx, target) {
            return cx.type_error("FinalizationRegistry.register: invalid target");
        }
        if target.same_value(held) {
            return cx.type_error("FinalizationRegistry.register: target and holdings must not be same");
        }
        if !can_be_weak(cx, token) && !matches!(token, V::Undef) {
            return cx.type_error("FinalizationRegistry.register: invalid unregister token");
        }
        let token = if matches!(token, V::Undef) { V::Empty } else { token };
        r.cells.borrow_mut().push((target, held, token));
        Ok(V::Undef)
    };
    "unregister" 1 |cx, this, args| {
        let r = registry(cx, this)?;
        let token = arg(args, 0);
        if !can_be_weak(cx, token) {
            return cx.type_error("FinalizationRegistry.unregister: invalid unregister token");
        }
        let mut cells = r.cells.borrow_mut();
        let before = cells.len();
        cells.retain(|c| !c.2.strict_eq(token));
        Ok(V::Bool(cells.len() != before))
    };
};

static WEAK_REF_CONSTRUCTOR: FnInfo = FnInfo::new(
    "WeakRef",
    |cx, _, _, args| {
        if cx.new_target.get().nullish() {
            return cx.type_error("Constructor WeakRef requires 'new'");
        }
        let target = arg(args, 0);
        if !can_be_weak(cx, target) {
            cx.new_target.set(V::Undef);
            return cx.type_error("WeakRef: invalid target");
        }
        let o = cx.alloc_new(P::WeakRef, Kind::WeakRef(Slot::of(target)))?;
        Ok(V::Obj(o))
    },
    1,
    FnKind::Ctor,
);

static REGISTRY_CONSTRUCTOR: FnInfo = FnInfo::new(
    "FinalizationRegistry",
    |cx, _, _, args| {
        if cx.new_target.get().nullish() {
            return cx.type_error("Constructor FinalizationRegistry requires 'new'");
        }
        let cleanup = arg(args, 0);
        if cx.type_of(cleanup) != "function" {
            cx.new_target.set(V::Undef);
            return cx.type_error("FinalizationRegistry: cleanup must be callable");
        }
        let kind = Kind::Registry(Box::new(Registry {
            cleanup,
            cells: RefCell::default(),
        }));
        Ok(V::Obj(cx.alloc_new(P::FinalizationRegistry, kind)?))
    },
    1,
    FnKind::Ctor,
);

impl<'g> Ctx<'g> {
    pub(crate) fn install_weak(&'g self) {
        for (p, list, name, info) in [
            (P::WeakRef, WEAK_REF, "WeakRef", &WEAK_REF_CONSTRUCTOR),
            (
                P::FinalizationRegistry,
                REGISTRY,
                "FinalizationRegistry",
                &REGISTRY_CONSTRUCTOR,
            ),
        ] {
            let proto = self.proto(p);
            self.add_methods(proto, list);
            self.define(
                proto,
                self.names.to_string_tag,
                self.str(name),
                crate::object::C,
            );
            self.add_class(info, p, &[]);
        }
    }
}
