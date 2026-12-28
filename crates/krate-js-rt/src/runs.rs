//! Reads and writes of properties that follow one another with nothing between
//! them that a script could notice: `this.a = x; this.b = null; t.c = u.c`, and
//! `let { a, b, c = 1 } = v`.
//!
//! Compiled code hands over the whole run. Where each value goes is looked up
//! once for the shapes the objects had, and as long as objects come with those
//! shapes the values are only moved between slots: no name is looked at, and no
//! code of the script can run. For anything else (a setter, a proxy, a name
//! that is not there) the run is done one step after the other, as written.

use crate::object::{ACC, DEFAULT, Ic, Obj, SHARED, Shape, W};
use crate::rt::{Ctx, Lit, Module};
use crate::slot::Slot;
use crate::slots::{Move, Moves};
use crate::value::{Atom, R, V};
use std::cell::{Cell, RefCell};

/// The value of a step is one that was handed over, by its number in `read`.
pub const VALUE: u8 = 255;
/// It is what the step before wrote.
pub const LAST: u8 = 254;
/// What is read goes to the results, not to an object.
pub const RESULT: u8 = 255;
/// So many objects a run may have.
pub const OBJECTS: usize = 4;

/// `to.name = from.read`: objects by their number, names by theirs in the
/// module.
pub struct Step(pub u8, pub u16, pub u8, pub u16);

/// A run as it is in the script.
pub struct Run {
    pub lits: &'static [Lit],
    /// Two for each step, from `first` on.
    pub ics: &'static [Ic],
    pub first: usize,
    pub steps: &'static [Step],
}

impl Run {
    fn name(&self, i: u16) -> Atom {
        self.lits[i as usize].a()
    }
}

/// Of the values handed over: none, which is `undefined`.
const NONE: u16 = u16::MAX;

/// Where everything is for objects of some shapes. No step reads or writes what
/// one before it wrote, so the order does not matter.
pub(crate) struct Plan<'g> {
    seen: [u32; OBJECTS],
    /// The objects something is written into, one bit each.
    written: u8,
    /// The shapes of objects that get properties.
    grows: Vec<(u8, &'g Shape<'g>)>,
    /// It holds only while no prototype changes.
    epoch: Option<u32>,
    moves: Moves,
}

/// What a place in the script knows.
#[derive(Default)]
pub(crate) struct Place<'g> {
    plan: Option<Plan<'g>>,
    /// How often it was made. A place that sees ever new shapes stops trying.
    tries: u8,
}
const TRIES: u8 = 12;

/// Those of a module, by number.
#[derive(Default)]
pub struct Places<'g>(RefCell<Vec<Place<'g>>>);

impl<'g> Places<'g> {
    pub(crate) fn shapes(&self, mut f: impl FnMut(&'g Shape<'g>)) {
        let places = self.0.borrow();
        let plans = places.iter().filter_map(|p| p.plan.as_ref());
        plans.for_each(|p| p.grows.iter().for_each(|g| f(g.1)));
    }
}

/// Whether the name is found by the shape or nowhere on the object.
fn by_shape(o: &Obj<'_>) -> bool {
    !o.is_exotic() && !o.is_open()
}

impl<'g> Ctx<'g> {
    /// Does a run that writes.
    pub fn run_steps(
        &'g self,
        m: &'g Module<'g>,
        site: usize,
        run: &'static Run,
        objs: &[V<'g>],
        values: &[Slot<'g>],
    ) -> R<'g, ()> {
        match self.run_known(m, site, run, objs, values, &[]) {
            true => Ok(()),
            false => self.run_slow(run, objs, values, &[]),
        }
    }

    /// Reads properties of one object.
    #[inline(always)]
    pub fn read_steps<const N: usize>(
        &'g self,
        m: &'g Module<'g>,
        site: usize,
        run: &'static Run,
        v: V<'g>,
    ) -> R<'g, [V<'g>; N]> {
        let out = [const { Cell::new(V::Undef) }; N];
        self.read_into(m, site, run, v, &out)?;
        Ok(out.map(Cell::into_inner))
    }

