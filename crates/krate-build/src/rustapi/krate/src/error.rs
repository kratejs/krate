use std::borrow::Cow;
use std::fmt;

use hyper::StatusCode;

type Source = Box<dyn std::error::Error + Send + Sync>;

/// The result of a handler or a host function. The error type is [`Error`] unless another is named.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// An error for whoever called.
///
/// An API route answers it as `{"error": "<message>"}` with its HTTP status.
/// `?` turns any other error into a 500: its text goes to the server's log,
/// and to the client only in `krate dev`.
///
/// In the page of an app the promise is rejected with its code, its message
/// and its data. `?` turns any other error into one with the code `internal`.
pub struct Error {
    status: StatusCode,
    code: Cow<'static, str>,
    message: Cow<'static, str>,
    data: Option<Box<serde_json::Value>>,
    source: Option<Source>,
}

/// What an [`Error`] is: an HTTP status such as `404`, or a code such as
/// `"not_found"`. Each has the other one that goes with it; a code of your own
/// has the status 500.
pub struct Kind {
    status: StatusCode,
    code: Cow<'static, str>,
}

const CODES: [(StatusCode, &str); 8] = [
    (StatusCode::BAD_REQUEST, "bad_request"),
    (StatusCode::UNAUTHORIZED, "unauthorized"),
    (StatusCode::FORBIDDEN, "forbidden"),
    (StatusCode::NOT_FOUND, "not_found"),
    (StatusCode::CONFLICT, "conflict"),
    (StatusCode::TOO_MANY_REQUESTS, "too_many_requests"),
    (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
];

impl From<u16> for Kind {
    fn from(status: u16) -> Kind {
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let known = CODES.iter().find(|(s, _)| *s == status);
        let code = known.map_or_else(
            || format!("http_{}", status.as_u16()).into(),
            |(_, code)| Cow::Borrowed(*code),
        );
        Kind { status, code }
    }
}

impl From<Cow<'static, str>> for Kind {
    fn from(code: Cow<'static, str>) -> Kind {
        let known = CODES.iter().find(|(_, c)| *c == code);
        let status = known.map_or(StatusCode::INTERNAL_SERVER_ERROR, |(s, _)| *s);
        Kind { status, code }
    }
}

impl From<&'static str> for Kind {
    fn from(code: &'static str) -> Kind {
        Cow::Borrowed(code).into()
    }
}

impl From<String> for Kind {
    fn from(code: String) -> Kind {
        Cow::<'static, str>::Owned(code).into()
    }
}

impl Error {
    /// An error the client sees, with its message: `Error::new(429, "slow
    /// down")` or `Error::new("quota", "the disk is full")`.
    pub fn new(kind: impl Into<Kind>, message: impl Into<Cow<'static, str>>) -> Error {
        let Kind { status, code } = kind.into();
        Error {
            status,
            code,
            message: message.into(),
            data: None,
            source: None,
        }
    }

    /// Adds data for the page of an app, as `error.data`. API routes do not
    /// send it.
    pub fn with_data(mut self, data: impl serde::Serialize) -> Error {
        self.data = serde_json::to_value(data).ok().map(Box::new);
        self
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
            source: Some(source.into()),
            ..Error::new(500, "Internal Server Error")
        }
    }

    pub fn status(&self) -> StatusCode {
        self.status
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn data(&self) -> Option<&serde_json::Value> {
        self.data.as_deref()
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
    #[cfg(feature = "api")]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_and_codes_go_together() {
        let of = |e: Error| (e.status().as_u16(), e.code().to_owned());
        assert_eq!(of(Error::new(404, "")), (404, "not_found".into()));
        assert_eq!(of(Error::new("not_found", "")), (404, "not_found".into()));
        assert_eq!(of(Error::new(418, "")), (418, "http_418".into()));
        assert_eq!(
            of(Error::new("quota".to_owned(), "")),
            (500, "quota".into())
        );
        assert_eq!(
            of(std::io::Error::other("x").into()),
            (500, "internal".into())
        );
        let e = Error::new("quota", "full").with_data([1, 2]);
        assert_eq!(e.data(), Some(&serde_json::json!([1, 2])));
        assert_eq!(e.to_string(), "full");
    }
}
