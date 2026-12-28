//! Promises and the jobs they start.

use crate::heap::Tracer;
use crate::object::{Kind, Obj};
use crate::rt::{Ctx, Cx, FnInfo, FnKind, Job, P, arg};
use crate::value::{R, V};
use std::cell::{Cell, RefCell};
use thin_vec::ThinVec;

#[derive(Clone, Copy)]
pub enum State<'g> {
    Pending,
    Done(V<'g>),
    Failed(V<'g>),
}

/// Who waits: handlers and the promise they settle, or an async function.
#[derive(Clone, Copy)]
pub enum Waiter<'g> {
    Then(V<'g>, V<'g>, Option<&'g Obj<'g>>),
    Co(&'g Obj<'g>),
}

pub struct Promise<'g> {
    pub state: Cell<State<'g>>,
    waiters: RefCell<ThinVec<Waiter<'g>>>,
    pub handled: Cell<bool>,
}

impl<'g> Promise<'g> {
    pub fn new() -> Self {
        Promise {
            state: Cell::new(State::Pending),
            waiters: RefCell::default(),
            handled: Cell::new(false),
        }
    }

    pub fn trace(&self, t: &mut Tracer<'g>) {
        if let State::Done(v) | State::Failed(v) = self.state.get() {
            t.value(v);
        }
        for w in self.waiters.borrow().iter() {
            match w {
                Waiter::Then(a, b, p) => {
                    t.value(*a);
                    t.value(*b);
                    if let Some(p) = p {
                        t.obj(p);
                    }
                }
                Waiter::Co(c) => t.obj(c),
            }
        }
    }
}

impl Default for Promise<'_> {
    fn default() -> Self {
        Self::new()
    }
}

static RESOLVE: FnInfo = FnInfo::new("", resolver, 1, FnKind::Arrow);
static REJECT: FnInfo = FnInfo::new("", rejecter, 1, FnKind::Arrow);

