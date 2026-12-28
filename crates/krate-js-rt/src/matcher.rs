//! Regular expressions on texts of ASCII, for the patterns that most are.
//!
//! `regress` knows the whole language and all of Unicode. It sets up its state
//! for each call and tries a pattern that begins with `^` at every place. This
//! matcher takes plain patterns only: `Pattern::new` gives `None` for what it
//! does not know, and for what may be an error, and `regress` has the say.

use crate::value::View;
use std::cell::OnceCell;

/// What a place that is not set has.
pub const NONE: u32 = u32::MAX;
/// Repetitions are written out up to this many steps; more goes to `regress`.
const LONGEST: usize = 2000;

type Set = u128;
const ALL: Set = u128::MAX;

fn set_of(f: impl Fn(u8) -> bool) -> Set {
    (0..128u8).filter(|b| f(*b)).fold(0, |s, b| s | 1 << b)
}
fn digits() -> Set {
    set_of(|b| b.is_ascii_digit())
}
fn word() -> Set {
    set_of(is_word)
}
fn spaces() -> Set {
    set_of(|b| matches!(b, 9..=13 | b' '))
}
fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

enum Node {
    Empty,
    Set(Set),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Group(Box<Node>, usize),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: u32,
        greedy: bool,
        /// The groups inside, which each round begins without.
        groups: std::ops::Range<usize>,
    },
    Start,
    End,
    Border(bool),
    Look(Box<Node>, bool),
    Back(usize),
}

