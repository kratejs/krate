//! What API routes in `src/api/*.rs` use: the request, the response,
//! errors, cookies, shared state and cache revalidation.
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

#![forbid(unsafe_code)]

mod cookie;
mod error;
mod form;
mod request;
mod response;
mod revalidate;
mod server;
mod state;
mod values;

pub use cookie::Cookie;
pub use error::{Error, Result};
pub use form::{FormData, Part};
pub use hyper::body::Bytes;
pub use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
pub use hyper::{Method, StatusCode};
pub use request::{Body, Request};
pub use response::{Event, EventSender, IntoResponse, Json, Response, StreamSender};
pub use revalidate::{Revalidated, revalidate, revalidate_layout, revalidate_path, revalidate_tag};
pub use serde;
pub use serde_json::{self, Value, json};
pub use state::{spawn, state};

/// `use krate::prelude::*;`
pub mod prelude {
    pub use crate::{
        Cookie, Error, Event, IntoResponse, Json, Request, Response, Result, StatusCode, json,
    };
    pub use serde::{Deserialize, Serialize};
}

/// What the generated host calls. Not for route files.
#[doc(hidden)]
pub mod __private {
    pub use crate::server::{Handler, Init, Route, async0, async1, serve, sync0, sync1};
    pub use crate::state::init;
}
