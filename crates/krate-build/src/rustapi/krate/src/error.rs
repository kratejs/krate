use std::borrow::Cow;
use std::fmt;

use hyper::StatusCode;

type Source = Box<dyn std::error::Error + Send + Sync>;

/// A handler's result. The error type is [`Error`] unless another is named.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// An error with an HTTP status, answered as `{"error": "<message>"}`.
///
/// `?` turns any other error into a 500: its text goes to the server's log,
/// and to the client only in `krate dev`.
pub struct Error {
    status: StatusCode,
    message: Cow<'static, str>,
    source: Option<Source>,
}

impl Error {
    /// An error the client sees, with its message.
    pub fn new(status: u16, message: impl Into<Cow<'static, str>>) -> Error {
        Error {
            status: StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            message: message.into(),
            source: None,
        }
    }

    pub fn bad_request(message: impl Into<Cow<'static, str>>) -> Error {
        Error::new(400, message)
    }

    pub fn unauthorized(message: impl Into<Cow<'static, str>>) -> Error {
        Error::new(401, message)
    }

    pub fn forbidden(message: impl Into<Cow<'static, str>>) -> Error {
        Error::new(403, message)
    }

    pub fn not_found(message: impl Into<Cow<'static, str>>) -> Error {
        Error::new(404, message)
    }

    pub fn conflict(message: impl Into<Cow<'static, str>>) -> Error {
        Error::new(409, message)
    }

    /// A 500 that is logged and not shown to the client. For errors `?`
    /// does not take, such as `anyhow::Error` and plain messages.
    pub fn internal(source: impl Into<Source>) -> Error {
        Error {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: Cow::Borrowed("Internal Server Error"),
            source: Some(source.into()),
        }
    }

    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// What the client is told.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The error and its causes, for the log. None when the client is told
    /// everything.
    pub(crate) fn detail(&self) -> Option<String> {
        let source = self.source.as_deref()?;
        let mut out = source.to_string();
        let mut next = source.source();
        while let Some(e) = next {
            let text = e.to_string();
            if !out.ends_with(&text) {
                out.push_str(": ");
                out.push_str(&text);
            }
            next = e.source();
        }
        Some(out)
    }

    /// The error behind any error a handler returns.
    pub(crate) fn from_source(e: Source) -> Error {
        match e.downcast::<AsStdError>() {
            Ok(e) => e.0,
            Err(e) => Error::internal(e),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.detail() {
            Some(d) => f.write_str(&d),
            None => f.write_str(&self.message),
        }
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {self}", self.status.as_u16())
    }
}

impl<E: std::error::Error + Send + Sync + 'static> From<E> for Error {
    fn from(e: E) -> Error {
        Error::internal(e)
    }
}

/// `Error` cannot be a `std::error::Error` itself (`From` above would then
/// overlap with the standard one); this carries it where one is asked for.
struct AsStdError(Error);

impl fmt::Debug for AsStdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl fmt::Display for AsStdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl std::error::Error for AsStdError {}

impl From<Error> for Source {
    fn from(e: Error) -> Source {
        Box::new(AsStdError(e))
    }
}
