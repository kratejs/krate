use std::fmt::Display;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Mutex;

use hyper::body::{Body as _, Bytes, Incoming};
use hyper::header::{CONTENT_TYPE, HOST, HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, Uri};
use serde::de::DeserializeOwned;

use crate::{Error, FormData, Result};

/// A request to an API route.
///
/// The body is read once, by one of `json`, `form`, `form_data`, `text`,
/// `bytes` or `body`. When the client leaves or the route's time is up, the
/// handler stops at its next `.await`; see [`spawn`](crate::spawn) for work
/// that must finish.
pub struct Request {
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    params: Vec<(String, String)>,
    body: Mutex<Option<Body>>,
}

impl Request {
    /// A request made by hand, for tests of a handler.
    pub fn new(method: &str, path_and_query: &str) -> Request {
        Request {
            method: method.parse().expect("an HTTP method"),
            uri: path_and_query.parse().expect("a path and query"),
            headers: HeaderMap::new(),
            params: Vec::new(),
            body: Mutex::new(Some(Body(Inner::Full(Bytes::new())))),
        }
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Request {
        self.headers.append(
            HeaderName::from_str(name).expect("a header name"),
            HeaderValue::from_str(value).expect("a header value"),
        );
        self
    }

    pub fn with_param(mut self, name: &str, value: &str) -> Request {
        self.params.push((name.into(), value.into()));
        self
    }

    pub fn with_body(self, body: impl Into<Bytes>) -> Request {
        *self.body.lock().expect("body") = Some(Body(Inner::Full(body.into())));
        self
    }

    pub(crate) fn from_parts(
        parts: hyper::http::request::Parts,
        params: Vec<(String, String)>,
        body: Incoming,
    ) -> Request {
        Request {
            method: parts.method,
            uri: parts.uri,
            headers: parts.headers,
            params,
            body: Mutex::new(Some(Body(Inner::Incoming(body)))),
        }
    }

    /// Compares with text too: `req.method() == "GET"`.
    pub fn method(&self) -> &Method {
        &self.method
    }

    /// The whole URL, as the client sees it, without the base path.
    pub fn url(&self) -> String {
        let https = self
            .header("x-forwarded-proto")
            .and_then(|v| v.split(',').next())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("https"));
        format!(
            "{}://{}{}",
            if https { "https" } else { "http" },
            self.headers
                .get(HOST)
                .and_then(|h| h.to_str().ok())
                .unwrap_or("localhost"),
            self.uri
        )
    }

    /// The path, percent-encoded, below the site's base path.
    pub fn path(&self) -> &str {
        self.uri.path()
    }

    /// The query string without its `?`.
    pub fn query_string(&self) -> &str {
        self.uri.query().unwrap_or("")
    }

    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// A header's value. None when it is missing or not text.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    /// The value of a request cookie.
    pub fn cookie(&self, name: &str) -> Option<String> {
        crate::cookie::find(&self.headers, name)
    }

    /// The value of `[name]` in the route's file name. A value that does not
    /// parse is a 400. `[...name]` is the rest of the path (`a/b`), and
    /// `[[...name]]` is empty when there is none.
    pub fn param<T: FromStr<Err: Display>>(&self, name: &str) -> Result<T> {
        let (_, value) = self.params.iter().find(|(n, _)| n == name).ok_or_else(|| {
            Error::internal(format!(
                "this route has no parameter {name:?}: the file name has {}",
                match self.params.as_slice() {
                    [] => "none".to_owned(),
                    all => all
                        .iter()
                        .map(|(n, _)| format!("[{n}]"))
                        .collect::<Vec<_>>()
                        .join(", "),
                }
            ))
        })?;
        value
            .parse()
            .map_err(|e| Error::bad_request(format!("invalid {name}: {e}")))
    }