struct Parser<'p> {
    s: &'p [u16],
    at: usize,
    groups: usize,
    total: usize,
    fold: bool,
    dot_all: bool,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.at).map(|u| u8::try_from(*u).unwrap_or(255))
    }

    fn eat(&mut self, b: u8) -> bool {
        let is = self.peek() == Some(b);
        self.at += usize::from(is);
        is
    }

    /// Both cases of the letters, when case is no matter.
    fn folded(&self, s: Set) -> Set {
        if !self.fold {
            return s;
        }
        set_of(|b| {
            let has = |b: u8| s >> b & 1 != 0;
            has(b) || has(b.to_ascii_lowercase()) || has(b.to_ascii_uppercase())
        })
    }

    fn alternatives(&mut self) -> Option<Node> {
        self.depth += 1;
        if self.depth > 60 {
            return None;
        }
        let mut all = vec![self.sequence()?];
        while self.eat(b'|') {
            all.push(self.sequence()?);
        }
        self.depth -= 1;
        if all.len() == 1 {
            return all.pop();
        }
        Some(Node::Alt(all))
    }

    fn sequence(&mut self) -> Option<Node> {
        let mut all = Vec::new();
        while !matches!(self.peek(), None | Some(b'|' | b')')) {
            let before = self.groups;
            let atom = self.atom()?;
            all.push(self.repeated(atom, before)?);
        }
        Some(match all.len() {
            0 => Node::Empty,
            1 => all.pop()?,
            _ => Node::Seq(all),
        })
    }

    fn atom(&mut self) -> Option<Node> {
        let u = *self.s.get(self.at)?;
        self.at += 1;
        // In no text of ASCII.
        let Ok(b @ 0..128) = u8::try_from(u) else {
            return Some(Node::Set(0));
        };
        Some(match b {
            b'^' => Node::Start,
            b'$' => Node::End,
            b'.' if self.dot_all => Node::Set(ALL),
            b'.' => Node::Set(set_of(|b| !matches!(b, b'\n' | b'\r'))),
            b'[' => self.class()?,
            b'(' => self.group()?,
            b'\\' => self.escape()?,
            b'*' | b'+' | b'?' | b'{' | b'}' | b']' => return None,
            b => Node::Set(self.folded(1 << b)),
        })
    }

    fn group(&mut self) -> Option<Node> {
        let mut index = None;
        let mut look = None;
        if self.eat(b'?') {
            let kind = self.peek()?;
            self.at += 1;
            match kind {
                b':' => {}
                b'=' => look = Some(true),
                b'!' => look = Some(false),
                b'<' => {
                    // Looking behind goes to `regress`, as odd names do.
                    if !self.peek()?.is_ascii_alphabetic() && self.peek()? != b'_' {
                        return None;
                    }
                    while !self.eat(b'>') {
                        if !is_word(self.peek()?) {
                            return None;
                        }
                        self.at += 1;
                    }
                    index = Some(());
                }
                _ => return None,
            }
        } else {
            index = Some(());
        }
        let index = index.map(|()| {
            self.groups += 1;
            self.groups
        });
        let inner = self.alternatives()?;
        if !self.eat(b')') {
            return None;
        }
        Some(match (index, look) {
            (Some(i), _) => Node::Group(Box::new(inner), i),
            (_, Some(positive)) => Node::Look(Box::new(inner), positive),
            _ => inner,
        })
    }

    fn number(&mut self) -> Option<u32> {
        let mut n: Option<u32> = None;
        while let Some(d @ b'0'..=b'9') = self.peek() {
            let more = n.unwrap_or(0).checked_mul(10)?;
            n = Some(more.checked_add(u32::from(d - b'0'))?);
            self.at += 1;
        }
        n
    }

    fn repeated(&mut self, node: Node, before: usize) -> Option<Node> {
        let (min, max) = match self.peek() {
            Some(b'*') => (0, NONE),
            Some(b'+') => (1, NONE),
            Some(b'?') => (0, 1),
            Some(b'{') => {
                self.at += 1;
                let min = self.number()?;
                let max = match self.eat(b',') {
                    true if self.peek() == Some(b'}') => NONE,
                    true => self.number()?,
                    false => min,
                };
                if self.peek() != Some(b'}') || min > max {
                    return None;
                }
                (min, max)
            }
            _ => return Some(node),
        };
        self.at += 1;
        let greedy = !self.eat(b'?');
        if matches!(self.peek(), Some(b'*' | b'+' | b'?' | b'{'))
            || matches!(
                node,
                Node::Start | Node::End | Node::Border(_) | Node::Look(..)
            )
        {
            return None;
        }
        Some(Node::Repeat {
            node: Box::new(node),
            min,
            max,
            greedy,
            groups: before + 1..self.groups + 1,
        })
    }

    fn hex(&mut self, digits: usize) -> Option<u16> {
        let mut n = 0;
        for _ in 0..digits {
            let d = char::from(self.peek()?).to_digit(16)?;
            n = n * 16 + d as u16;
            self.at += 1;
        }
        Some(n)
    }

    /// What an escape that stands for characters means: one, or a set.
    fn characters(&mut self) -> Option<Result<u16, Set>> {
        let b = self.peek()?;
        self.at += 1;
        Some(match b {
            b'd' => Err(digits()),
            b'D' => Err(!digits()),
            b'w' => Err(word()),
            b'W' => Err(!word()),
            b's' => Err(spaces()),
            b'S' => Err(!spaces()),
            b't' => Ok(9),
            b'n' => Ok(10),
            b'v' => Ok(11),
            b'f' => Ok(12),
            b'r' => Ok(13),
            b'0' if !matches!(self.peek(), Some(b'0'..=b'9')) => Ok(0),
            b'x' => Ok(self.hex(2)?),
            b'u' => Ok(self.hex(4)?),
            b if b.is_ascii_punctuation() || b == b' ' => Ok(u16::from(b)),
            _ => return None,
        })
    }

    fn escape(&mut self) -> Option<Node> {
        match self.peek()? {
            b'b' => {
                self.at += 1;
                Some(Node::Border(true))
            }
            b'B' => {
                self.at += 1;
                Some(Node::Border(false))
            }
            b'1'..=b'9' => {
                let n = self.number()? as usize;
                (n <= self.total).then_some(Node::Back(n))
            }
            _ => Some(match self.characters()? {
                Ok(u) => Node::Set(self.folded(one(u))),
                Err(set) => Node::Set(self.folded(set)),
            }),
        }
    }

    fn class(&mut self) -> Option<Node> {
        let not = self.eat(b'^');
        let mut set: Set = 0;
        while !self.eat(b']') {
            let from = self.member()?;
            let range = self.peek() == Some(b'-')
                && !matches!(self.s.get(self.at + 1), None | Some(0x5d));
            if !range {
                set |= from.map_or_else(|s| s, one);
                continue;
            }
            self.at += 1;
            let to = self.member()?;
            match (from, to) {
                (Ok(a), Ok(b)) if a <= b => {
                    set |= set_of(|x| (a..=b).contains(&u16::from(x)));
                }
                (Ok(_), Ok(_)) => return None,
                // `[\w-x]`: the line stands for itself.
                (a, b) => {
                    set |= a.map_or_else(|s| s, one) | b.map_or_else(|s| s, one) | one(0x2d);
                }
            }
        }
        let set = self.folded(set);
        Some(Node::Set(if not { !set } else { set }))
    }

    fn member(&mut self) -> Option<Result<u16, Set>> {
        let u = *self.s.get(self.at)?;
        self.at += 1;
        if u != u16::from(b'\\') {
            return Some(Ok(u));
        }
        if self.eat(b'b') {
            return Some(Ok(8));
        }
        self.characters()
    }
}

/// The set of one unit, which is empty past ASCII.
fn one(u: u16) -> Set {
    if u < 128 { 1 << u } else { 0 }
}

