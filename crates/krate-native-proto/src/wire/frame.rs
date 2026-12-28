use std::fmt::Write as _;
use std::sync::Arc;

use bytes::{BufMut, Bytes, BytesMut};

use super::{Payload, Reader, WireError, write_string};

/// Most blobs one frame can carry (the count is a u16).
pub const MAX_BLOBS: usize = u16::MAX as usize;
/// Largest frame a reader accepts.
pub const MAX_FRAME: usize = 256 << 20;

/// Blobs up to this size are copied into the chunk before them.
const INLINE_BLOB: usize = 16 << 10;

/// One frame: a JSON text and its blobs.
#[derive(Debug, Clone)]
pub struct Frame {
    json: Bytes,
    blobs: Arc<[Bytes]>,
}

impl Frame {
    pub(crate) fn from_parts(json: Bytes, blobs: Arc<[Bytes]>) -> Self {
        Self { json, blobs }
    }

    /// A frame whose value has no blobs.
    pub fn from_json(json: impl Into<Bytes>) -> Self {
        Self::from_parts(json.into(), Arc::from([]))
    }

    /// `{"id":<id>,"<key>":<value>}`.
    pub fn with_id(id: i64, key: &str, value: &Payload) -> Self {
        let mut json = String::with_capacity(value.json.len() + key.len() + 24);
        let _ = write!(json, "{{\"id\":{id},\"{key}\":");
        Self::close(json, value)
    }

    /// `{"<key>":<value>}`. The key must not be a reserved tag.
    pub fn with_key(key: &str, value: &Payload) -> Self {
        let mut json = String::with_capacity(value.json.len() + key.len() + 8);
        let _ = write!(json, "{{\"{key}\":");
        Self::close(json, value)
    }

    /// `{"sig":"<name>","<key>":<value>}`.
    pub fn for_signal(name: &str, key: &str, value: &Payload) -> Self {
        let mut json = String::from("{\"sig\":");
        write_string(&mut json, name);
        let _ = write!(json, ",\"{key}\":");
        Self::close(json, value)
    }

    fn close(mut json: String, value: &Payload) -> Self {
        json.push_str(value.json());
        json.push('}');
        Self::from_parts(json.into(), value.blobs.clone())
    }

    pub fn json(&self) -> &str {
        std::str::from_utf8(&self.json).unwrap_or("null")
    }

    pub fn blobs(&self) -> &[Bytes] {
        &self.blobs
    }

    /// The whole frame as one value.
    pub fn payload(&self) -> Payload {
        Payload::from_parts(self.json.clone(), self.blobs.clone())
    }

    /// The members of the frame's object, undecoded.
    pub fn members(&self) -> Result<Vec<(String, Payload)>, WireError> {
        let mut out = Vec::new();
        let mut reader = self.reader();
        reader.object(|r, key| {
            let range = r.skip()?;
            out.push((key.to_owned(), self.part(range)));
            Ok(())
        })?;
        reader.finish()?;
        Ok(out)
    }

    pub fn reader(&self) -> Reader<'_> {
        Reader::new(&self.json, &self.blobs)
    }

    /// The value at `range`, as returned by [`Reader::skip`].
    pub fn part(&self, range: std::ops::Range<usize>) -> Payload {
        Payload::from_parts(self.json.slice(range), self.blobs.clone())
    }

    /// Reads a frame that fills `data` exactly.
    pub fn parse(data: Bytes) -> Result<Self, WireError> {
        let mut buffer = FrameBuffer::default();
        buffer.push(data);
        match buffer.next()? {
            Some(frame) if buffer.is_empty() => Ok(frame),
            Some(_) => Err(WireError::new(
                "wire: decode at byte 0: trailing bytes after last blob",
            )),
            None => Err(WireError::new(
                "wire: read frame: the frame ends before its last byte",
            )),
        }
    }

    /// The encoded frame in one piece.
    pub fn encode(&self) -> Bytes {
        let mut chunks = self.chunks();
        if chunks.len() == 1 {
            return chunks.remove(0);
        }
        let mut out = BytesMut::with_capacity(chunks.iter().map(Bytes::len).sum());
        for c in chunks {
            out.put(c);
        }
        out.freeze()
    }

    /// The encoded frame in pieces, so that large blobs are not copied.
    pub fn chunks(&self) -> Vec<Bytes> {
        let len = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let mut out = Vec::new();
        let mut head = BytesMut::with_capacity(self.json.len() + 6);
        head.put_u32(len(self.json.len()));
        head.put_slice(&self.json);
        head.put_u16(u16::try_from(self.blobs.len()).unwrap_or(u16::MAX));
        for blob in self.blobs.iter() {
            head.put_u32(len(blob.len()));
            if blob.len() <= INLINE_BLOB {
                head.put_slice(blob);
            } else {
                out.push(head.split().freeze());
                out.push(blob.clone());
            }
        }
        if !head.is_empty() {
            out.push(head.freeze());
        }
        out
    }
}

/// Cuts a byte stream into frames.
#[derive(Debug, Default)]
pub struct FrameBuffer {
    data: BytesMut,
    /// Total size of the frame being read, as far as it is known.
    need: usize,
    limit: Option<usize>,
}

impl FrameBuffer {
    pub fn with_limit(limit: usize) -> Self {
        Self {
            limit: Some(limit),
            ..Self::default()
        }
    }

    pub fn push(&mut self, chunk: Bytes) {
        if self.data.is_empty() {
            // Take over the chunk's memory when nothing else holds it.
            self.data = BytesMut::from(chunk);
        } else {
            self.data.extend_from_slice(&chunk);
        }
    }

    /// Reports whether the stream stands between two frames.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Takes the next complete frame, or `None` when more bytes are needed.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Frame>, WireError> {
        if self.data.len() < self.need.max(6) {
            // A length over the limit is refused before its bytes arrive.
            if let Some(json) = self.u32_at(0) {
                self.check(json + 6)?;
            }
            return Ok(None);
        }
        let Some(json_len) = self.u32_at(0) else {
            return Ok(None);
        };
        let mut end = 4 + json_len + 2;
        self.check(end)?;
        if !self.has(end) {
            return Ok(None);
        }
        let count = usize::from(u16::from_be_bytes([self.data[end - 2], self.data[end - 1]]));
        let mut spans = Vec::with_capacity(count);
        for _ in 0..count {
            if !self.has(end + 4) {
                return Ok(None);
            }
            let len = self.u32_at(end).unwrap_or(0);
            let start = end + 4;
            end = start + len;
            self.check(end)?;
            spans.push(start..end);
        }
        if !self.has(end) {
            return Ok(None);
        }
        self.need = 0;
        let raw = self.data.split_to(end).freeze();
        let mut json = raw.slice(4..4 + json_len);
        if std::str::from_utf8(&json).is_err() {
            json = String::from_utf8_lossy(&json).into_owned().into();
        }
        let blobs = spans.into_iter().map(|s| raw.slice(s)).collect();
        Ok(Some(Frame::from_parts(json, blobs)))
    }

    fn u32_at(&self, at: usize) -> Option<usize> {
        let b = self.data.get(at..at + 4)?;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }

    fn has(&mut self, end: usize) -> bool {
        if self.data.len() < end {
            self.need = end;
            return false;
        }
        true
    }

    fn check(&self, size: usize) -> Result<(), WireError> {
        let limit = self.limit.unwrap_or(MAX_FRAME);
        if size > limit {
            return Err(WireError::new(format!(
                "wire: decode at byte 0: frame of {size} bytes exceeds limit {limit}"
            )));
        }
        Ok(())
    }
}
