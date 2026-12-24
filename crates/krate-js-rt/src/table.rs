//! The entries of `Map` and `Set`, in the order they were added.

use crate::value::{Fast, HashKey, V};
use std::hash::{Hash, Hasher};

/// Up to this many entries a table is searched without an index.
const SMALL: usize = 8;

/// The entries of a `Map` or `Set`. An empty one takes no memory of its own.
#[derive(Default)]
pub struct Table<'g>(Option<Box<Entries<'g>>>);

#[derive(Default)]
struct Entries<'g> {
    /// Sequence number, key and value, in order of insertion; `None` marks
    /// a removed one.
    list: Vec<(u64, Option<(V<'g>, V<'g>)>)>,
    /// Where the entries are by their hash: half of it in the upper half, and
    /// in the lower the place in the list and one, 0 for nothing. What was
    /// removed keeps its place, as its entry is `None` or another one's. Its
    /// length is a power of two; empty while the list is searched.
    index: Box<[u64]>,
    /// How many places of the index are taken.
    taken: usize,
    live: usize,
    seq: u64,
}

fn hash(k: V<'_>) -> u32 {
    let mut h = Fast::default();
    HashKey(k).hash(&mut h);
    (h.finish() >> 32) as u32
}

impl<'g> Entries<'g> {
    /// With the hash of the key, when there is an index.
    #[inline]
    fn find(&self, k: V<'g>, hash: u32) -> Option<usize> {
        if self.index.is_empty() {
            return match k {
                // Keys are mostly objects, which compare by address.
                V::Obj(o) => self
                    .list
                    .iter()
                    .position(|e| matches!(e.1, Some((V::Obj(x), _)) if std::ptr::eq(x, o))),
                k => {
                    let is = |e: &(u64, Option<(V<'g>, V<'g>)>)| {
                        e.1.is_some_and(|e| e.0.same_value_zero(k))
                    };
                    self.list.iter().position(is)
                }
            };
        }
        let mask = self.index.len() - 1;
        let mut at = self.start(hash);
        loop {
            let place = self.index[at];
            if place == 0 {
                return None;
            }
            if (place >> 32) as u32 == hash {
                let i = place as u32 as usize - 1;
                if let Some((_, Some((x, _)))) = self.list.get(i)
                    && x.same_value_zero(k)
                {
                    return Some(i);
                }
            }
            at = (at + 1) & mask;
        }
    }

    /// Where to look first: by the upper bits, which a product mixes best. The
    /// lower ones are the same for all small numbers.
    #[inline(always)]
    fn start(&self, hash: u32) -> usize {
        (u64::from(hash) * self.index.len() as u64 >> 32) as usize
    }

    fn hash(&self, k: V<'g>) -> u32 {
        if self.index.is_empty() { 0 } else { hash(k) }
    }

    /// Notes the place of an entry that the index does not have.
    fn note(&mut self, hash: u32, i: usize) {
        let mask = self.index.len() - 1;
        let mut at = self.start(hash);
        while self.index[at] != 0 {
            at = (at + 1) & mask;
        }
        self.index[at] = u64::from(hash) << 32 | (i as u64 + 1);
        self.taken += 1;
    }

    fn reindex(&mut self) {
        self.taken = 0;
        if self.list.len() <= SMALL {
            self.index = Box::default();
            return;
        }
        let room = (self.list.len() * 2).next_power_of_two().max(32);
        if self.index.len() == room {
            self.index.fill(0);
        } else {
            self.index = vec![0; room].into();
        }
        for i in 0..self.list.len() {
            if let Some((k, _)) = self.list[i].1 {
                self.note(hash(k), i);
            }
        }
    }
}

