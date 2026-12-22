//! The coded error that crosses the host boundary.

use std::borrow::Cow;
use std::fmt;

use serde_json::Value as Json;

/// An error the UI sees as `{code, message, data}`.
#[derive(Debug, Clone, PartialEq)]
pub struct HostError {
    pub code: Cow<'static, str>,
    pub message: String,
    pub data: Option<Json>,
}

pub type HostResult<T> = Result<T, HostError>;

impl HostError {
    pub fn new(code: impl Into<Cow<'static, str>>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Json) -> Self {
        self.data = Some(data);
        self
    }

    pub fn internal(message: impl fmt::Display) -> Self {
        Self::new("internal", message.to_string())
    }

    pub fn bad_args(message: impl Into<String>) -> Self {
        Self::new("bad_args", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("not_found", message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new("unsupported", message)
    }

    pub fn canceled() -> Self {
        Self::new("canceled", "context canceled")
    }

    /// The error of a call whose permission is not granted.
    pub fn denied(permission: &str) -> Self {
        Self::new(
            "permission_denied",
            format!("permission {permission:?} is not granted in app.json"),
        )
        .with_data(serde_json::json!({ "permission": permission }))
    }

    pub fn is_unsupported(&self) -> bool {
        self.code == "unsupported"
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.message.is_empty() {
            f.write_str(&self.code)
        } else {
            write!(f, "{}: {}", self.code, self.message)
        }
    }
}

impl std::error::Error for HostError {}

impl From<std::io::Error> for HostError {
    fn from(e: std::io::Error) -> Self {
        Self::internal(e)
    }
}
