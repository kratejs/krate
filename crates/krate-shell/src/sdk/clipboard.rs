//! The clipboard. Reading has a permission of its own.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bytes::Bytes;
use krate_native_platform::clipboard::{
    Entry, FILES, HTML, PNG, RTF, TEXT, decode_text, local_paths, uri_list,
};
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::Payload;
use serde::Deserialize;

use super::desk::Desk;
use super::{Args, encode, func};
use crate::registry::Registration;

const MAX_IMAGE: usize = 32 << 20;
/// Windows also gets an uncompressed copy of an image.
const MAX_PIXELS: u64 = 50 << 20;
const MAX_FILES: usize = 4096;
const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

fn bad(message: impl std::fmt::Display) -> HostError {
    HostError::bad_args(format!("clipboard: {message}"))
}

/// Checks the head of a PNG file; the system reads the rest.
fn check_png(b: &[u8]) -> HostResult<()> {
    if b.len() > MAX_IMAGE {
        return Err(bad(format_args!(
            "the image is larger than {MAX_IMAGE} bytes"
        )));
    }
    let number = |at: usize| {
        let bytes = b.get(at..at + 4)?;
        Some(u64::from(u32::from_be_bytes(bytes.try_into().ok()?)))
    };
    let head = b.starts_with(SIGNATURE) && b.get(12..16) == Some(b"IHDR");
    let (Some(width), Some(height), true) = (number(16), number(20), head) else {
        return Err(bad("the image is not a valid PNG"));
    };
    if width == 0 || height == 0 || width.saturating_mul(height) > MAX_PIXELS {
        return Err(bad(format_args!(
            "the image is {width}x{height}, over the {MAX_PIXELS} pixel limit"
        )));
    }
    Ok(())
}