    fn read_into(
        &'g self,
        m: &'g Module<'g>,
        site: usize,
        run: &'static Run,
        v: V<'g>,
        out: &[Cell<V<'g>>],
    ) -> R<'g, ()> {
        match self.run_known(m, site, run, &[v], &[], out) {
            true => Ok(()),
            false => self.run_slow(run, &[v], &[], out),
        }
    }

    /// Does the run when the shapes are known, or can be.
    fn run_known(
        &'g self,
        m: &'g Module<'g>,
        site: usize,
        run: &'static Run,
        objs: &[V<'g>],
        values: &[Slot<'g>],
        out: &[Cell<V<'g>>],
    ) -> bool {
        if let Some(place) = m.places.0.borrow().get(site)
            && let Some(plan) = &place.plan
            && self.follow_plan(plan, objs, values, out)
        {
            return true;
        }
        self.run_first(m, site, run, objs, values, out)
    }

    /// Nothing of the script runs in here, and nothing is looked up. False when
    /// the objects are others, before anything was done.
    #[inline(always)]
    fn follow_plan(
        &'g self,
        plan: &Plan<'g>,
        objs: &[V<'g>],
        values: &[Slot<'g>],
        out: &[Cell<V<'g>>],
    ) -> bool {
        let Some(V::Obj(first)) = objs.first() else {
            return false;
        };
        let mut all = [*first; OBJECTS];
        for (i, v) in objs.iter().enumerate().take(OBJECTS) {
            let V::Obj(o) = v else { return false };
            if o.slots.seen_as.get() != plan.seen[i] {
                return false;
            }
            // One object under two names may be written before it is read.
            if all[..i].iter().any(|x| std::ptr::eq(*x, *o)) {
                return false;
            }
            all[i] = o;
        }
        if plan.epoch.is_some_and(|e| e != self.epoch.get()) {
            return false;
        }
        let grows = plan
            .grows
            .iter()
            .map(|(i, next)| (all[*i as usize % OBJECTS], *next));
        if grows.clone().any(|(o, _)| !o.is_open_to_more()) {
            return false;
        }
        for (o, next) in grows {
            if o.slots.make_room(o.named(), next.len()) {
                Self::outgrown(o);
            }
            o.set_shape(next);
        }
        for (i, o) in all.iter().enumerate() {
            if plan.written >> i & 1 != 0 {
                o.slots.wrote();
            }
        }
        let done = plan.moves.follow(all.map(|o| &o.slots), values, out);
        // The lists are those of the script, and there is room now.
        debug_assert!(done || plan.grows.is_empty());
        done
    }

    #[inline(never)]
    fn run_first(
        &'g self,
        m: &'g Module<'g>,
        site: usize,
        run: &'static Run,
        objs: &[V<'g>],
        values: &[Slot<'g>],
        out: &[Cell<V<'g>>],
    ) -> bool {
        let mut places = m.places.0.borrow_mut();
        if places.len() <= site {
            places.resize_with(site + 1, Place::default);
        }
        let place = &mut places[site];
        // A plan that only a prototype ended is made again without counting.
        let same = |p: &Plan<'g>| {
            let ids = objs.iter().map(|v| v.obj().map(|o| o.slots.seen_as.get()));
            ids.zip(&p.seen).all(|(id, seen)| id == Some(*seen))
        };
        if !place.plan.as_ref().is_some_and(same) {
            if place.tries == TRIES {
                return false;
            }
            place.tries += 1;
        }
        let Some(plan) = self.plan(run, objs) else {
            return false;
        };
        let done = self.follow_plan(&plan, objs, values, out);
        place.plan = Some(plan);
        done
    }

    /// Looks up everything without doing anything. `None` when some step has to
    /// run code or to throw.
    fn plan(&'g self, run: &'static Run, objs: &[V<'g>]) -> Option<Plan<'g>> {
        let objs: Vec<&'g Obj<'g>> = objs.iter().map(|v| v.obj()).collect::<Option<_>>()?;
        if objs.is_empty() || objs.len() > OBJECTS {
            return None;
        }
        let mut seen = [0; OBJECTS];
        for (o, id) in objs.iter().zip(&mut seen) {
            *id = o.slots.seen_as.get();
        }
        // The shape each has after the steps so far.
        let mut now: Vec<&'g Shape<'g>> = objs.iter().map(|o| o.shape()).collect();
        for (i, o) in objs.iter().enumerate() {
            if objs[..i].iter().any(|x| std::ptr::eq(*x, *o)) {
                return None;
            }
        }
        let mut epoch = None;
        let mut moves: Vec<Move> = Vec::with_capacity(run.steps.len());
        // What the step before took its value from.
        let mut last = (VALUE, NONE);
        for (n, &Step(to, name, from, read)) in run.steps.iter().enumerate() {
            let (from, read) = match from {
                VALUE => (VALUE, read),
                LAST => last,
                i => {
                    let (o, a) = (*objs.get(i as usize)?, run.name(read));
                    match now[i as usize].find(a) {
                        Some((slot, flags)) => {
                            if flags & ACC != 0 || o.is_open() {
                                return None;
                            }
                            (i, u16::try_from(slot).ok()?)
                        }
                        None => {
                            let mut at = Some(o);
                            while let Some(p) = at {
                                if !by_shape(p) || p.shape().find(a).is_some() {
                                    return None;
                                }
                                at = p.proto();
                            }
                            epoch = Some(self.epoch.get());
                            (VALUE, NONE)
                        }
                    }
                }
            };
            last = (from, read);
            let written = |o: u8, slot: u16| moves.iter().any(|m| (m.to, m.slot) == (o, slot));
            if from != VALUE && written(from, read) {
                return None;
            }
            let slot = if to == RESULT {
                n as u16
            } else {
                let (o, a) = (*objs.get(to as usize)?, run.name(name));
                match now[to as usize].find(a) {
                    Some((slot, flags)) if flags & (ACC | W) == W && !o.is_open() => {
                        let slot = u16::try_from(slot).ok()?;
                        if written(to, slot) {
                            return None;
                        }
                        slot
                    }
                    Some(_) => return None,
                    None => {
                        let shape = now[to as usize];
                        if !self.may_add(o, a) || shape.len() >= SHARED || shape.is_dict() {
                            return None;
                        }
                        epoch = Some(self.epoch.get());
                        now[to as usize] = self.next_shape(shape, a, DEFAULT);
                        shape.len() as u16
                    }
                }
            };
            moves.push(Move {
                from,
                to,
                read,
                slot,
            });
        }
        let grows = now.iter().enumerate().zip(&objs);
        let grows = grows.filter(|((_, s), o)| !std::ptr::eq(**s, o.shape()));
        let written = moves.iter().filter(|m| m.to != RESULT);
        Some(Plan {
            seen,
            written: written.fold(0, |all, m| all | 1 << m.to),
            grows: grows.map(|((i, s), _)| (i as u8, *s)).collect(),
            epoch,
            moves: Moves::new(&moves)?,
        })
    }

    /// Whether a write of a name the object does not have only adds it.
    fn may_add(&'g self, o: &'g Obj<'g>, a: Atom) -> bool {
        if !by_shape(o) || !o.is_open_to_more() {
            return false;
        }
        let mut at = o.proto();
        while let Some(p) = at {
            if !by_shape(p) {
                return false;
            }
            if let Some((_, flags)) = p.shape().find(a) {
                return flags & (ACC | W) == W;
            }
            at = p.proto();
        }
        true
    }

    /// The steps as the script has them.
    #[inline(never)]
    fn run_slow(
        &'g self,
        run: &'static Run,
        objs: &[V<'g>],
        values: &[Slot<'g>],
        out: &[Cell<V<'g>>],
    ) -> R<'g, ()> {
        let mut last = V::Undef;
        for (n, &Step(to, name, from, read)) in run.steps.iter().enumerate() {
            let ic = |k: usize| &run.ics[run.first + n * 2 + k];
            last = match from {
                VALUE => values[read as usize].get(),
                LAST => last,
                i => self.get(objs[i as usize], run.name(read), ic(0))?,
            };
            match to {
                RESULT => out[n].set(last),
                i => self.set(objs[i as usize], run.name(name), last, ic(1))?,
            }
        }
        Ok(())
    }
}
