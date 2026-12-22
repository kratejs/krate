use hyper::body::Bytes;

use crate::{Error, Result};

/// One part of a form: a text field or an uploaded file.
#[derive(Clone, Debug)]
pub struct Part {
    pub name: String,
    /// The name the browser gave the file. Not a path to write to.
    pub file_name: Option<String>,
    pub content_type: Option<String>,
    pub data: Bytes,
}

impl Part {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.data).into_owned()
    }
}

/// A submitted form, urlencoded or multipart.
#[derive(Clone, Debug, Default)]
pub struct FormData {
    pub parts: Vec<Part>,
}

impl FormData {
    /// The first text field with this name.
    pub fn text(&self, name: &str) -> Option<String> {
        self.parts
            .iter()
            .find(|p| p.name == name && p.file_name.is_none())
            .map(Part::text)
    }

    /// The first file with this name. None for a file input left empty.
    pub fn file(&self, name: &str) -> Option<&Part> {
        self.parts.iter().find(|p| {
            p.name == name
                && p.file_name
                    .as_ref()
                    .is_some_and(|f| !f.is_empty() || !p.data.is_empty())
        })
    }

    pub(crate) fn text_pairs(self) -> Vec<(String, String)> {
        self.parts
            .into_iter()
            .filter(|p| p.file_name.is_none())
            .map(|p| (p.name.clone(), p.text()))
            .collect()
    }

    pub(crate) fn urlencoded(body: &[u8]) -> FormData {
        FormData {
            parts: crate::values::pairs(&String::from_utf8_lossy(body))
                .into_iter()
                .map(|(name, value)| Part {
                    name,
                    file_name: None,
                    content_type: None,
                    data: value.into(),
                })
                .collect(),
        }
    }

    pub(crate) fn multipart(body: &Bytes, boundary: &str) -> Result<FormData> {
        let bad = |what: &'static str| Error::bad_request(what);
        let open = format!("--{boundary}");
        let next = format!("\r\n--{boundary}");
        let mut at = find(body, open.as_bytes(), 0).ok_or_else(|| bad("the form has no parts"))?
            + open.len();
        let mut parts = Vec::new();
        loop {
            if body[at..].starts_with(b"--") {
                return Ok(FormData { parts });
            }
            let head_end = find(body, b"\r\n\r\n", at).ok_or_else(|| bad("the form is cut off"))?;
            let end = find(body, next.as_bytes(), head_end + 2)
                .ok_or_else(|| bad("the form is cut off"))?;
            let head = String::from_utf8_lossy(&body[at..head_end]).into_owned();
            let mut part = Part {
                name: String::new(),
                file_name: None,
                content_type: None,
                data: body.slice((head_end + 4).min(end)..end),
            };
            for line in head.split("\r\n") {
                let Some((name, value)) = line.split_once(':') else {
                    continue;
                };
                if name.eq_ignore_ascii_case("content-disposition") {
                    part.name = attribute(value, "name").unwrap_or_default();
                    part.file_name = attribute(value, "filename");
                } else if name.eq_ignore_ascii_case("content-type") {
                    part.content_type = Some(value.trim().to_owned());
                }
            }
            parts.push(part);
            at = end + next.len();
        }
    }
}

fn find(body: &[u8], what: &[u8], from: usize) -> Option<usize> {
    let first = *what.first()?;
    let mut at = from;
    while let Some(i) = body.get(at..)?.iter().position(|b| *b == first) {
        at += i;
        if body[at..].starts_with(what) {
            return Some(at);
        }
        at += 1;
    }
    None
}

/// `name="value"` of a header. Browsers write `"` and line ends in it as
/// `%22`, `%0D` and `%0A`.
pub(crate) fn attribute(header: &str, name: &str) -> Option<String> {
    let mut rest = header;
    while let Some(i) = rest.find(';') {
        rest = rest[i + 1..].trim_start();
        let Some((key, value)) = rest.split_once('=') else {
            continue;
        };
        let (value, after) = match value.strip_prefix('"') {
            Some(v) => v.split_once('"').unwrap_or((v, "")),
            None => value.split_at(value.find(';').unwrap_or(value.len())),
        };
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(
                value
                    .trim()
                    .replace("%22", "\"")
                    .replace("%0D", "\r")
                    .replace("%0A", "\n"),
            );
        }
        rest = after;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipart_parts_keep_their_bytes() {
        let body = Bytes::from_static(
            b"--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nhi; there\r\n--b\r\ncontent-disposition: form-data; name=\"f\"; filename=\"a;%22b.bin\"\r\nContent-Type: application/x\r\n\r\n\x00\r\n--\xff\r\n--b\r\nContent-Disposition: form-data; name=\"empty\"\r\n\r\n\r\n--b--\r\n",
        );
        let f = FormData::multipart(&body, "b").unwrap();
        assert_eq!(f.text("title").as_deref(), Some("hi; there"));
        assert_eq!(f.text("empty").as_deref(), Some(""));
        assert_eq!(f.text("f"), None);
        let file = f.file("f").unwrap();
        assert_eq!(&file.data[..], b"\x00\r\n--\xff");
        assert_eq!(file.file_name.as_deref(), Some("a;\"b.bin"));
        assert_eq!(file.content_type.as_deref(), Some("application/x"));
        assert!(FormData::multipart(&body.slice(..60), "b").is_err());
        assert!(FormData::multipart(&Bytes::new(), "b").is_err());
        assert_eq!(
            attribute("multipart/form-data; boundary=x-1", "boundary").as_deref(),
            Some("x-1")
        );
    }
}
