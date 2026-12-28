//! What a build is doing right now, for a progress display.
//!
//! The crates of a build report phases ([`phase`]) and the items they work
//! on ([`Node::item`]); the CLI reads [`snapshot`]s and draws them. Reporting
//! never waits: nodes live in a fixed table of atomics, names are copied into
//! them (cut when long), and a node that finds the table full is not shown.
//! While nobody listens a report is one relaxed load, and nothing a report
//! does can change what is built.

use std::fmt::{Display, Write as _};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};

const SLOTS: usize = 256;
const WORDS: usize = 15;
/// The longest name kept, in bytes.
const NAME: usize = WORDS * 8;
const NONE: u32 = u32::MAX;
/// The parent of phases.
const ROOT: u32 = u32::MAX - 1;

struct Slot {
    /// Odd while the slot changes: a reader that saw two different or odd
    /// values throws away what it read.
    version: AtomicU32,
    parent: AtomicU32,
    /// Orders siblings by when they started.
    order: AtomicU32,
    done: AtomicU32,
    /// 0: not known.
    total: AtomicU32,
    len: AtomicU32,
    name: [AtomicU64; WORDS],
    /// The next free slot, while this one is free.
    next: AtomicU32,
}

impl Slot {
    const fn new() -> Slot {
        Slot {
            version: AtomicU32::new(0),
            parent: AtomicU32::new(NONE),
            order: AtomicU32::new(0),
            done: AtomicU32::new(0),
            total: AtomicU32::new(0),
            len: AtomicU32::new(0),
            name: [const { AtomicU64::new(0) }; WORDS],
            next: AtomicU32::new(NONE),
        }
    }
}

static TABLE: [Slot; SLOTS] = [const { Slot::new() }; SLOTS];
/// Slots used at least once.
static USED: AtomicU32 = AtomicU32::new(0);
/// The list of free slots: its first slot, and a counter in the high half
/// that tells a changed list from an unchanged one.
static FREE: AtomicU64 = AtomicU64::new(NONE as u64);
static ORDER: AtomicU32 = AtomicU32::new(0);
static LISTENING: AtomicBool = AtomicBool::new(false);
/// Whether the names of phases are kept, for tests: one may be over before
/// anyone looks at the table.
static RECORDING: AtomicBool = AtomicBool::new(false);
static NAMES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
static DONE: AtomicU32 = AtomicU32::new(0);
static TOTAL: AtomicU32 = AtomicU32::new(0);

fn take_slot() -> Option<u32> {
    let mut head = FREE.load(Ordering::Acquire);
    while head as u32 != NONE {
        let slot = head as u32;
        let next = TABLE[slot as usize].next.load(Ordering::Relaxed);
        let new = ((head >> 32).wrapping_add(1) << 32) | u64::from(next);
        match FREE.compare_exchange_weak(head, new, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(slot),
            Err(h) => head = h,
        }
    }
    USED.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
        (n < SLOTS as u32).then_some(n + 1)
    })
    .ok()
}

fn free_slot(slot: u32) {
    let mut head = FREE.load(Ordering::Relaxed);
    loop {
        TABLE[slot as usize]
            .next
            .store(head as u32, Ordering::Relaxed);
        let new = ((head >> 32).wrapping_add(1) << 32) | u64::from(slot);
        match FREE.compare_exchange_weak(head, new, Ordering::AcqRel, Ordering::Relaxed) {
            Ok(_) => return,
            Err(h) => head = h,
        }
    }
}

/// Changes a slot so that readers notice.
fn change(slot: &Slot, f: impl FnOnce()) {
    let v = slot.version.load(Ordering::Relaxed);
    slot.version.store(v.wrapping_add(1), Ordering::Relaxed);
    fence(Ordering::Release);
    f();
    slot.version.store(v.wrapping_add(2), Ordering::Release);
}

/// A name being written, on the stack.
struct Name {
    bytes: [u8; NAME],
    len: usize,
}

impl std::fmt::Write for Name {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let mut n = s.len().min(NAME - self.len);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.bytes[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        // Stops the formatting of what no longer fits.
        if n < s.len() {
            Err(std::fmt::Error)
        } else {
            Ok(())
        }
    }
}

fn start(parent: u32, name: impl Display, total: usize) -> Node {
    let Some(at) = take_slot() else {
        return Node(NONE);
    };
    let mut text = Name {
        bytes: [0; NAME],
        len: 0,
    };
    let _ = write!(text, "{name}");
    let slot = &TABLE[at as usize];
    slot.next.store(0, Ordering::Relaxed);
    change(slot, || {
        slot.order
            .store(ORDER.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
        slot.done.store(0, Ordering::Relaxed);
        slot.total.store(count(total), Ordering::Relaxed);
        slot.len.store(text.len as u32, Ordering::Relaxed);
        for (to, from) in slot.name.iter().zip(text.bytes.as_chunks::<8>().0) {
            let word = u64::from_le_bytes(*from);
            to.store(word, Ordering::Relaxed);
        }
        slot.parent.store(parent, Ordering::Relaxed);
    });
    Node(at)
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX / 2)
}

