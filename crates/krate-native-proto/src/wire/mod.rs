//! The host call wire format of `packages/native/PROTOCOL.md`.
//!
//! A [`Frame`] is one JSON text plus the binary values it refers to. A
//! [`Payload`] is one value inside a frame: it shares the frame's memory, so
//! arguments and results that are only passed on are never decoded.

mod date;
mod de;
mod frame;
mod reader;
mod ser;
mod value;

pub use date::Date;
pub use de::from_value;
pub use frame::{Frame, FrameBuffer, MAX_BLOBS, MAX_FRAME};
pub use reader::{MAX_DEPTH, Reader};
pub use ser::write_string;
pub use value::Value;

use std::sync::Arc;

use bytes::Bytes;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// A malformed frame or a value that has no wire form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireError(pub String);

impl WireError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for WireError {}

/// One encoded value: its JSON text and the blobs that text refers to.
#[derive(Debug, Clone, Default)]
pub struct Payload {
    json: Bytes,
    blobs: Arc<[Bytes]>,
}

impl Payload {
    pub(crate) fn from_parts(json: Bytes, blobs: Arc<[Bytes]>) -> Self {
        Self { json, blobs }
    }

    /// A value whose JSON text refers to `blobs` by index. The caller
    /// guarantees that the text is one valid JSON value.
    pub fn new(json: impl Into<Bytes>, blobs: Vec<Bytes>) -> Self {
        Self {
            json: json.into(),
            blobs: blobs.into(),
        }
    }

    /// Encodes a serde value.
    pub fn encode<T: Serialize + ?Sized>(value: &T) -> Result<Self, WireError> {
        let (json, blobs) = ser::to_parts(value)?;
        Ok(Self {
            json: json.into(),
            blobs: blobs.into(),
        })
    }

    /// Encodes a dynamic value without copying its binary parts.
    pub fn from_value(value: &Value) -> Result<Self, WireError> {
        let (json, blobs) = ser::value_to_parts(value)?;
        Ok(Self {
            json: json.into(),
            blobs: blobs.into(),
        })
    }

    /// A value that is one binary blob.
    pub fn bytes(data: Bytes) -> Self {
        Self {
            json: Bytes::from_static(br#"{"$b":0}"#),
            blobs: Arc::from([data]),
        }
    }

    pub fn null() -> Self {
        Self {
            json: Bytes::from_static(b"null"),
            blobs: Arc::from([]),
        }
    }

    /// The empty argument list.
    pub fn no_args() -> Self {
        Self {
            json: Bytes::from_static(b"[]"),
            blobs: Arc::from([]),
        }
    }

    /// Plain JSON text with no blobs. The caller guarantees that it is one
    /// valid JSON value.
    pub fn from_json(json: impl Into<Bytes>) -> Self {
        Self {
            json: json.into(),
            blobs: Arc::from([]),
        }
    }

    /// The JSON text of the value.
    pub fn json(&self) -> &str {
        // Frames repair invalid UTF-8 when they are read.
        std::str::from_utf8(&self.json).unwrap_or("null")
    }

    pub fn blobs(&self) -> &[Bytes] {
        &self.blobs
    }

    pub fn is_null(&self) -> bool {
        self.json.as_ref() == b"null"
    }

    pub fn to_value(&self) -> Result<Value, WireError> {
        let mut reader = Reader::new(&self.json, &self.blobs);
        let value = reader.value()?;
        reader.finish()?;
        Ok(value)
    }

    pub fn decode<T: DeserializeOwned>(&self) -> Result<T, WireError> {
        from_value(self.to_value()?)
    }

    /// The value as a frame of its own.
    pub fn into_frame(self) -> Frame {
        Frame::from_parts(self.json, self.blobs)
    }
}
