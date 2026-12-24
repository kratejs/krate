//! Async functions and generators.
//!
//! The generator turns the body into a Rust `async` block. What the block
//! would keep across an `await` or `yield` is in `Co::slots` instead, where
//! the collector sees it: the future itself only holds where it is.

use crate::heap::Tracer;
use crate::object::{IterState, Kind, Obj};
use crate::promise::{State, Waiter};
use crate::rt::{Ctx, Cx, P};
use crate::value::{R, Thrown, V};
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

pub type Fut<'g> = Pin<Box<dyn Future<Output = R<'g>> + 'g>>;
pub type Body = for<'g> fn(Cx<'g>, &'g Co<'g>) -> Fut<'g>;

pub fn fut<'g>(f: impl Future<Output = R<'g>> + 'g) -> Fut<'g> {
    Box::pin(f)
}

/// Why a body stopped.
#[derive(Clone, Copy)]
enum Out<'g> {
    Nothing,
    Await(V<'g>),
    Yield(V<'g>),
}

/// What an iterator answers.
pub(crate) enum Answer<'g> {
    Next(V<'g>),
    Last(V<'g>),
    /// An object with `done` and `value`, which nobody read yet.
    Object(V<'g>),
}

/// How it goes on.
#[derive(Clone, Copy)]
pub enum In<'g> {
    Nothing,
    Value(V<'g>),
    Throw(V<'g>),
    /// `generator.return(v)`.
    Return(V<'g>),
}

#[derive(Clone, Copy, PartialEq)]
enum Is {
    Async,
    Generator,
    AsyncGenerator,
}

pub struct Co<'g> {
    pub slots: Box<[Cell<V<'g>>]>,
    pub env: Box<[V<'g>]>,
    pub this: V<'g>,
    pub args: Box<[V<'g>]>,
    fut: RefCell<Option<Fut<'g>>>,
    out: Cell<Out<'g>>,
    sent: Cell<In<'g>>,
    is: Is,
    started: Cell<bool>,
    running: Cell<bool>,
    done: Cell<bool>,
    /// The promise of an async function.
    result: Cell<Option<&'g Obj<'g>>>,
    /// Calls of an async generator that wait for their turn.
    queue: RefCell<std::collections::VecDeque<(In<'g>, &'g Obj<'g>)>>,
}

struct Pause<'c, 'g>(&'c Co<'g>, bool);
impl<'g> Future for Pause<'_, 'g> {
    type Output = In<'g>;
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<In<'g>> {
        if self.1 {
            return Poll::Ready(self.0.sent.replace(In::Nothing));
        }
        self.1 = true;
        Poll::Pending
    }
}

impl<'g> Co<'g> {
    #[inline]
    pub fn s(&self, i: usize) -> V<'g> {
        self.slots[i].get()
    }
    #[inline]
    pub fn set(&self, i: usize, v: V<'g>) {
        self.slots[i].set(v);
    }

    /// `await v`.
    pub async fn wait(&self, cx: Cx<'g>, v: V<'g>) -> R<'g> {
        self.out.set(Out::Await(v));
        match Pause(self, false).await {
            In::Throw(e) => cx.throw(e),
            In::Value(v) | In::Return(v) => Ok(v),
            In::Nothing => Ok(V::Undef),
        }
    }

    /// The stop between the parameters of a generator and its body: what the
    /// function gives back when it ends here.
    pub async fn begin(&self, cx: Cx<'g>) -> Option<R<'g>> {
        match Pause(self, false).await {
            In::Throw(e) => Some(cx.throw(e)),
            In::Return(v) => Some(Ok(v)),
            In::Value(_) | In::Nothing => None,
        }
    }

    /// `yield v`; the error is a `return` the caller asked for.
    pub async fn give(&self, cx: Cx<'g>, v: V<'g>) -> Result<R<'g>, V<'g>> {
        self.out.set(Out::Yield(v));
        match Pause(self, false).await {
            In::Throw(e) => Ok(cx.throw(e)),
            In::Return(v) => Err(v),
            In::Value(v) => Ok(Ok(v)),
            In::Nothing => Ok(Ok(V::Undef)),
        }
    }

    pub fn trace(&self, t: &mut Tracer<'g>) {
        self.slots.iter().for_each(|s| t.value(s.get()));
        self.env.iter().chain(self.args.iter()).for_each(|v| t.value(*v));
        t.value(self.this);
        if let Out::Await(v) | Out::Yield(v) = self.out.get() {
            t.value(v);
        }
        if let In::Value(v) | In::Throw(v) | In::Return(v) = self.sent.get() {
            t.value(v);
        }
        if let Some(p) = self.result.get() {
            t.obj(p);
        }
        for (i, p) in self.queue.borrow().iter() {
            if let In::Value(v) | In::Throw(v) | In::Return(v) = i {
                t.value(*v);
            }
            t.obj(p);
        }
    }

    /// Runs until the next stop; `None` when it stopped, else the result.
    fn turn(&self, cx: Cx<'g>, with: In<'g>) -> Option<R<'g>> {
        self.sent.set(with);
        self.out.set(Out::Nothing);
        let Some(mut fut) = self.fut.take() else {
            return Some(Ok(V::Undef));
        };
        self.running.set(true);
        let poll = fut.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        self.running.set(false);
        let _ = cx;
        match poll {
            Poll::Pending => {
                *self.fut.borrow_mut() = Some(fut);
                None
            }
            Poll::Ready(r) => {
                self.done.set(true);
                Some(r)
            }
        }
    }
}

impl<'g> Ctx<'g> {
    #[allow(clippy::too_many_arguments)]
    fn co(
        &'g self,
        is: Is,
        p: P,
        slots: usize,
        env: &[V<'g>],
        this: V<'g>,
        args: &[V<'g>],
        body: Body,
    ) -> &'g Obj<'g> {
        let o = self.alloc(
            p,
            Kind::Co(Box::new(Co {
                slots: vec![Cell::new(V::Undef); slots].into(),
                env: env.into(),
                this,
                args: args.into(),
                fut: RefCell::new(None),
                out: Cell::new(Out::Nothing),
                sent: Cell::new(In::Nothing),
                is,
                started: Cell::new(false),
                running: Cell::new(false),
                done: Cell::new(false),
                result: Cell::new(None),
                queue: RefCell::default(),
            })),
        );
        if let Kind::Co(co) = &o.kind {
            *co.fut.borrow_mut() = Some(body(self, co));
        }
        o
    }

    /// Runs the parameters of a generator that was just made.
    pub fn begun(&'g self, made: R<'g>) -> R<'g> {
        let v = made?;
        if let V::Obj(o) = v
            && let Kind::Co(co) = &o.kind
            && let Some(r) = co.turn(self, In::Nothing)
        {
            r?;
        }
        Ok(v)
    }

    /// Calls an async function.
    pub fn start_async(
        &'g self,
        slots: usize,
        env: &[V<'g>],
        this: V<'g>,
        args: &[V<'g>],
        body: Body,
    ) -> R<'g> {
        self.check_stack()?;
        let o = self.co(Is::Async, P::Object, slots, env, this, args, body);
        let p = self.promise();
        if let Kind::Co(co) = &o.kind {
            co.result.set(Some(p));
        }
        self.advance(o, In::Nothing);
        Ok(V::Obj(p))
    }

    pub fn start_generator(
        &'g self,
        slots: usize,
        env: &[V<'g>],
        this: V<'g>,
        args: &[V<'g>],
        body: Body,
    ) -> R<'g> {
        Ok(V::Obj(self.co(
            Is::Generator,
            P::Generator,
            slots,
            env,
            this,
            args,
            body,
        )))
    }

    pub fn start_async_generator(
        &'g self,
        slots: usize,
        env: &[V<'g>],
        this: V<'g>,
        args: &[V<'g>],
        body: Body,
    ) -> R<'g> {
        Ok(V::Obj(self.co(
            Is::AsyncGenerator,
            P::AsyncGenerator,
            slots,
            env,
            this,
            args,
            body,
        )))
    }

    pub(crate) fn resume(&'g self, o: &'g Obj<'g>, r: Result<V<'g>, V<'g>>) {
        // A completed generator can still be awaiting a queued return.
        if let Kind::Co(co) = &o.kind && co.done.get() && co.is == Is::AsyncGenerator {
            let request = co.queue.borrow_mut().pop_front();
            if let Some((_, p)) = request {
                match r {
                    Ok(v) => self.resolve(p, self.iter_result(v, true)),
                    Err(e) => self.settle(p, State::Failed(e)),
                }
            }
            return self.next_call(o);
        }
        self.advance(
            o,
            match r {
                Ok(v) => In::Value(v),
                Err(e) => In::Throw(e),
            },
        );
    }

    /// Runs an async body to its next `await`, `yield` or end.
    fn advance(&'g self, o: &'g Obj<'g>, with: In<'g>) {
        let Kind::Co(co) = &o.kind else { return };
        let r = co.turn(self, with);
        match (r, co.out.get()) {
            (None, Out::Await(v)) => {
                let p = self.promise_of(v);
                self.wait_for(p, Waiter::Co(o));
            }
            (None, Out::Yield(v)) => {
                if let Some((_, p)) = co.queue.borrow_mut().pop_front() {
                    self.resolve(p, self.iter_result(v, false));
                }
                self.next_call(o);
            }
            (None, Out::Nothing) => {}
            (Some(r), _) => {
                let r = r.map_err(|Thrown| self.caught());
                let to = match co.is {
                    Is::Async => co.result.get(),
                    _ => co.queue.borrow_mut().pop_front().map(|q| q.1),
                };
                if let Some(p) = to {
                    match r {
                        Ok(v) if co.is == Is::Async => self.resolve(p, v),
                        Ok(v) => self.resolve(p, self.iter_result(v, true)),
                        Err(e) => self.settle(p, State::Failed(e)),
                    }
                }
                if co.is == Is::AsyncGenerator {
                    self.next_call(o);
                }
            }
        }
    }

    /// The next waiting call of an async generator.
    fn next_call(&'g self, o: &'g Obj<'g>) {
        let Kind::Co(co) = &o.kind else { return };
        while let Some((with, p)) = { co.queue.borrow().front().copied() } {
            if !co.started.replace(true) && matches!(with, In::Throw(_) | In::Return(_)) {
                co.done.set(true);
                co.fut.take();
            }
            if !co.done.get() {
                return self.advance(o, with);
            }
            if let In::Return(v) = with {
                // Keep the request at the front until the returned value settles.
                if matches!(v, V::Obj(obj) if matches!(obj.kind, Kind::Promise(_)))
                    && self.get_atom(v, self.names.constructor).is_err()
                {
                    let error = self.caught();
                    co.queue.borrow_mut().pop_front();
                    self.settle(p, State::Failed(error));
                    continue;
                }
                self.wait_for(self.promise_of(v), Waiter::Co(o));
                return;
            }
            co.queue.borrow_mut().pop_front();
            match with {
                In::Throw(e) => self.settle(p, State::Failed(e)),
                _ => self.resolve(p, self.iter_result(V::Undef, true)),
            }
        }
    }

    pub fn iter_result(&'g self, v: V<'g>, done: bool) -> V<'g> {
        let shape = self.result.get_or_init(|| {
            let default = crate::object::DEFAULT;
            let empty = self.object().shape();
            let one = self.next_shape(empty, self.names.value, default);
            self.next_shape(one, self.names.done, default)
        });
        V::Obj(self.pools.objs.make(shape, Kind::Plain, &[], &[v, V::Bool(done)], 0))
    }

    /// Asks an iterator for what comes next, with `sent`, if anything,
    /// for the `yield` it waits at.
    pub(crate) fn asked(&'g self, it: V<'g>, next: V<'g>, sent: &[V<'g>]) -> R<'g, Answer<'g>> {
        // A generator with the `next` of all generators needs no object for
        // the answer.
        if let (V::Obj(o), V::Obj(next)) = (it, next)
            && let (Kind::Co(co), Kind::Func(next)) = (&o.kind, &next.kind)
            && std::ptr::eq(*next, &crate::builtins::GENERATOR[0])
            && co.is != Is::AsyncGenerator
        {
            self.check_stack()?;
            let (v, done) = self.generator_step(co, In::Value(crate::rt::arg(sent, 0)))?;
            return Ok(if done { Answer::Last(v) } else { Answer::Next(v) });
        }
        let r = self.call(next, it, sent)?;
        if r.obj().is_none() {
            return self.type_error("Iterator result is not an object");
        }
        Ok(Answer::Object(r))
    }

    /// A step of the iterator that `yield*` goes through.
    pub fn delegated(&'g self, it: V<'g>, sent: V<'g>) -> R<'g, (V<'g>, bool)> {
        Ok(match self.asked(it, self.get_atom(it, self.names.next)?, &[sent])? {
            Answer::Next(v) => (v, false),
            Answer::Last(v) => (v, true),
            Answer::Object(r) => {
                let done = self.get_atom(r, self.names.done)?.truthy();
                (self.get_atom(r, self.names.value)?, done)
            }
        })
    }

    /// What `yield*` asks of its iterator after `how` its own `yield` was
    /// left: by `next`, by `throw`, or as an error by `return`. `None` when it
    /// is to return and the iterator has nothing to say about that.
    pub fn delegate(&'g self, it: V<'g>, how: Result<R<'g>, V<'g>>) -> R<'g, Option<V<'g>>> {
        let (name, sent) = match how {
            Ok(Ok(v)) => ("next", v),
            Ok(Err(_)) => ("throw", self.caught()),
            Err(v) => ("return", v),
        };
        let method = self.get_named(it, name)?;
        if method.nullish() {
            match name {
                "return" => return Ok(None),
                "throw" => {
                    let close = self.get_named(it, "return")?;
                    if !close.nullish() {
                        if self.call(close, it, &[])?.obj().is_none() {
                            return self.type_error("Iterator return must return an object");
                        }
                    }
                    return self.type_error("The iterator of yield* has no throw method");
                }
                _ => {}
            }
        }
        Ok(Some(self.call(method, it, &[sent])?))
    }

    /// Whether an answer of an iterator is the last one, and its value.
    pub fn answered(&'g self, r: V<'g>) -> R<'g, (V<'g>, bool)> {
        if r.obj().is_none() {
            return self.type_error("Iterator result is not an object");
        }
        let done = self.get_atom(r, self.names.done)?.truthy();
        Ok((self.get_atom(r, self.names.value)?, done))
    }

    /// Invalid receivers of async generator methods reject instead of throwing.
    pub(crate) fn async_generator_call(&'g self, this: V<'g>, with: In<'g>) -> R<'g> {
        if matches!(this, V::Obj(o) if matches!(&o.kind, Kind::Co(co) if co.is == Is::AsyncGenerator)) {
            return self.generator_call(this, with);
        }
        let p = self.promise();
        self.settle(p, State::Failed(self.error(P::TypeError, "not an async generator")));
        Ok(V::Obj(p))
    }

    /// `next`, `throw` and `return` of both kinds of generator.
    pub fn generator_call(&'g self, this: V<'g>, with: In<'g>) -> R<'g> {
        let V::Obj(o) = this else {
            return self.type_error("not a generator");
        };
        let Kind::Co(co) = &o.kind else {
            return self.type_error("not a generator");
        };
        if co.is == Is::AsyncGenerator {
            let p = self.promise();
            let idle = co.queue.borrow().is_empty() && !co.running.get();
            co.queue.borrow_mut().push_back((with, p));
            if idle {
                self.next_call(o);
            }
            return Ok(V::Obj(p));
        }
        let (v, done) = self.generator_step(co, with)?;
        Ok(self.iter_result(v, done))
    }

    /// Runs a generator to its next `yield` or its end.
    fn generator_step(&'g self, co: &Co<'g>, with: In<'g>) -> R<'g, (V<'g>, bool)> {
        if co.running.get() {
            return self.type_error("Generator is already running");
        }
        if !co.started.replace(true) && matches!(with, In::Throw(_) | In::Return(_)) {
            co.done.set(true);
            co.fut.take();
        }
        if co.done.get() {
            return match with {
                In::Throw(e) => self.throw(e),
                In::Return(v) => Ok((v, true)),
                _ => Ok((V::Undef, true)),
            };
        }
        match (co.turn(self, with), co.out.get()) {
            (Some(r), _) => Ok((r?, true)),
            (None, Out::Yield(v) | Out::Await(v)) => Ok((v, false)),
            (None, Out::Nothing) => Ok((V::Undef, true)),
        }
    }

    /// The iterator object of `yield*`.
    pub fn sync_iter(&'g self, v: V<'g>) -> R<'g> {
        let f = self.get_atom(v, self.names.iterator)?;
        self.call(f, v, &[])
    }

    /// `async_iter` for `yield*`, and whether the iterable is a sync one.
    pub fn delegate_iter(&'g self, v: V<'g>) -> R<'g, (V<'g>, bool)> {
        let f = self.get_atom(v, self.names.async_iterator)?;
        if !f.nullish() {
            return Ok((self.call(f, v, &[])?, false));
        }
        // Delegate directly so return/throw reach the original receiver and
        // done and value are observed even on the final step.
        let it = self.sync_iter(v)?;
        if it.obj().is_none() {
            return self.type_error("Iterator must be an object");
        }
        Ok((it, true))
    }

    /// Whether `for await` goes through a sync iterable.
    pub fn is_steps(&'g self, v: V<'g>) -> bool {
        matches!(
            v,
            V::Obj(Obj {
                kind: Kind::Iter(_),
                ..
            })
        )
    }

    /// The iteration of `for await` and `yield*`.
    pub fn async_iter(&'g self, v: V<'g>) -> R<'g> {
        let f = self.get_atom(v, self.names.async_iterator)?;
        if !f.nullish() {
            return self.call(f, v, &[]);
        }
        let it = self.iter(v)?;
        Ok(self.iter_object(it))
    }
}

/// So that `IterState` stays in one place for generated code.
pub type Steps<'g> = IterState<'g>;