/// Something in progress: a phase of the build, or an item of one. It is
/// shown until dropped.
#[derive(Debug)]
#[must_use = "a node is shown until it is dropped"]
pub struct Node(u32);

/// Starts a phase. With a total it shows how much of it is done; without
/// one, only its name.
pub fn phase(name: &str, total: Option<usize>) -> Node {
    if !LISTENING.load(Ordering::Relaxed) {
        return Node(NONE);
    }
    if RECORDING.load(Ordering::Relaxed) {
        NAMES.lock().expect("names").push(name.to_owned());
    }
    let node = start(ROOT, name, total.unwrap_or(0));
    if node.0 != NONE {
        // A phase that does not count its work is one step itself.
        TOTAL.fetch_add(count(total.unwrap_or(1)), Ordering::Relaxed);
        TABLE[node.0 as usize]
            .next
            .store(u32::from(total.is_some()), Ordering::Relaxed);
    }
    node
}

/// The phases that start while `f` runs and somebody listens, for tests.
/// The table is one per process: those of other work may be among them.
pub fn recorded<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
    RECORDING.store(true, Ordering::Relaxed);
    let done = f();
    RECORDING.store(false, Ordering::Relaxed);
    (done, std::mem::take(&mut NAMES.lock().expect("names")))
}

impl Node {
    /// A node that shows nothing.
    pub const fn none() -> Node {
        Node(NONE)
    }

    fn slot(&self) -> Option<&'static Slot> {
        TABLE.get(self.0 as usize)
    }

    /// Whether the node counts its steps. A used slot is in no free list,
    /// so its link holds this.
    fn counts(slot: &Slot) -> bool {
        slot.next.load(Ordering::Relaxed) == 1
    }

    /// Starts an item of this phase. Dropping it completes one step.
    pub fn item(&self, name: impl Display) -> Node {
        if self.0 == NONE {
            return Node(NONE);
        }
        let node = start(self.0, name, 0);
        if node.0 == NONE {
            // Not shown, but still a step: nobody would count it otherwise.
            self.step();
        }
        node
    }

    /// Completes one step that was not worth showing.
    pub fn step(&self) {
        if let Some(slot) = self.slot()
            && Self::counts(slot)
        {
            slot.done.fetch_add(1, Ordering::Relaxed);
            DONE.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Adds steps found while the phase runs.
    pub fn expect(&self, more: usize) {
        if let Some(slot) = self.slot()
            && Self::counts(slot)
        {
            slot.total.fetch_add(count(more), Ordering::Relaxed);
            TOTAL.fetch_add(count(more), Ordering::Relaxed);
        }
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let Some(slot) = self.slot() else { return };
        let parent = slot.parent.load(Ordering::Relaxed);
        if parent == ROOT {
            if Self::counts(slot) {
                // Steps that were not needed after all.
                let (done, total) = (
                    slot.done.load(Ordering::Relaxed),
                    slot.total.load(Ordering::Relaxed),
                );
                TOTAL.fetch_sub(total.saturating_sub(done), Ordering::Relaxed);
            } else {
                DONE.fetch_add(1, Ordering::Relaxed);
            }
        } else {
            Node::ref_step(parent);
        }
        change(slot, || slot.parent.store(NONE, Ordering::Relaxed));
        free_slot(self.0);
    }
}

impl Node {
    fn ref_step(parent: u32) {
        let node = std::mem::ManuallyDrop::new(Node(parent));
        node.step();
    }
}

/// Whether a display shows the phases. What a node says needs no line then.
pub fn shown() -> bool {
    LISTENING.load(Ordering::Relaxed)
}

/// Phases are reported while this is held.
#[derive(Debug)]
pub struct Listener(());

/// Starts a display: counts begin at zero.
pub fn listen() -> Listener {
    DONE.store(0, Ordering::Relaxed);
    TOTAL.store(0, Ordering::Relaxed);
    LISTENING.store(true, Ordering::Relaxed);
    Listener(())
}

impl Drop for Listener {
    fn drop(&mut self) {
        LISTENING.store(false, Ordering::Relaxed);
    }
}

/// A node as it was at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    pub name: String,
    pub done: usize,
    /// 0: not known.
    pub total: usize,
    pub children: Vec<View>,
}