/// The names of groups and their numbers, in any pattern.
pub fn names(source: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut count = 0;
    let mut class = false;
    let mut rest = source;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        match c {
            '\\' => {
                let next = rest.chars().next().map_or(0, char::len_utf8);
                rest = &rest[next..];
            }
            '[' => class = true,
            ']' => class = false,
            '(' if !class => {
                let named = rest.strip_prefix("?<").filter(|r| !r.starts_with(['=', '!']));
                if let Some((name, _)) = named.and_then(|r| r.split_once('>')) {
                    count += 1;
                    out.push((name.to_string(), count));
                } else if !rest.starts_with('?') {
                    count += 1;
                }
            }
            _ => {}
        }
    }
    out
}

/// How many groups a pattern has.
fn count_groups(source: &[u16]) -> usize {
    let is = |i: usize, b: u8| source.get(i) == Some(&u16::from(b));
    let (mut n, mut i, mut class) = (0, 0, false);
    while i < source.len() {
        if is(i, b'\\') {
            i += 1;
        } else if is(i, b'[') {
            class = true;
        } else if is(i, b']') {
            class = false;
        } else if is(i, b'(') && !class {
            let named = is(i + 1, b'?') && is(i + 2, b'<') && !is(i + 3, b'=') && !is(i + 3, b'!');
            n += usize::from(named || !is(i + 1, b'?'));
        }
        i += 1;
    }
    n
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    Greedy,
    Lazy,
    /// Greedy, and never gives back: what follows cannot begin with one of
    /// these characters.
    Keeps,
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Byte(u8),
    /// A character of a set, by number.
    Set(u16),
    Text(u32, u32),
    Run {
        set: u16,
        how: How,
        min: u32,
        max: u32,
    },
    /// Goes on at the first, and at the second when that fails.
    Split(u32, u32),
    Jump(u32),
    /// Notes the place.
    Save(u16),
    /// Forgets groups.
    Forget(u16, u16),
    /// Fails when nothing was read since the place was noted.
    Moved(u16),
    Start,
    End,
    LineStart,
    LineEnd,
    Border(bool),
    /// Looks ahead with the steps behind it, up to the one before the number.
    Look(bool, u32),
    Back(u16),
    Done,
}

/// What a pattern can begin with, and whether it may read nothing.
type First = (Set, bool);

struct Writer {
    ops: Vec<Op>,
    sets: Vec<Set>,
    text: Vec<u8>,
    lines: bool,
    slots: usize,
}

impl Writer {
    /// `ends` says that the end of the text counts as something to begin with
    /// that no character is.
    fn first(&self, n: &Node, ends: bool) -> First {
        match n {
            Node::Empty | Node::Start | Node::Border(_) | Node::Look(..) => (0, true),
            Node::End => (0, !ends || self.lines),
            Node::Back(_) => (ALL, true),
            Node::Set(s) => (*s, false),
            Node::Group(n, _) => self.first(n, ends),
            Node::Seq(all) => self.first_of(all, ends),
            Node::Alt(all) => all.iter().fold((0, false), |f, n| {
                let n = self.first(n, ends);
                (f.0 | n.0, f.1 | n.1)
            }),
            Node::Repeat { max: 0, .. } => (0, true),
            Node::Repeat { node, min, .. } => {
                let f = self.first(node, ends);
                (f.0, f.1 || *min == 0)
            }
        }
    }

    fn first_of(&self, all: &[Node], ends: bool) -> First {
        let mut set = 0;
        for n in all {
            let f = self.first(n, ends);
            set |= f.0;
            if !f.1 {
                return (set, false);
            }
        }
        (set, true)
    }

    fn set(&mut self, s: Set) -> u16 {
        let i = self.sets.iter().position(|x| *x == s).unwrap_or_else(|| {
            self.sets.push(s);
            self.sets.len() - 1
        });
        i as u16
    }

    fn push(&mut self, op: Op) -> Option<usize> {
        (self.ops.len() < LONGEST).then(|| {
            self.ops.push(op);
            self.ops.len() - 1
        })
    }

    fn here(&self) -> u32 {
        self.ops.len() as u32
    }

