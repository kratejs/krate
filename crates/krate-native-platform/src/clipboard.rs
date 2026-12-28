//! The formats of the clipboard, by their MIME names on every system.

use std::path::{Path, PathBuf};

use bytes::Bytes;

/// UTF-8 text.
pub const TEXT: &str = "text/plain";
/// A fragment of HTML in UTF-8.
pub const HTML: &str = "text/html";
pub const RTF: &str = "text/rtf";
pub const PNG: &str = "image/png";
/// Files, as a list of `file:` URIs; see [`uri_list`].
pub const FILES: &str = "text/uri-list";

/// One format on the clipboard. Any other name is one of the system's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub format: String,
    pub data: Bytes,
}

impl Entry {
    pub fn new(format: impl Into<String>, data: impl Into<Bytes>) -> Self {
        Self {
            format: format.into(),
            data: data.into(),
        }
    }
}

/// Text another program left, which may be UTF-16 or end in NUL.
pub fn decode_text(b: &[u8]) -> String {
    let utf16 = |b: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = b.chunks_exact(2).map(|c| unit([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    };
    let text = match b {
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [first, 0, _, 0, ..] if *first != 0 && b.len() % 2 == 0 => utf16(b, u16::from_le_bytes),
        _ => String::from_utf8_lossy(b).into_owned(),
    };
    text.trim_end_matches('\0').to_owned()
}

fn is_plain(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-._~/$&+,:;=@!'()*".contains(&b)
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> (&'static str, Vec<u8>) {
    use std::os::unix::ffi::OsStrExt;
    ("", path.as_os_str().as_bytes().to_vec())
}

/// `C:\a` is `/C:/a` in a URI, and `\\server\share` has a host.
#[cfg(not(unix))]
fn path_bytes(path: &Path) -> (&'static str, Vec<u8>) {
    let text = path.to_string_lossy().replace('\\', "/");
    match text.strip_prefix("//") {
        Some(rest) => ("", rest.as_bytes().to_vec()),
        None => ("/", text.into_bytes()),
    }
}

/// The `file:` URI of an absolute path.
pub fn file_uri(path: &Path) -> String {
    let (lead, bytes) = path_bytes(path);
    let mut out = format!("file://{lead}");
    for b in bytes {
        if is_plain(b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn uri_list(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| file_uri(p) + "\r\n").collect()
}

/// The local file a URI names. Another scheme or another host has none.
fn local_path(uri: &str) -> Option<PathBuf> {
    let (scheme, rest) = uri.trim().split_once("://")?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let slash = rest.find('/')?;
    let (host, path) = rest.split_at(slash);
    if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) {
        return None;
    }
    let path = path.split(['?', '#']).next()?;
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.bytes();
    while let Some(b) = rest.next() {
        if b != b'%' {
            bytes.push(b);
            continue;
        }
        let mut digit = || char::from(rest.next()?).to_digit(16);
        let (hi, lo) = (digit()?, digit()?);
        bytes.push(u8::try_from(hi * 16 + lo).ok()?);
    }
    if bytes.contains(&0) {
        return None;
    }
    let mut out = PathBuf::new();
    for part in from_bytes(bytes)?.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    Some(out)
}

/// A file name is bytes on Unix, not text.
#[cfg(unix)]
fn from_bytes(bytes: Vec<u8>) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    Some(std::ffi::OsString::from_vec(bytes).into())
}

#[cfg(not(unix))]
fn from_bytes(bytes: Vec<u8>) -> Option<PathBuf> {
    let text = String::from_utf8(bytes).ok()?;
    Some(text.trim_start_matches('/').into())
}

/// The local files of a `text/uri-list`, each once.
pub fn local_paths(list: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let lines = list.lines().filter(|l| !l.starts_with('#'));
    for path in lines.filter_map(local_path) {
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn only_local_files_have_a_path() {
        let got = local_paths(
            "# a comment\r\nfile:///tmp/a%20b.txt\r\nFILE://localhost/tmp/caf%C3%A9/../x\r\n\
             file:///tmp/a%20b.txt\r\nfile://server/share/x\r\nhttps://example.com/x\r\n\
             file:///bad%zz\r\nfile:///nul%00\r\n/no/scheme\r\n",
        );
        assert_eq!(got, [PathBuf::from("/tmp/a b.txt"), "/tmp/x".into()]);
    }

    #[test]
    fn a_path_survives_the_list() {
        let paths: Vec<PathBuf> = if cfg!(windows) {
            vec![r"C:\a b\100% #1 caf\u{e9}.txt".into()]
        } else {
            vec!["/a b/100% #1 caf\u{e9}?.txt".into(), "/x".into()]
        };
        let list = uri_list(&paths);
        assert!(!list.contains([' ', '#']), "{list}");
        assert_eq!(local_paths(&list), paths);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_name_need_not_be_text() {
        use std::os::unix::ffi::OsStrExt;
        let odd = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/\xff"));
        assert_eq!(file_uri(odd), "file:///tmp/%FF");
        assert_eq!(local_paths("file:///tmp/%ff"), [odd]);
    }

    #[test]
    fn text_of_other_programs_is_decoded() {
        for (bytes, want) in [
            (&b"plain\0"[..], "plain"),
            (b"\xef\xbb\xbfbom", "bom"),
            (b"\xff\xfeh\0i\0\0\0", "hi"),
            (b"\xfe\xff\0h\0i", "hi"),
            (b"h\0i\0", "hi"),
            (b"", ""),
        ] {
            assert_eq!(decode_text(bytes), want, "{bytes:?}");
        }
    }
}
