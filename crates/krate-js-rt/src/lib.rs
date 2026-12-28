//! Trial: what page scripts compiled to Rust run on.
//!
//! Values are `Copy` references into a heap that is marked and swept between
//! tasks (`heap`). Objects have shapes and compiled property accesses have
//! inline caches (`object`). Async functions and generators are Rust futures
//! whose variables live in the heap (`co`).

pub mod alloc;
pub mod bigint;
pub mod buffer;
pub mod builtins;
pub mod co;
mod date;
mod iterator;
pub mod matcher;
mod newer;
mod array_api;
mod proxy;
mod object_api;
pub mod direct;
#[cfg(feature = "doc")]
pub mod doc_host;
#[cfg(feature = "dom")]
pub mod dom;
pub mod grown;
pub mod heap;
pub mod items;
pub mod json;
mod loops;
pub mod object;
pub mod ops;
#[cfg(feature = "dom")]
pub mod page;
pub mod promise;
mod promise_api;
mod regexp_api;
mod replace;
pub mod regs;
pub mod rt;
pub mod runs;
pub mod slot;
pub mod slots;
mod table;
pub mod text;
pub mod value;
pub mod weak;
#[cfg(feature = "web-parts")]
pub mod web_parts;
/// The scripts of `tests/pages`, for tests here and of the renderer.
#[cfg(feature = "web-parts")]
pub mod fixtures {
    use crate::rt::ModInfo;
    include!(concat!(env!("OUT_DIR"), "/fixtures.rs"));
}

/// For the harness of the editing comparison.
#[cfg(feature = "web-parts")]
pub mod editing_scripts {
    use crate::rt::ModInfo;
    include!(concat!(env!("OUT_DIR"), "/editing.rs"));
}

// Generated code names the crate it is built against.
#[cfg(feature = "web-parts")]
extern crate self as krate_js_rt;

/// The border to the renderer.
#[cfg(feature = "dom")]
pub use krate_logic_abi as abi;

pub use heap::Vm;
pub use rt::{Ctx, Cx};
pub use value::{Atom, R, Thrown, V};

/// What generated code imports.
pub mod gen_prelude {
    pub use crate::json::json_parse;
    pub use crate::ops::{as_b, as_n, cases, is_num, is_text, is_type, whole};
    pub use crate::co::{Co, Fut, fut};
    pub use crate::object::{Ic, IterState, Obj};
    pub use crate::regs::{In, Out, out};
    pub use crate::rt::{Cx, FnInfo, FnKind, Lit, ModInfo, Module, NameList, arg, cell, rest};
    pub use crate::runs::{LAST, RESULT, Run, Step, VALUE};
    pub use crate::slot::{Slot, to_slot};
    pub use crate::value::{R, Thrown, V};

    /// What a block that catches ends with.
    #[derive(Clone, Copy)]
    pub enum Flow<'g> {
        Next,
        Throw,
        Return(V<'g>),
        /// Leaves for the numbered target of the function.
        Jump(u32),
    }

    /// `?` inside a `try` block.
    #[macro_export]
    macro_rules! t {
        ($l:lifetime, $e:expr) => {
            match $e {
                Ok(v) => v,
                Err(_) => {
                    std::hint::cold_path();
                    break $l $crate::gen_prelude::Flow::Throw
                }
            }
        };
    }
    pub use crate::t;

    /// `?`, for what seldom fails.
    #[macro_export]
    macro_rules! e {
        ($e:expr) => {
            match $e {
                Ok(v) => v,
                Err(e) => {
                    std::hint::cold_path();
                    return Err(e);
                }
            }
        };
    }
    pub use crate::e;
}