    /// Writes `n`; `then` is what can follow it.
    fn node(&mut self, n: &Node, then: First) -> Option<()> {
        match n {
            Node::Empty => {}
            Node::Set(s) if s.count_ones() == 1 => {
                self.push(Op::Byte(s.trailing_zeros() as u8))?;
            }
            Node::Set(s) => {
                let s = self.set(*s);
                self.push(Op::Set(s))?;
            }
            Node::Seq(all) => {
                let mut i = 0;
                while i < all.len() {
                    // Characters behind each other are one text.
                    let byte = |n: &Node| match n {
                        Node::Set(s) if s.count_ones() == 1 => Some(s.trailing_zeros() as u8),
                        _ => None,
                    };
                    let from = self.text.len();
                    self.text.extend(all[i..].iter().map_while(byte));
                    let n = self.text.len() - from;
                    if n > 1 {
                        self.push(Op::Text(from as u32, n as u32))?;
                        i += n;
                        continue;
                    }
                    self.text.truncate(from);
                    let rest = self.first_of(&all[i + 1..], true);
                    let rest = if rest.1 { (rest.0 | then.0, then.1) } else { rest };
                    self.node(&all[i], rest)?;
                    i += 1;
                }
            }
            Node::Alt(all) => {
                let mut jumps = Vec::new();
                for (i, n) in all.iter().enumerate() {
                    if i + 1 == all.len() {
                        self.node(n, then)?;
                        break;
                    }
                    let split = self.push(Op::Split(self.here() + 1, 0))?;
                    self.node(n, then)?;
                    jumps.push(self.push(Op::Jump(0))?);
                    self.ops[split] = Op::Split(split as u32 + 1, self.here());
                }
                let end = self.here();
                jumps.into_iter().for_each(|j| self.ops[j] = Op::Jump(end));
            }
            Node::Group(n, i) => {
                self.push(Op::Save(*i as u16 * 2))?;
                self.node(n, then)?;
                self.push(Op::Save(*i as u16 * 2 + 1))?;
            }
            Node::Repeat { max: 0, .. } => {}
            Node::Repeat {
                node,
                min,
                max,
                greedy,
                groups,
            } => {
                if let Node::Set(s) = **node {
                    let how = if s & then.0 == 0 && !then.1 {
                        // Lazy ones too end where the set does, once what
                        // follows is not in it.
                        How::Keeps
                    } else if *greedy {
                        How::Greedy
                    } else {
                        How::Lazy
                    };
                    let how = if *greedy || *max == NONE { how } else { How::Lazy };
                    let set = self.set(s);
                    self.push(Op::Run {
                        set,
                        how,
                        min: *min,
                        max: *max,
                    })?;
                    return Some(());
                }
                let inner = self.first(node, true);
                let again = (inner.0 | then.0, inner.1 || then.1);
                let forget = |w: &mut Self| match groups.is_empty() {
                    true => Some(0),
                    false => w.push(Op::Forget(
                        groups.start as u16 * 2,
                        groups.end as u16 * 2,
                    )),
                };
                for _ in 0..*min {
                    forget(self)?;
                    self.node(node, again)?;
                }
                let split = |to: u32, out: u32| match greedy {
                    true => Op::Split(to, out),
                    false => Op::Split(out, to),
                };
                // Rounds past the smallest number have to read something.
                let mark = self.first(node, false).1.then(|| {
                    self.slots += 1;
                    self.slots as u16 - 1
                });
                let mut splits = Vec::new();
                let rounds = if *max == NONE { 1 } else { max - min };
                for _ in 0..rounds {
                    let at = self.push(Op::Done)?;
                    splits.push(at);
                    if let Some(m) = mark {
                        self.push(Op::Save(m))?;
                    }
                    forget(self)?;
                    self.node(node, again)?;
                    if let Some(m) = mark {
                        self.push(Op::Moved(m))?;
                    }
                    if *max == NONE {
                        self.push(Op::Jump(at as u32))?;
                    }
                }
                let end = self.here();
                for at in splits {
                    self.ops[at] = split(at as u32 + 1, end);
                }
            }
            Node::Start => {
                self.push(if self.lines { Op::LineStart } else { Op::Start })?;
            }
            Node::End => {
                self.push(if self.lines { Op::LineEnd } else { Op::End })?;
            }
            Node::Border(is) => {
                self.push(Op::Border(*is))?;
            }
            Node::Look(n, positive) => {
                let at = self.push(Op::Done)?;
                self.node(n, (ALL, true))?;
                self.push(Op::Done)?;
                self.ops[at] = Op::Look(*positive, self.here());
            }
            Node::Back(i) => {
                self.push(Op::Back(*i as u16))?;
            }
        }
        Some(())
    }
}

/// Whether every way through the pattern begins at the start of the text.
fn is_anchored(n: &Node) -> bool {
    match n {
        Node::Start => true,
        Node::Seq(all) => all.first().is_some_and(is_anchored),
        Node::Alt(all) => all.iter().all(is_anchored),
        Node::Group(n, _) => is_anchored(n),
        _ => false,
    }
}

pub struct Pattern {
    ops: Vec<Op>,
    /// By character; those past ASCII are in none.
    sets: Vec<[bool; 256]>,
    text: Vec<u8>,
    /// What a match begins with, when it reads something.
    first: Option<Box<[bool; 256]>>,
    anchored: bool,
    fold: bool,
    groups: usize,
    slots: usize,
}

