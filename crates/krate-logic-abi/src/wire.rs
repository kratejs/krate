//! How arguments and answers cross. The unsafe code of the border is here.
#![allow(unsafe_code)]

use crate::Node;
use std::ffi::c_void;

/// An argument: a number, or where a text is and how long.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Word {
    pub a: u64,
    pub b: u64,
}

/// One side of an interface, as the other side has it.
#[repr(C)]
pub struct Table {
    pub version: u32,
    pub data: *mut c_void,
    /// Does operation `op`. The number of the answer is returned; its bytes
    /// go to `sink`, once, when it has any. When the other side panicked,
    /// `sink` gets the message with `failed` set: no panic crosses.
    pub call: unsafe extern "C" fn(
        data: *mut c_void,
        op: u32,
        args: *const Word,
        count: usize,
        sink: unsafe extern "C" fn(*mut c_void, *const u8, usize, bool),
        out: *mut c_void,
    ) -> u64,
}

impl Table {
    pub fn ask(&self, op: u32, args: &[Word]) -> Reply {
        unsafe extern "C" fn sink(out: *mut c_void, p: *const u8, n: usize, failed: bool) {
            // SAFETY: `out` is the pair below, and the caller says that `n`
            // bytes are at `p` during this call.
            unsafe {
                let out = &mut *out.cast::<(Vec<u8>, bool)>();
                out.0.extend_from_slice(std::slice::from_raw_parts(p, n));
                out.1 |= failed;
            }
        }
        let mut got = (Vec::new(), false);
        // SAFETY: whoever made the table keeps `data` alive as long as it
        // (rule 1), and the arguments live until the call is over.
        let word = unsafe {
            (self.call)(
                self.data,
                op,
                args.as_ptr(),
                args.len(),
                sink,
                (&raw mut got).cast(),
            )
        };
        let (bytes, failed) = got;
        if failed {
            return Reply {
                failed: Some(text(bytes)),
                ..Reply::default()
            };
        }
        Reply {
            word,
            bytes,
            failed: None,
        }
    }
}

/// An answer.
#[derive(Debug, Default)]
pub struct Reply {
    pub word: u64,
    pub bytes: Vec<u8>,
    /// The message of the panic that ended the operation.
    pub failed: Option<String>,
}

/// An operation that the other side did not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub operation: &'static str,
    pub message: String,
}

/// What a panic was raised with.
pub fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    let text = panic.downcast_ref::<&str>().copied();
    let text = text.or_else(|| panic.downcast_ref::<String>().map(String::as_str));
    text.unwrap_or("a panic without a message").to_owned()
}

const NONE: u64 = u64::MAX;

/// What can be an argument.
pub trait Arg<'a>: Sized {
    fn put(self) -> Word;
    /// # Safety
    /// The word was made by `put` of the same type, and what it borrows lives
    /// for `'a`.
    unsafe fn take(w: Word) -> Self;
}

/// What can be an answer.
pub trait Give: Sized {
    fn give(self, r: &mut Reply);
    fn get(r: Reply) -> Self;
}

macro_rules! number {
    ($($t:ty: $put:expr, $take:expr;)*) => {$(
        impl Arg<'_> for $t {
            fn put(self) -> Word {
                Word { a: ($put)(self), b: 0 }
            }
            unsafe fn take(w: Word) -> Self {
                ($take)(w.a)
            }
        }
        impl Give for $t {
            fn give(self, r: &mut Reply) {
                r.word = ($put)(self);
            }
            fn get(r: Reply) -> Self {
                ($take)(r.word)
            }
        }
        impl Arg<'_> for Option<$t> {
            fn put(self) -> Word {
                Word { a: self.map_or(0, $put), b: self.is_none() as u64 }
            }
            unsafe fn take(w: Word) -> Self {
                (w.b == 0).then(|| ($take)(w.a))
            }
        }
        impl Give for Option<$t> {
            fn give(self, r: &mut Reply) {
                r.word = self.map_or(NONE, $put);
            }
            fn get(r: Reply) -> Self {
                (r.word != NONE).then(|| ($take)(r.word))
            }
        }
    )*};
}
number! {
    Node: |n: Node| n.0, Node;
    u32: |n: u32| n as u64, |n: u64| n as u32;
    i32: |n: i32| n as u32 as u64, |n: u64| n as u32 as i32;
    bool: |b: bool| b as u64, |n: u64| n != 0;
}
impl Arg<'_> for f64 {
    fn put(self) -> Word {
        Word {
            a: self.to_bits(),
            b: 0,
        }
    }
    unsafe fn take(w: Word) -> Self {
        f64::from_bits(w.a)
    }
}
impl Give for f64 {
    fn give(self, r: &mut Reply) {
        r.word = self.to_bits();
    }
    fn get(r: Reply) -> Self {
        f64::from_bits(r.word)
    }
}
impl Give for () {
    fn give(self, _: &mut Reply) {}
    fn get(_: Reply) -> Self {}
}