/// `env` is the promise and a cell that says whether it was settled.
fn resolver<'g>(cx: Cx<'g>, env: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let (V::Obj(p), V::Cell(used)) = (env[0], env[1])
        && !used.v.replace(V::Bool(true)).truthy()
    {
        cx.resolve(p, arg(args, 0));
    }
    Ok(V::Undef)
}
fn rejecter<'g>(cx: Cx<'g>, env: &[V<'g>], _: V<'g>, args: &[V<'g>]) -> R<'g> {
    if let (V::Obj(p), V::Cell(used)) = (env[0], env[1])
        && !used.v.replace(V::Bool(true)).truthy()
    {
        cx.settle(p, State::Failed(arg(args, 0)));
    }
    Ok(V::Undef)
}

impl<'g> Ctx<'g> {
    pub fn promise(&'g self) -> &'g Obj<'g> {
        self.alloc(P::Promise, Kind::Promise(Box::new(Promise::new())))
    }

    pub fn resolvers(&'g self, p: &'g Obj<'g>) -> (V<'g>, V<'g>) {
        let used = self.var(V::Bool(false));
        (
            self.func(&RESOLVE, &[V::Obj(p), used]),
            self.func(&REJECT, &[V::Obj(p), used]),
        )
    }

    /// `Promise.resolve(v)`.
    pub fn promise_of(&'g self, v: V<'g>) -> &'g Obj<'g> {
        if let V::Obj(o) = v
            && matches!(o.kind, Kind::Promise(_))
        {
            match self.get_atom(v, self.names.constructor) {
                Ok(c) if crate::promise_api::intrinsic(c) => return o,
                Ok(_) => {}
                Err(_) => {
                    let error = self.caught();
                    let p = self.promise();
                    self.settle(p, State::Failed(error));
                    return p;
                }
            }
        }
        let p = self.promise();
        self.resolve(p, v);
        p
    }

    pub fn resolve(&'g self, p: &'g Obj<'g>, v: V<'g>) {
        if let V::Obj(o) = v {
            if std::ptr::eq(o, p) {
                let e = self.error(P::TypeError, "Chaining cycle detected for promise");
                return self.settle(p, State::Failed(e));
            }
            match self.get_atom(v, self.names.then) {
                Err(_) => {
                    let e = self.caught();
                    return self.settle(p, State::Failed(e));
                }
                Ok(then @ V::Obj(f)) if f.func().is_some() => {
                    self.jobs.borrow_mut().push_back(Job::Thenable(p, v, then));
                    return;
                }
                Ok(_) => {}
            }
        }
        self.settle(p, State::Done(v));
    }

    pub fn settle(&'g self, p: &'g Obj<'g>, s: State<'g>) {
        let Kind::Promise(promise) = &p.kind else {
            return;
        };
        if !matches!(promise.state.get(), State::Pending) {
            return;
        }
        promise.state.set(s);
        let waiters = promise.waiters.take();
        if matches!(s, State::Failed(_)) && !promise.handled.get() {
            self.rejected.borrow_mut().push(p);
        }
        for w in waiters {
            self.wake(w, s);
        }
    }

    fn wake(&'g self, w: Waiter<'g>, s: State<'g>) {
        let job = match (w, s) {
            (_, State::Pending) => return,
            (Waiter::Then(ok, _, p), State::Done(v)) => Job::React(ok, v, p, false),
            (Waiter::Then(_, no, p), State::Failed(v)) => Job::React(no, v, p, true),
            (Waiter::Co(c), State::Done(v)) => Job::Resume(c, Ok(v)),
            (Waiter::Co(c), State::Failed(v)) => Job::Resume(c, Err(v)),
        };
        self.jobs.borrow_mut().push_back(job);
    }

    pub fn wait_for(&'g self, p: &'g Obj<'g>, w: Waiter<'g>) {
        let Kind::Promise(promise) = &p.kind else {
            return;
        };
        promise.handled.set(true);
        match promise.state.get() {
            State::Pending => promise.waiters.borrow_mut().push(w),
            s => self.wake(w, s),
        }
    }

    pub fn then(&'g self, p: &'g Obj<'g>, ok: V<'g>, no: V<'g>) -> V<'g> {
        let next = self.promise();
        self.wait_for(p, Waiter::Then(ok, no, Some(next)));
        V::Obj(next)
    }

    /// Runs the jobs that are ready, and those they start.
    pub fn run_jobs(&'g self) {
        loop {
            while let Some(job) = { self.jobs.borrow_mut().pop_front() } {
                match job {
                    Job::Call(f, args) => {
                        if self.call(f, V::Undef, &args).is_err() {
                            self.report();
                        }
                    }
                    Job::React(handler, v, p, failed) => {
                        let r = if handler.obj().is_some_and(|h| h.func().is_some()) {
                            self.call(handler, V::Undef, &[v])
                                .map_err(|_| self.caught())
                        } else if failed {
                            Err(v)
                        } else {
                            Ok(v)
                        };
                        match (p, r) {
                            (Some(p), Ok(v)) => self.resolve(p, v),
                            (Some(p), Err(e)) => self.settle(p, State::Failed(e)),
                            (None, Ok(_)) => {}
                            (None, Err(e)) => {
                                self.exc.set(e);
                                self.report();
                            }
                        }
                    }
                    Job::Thenable(p, v, then) => {
                        let (ok, no) = self.resolvers(p);
                        if self.call(then, v, &[ok, no]).is_err() {
                            let e = self.caught();
                            let _ = self.call(no, V::Undef, &[e]);
                        }
                    }
                    Job::Resume(c, r) => self.resume(c, r),
                }
            }
            for p in self.rejected.take() {
                if let Kind::Promise(promise) = &p.kind
                    && let (State::Failed(e), false) = (promise.state.get(), promise.handled.get())
                {
                    #[cfg(feature = "dom")]
                    if !crate::dom::unhandled(self, V::Obj(p), e) {
                        continue;
                    }
                    let text = self.describe(e);
                    self.log(format!("Uncaught (in promise) {text}"));
                }
            }
            if self.jobs.borrow().is_empty() {
                break;
            }
        }
    }
}