/// What to do when a way fails.
#[derive(Clone, Copy)]
enum Else {
    /// Goes on at a step and a place.
    Try(u32, u32),
    /// A slot had this.
    Put(u16, u32),
    /// A run at `op` that began at `from` and now ends at `to`.
    Less { op: u32, from: u32, to: u32 },
    More { op: u32, from: u32, to: u32 },
}

/// The state of a match, kept for the next one. `slots` has the start and the
/// end of the match and of each group, or [`NONE`].
#[derive(Default)]
pub struct State {
    pub slots: Vec<u32>,
    left: Vec<Else>,
}

impl State {
    /// How many groups there are, with the whole match.
    pub fn groups(&self) -> usize {
        self.slots.len() / 2
    }

    pub fn group(&self, i: usize) -> Option<std::ops::Range<usize>> {
        let (a, b) = (*self.slots.get(i * 2)?, *self.slots.get(i * 2 + 1)?);
        (a != NONE && b != NONE).then_some(a as usize..b as usize)
    }

    fn put(&mut self, slot: u16, to: u32) {
        if let Some(s) = self.slots.get_mut(slot as usize) {
            self.left.push(Else::Put(slot, *s));
            *s = to;
        }
    }
}

fn table(s: Set) -> [bool; 256] {
    std::array::from_fn(|i| i < 128 && s >> i & 1 != 0)
}

impl Pattern {
    pub fn new(source: &str, flags: &str) -> Option<Pattern> {
        if flags.contains(['u', 'v']) || source.len() > 5000 {
            return None;
        }
        let units: Vec<u16> = source.encode_utf16().collect();
        let mut p = Parser {
            s: &units,
            at: 0,
            groups: 0,
            total: count_groups(&units),
            fold: flags.contains('i'),
            dot_all: flags.contains('s'),
            depth: 0,
        };
        let node = p.alternatives()?;
        if p.at != units.len() || p.groups != p.total || p.groups > 500 {
            return None;
        }
        // The same name twice needs more care.
        let mut all = names(source);
        all.sort();
        if all.windows(2).any(|w| w[0].0 == w[1].0) {
            return None;
        }
        let mut w = Writer {
            ops: Vec::new(),
            sets: Vec::new(),
            text: Vec::new(),
            lines: flags.contains('m'),
            slots: (p.groups + 1) * 2,
        };
        w.node(&node, (ALL, true))?;
        w.push(Op::Done)?;
        let first = w.first(&node, false);
        Some(Pattern {
            first: (!first.1).then(|| Box::new(table(first.0))),
            anchored: !w.lines && is_anchored(&node),
            sets: w.sets.iter().map(|s| table(*s)).collect(),
            ops: w.ops,
            text: w.text,
            fold: p.fold,
            groups: p.groups,
            slots: w.slots,
        })
    }

    /// Looks for the first match from `from` on, or only there. The state has
    /// the groups afterwards.
    pub fn find(&self, text: &str, from: usize, only: bool, st: &mut State) -> bool {
        let t = text.as_bytes();
        let mut at = from;
        if t.len() >= NONE as usize || (self.anchored && from > 0) {
            return false;
        }
        st.left.clear();
        st.slots.clear();
        st.slots.resize(self.slots, NONE);
        loop {
            if let Some(first) = &self.first {
                let rest = t.get(at..).unwrap_or_default();
                match rest.iter().position(|b| first[*b as usize]) {
                    Some(0) => {}
                    Some(n) if !only => at += n,
                    _ => return false,
                }
            }
            if let Some(end) = self.run(t, 0, at as u32, st) {
                st.slots[0] = at as u32;
                st.slots[1] = end;
                st.slots.truncate((self.groups + 1) * 2);
                return true;
            }
            if only || self.anchored || at >= t.len() {
                return false;
            }
            at += 1;
        }
    }

    /// Whether the step can match here, as far as one look tells.
    #[inline(always)]
    fn may(&self, t: &[u8], ip: u32, at: u32) -> bool {
        let b = t.get(at as usize);
        match self.ops.get(ip as usize) {
            Some(Op::Byte(x)) => b == Some(x),
            Some(Op::Set(s)) => b.is_some_and(|b| self.sets[*s as usize][*b as usize]),
            Some(Op::Text(from, _)) => b == self.text.get(*from as usize),
            Some(Op::Run { set, min, .. }) if *min > 0 => {
                b.is_some_and(|b| self.sets[*set as usize][*b as usize])
            }
            _ => true,
        }
    }