macro_rules! slice {
    ($($t:ty, $bytes:expr, $take:expr;)*) => {$(
        impl<'a> Arg<'a> for &'a $t {
            fn put(self) -> Word {
                Word { a: self.as_ptr() as u64, b: self.len() as u64 }
            }
            unsafe fn take(w: Word) -> Self {
                // SAFETY: made by `put` from such a slice, which still lives.
                #[allow(clippy::redundant_closure_call)]
                unsafe { ($take)(w.a as usize, w.b as usize) }
            }
        }
        impl<'a> Arg<'a> for Option<&'a $t> {
            fn put(self) -> Word {
                self.map_or(Word { a: 0, b: 0 }, Arg::put)
            }
            unsafe fn take(w: Word) -> Self {
                // The start of a slice is never null, not even of an empty one.
                // SAFETY: as above.
                (w.a != 0).then(|| unsafe { Arg::take(w) })
            }
        }
    )*};
}
slice! {
    str, str::as_bytes, |p, n| std::str::from_utf8_unchecked(std::slice::from_raw_parts(p as *const u8, n));
    [u8], |b| b, |p, n| std::slice::from_raw_parts(p as *const u8, n);
    [f64], |b| b, |p, n| std::slice::from_raw_parts(p as *const f64, n);
    [crate::Node], |b| b, |p, n| std::slice::from_raw_parts(p as *const crate::Node, n);
}

fn text(b: Vec<u8>) -> String {
    String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

impl Give for String {
    fn give(self, r: &mut Reply) {
        r.bytes = self.into_bytes();
    }
    fn get(r: Reply) -> Self {
        text(r.bytes)
    }
}
impl Give for Option<String> {
    fn give(self, r: &mut Reply) {
        r.word = self.is_some() as u64;
        r.bytes = self.map(String::into_bytes).unwrap_or_default();
    }
    fn get(r: Reply) -> Self {
        (r.word != 0).then(|| text(r.bytes))
    }
}
impl Give for Vec<u8> {
    fn give(self, r: &mut Reply) {
        r.bytes = self;
    }
    fn get(r: Reply) -> Self {
        r.bytes
    }
}
fn eights(b: &[u8]) -> impl Iterator<Item = u64> + '_ {
    b.as_chunks::<8>().0.iter().map(|c| {
        let mut n = [0; 8];
        n.copy_from_slice(c);
        u64::from_ne_bytes(n)
    })
}
impl Give for Vec<f64> {
    fn give(self, r: &mut Reply) {
        r.bytes = self
            .iter()
            .flat_map(|n| n.to_bits().to_ne_bytes())
            .collect();
    }
    fn get(r: Reply) -> Self {
        eights(&r.bytes).map(f64::from_bits).collect()
    }
}
impl Give for Vec<Node> {
    fn give(self, r: &mut Reply) {
        r.bytes = self.iter().flat_map(|n| n.0.to_ne_bytes()).collect();
    }
    fn get(r: Reply) -> Self {
        eights(&r.bytes).map(Node).collect()
    }
}
impl Give for Option<Vec<Node>> {
    fn give(self, r: &mut Reply) {
        if let Some(l) = self {
            l.give(r);
            r.word = 1;
        }
    }
    fn get(r: Reply) -> Self {
        (r.word != 0).then(|| Vec::get(r))
    }
}
impl Give for Vec<String> {
    fn give(self, r: &mut Reply) {
        for s in self {
            r.bytes.extend_from_slice(&(s.len() as u64).to_ne_bytes());
            r.bytes.extend_from_slice(s.as_bytes());
        }
    }
    fn get(r: Reply) -> Self {
        let mut rest = &r.bytes[..];
        let mut out = Vec::new();
        while let Some((n, tail)) = rest.split_at_checked(8) {
            let n = eights(n).next().unwrap_or(0) as usize;
            let Some((s, tail)) = tail.split_at_checked(n) else {
                break;
            };
            out.push(String::from_utf8_lossy(s).into_owned());
            rest = tail;
        }
        out
    }
}