fn check_files(paths: &[PathBuf]) -> HostResult<()> {
    if paths.len() > MAX_FILES {
        return Err(bad(format_args!("more than {MAX_FILES} files")));
    }
    for p in paths {
        if p.as_os_str().is_empty() || p.to_string_lossy().contains('\0') {
            return Err(bad("empty or invalid file path"));
        }
        if !p.is_absolute() {
            return Err(bad(format_args!("file path {p:?} is not absolute")));
        }
        if std::fs::metadata(p).is_err() {
            return Err(bad(format_args!(
                "file {p:?} does not exist or cannot be read"
            )));
        }
    }
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Data {
    text: String,
    html: String,
    rtf: String,
    image: Option<Bytes>,
    files: Vec<PathBuf>,
}

impl Data {
    /// The entries, with the names of the fields they come from.
    fn entries(self) -> HostResult<Vec<(&'static str, Entry)>> {
        let mut out = Vec::new();
        for (field, format, text) in [
            ("text", TEXT, self.text),
            ("html", HTML, self.html),
            ("rtf", RTF, self.rtf),
        ] {
            if !text.is_empty() {
                out.push((field, Entry::new(format, text)));
            }
        }
        if let Some(image) = self.image.filter(|b| !b.is_empty()) {
            check_png(&image)?;
            out.push(("image", Entry::new(PNG, image)));
        }
        if !self.files.is_empty() {
            check_files(&self.files)?;
            out.push(("files", Entry::new(FILES, uri_list(&self.files))));
        }
        Ok(out)
    }
}

impl Desk {
    pub async fn copy(&self, entries: Vec<Entry>) -> HostResult<()> {
        self.on_main(move |d| d.write_clipboard(entries)).await
    }

    async fn paste(&self, format: String) -> HostResult<Option<Bytes>> {
        self.ask(move |d, answer| d.read_clipboard(&format, answer))
            .await
    }

    async fn paste_text(&self, format: &str) -> HostResult<Payload> {
        let data = self.paste(format.into()).await?.unwrap_or_default();
        encode(&decode_text(&data))
    }
}

fn blob(data: Option<Bytes>) -> HostResult<Payload> {
    Ok(data.map_or_else(Payload::null, Payload::bytes))
}

pub fn area(desk: &Arc<Desk>) -> Vec<Registration> {
    macro_rules! on {
        ($id:literal, |$desk:ident, $args:ident| $body:expr) => {{
            let desk = desk.clone();
            func($id, move |_, args| {
                let $desk = desk.clone();
                #[allow(unused_mut)]
                let mut $args: Args = args;
                async move { $body }
            })
        }};
    }
    vec![
        on!("krate/clipboard.readText", |desk, args| {
            args.done()?;
            desk.paste_text(TEXT).await
        }),
        on!("krate/clipboard.readHtml", |desk, args| {
            args.done()?;
            desk.paste_text(HTML).await
        }),
        on!("krate/clipboard.readRtf", |desk, args| {
            args.done()?;
            desk.paste_text(RTF).await
        }),
        on!("krate/clipboard.readImage", |desk, args| {
            args.done()?;
            blob(desk.paste(PNG.into()).await?)
        }),
        on!("krate/clipboard.readFiles", |desk, args| {
            args.done()?;
            let list = desk.paste(FILES.into()).await?.unwrap_or_default();
            let paths = local_paths(&decode_text(&list));
            let names: Vec<_> = paths.iter().map(|p| p.to_string_lossy()).collect();
            encode(&names)
        }),
        on!("krate/clipboard.readFormat", |desk, args| {
            let format: String = args.required("format")?;
            args.done()?;
            blob(desk.paste(format).await?)
        }),
        on!("krate/clipboard.formats", |desk, args| {
            args.done()?;
            encode(&desk.ask(|d, answer| d.clipboard_formats(answer)).await?)
        }),
        on!("krate/clipboard.clear", |desk, args| {
            args.done()?;
            desk.copy(Vec::new()).await?;
            Ok(Payload::null())
        }),
        on!("krate/clipboard.writeText", |desk, args| {
            let text: String = args.required("text")?;
            args.done()?;
            desk.copy(vec![Entry::new(TEXT, text)]).await?;
            Ok(Payload::null())
        }),
        on!("krate/clipboard.writeImage", |desk, args| {
            let image = args.bytes("png")?;
            args.done()?;
            check_png(&image)?;
            desk.copy(vec![Entry::new(PNG, image)]).await?;
            Ok(Payload::null())
        }),
        on!("krate/clipboard.writeFiles", |desk, args| {
            let paths: Vec<PathBuf> = args.required("paths")?;
            args.done()?;
            if let Some(p) = paths.iter().find(|p| !Path::is_absolute(p)) {
                return Err(bad(format_args!("file path {p:?} is not absolute")));
            }
            desk.copy(vec![Entry::new(FILES, uri_list(&paths))]).await?;
            Ok(Payload::null())
        }),
        on!("krate/clipboard.writeFormat", |desk, args| {
            let format: String = args.required("format")?;
            let data = args.bytes("data")?;
            args.done()?;
            if format.is_empty() || data.is_empty() {
                return Err(bad(format_args!("empty data for {format:?}")));
            }
            desk.copy(vec![Entry::new(format, data)]).await?;
            Ok(Payload::null())
        }),
        on!("krate/clipboard.write", |desk, args| {
            let data: Data = args.optional("data")?.unwrap_or_default();
            args.done()?;
            let entries = tokio::task::spawn_blocking(|| data.entries())
                .await
                .map_err(|e| HostError::internal(e.to_string()))??;
            // The page learns what was applied: older shells know no images
            // and files here.
            let (applied, entries): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
            desk.copy(entries).await?;
            encode(&applied)
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut b = SIGNATURE.to_vec();
        b.extend(b"\0\0\0\x0dIHDR");
        b.extend(width.to_be_bytes());
        b.extend(height.to_be_bytes());
        b
    }

    #[test]
    fn images_are_checked() {
        check_png(&png(10, 20)).expect("a head of a PNG");
        for b in [
            Vec::new(),
            b"GIF89a".to_vec(),
            png(0, 1),
            png(100_000, 100_000),
            png(1, 1)[..18].to_vec(),
        ] {
            assert_eq!(check_png(&b).expect_err("refused").code, "bad_args");
        }
    }

    #[test]
    fn files_must_exist_and_be_absolute() {
        let here = std::env::current_exe().expect("a path");
        check_files(&[here]).expect("it exists");
        for p in ["", "relative", "/no/such/file"] {
            assert!(check_files(&[p.into()]).is_err(), "{p:?}");
        }
    }
}