    /// Runs from a step to the end of the pattern or of what looks ahead, and
    /// gives the place. What it notes for ways that are left stays when it
    /// succeeds, and is used up when it fails.
    fn run(&self, t: &[u8], ip: u32, at: u32, st: &mut State) -> Option<u32> {
        let base = st.left.len();
        let (mut ip, mut at) = (ip, at);
        let same = |a: &[u8], b: &[u8]| match self.fold {
            true => a.eq_ignore_ascii_case(b),
            false => a == b,
        };
        let word = |i: Option<usize>| i.and_then(|i| t.get(i)).is_some_and(|b| is_word(*b));
        loop {
            let ok = match self.ops[ip as usize] {
                Op::Byte(b) => {
                    let ok = t.get(at as usize) == Some(&b);
                    at += 1;
                    ok
                }
                Op::Set(s) => {
                    let set = &self.sets[s as usize];
                    let ok = t.get(at as usize).is_some_and(|b| set[*b as usize]);
                    at += 1;
                    ok
                }
                Op::Text(from, n) => {
                    let text = &self.text[from as usize..(from + n) as usize];
                    let ok = t.get(at as usize..).is_some_and(|t| t.starts_with(text));
                    at += n;
                    ok
                }
                Op::Run { set, how, min, max } => {
                    let set = &self.sets[set as usize];
                    let rest = t.get(at as usize..).unwrap_or_default();
                    let most = if how == How::Lazy { min } else { max };
                    let rest = &rest[..rest.len().min(most as usize)];
                    let n = rest
                        .iter()
                        .position(|b| !set[*b as usize])
                        .unwrap_or(rest.len()) as u32;
                    let (from, to) = (at, at + n);
                    if n < min {
                        false
                    } else {
                        at = to;
                        match how {
                            How::Greedy if n > min => {
                                let (op, from) = (ip, from + min);
                                st.left.push(Else::Less { op, from, to });
                            }
                            How::Lazy if min < max => {
                                st.left.push(Else::More { op: ip, from, to });
                            }
                            _ => {}
                        }
                        true
                    }
                }
                Op::Split(a, b) => {
                    if !self.may(t, a, at) {
                        ip = b;
                        continue;
                    }
                    if self.may(t, b, at) {
                        st.left.push(Else::Try(b, at));
                    }
                    ip = a;
                    continue;
                }
                Op::Jump(to) => {
                    ip = to;
                    continue;
                }
                Op::Save(slot) => {
                    st.put(slot, at);
                    true
                }
                Op::Forget(from, to) => {
                    for slot in from..to {
                        if st.slots[slot as usize] != NONE {
                            st.put(slot, NONE);
                        }
                    }
                    true
                }
                Op::Moved(slot) => st.slots[slot as usize] != at,
                Op::Start => at == 0,
                Op::End => at as usize == t.len(),
                Op::LineStart => at == 0 || matches!(t[at as usize - 1], b'\n' | b'\r'),
                Op::LineEnd => matches!(t.get(at as usize), None | Some(b'\n' | b'\r')),
                Op::Border(is) => {
                    let at = at as usize;
                    (word(at.checked_sub(1)) != word(Some(at))) == is
                }
                Op::Look(positive, after) => {
                    let kept = st.left.len();
                    let found = self.run(t, ip + 1, at, st).is_some();
                    if found && positive {
                        // Ways left inside are not tried again; what groups
                        // had before is still needed.
                        let mut to = kept;
                        for i in kept..st.left.len() {
                            if let Else::Put(..) = st.left[i] {
                                st.left.swap(to, i);
                                to += 1;
                            }
                        }
                        st.left.truncate(to);
                    } else {
                        while st.left.len() > kept {
                            if let Some(Else::Put(slot, old)) = st.left.pop() {
                                st.slots[slot as usize] = old;
                            }
                        }
                    }
                    if found == positive {
                        ip = after;
                        continue;
                    }
                    false
                }
                Op::Back(i) => match st.group(i as usize) {
                    None => true,
                    Some(r) => {
                        let (text, n) = (&t[r.clone()], r.len());
                        let here = t.get(at as usize..at as usize + n);
                        at += n as u32;
                        here.is_some_and(|h| same(h, text))
                    }
                },
                Op::Done => return Some(at),
            };
            if ok {
                ip += 1;
                continue;
            }
            // The last way that is left.
            loop {
                if st.left.len() == base {
                    return None;
                }
                match st.left.pop() {
                    None => return None,
                    Some(Else::Put(slot, old)) => st.slots[slot as usize] = old,
                    Some(Else::Try(to, place)) => {
                        (ip, at) = (to, place);
                        break;
                    }
                    Some(Else::Less { op, from, mut to }) => {
                        let mut found = false;
                        while to > from && !found {
                            to -= 1;
                            found = self.may(t, op + 1, to);
                        }
                        if !found {
                            continue;
                        }
                        if to > from {
                            st.left.push(Else::Less { op, from, to });
                        }
                        (ip, at) = (op + 1, to);
                        break;
                    }
                    Some(Else::More { op, from, mut to }) => {
                        let Op::Run { set, max, .. } = self.ops[op as usize] else {
                            continue;
                        };
                        let set = &self.sets[set as usize];
                        let mut found = false;
                        while to - from < max && !found {
                            if !t.get(to as usize).is_some_and(|b| set[*b as usize]) {
                                break;
                            }
                            to += 1;
                            found = self.may(t, op + 1, to);
                        }
                        if !found {
                            continue;
                        }
                        st.left.push(Else::More { op, from, to });
                        (ip, at) = (op + 1, to);
                        break;
                    }
                }
            }
        }
    }
}