/// Makes from the operations of an interface: the trait, the numbers of the
/// operations, the trait for the other side of the border, and a table that
/// serves an implementation.
#[macro_export]
macro_rules! interface {
    (
        $(#[$about:meta])*
        trait $trait:ident, $ops:ident, $remote:ident, $serve:ident, unwinds = $unwinds:literal {
            $($(#[$doc:meta])* fn $name:ident($($arg:ident: $t:ty),* $(,)?) -> $r:ty;)*
        }
    ) => {
        $(#[$about])*
        pub trait $trait {
            $($(#[$doc])* fn $name(&self, $($arg: $t),*) -> $r {
                $(let _ = $arg;)*
                $crate::missing(stringify!($name))
            })*
        }

        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u32)]
        pub enum $ops { $($name),* }
        impl $ops {
            pub const ALL: &'static [&'static str] = &[$(stringify!($name)),*];
        }

        /// The interface over the border.
        ///
        /// A panic of the other side does not cross. Where `unwinds` is set
        /// it goes on here as a panic of this side, to the next border; else
        /// it is kept as the [`Fault`]($crate::Fault), and nothing is asked
        /// any more until [`Self::revive`].
        pub struct $remote {
            table: *const $crate::Table,
            fault: std::cell::RefCell<Option<$crate::Fault>>,
        }
        impl $remote {
            /// # Safety
            /// The table is one that the function of the other side gave, of
            /// the same version, and lives as long as this.
            #[allow(unsafe_code)]
            pub unsafe fn new(table: *const $crate::Table) -> Self {
                $remote {
                    table,
                    fault: Default::default(),
                }
            }

            pub fn fault(&self) -> Option<$crate::Fault> {
                self.fault.borrow().clone()
            }

            /// Takes the fault, so that the other side can be asked again.
            pub fn revive(&self) -> Option<$crate::Fault> {
                self.fault.borrow_mut().take()
            }
        }
        impl $trait for $remote {
            $(fn $name(&self, $($arg: $t),*) -> $r {
                if self.fault.borrow().is_some() {
                    return $crate::wire::Give::get($crate::Reply::default());
                }
                // SAFETY: as `new` asks.
                #[allow(unsafe_code)]
                let table = unsafe { &*self.table };
                let mut r = table.ask($ops::$name as u32, &[$($crate::Arg::put($arg)),*]);
                if let Some(message) = r.failed.take() {
                    if $unwinds {
                        // The other side has printed it already.
                        std::panic::resume_unwind(Box::new(format!(
                            "in `{}`: {message}",
                            stringify!($name)
                        )));
                    }
                    *self.fault.borrow_mut() = Some($crate::Fault {
                        operation: stringify!($name),
                        message,
                    });
                }
                $crate::wire::Give::get(r)
            })*
        }

        /// A table for an implementation. The table is never freed: a
        /// renderer makes one for each window, an app one.
        #[allow(unsafe_code)]
        pub fn $serve(of: Box<dyn $trait>) -> *const $crate::Table {
            unsafe extern "C" fn call(
                data: *mut std::ffi::c_void,
                op: u32,
                args: *const $crate::Word,
                count: usize,
                sink: unsafe extern "C" fn(*mut std::ffi::c_void, *const u8, usize, bool),
                out: *mut std::ffi::c_void,
            ) -> u64 {
                // Nothing unwinds into the caller, which was built apart.
                let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    // SAFETY: `data` is the box below, and `ask` gave the
                    // arguments of this operation, in order, for this call.
                    let (of, args) = unsafe {
                        (&*data.cast::<Box<dyn $trait>>(), std::slice::from_raw_parts(args, count))
                    };
                    let mut reply = $crate::Reply::default();
                    let mut args = args.iter();
                    let _ = &mut args;
                    $(if op == $ops::$name as u32 {
                        $(let $arg: $t = {
                            let word = args.next().copied().unwrap_or_default();
                            // SAFETY: `ask` of the same version put it there.
                            unsafe { $crate::Arg::take(word) }
                        };)*
                        $crate::wire::Give::give(of.$name($($arg),*), &mut reply);
                    } else)* {
                        $crate::missing("operation of a newer version");
                    }
                    reply
                }));
                let (word, bytes, failed) = match done {
                    Ok(reply) => (reply.word, reply.bytes, false),
                    Err(panic) => (0, $crate::panic_message(panic.as_ref()).into_bytes(), true),
                };
                if failed || !bytes.is_empty() {
                    // SAFETY: `sink` and `out` are of the caller, for this call.
                    unsafe { sink(out, bytes.as_ptr(), bytes.len(), failed) };
                }
                word
            }
            let data = Box::into_raw(Box::new(of)).cast();
            Box::leak(Box::new($crate::Table { version: $crate::VERSION, data, call }))
        }
    };
}
