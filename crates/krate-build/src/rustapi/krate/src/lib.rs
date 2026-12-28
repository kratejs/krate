//! What the Rust code of a project uses.
//!
//! API routes in `src/api/*.rs` (the feature `api`): the request, the
//! response, errors, cookies, shared state and cache revalidation.
//!
//! ```ignore
//! // src/api/users/[id].rs
//! use krate::prelude::*;
//!
//! pub async fn GET(req: Request) -> Result<Json<User>> {
//!     let id: u64 = req.param("id")?;
//!     let user = find(id).await?.ok_or(Error::not_found("no such user"))?;
//!     Ok(Json(user))
//! }
//! ```
//!
//! The host code of native apps, `.rs` files that the UI imports (the feature
//! `native`): signals, streams, who called, and the native API.
//!
//! ```ignore
//! // src/lib/tasks.rs
//! use krate::prelude::*;
//!
//! pub static COUNT: Signal<u32> = Signal::new(0);
//!
//! pub async fn add(title: String) -> Result<Task> {
//!     let task = save(title).await?;
//!     COUNT.update(|n| *n += 1);
//!     Ok(task)
//! }
//! ```

#![forbid(unsafe_code)]

mod error;
mod listen;
mod state;

#[cfg(feature = "api")]
mod cookie;
#[cfg(feature = "api")]
mod form;
#[cfg(feature = "native")]
mod native;
#[cfg(feature = "api")]
mod request;
#[cfg(feature = "api")]
mod response;
#[cfg(feature = "api")]
mod revalidate;
#[cfg(feature = "api")]
mod server;
#[cfg(feature = "native")]
#[allow(dead_code)]
mod transport;
#[cfg(feature = "api")]
mod values;
#[cfg(feature = "native")]
#[allow(dead_code, unused_imports)]
mod wire;

pub use error::{Error, Kind, Result};
pub use hyper::StatusCode;
pub use hyper::body::Bytes;
pub use serde;
pub use serde_json::{self, Value, json};
pub use state::{spawn, state};

#[cfg(feature = "api")]
pub use cookie::Cookie;
#[cfg(feature = "api")]
pub use form::{FormData, Part};
#[cfg(feature = "api")]
pub use hyper::Method;
#[cfg(feature = "api")]
pub use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
#[cfg(feature = "api")]
pub use request::{Body, Request};
#[cfg(feature = "api")]
pub use response::{Event, EventSender, IntoResponse, Json, Response, StreamSender};
#[cfg(feature = "api")]
pub use revalidate::{Revalidated, revalidate, revalidate_layout, revalidate_path, revalidate_tag};

#[cfg(feature = "native")]
pub use native::sdk;
#[cfg(feature = "native")]
pub use native::{Ctx, Sender, Signal, Stream, Watch, stream, try_stream};
#[cfg(feature = "native")]
pub use wire::Date;

/// `use krate::prelude::*;`
pub mod prelude {
    #[cfg(feature = "api")]
    pub use crate::{Cookie, Event, IntoResponse, Json, Request, Response, StatusCode};
    #[cfg(feature = "native")]
    pub use crate::{Ctx, Date, Signal, Stream, sdk, stream, try_stream};
    pub use crate::{Error, Result, json};
    pub use serde::{Deserialize, Serialize};
}

/// What the generated API host calls. Not for route files.
#[cfg(feature = "api")]
#[doc(hidden)]
pub mod __private {
    pub use crate::server::{Handler, Init, Route, async0, async1, serve, sync0, sync1};
    pub use crate::state::init;
}

/// What the generated program of an app calls. Not for host code.
#[cfg(feature = "native")]
#[doc(hidden)]
pub use native::host as __native;