/// A regular expression of a script.
pub struct Regex {
    own: Option<Pattern>,
    /// Made when it is needed: for texts that are not ASCII, or because the
    /// pattern is not one of ours.
    other: OnceCell<regress::Regex>,
    /// The named groups and their numbers.
    pub names: Vec<(String, usize)>,
    pub source: String,
    pub flags: String,
}

/// The pattern as the engine of the standard reads it. Without `u` and `v` the
/// halves of a surrogate pair are two characters; `regress` joins `\uD83C\uDDE9`
/// written as escapes, so those are given to it as they are.
fn compiled(source: &str, flags: &str) -> Result<regress::Regex, regress::Error> {
    if flags.contains(['u', 'v']) {
        return regress::Regex::with_flags(source, flags);
    }
    let units: Vec<u16> = source.encode_utf16().collect();
    let half = |at: usize| {
        let hex = units.get(at + 1..at + 6)?;
        let text = String::from_utf16(hex).ok()?;
        let n = u32::from_str_radix(text.strip_prefix('u')?, 16).ok()?;
        (0xD800..0xE000).contains(&n).then_some(n)
    };
    let mut out = Vec::with_capacity(units.len());
    let mut i = 0;
    while i < units.len() {
        if units[i] != u16::from(b'\\') {
            out.push(u32::from(units[i]));
            i += 1;
        } else if let Some(n) = half(i) {
            out.push(n);
            i += 6;
        } else {
            out.push(u32::from(units[i]));
            out.extend(units.get(i + 1).map(|u| u32::from(*u)));
            i += 2;
        }
    }
    regress::Regex::from_unicode(out.into_iter(), flags)
}

impl Regex {
    pub fn new(source: &str, flags: &str) -> Result<Regex, regress::Error> {
        let other = OnceCell::new();
        let own = Pattern::new(source, flags);
        if own.is_none() {
            let _ = other.set(compiled(source, flags)?);
        }
        Ok(Regex {
            own,
            other,
            names: names(source),
            source: source.into(),
            flags: flags.into(),
        })
    }

    fn other(&self) -> &regress::Regex {
        self.other.get_or_init(|| {
            let made = compiled(&self.source, &self.flags);
            match made.or_else(|_| regress::Regex::new("[]")) {
                Ok(r) => r,
                Err(_) => unreachable!("a class without characters is a pattern"),
            }
        })
    }

