//! Host code of native apps: what the page calls runs in this program.

mod ctx;
mod guard;
mod reply;
pub mod sdk;
mod serve;
mod signal;
mod stream;

pub use ctx::Ctx;
pub use futures_core::Stream;
pub use signal::{Signal, Watch};
pub use stream::{Sender, stream, try_stream};

/// What the generated program uses.
#[doc(hidden)]
pub mod host {
    pub use super::ctx::Args;
    pub use super::reply::{
        OpenFallible, OpenPlain, OpenShown, Reply, ReplyFallible, ReplyPlain, ReplyShown,
    };
    pub use super::serve::{Export, Exports, Init, Values, blocking, serve, values};
    pub use crate::state::init;

    /// The answer of a function: a value, or a `Result` with any error that
    /// can be shown. The number of `&` chooses the first that fits.
    #[macro_export]
    #[doc(hidden)]
    macro_rules! __reply {
        ($value:expr) => {{
            #[allow(unused_imports)]
            use $crate::__native::{ReplyFallible as _, ReplyPlain as _, ReplyShown as _};
            (&&&$crate::__native::Reply::new($value)).reply()
        }};
    }

    /// The stream of a function, which may be in a `Result`.
    #[macro_export]
    #[doc(hidden)]
    macro_rules! __open {
        ($value:expr) => {{
            #[allow(unused_imports)]
            use $crate::__native::{OpenFallible as _, OpenPlain as _, OpenShown as _};
            (&&&$crate::__native::Reply::new($value)).open()
        }};
    }
}