impl<'g> Table<'g> {
    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |t| t.live)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, k: V<'g>) -> Option<V<'g>> {
        let t = self.0.as_ref()?;
        t.list[t.find(k, t.hash(k))?].1.map(|e| e.1)
    }
    pub fn has(&self, k: V<'g>) -> bool {
        self.0
            .as_ref()
            .is_some_and(|t| t.find(k, t.hash(k)).is_some())
    }
    pub fn set(&mut self, k: V<'g>, v: V<'g>) {
        // -0 is kept as 0, which the sum makes of it.
        let k = match k {
            V::Num(n) => V::Num(n + 0.0),
            k => k,
        };
        let t = self.0.get_or_insert_default();
        let hash = t.hash(k);
        if let Some(i) = t.find(k, hash) {
            t.list[i].1 = Some((k, v));
            return;
        }
        t.seq += 1;
        t.list.push((t.seq, Some((k, v))));
        t.live += 1;
        if t.index.is_empty() {
            if t.list.len() > SMALL {
                t.reindex();
            }
        } else if (t.taken + 1) * 4 > t.index.len() * 3 {
            t.reindex();
        } else {
            t.note(hash, t.list.len() - 1);
        }
    }
    pub fn delete(&mut self, k: V<'g>) -> bool {
        let Some(t) = &mut self.0 else {
            return false;
        };
        let Some(i) = t.find(k, t.hash(k)) else {
            return false;
        };
        t.list[i].1 = None;
        t.live -= 1;
        if i + 1 == t.list.len() {
            t.list.pop();
        } else if t.list.len() > SMALL && t.list.len() > t.live * 2 {
            // Iterators find their place again by sequence number.
            t.list.retain(|e| e.1.is_some());
            t.reindex();
        }
        true
    }
    pub fn clear(&mut self) {
        // The numbers go on, for iterators that stand in the table.
        if let Some(t) = &mut self.0 {
            // The room stays: sets are often filled again.
            t.list.clear();
            t.index = Box::default();
            t.taken = 0;
            t.live = 0;
        }
    }
    /// The entry after the one with the number `last`, which was at `pos - 1`.
    pub fn after(&self, pos: &mut usize, last: &mut u64) -> Option<(V<'g>, V<'g>)> {
        let list = &self.0.as_ref()?.list;
        if *last != 0 && list.get(pos.wrapping_sub(1)).map(|e| e.0) != Some(*last) {
            *pos = list.partition_point(|e| e.0 <= *last);
        }
        while let Some(e) = list.get(*pos) {
            *pos += 1;
            *last = e.0;
            if e.1.is_some() {
                return e.1;
            }
        }
        None
    }
    pub fn entries(&self) -> impl Iterator<Item = (V<'g>, V<'g>)> + '_ {
        self.0
            .iter()
            .flat_map(|t| t.list.iter())
            .filter_map(|e| e.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keys of one kind do not all go to the same places.
    #[test]
    fn keys_are_spread() {
        let mut vm = crate::Vm::new();
        vm.enter(|cx| {
            for kind in 0..4 {
                let key = |i: usize| match kind {
                    0 => V::Num(i as f64),
                    1 => V::Num(i as f64 * 1024.0),
                    2 => V::Obj(cx.object()),
                    _ => cx.str(&format!("row-{i}")),
                };
                let mut t = Entries::default();
                for i in 0..1000 {
                    t.list.push((i as u64, Some((key(i), V::Undef))));
                }
                t.reindex();
                let far = |(k, _): (V<'_>, V<'_>)| {
                    let hash = hash(k);
                    let from = t.start(hash);
                    let place =
                        (0..).find(|d| (t.index[(from + d) % t.index.len()] >> 32) as u32 == hash);
                    place.unwrap_or_default()
                };
                let steps: usize = t.list.iter().filter_map(|e| e.1).map(far).sum();
                assert!(steps < 2000, "kind {kind}: {steps} steps for 1,000 keys");
            }
        });
    }

    #[test]
    fn a_table_does_what_a_list_would() {
        let mut vm = crate::Vm::new();
        vm.enter(|cx| {
            let (mut t, mut list) = (Table::default(), Vec::<(V<'_>, f64)>::new());
            let mut n = 1u32;
            let mut random = |m: u32| {
                n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (n >> 8) % m
            };
            let objects: Vec<_> = (0..20).map(|_| V::Obj(cx.object())).collect();
            for step in 0..if cfg!(miri) { 300 } else { 60_000 } {
                // Few keys for a while and then many, so that it shrinks too.
                let i = random(if step / 700 % 2 == 0 { 12 } else { 90 });
                let k = match i % 4 {
                    0 => objects[i as usize % 20],
                    1 => cx.str(&format!("key {i}")),
                    2 => V::Num(f64::from(i) - 2.0),
                    _ => [V::Null, V::Undef, V::Bool(true), V::Num(f64::NAN)][i as usize % 16 / 4],
                };
                let at = list.iter().position(|e| e.0.same_value_zero(k));
                match random(5) {
                    0 | 1 => {
                        let v = f64::from(step);
                        t.set(k, V::Num(v));
                        match at {
                            Some(i) => list[i].1 = v,
                            None => list.push((k, v)),
                        }
                    }
                    2 => {
                        assert_eq!(t.delete(k), at.is_some());
                        at.map(|i| list.remove(i));
                    }
                    _ if random(3000) == 0 => {
                        t.clear();
                        list.clear();
                    }
                    _ => {
                        let v = at.map(|i| list[i].1);
                        assert_eq!(t.get(k).map(|v| matches!(v, V::Num(_))), v.map(|_| true));
                        assert!(
                            matches!((t.get(k), v), (Some(V::Num(a)), Some(b)) if a == b)
                                || v.is_none()
                        );
                    }
                }
                assert_eq!(t.len(), list.len());
            }
            assert!(
                t.entries()
                    .map(|e| e.0)
                    .zip(&list)
                    .all(|(a, b)| a.same_value_zero(b.0))
            );
        });
    }
}