    /// Looks for the first match from `from` on, or only there. The state has
    /// the groups afterwards.
    pub fn find(&self, s: View<'_>, from: usize, only: bool, st: &mut State) -> bool {
        let m = match (s, &self.own) {
            (View::Ascii(t), Some(p)) => return p.find(t, from, only, st),
            (View::Ascii(t), None) => self.other().find_from_ascii(t, from).next(),
            // Without `u` or `v` a half of a surrogate pair is a character.
            (View::Wide(t), _) if !self.flags.contains(['u', 'v']) => self.other().find_from_ucs2(t, from).next(),
            (View::Wide(t), _) => self.other().find_from_utf16(t, from).next(),
        };
        let Some(m) = m.filter(|m| !only || m.start() == from) else {
            return false;
        };
        let place = |r: Option<std::ops::Range<usize>>| match r {
            Some(r) => [r.start as u32, r.end as u32],
            None => [NONE; 2],
        };
        st.slots.clear();
        st.slots.extend(m.groups().flat_map(place));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ops::Range;

    type Found = Option<Vec<Option<Range<usize>>>>;

    fn ours(p: &Pattern, text: &str, from: usize) -> Found {
        let mut st = State::default();
        p.find(text, from, false, &mut st)
            .then(|| (0..=p.groups).map(|i| st.group(i)).collect())
    }

    fn theirs(source: &str, flags: &str, text: &str, from: usize) -> Found {
        let re = regress::Regex::with_flags(source, flags).expect(source);
        let m = re.find_from_ascii(text, from).next()?;
        Some(m.groups().collect())
    }

    #[test]
    fn patterns_of_packages_match_the_same() {
        let texts = [
            "",
            "1.2.3-beta.4+build",
            " v1.2.3 ",
            ">=1.2.3 <2.0.0 || ~3.4",
            "hover:bg-[#B91C1C]/50",
            "https://a.b/c?d=e&f#g",
            "2024-03-07T10:00:00Z",
            "someone@example.com",
            "a **bold** and `code` [x](/y)",
            "# Title\n\n- one\n- two\r\n",
            "aaa bbb  ccc",
            "aAbB_09",
            "1234567.89",
        ];
        for (source, flags) in [
            (r"^v?(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[a-zA-Z-][a-zA-Z0-9-]*)(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][a-zA-Z0-9-]*))*))?(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$", ""),
            (r"(\s*)((?:<|>)?=?)\s*([\d.]+|\*)", "g"),
            (r"^\[(.+)\]$", ""),
            (r"\[(?:([a-z-]+):)?(.+)\]$", "i"),
            (r"\B(?=(\d{3})+(?!\d))", "g"),
            (r"^(#{1,6}) (.*)$", ""),
            (r"^(#{1,6}) (.*)$", "m"),
            (r"\*\*([^*]+)\*\*", ""),
            (r"`([^`]+)`", ""),
            (r"\[([^\]]+)\]\(([^)]+)\)", ""),
            (r"^(?<y>\d{4})-(?<m>\d\d)-(\d\d)T(.*?)(?:Z|[+-]\d+)$", ""),
            (r"^[\w.+-]+@([\w-]+\.)+[\w-]{2,}$", ""),
            (r"(a+)+b", ""),
            (r"(?:a|ab)(?:c|bcd)?(d*)", ""),
            (r"(a*)*", ""),
            (r"(?:a*?)*?b", ""),
            (r"(z)((a+)?(b+)?(c))*", ""),
            (r"(?=(a+))a*b\1", ""),
            (r"([a-z])\1", "i"),
            (r"^|\s", "g"),
            (r"\bb+\b", ""),
            (r"[^]", ""),
            (r"[]", ""),
            (r"$", "m"),
            (r"x*", "y"),
            (r"é|a", ""),
            (r"[a-é]+", ""),
            (r"^a|b$", ""),
            (r"a??b", ""),
            (r"\d+?(?=\.)", ""),
        ] {
            let p = Pattern::new(source, flags).expect(source);
            for text in texts {
                for from in 0..=text.len() {
                    let want = theirs(source, flags, text, from);
                    assert_eq!(ours(&p, text, from), want, "/{source}/{flags} {text:?} {from}");
                }
            }
        }
    }

    #[test]
    fn what_is_odd_goes_to_the_other_matcher() {
        for (source, flags) in [
            ("(?<=a)b", ""),
            ("a{,2}", ""),
            ("a{2,1}", ""),
            ("a**", ""),
            ("(", ""),
            (")", ""),
            ("[b-a]", ""),
            (r"\1", ""),
            (r"\k<a>", ""),
            (r"\c", ""),
            ("a]", ""),
            ("(?:a)(?=b)*", ""),
            ("a", "u"),
            ("(?<a>x)|(?<a>y)", ""),
            ("(?i:a)", ""),
            ("(?:abcdefgh){3000}", ""),
        ] {
            assert!(Pattern::new(source, flags).is_none(), "{source}");
        }
    }

    #[test]
    fn names_have_the_numbers_of_their_groups() {
        assert_eq!(
            names(r"(a)(?<b>(?:c)[(](?=d)\((?<e>f))(?<!x)(?<=y)"),
            [("b".to_string(), 2), ("e".to_string(), 3)]
        );
    }

    /// Patterns made by chance from a few characters, with groups in groups
    /// and rounds that read nothing: what Node 24 found with each. A line has
    /// the pattern, the flags, the text with `~` for a new line, the start and
    /// the places of the groups.
    #[test]
    fn random_patterns_match_as_in_node() {
        let mut known = 0;
        for line in include_str!("../tests/regex.tsv").lines() {
            let [source, flags, text, from, want] =
                line.split('\t').collect::<Vec<_>>()[..] else {
                panic!("five columns: {line}");
            };
            let Some(p) = Pattern::new(source, flags) else {
                continue;
            };
            known += 1;
            let from = from.parse().expect("a number");
            let got = ours(&p, &text.replace('~', "\n"), from);
            let got = got.map_or("no".to_string(), |all| {
                let one = |g: Option<Range<usize>>| match g {
                    Some(g) => format!("{}-{},", g.start, g.end),
                    None => "-,".to_string(),
                };
                all.into_iter().map(one).collect()
            });
            assert_eq!(got, want, "/{source}/{flags} {text:?} from {from}");
        }
        assert!(known > 850, "{known}");
    }
}