fn read(slot: &Slot) -> Option<(u32, u32, View)> {
    for _ in 0..4 {
        let before = slot.version.load(Ordering::Acquire);
        let parent = slot.parent.load(Ordering::Relaxed);
        let order = slot.order.load(Ordering::Relaxed);
        let len = (slot.len.load(Ordering::Relaxed) as usize).min(NAME);
        let mut bytes = [0u8; NAME];
        for (to, from) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(&slot.name) {
            *to = from.load(Ordering::Relaxed).to_le_bytes();
        }
        let done = slot.done.load(Ordering::Relaxed) as usize;
        let total = slot.total.load(Ordering::Relaxed) as usize;
        fence(Ordering::Acquire);
        if before % 2 == 1 || slot.version.load(Ordering::Relaxed) != before {
            continue;
        }
        return (parent != NONE).then(|| {
            let view = View {
                name: String::from_utf8_lossy(&bytes[..len]).into_owned(),
                done: if total == 0 { 0 } else { done.min(total) },
                total,
                children: Vec::new(),
            };
            (parent, order, view)
        });
    }
    // It keeps changing: the next frame has it.
    None
}

/// The build as one node with its phases, each with its items, in the order
/// they started.
pub fn snapshot() -> View {
    let used = (USED.load(Ordering::Relaxed) as usize).min(SLOTS);
    let mut nodes: Vec<(u32, u32, u32, View)> = TABLE[..used]
        .iter()
        .enumerate()
        .filter_map(|(at, slot)| read(slot).map(|(p, o, v)| (at as u32, p, o, v)))
        .collect();
    nodes.sort_by_key(|n| n.2);
    let total = TOTAL.load(Ordering::Relaxed) as usize;
    let mut root = View {
        name: "build".into(),
        done: (DONE.load(Ordering::Relaxed) as usize).min(total),
        total,
        children: Vec::new(),
    };
    let mut phases: Vec<(u32, View)> = Vec::new();
    let (tops, items): (Vec<_>, Vec<_>) = nodes.into_iter().partition(|n| n.1 == ROOT);
    phases.extend(tops.into_iter().map(|(at, _, _, v)| (at, v)));
    for (_, parent, _, v) in items {
        // An item can outlive the read of its phase by a moment.
        if let Some((_, p)) = phases.iter_mut().find(|(at, _)| *at == parent) {
            p.children.push(v);
        }
    }
    root.children = phases.into_iter().map(|(_, v)| v).collect();
    root
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table is one per process: the tests that use it are one test.
    #[test]
    fn a_build_is_reported_while_someone_listens() {
        // Nobody listens.
        let quiet = phase("pages", Some(3));
        assert_eq!(quiet.0, NONE);
        quiet.item("a").step();
        assert_eq!(USED.load(Ordering::Relaxed), 0);
        drop(quiet);

        let listener = listen();
        let pages = phase("pages", Some(3));
        let client = phase("client bundle", None);
        let a = pages.item("/a/");
        let b = pages.item(format_args!("{} {}w", "b\u{e9}", 640));
        let s = snapshot();
        assert_eq!((s.done, s.total), (0, 4));
        assert_eq!(s.children[0].children[1].name, "b\u{e9} 640w");
        assert_eq!(
            (s.children[1].name.as_str(), s.children[1].total),
            ("client bundle", 0)
        );
        drop(a);
        drop(client);
        let s = snapshot();
        assert_eq!((s.done, s.total, s.children.len()), (2, 4, 1));
        assert_eq!((s.children[0].done, s.children[0].children.len()), (1, 1));
        pages.expect(2);
        assert_eq!(snapshot().total, 6);
        drop(b);
        // What the phase did not need is not left to do.
        drop(pages);
        let s = snapshot();
        assert_eq!((s.done, s.total, s.children.len()), (3, 3, 0));

        // A long name is cut between characters.
        let long = phase(&"\u{e9}".repeat(200), None);
        let name = snapshot().children[0].name.clone();
        assert!(
            name.len() <= NAME && name.chars().all(|c| c == '\u{e9}'),
            "{name}"
        );
        drop(long);

        // More nodes than there is room for are counted all the same.
        let many = phase("many", Some(400));
        let items: Vec<Node> = (0..400).map(|i| many.item(i)).collect();
        assert_eq!(snapshot().children[0].children.len(), SLOTS - 1);
        drop(items);
        assert_eq!(snapshot().children[0].done, 400);
        drop(many);

        // Reports from many threads while frames are read.
        let work = phase("work", Some(8 * 2000));
        std::thread::scope(|s| {
            for t in 0..8 {
                let work = &work;
                s.spawn(move || {
                    for i in 0..2000 {
                        let _item = work.item(format_args!("t{t}-{i}-{t}"));
                    }
                });
            }
            for _ in 0..200 {
                for item in &snapshot().children[0].children {
                    let parts: Vec<&str> = item.name.split('-').collect();
                    assert_eq!(parts.len(), 3, "{}", item.name);
                    assert_eq!(parts[0][1..], *parts[2], "{}", item.name);
                }
            }
        });
        assert_eq!(snapshot().children[0].done, 16000);
        drop(work);
        drop(listener);
        assert_eq!(phase("late", None).0, NONE);
        assert!(snapshot().children.is_empty());
    }
}