    /// The first value of a query parameter. One that does not parse is a
    /// 400.
    pub fn query<T: FromStr<Err: Display>>(&self, name: &str) -> Result<Option<T>> {
        crate::values::pairs(self.query_string())
            .into_iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| {
                v.parse()
                    .map_err(|e| Error::bad_request(format!("invalid {name}: {e}")))
            })
            .transpose()
    }

    /// The query string as a struct: `Option` fields may be missing, `Vec`
    /// fields take repeated names. Anything else that does not fit is a 400.
    pub fn query_as<T: DeserializeOwned>(&self) -> Result<T> {
        crate::values::from_pairs(crate::values::pairs(self.query_string()))
            .map_err(|e| Error::bad_request(format!("invalid query: {e}")))
    }

    /// The body, to read in chunks. An error when it was read already.
    pub fn body(&self) -> Result<Body> {
        self.body
            .lock()
            .expect("body")
            .take()
            .ok_or_else(|| Error::internal("the request body was already read"))
    }

    pub async fn bytes(&self) -> Result<Bytes> {
        self.body()?.bytes().await
    }

    pub async fn text(&self) -> Result<String> {
        String::from_utf8(self.bytes().await?.into())
            .map_err(|_| Error::bad_request("the body is not UTF-8 text"))
    }

    /// The body read as JSON. A body that does not fit `T` is a 400.
    pub async fn json<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.bytes().await?)
            .map_err(|e| Error::bad_request(format!("invalid JSON: {e}")))
    }

    /// The text fields of a form as a struct, like [`query_as`](Self::query_as).
    pub async fn form<T: DeserializeOwned>(&self) -> Result<T> {
        crate::values::from_pairs(self.form_data().await?.text_pairs())
            .map_err(|e| Error::bad_request(format!("invalid form: {e}")))
    }

    /// The fields and files of a form, held in memory.
    pub async fn form_data(&self) -> Result<FormData> {
        let kind = self
            .headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let essence = kind.split(';').next().unwrap_or("").trim();
        if essence.eq_ignore_ascii_case("multipart/form-data") {
            let boundary = crate::form::attribute(&kind, "boundary")
                .ok_or_else(|| Error::bad_request("the form has no boundary"))?;
            FormData::multipart(&self.bytes().await?, &boundary)
        } else if essence.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
            Ok(FormData::urlencoded(&self.bytes().await?))
        } else {
            Err(Error::new(415, "expected a form"))
        }
    }
}

/// A request body as it arrives.
///
/// ```ignore
/// let mut body = req.body()?;
/// while let Some(chunk) = body.chunk().await? {
///     file.write_all(&chunk).await?;
/// }
/// ```
pub struct Body(Inner);

enum Inner {
    Full(Bytes),
    Incoming(Incoming),
}

impl Body {
    /// The next chunk; None at the end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>> {
        match &mut self.0 {
            Inner::Full(b) => Ok(Some(std::mem::take(b)).filter(|b| !b.is_empty())),
            Inner::Incoming(body) => loop {
                let frame = std::future::poll_fn(|cx| Pin::new(&mut *body).poll_frame(cx)).await;
                match frame {
                    None => return Ok(None),
                    Some(Ok(f)) => {
                        if let Ok(data) = f.into_data()
                            && !data.is_empty()
                        {
                            return Ok(Some(data));
                        }
                    }
                    Some(Err(e)) => {
                        return Err(Error::bad_request(format!("the body was cut off: {e}")));
                    }
                }
            },
        }
    }

    async fn bytes(mut self) -> Result<Bytes> {
        let Some(first) = self.chunk().await? else {
            return Ok(Bytes::new());
        };
        let Some(second) = self.chunk().await? else {
            return Ok(first);
        };
        let mut all = Vec::with_capacity(first.len() + second.len());
        all.extend_from_slice(&first);
        all.extend_from_slice(&second);
        while let Some(chunk) = self.chunk().await? {
            all.extend_from_slice(&chunk);
        }
        Ok(all.into())
    }
}
