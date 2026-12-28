//! What is copied, pasted or dragged: the data store behind a `DataTransfer`.

use blitz_dom::NodeId;
use std::cell::{Ref, RefCell, RefMut};
use std::path::PathBuf;
use std::rc::Rc;

pub const TEXT: &str = "text/plain";
pub const HTML: &str = "text/html";
pub const URIS: &str = "text/uri-list";
pub const PNG: &str = "image/png";

/// Data in one format, as programs hand it to each other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Format {
    /// A MIME type.
    pub name: String,
    pub data: Vec<u8>,
}

impl Format {
    pub fn new(name: &str, data: impl Into<Vec<u8>>) -> Self {
        Self {
            name: name.into(),
            data: data.into(),
        }
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.data).into_owned()
    }
}

/// Where the bytes of a file are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bytes {
    Here(Rc<Vec<u8>>),
    /// A file of the user, which is read when a script does.
    At(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileItem {
    pub name: String,
    pub mime: String,
    pub bytes: Bytes,
    /// Of an object of a script, which stays that.
    pub token: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Text { mime: String, data: String },
    File(FileItem),
}

/// What a listener may do with the data now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    ReadWrite,
    ReadOnly,
    /// Only the types can be seen.
    Protected,
    /// The event is over.
    Gone,
}

#[derive(Debug, Default)]
pub struct Data {
    pub items: Vec<Item>,
    pub mode: Mode,
    pub drop_effect: Effect,
    pub allowed: Allowed,
    /// The element that is shown at the pointer, and where in it the pointer is.
    pub image: Option<(NodeId, f32, f32)>,
}

/// What a drop does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Effect {
    #[default]
    None,
    Copy,
    Link,
    Move,
}

impl Effect {
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Copy => "copy",
            Self::Link => "link",
            Self::Move => "move",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::None, Self::Copy, Self::Link, Self::Move].into_iter().find(|e| e.name() == name)
    }
}

/// What a source lets a drop do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allowed {
    pub copy: bool,
    pub link: bool,
    pub moves: bool,
    /// Nobody said so.
    pub unset: bool,
}

impl Default for Allowed {
    fn default() -> Self {
        Self {
            copy: true,
            link: true,
            moves: true,
            unset: true,
        }
    }
}

impl Allowed {
    pub const NAMES: [&'static str; 9] = [
        "none", "copy", "copyLink", "copyMove", "link", "linkMove", "move", "all", "uninitialized",
    ];

    pub fn name(self) -> &'static str {
        match (self.unset, self.copy, self.link, self.moves) {
            (true, ..) => "uninitialized",
            (_, false, false, false) => "none",
            (_, true, false, false) => "copy",
            (_, true, true, false) => "copyLink",
            (_, true, false, true) => "copyMove",
            (_, false, true, false) => "link",
            (_, false, true, true) => "linkMove",
            (_, false, false, true) => "move",
            (_, true, true, true) => "all",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        let (copy, link, moves) = match name {
            "none" => (false, false, false),
            "copy" => (true, false, false),
            "copyLink" => (true, true, false),
            "copyMove" => (true, false, true),
            "link" => (false, true, false),
            "linkMove" => (false, true, true),
            "move" => (false, false, true),
            "all" | "uninitialized" => (true, true, true),
            _ => return None,
        };
        Some(Self {
            copy,
            link,
            moves,
            unset: name == "uninitialized",
        })
    }

    pub fn has(self, effect: Effect) -> bool {
        match effect {
            Effect::None => false,
            Effect::Copy => self.copy,
            Effect::Link => self.link,
            Effect::Move => self.moves,
        }
    }
}

/// The data store of one event or drag. Copies share it.
#[derive(Clone, Debug, Default)]
pub struct Transfer(Rc<RefCell<Data>>);

/// The name a script may use for a format.
fn canonical(format: &str) -> (String, bool) {
    let format = format.to_ascii_lowercase();
    match format.as_str() {
        "text" => (TEXT.into(), false),
        "url" => (URIS.into(), true),
        _ => (format, false),
    }
}

/// The first address of a list of them.
pub fn first_uri(list: &str) -> &str {
    let mut lines = list.lines().map(str::trim);
    lines.find(|l| !l.is_empty() && !l.starts_with('#')).unwrap_or_default()
}

impl Transfer {
    pub fn of(items: Vec<Item>, mode: Mode) -> Self {
        Self(Rc::new(RefCell::new(Data {
            items,
            mode,
            ..Data::default()
        })))
    }

    pub fn get(&self) -> Ref<'_, Data> {
        self.0.borrow()
    }

    pub fn get_mut(&self) -> RefMut<'_, Data> {
        self.0.borrow_mut()
    }

    pub fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    pub fn set_mode(&self, mode: Mode) {
        self.get_mut().mode = mode;
    }

    /// The types in their order, and `Files` for all files.
    pub fn types(&self) -> Vec<String> {
        let data = self.get();
        if data.mode == Mode::Gone {
            return Vec::new();
        }
        let texts = data.items.iter().filter_map(|i| match i {
            Item::Text { mime, .. } => Some(mime.clone()),
            Item::File(_) => None,
        });
        let mut out: Vec<String> = texts.collect();
        if data.items.iter().any(|i| matches!(i, Item::File(_))) {
            out.push("Files".into());
        }
        out
    }

    /// `getData`.
    pub fn text(&self, format: &str) -> String {
        let data = self.get();
        if matches!(data.mode, Mode::Protected | Mode::Gone) {
            return String::new();
        }
        let (format, first) = canonical(format);
        let found = data.items.iter().find_map(|i| match i {
            Item::Text { mime, data } if *mime == format => Some(data.clone()),
            _ => None,
        });
        match found {
            Some(list) if first => first_uri(&list).to_owned(),
            Some(text) => text,
            None => String::new(),
        }
    }

    /// `setData`. False when nothing may be written now.
    pub fn set_text(&self, format: &str, text: &str) -> bool {
        let mut data = self.get_mut();
        if data.mode != Mode::ReadWrite {
            return false;
        }
        let (format, _) = canonical(format);
        let same = |i: &Item| matches!(i, Item::Text { mime, .. } if *mime == format);
        data.items.retain(|i| !same(i));
        data.items.push(Item::Text {
            mime: format,
            data: text.to_owned(),
        });
        true
    }

    /// `clearData`: of one format, or all but the files.
    pub fn clear(&self, format: Option<&str>) {
        let mut data = self.get_mut();
        if data.mode != Mode::ReadWrite {
            return;
        }
        let format = format.map(|f| canonical(f).0);
        data.items.retain(|i| match i {
            Item::Text { mime, .. } => format.as_ref().is_some_and(|f| f != mime),
            Item::File(_) => true,
        });
    }

    /// From what another program offers.
    pub fn from_formats(formats: Vec<Format>, mode: Mode) -> Self {
        let mut items = Vec::new();
        let mut files = Vec::new();
        // An image next to text or HTML is a picture of that.
        let words = formats.iter().any(|f| f.name == TEXT || f.name == HTML);
        for f in formats {
            match f.name.as_str() {
                URIS => {
                    let text = f.text();
                    let paths = local_files(&text);
                    if paths.is_empty() {
                        items.push(Item::Text {
                            mime: URIS.into(),
                            data: text,
                        });
                    }
                    files.extend(paths.into_iter().map(|p| Item::File(FileItem::at(p))));
                }
                name if name.starts_with("image/") => {
                    if !words {
                        let end = name.strip_prefix("image/").unwrap_or("png");
                        files.push(Item::File(FileItem {
                            name: format!("image.{end}"),
                            mime: f.name.clone(),
                            bytes: Bytes::Here(Rc::new(f.data)),
                            token: 0,
                        }));
                    }
                }
                name if name.starts_with("text/") || name.contains('/') => items.push(Item::Text {
                    mime: f.name.clone(),
                    data: f.text(),
                }),
                _ => {}
            }
        }
        // What names a file as text too is that file.
        if !files.is_empty() && !words {
            items.clear();
        }
        items.extend(files);
        Self::of(super::drag::sorted(&items), mode)
    }

    /// For other programs.
    pub fn formats(&self) -> Vec<Format> {
        let data = self.get();
        let mut out = Vec::new();
        let mut paths = Vec::new();
        for item in &data.items {
            match item {
                Item::Text { mime, data } => out.push(Format::new(mime, data.as_bytes())),
                Item::File(f) => match &f.bytes {
                    Bytes::At(path) => paths.push(path.clone()),
                    Bytes::Here(bytes) if f.mime == PNG => out.push(Format::new(PNG, bytes.as_ref().clone())),
                    Bytes::Here(_) => {}
                },
            }
        }
        if !paths.is_empty() {
            let list: String = paths.iter().filter_map(|p| url::Url::from_file_path(p).ok()).map(|u| format!("{u}\r\n")).collect();
            out.push(Format::new(URIS, list));
        }
        out
    }
}

impl FileItem {
    pub fn at(path: PathBuf) -> Self {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        let end = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
        Self {
            name: name.unwrap_or_default(),
            mime: mime_of(end.as_deref().unwrap_or_default()).into(),
            bytes: Bytes::At(path),
            token: 0,
        }
    }

    pub fn read(&self) -> std::io::Result<Vec<u8>> {
        match &self.bytes {
            Bytes::Here(b) => Ok(b.as_ref().clone()),
            Bytes::At(path) => std::fs::read(path),
        }
    }

    /// The size, and when it was changed in milliseconds.
    pub fn facts(&self) -> (u64, f64) {
        match &self.bytes {
            Bytes::Here(b) => (b.len() as u64, 0.0),
            Bytes::At(path) => std::fs::metadata(path).map_or((0, 0.0), |m| {
                let changed = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
                (m.len(), changed.map_or(0.0, |d| d.as_millis() as f64))
            }),
        }
    }
}

fn mime_of(end: &str) -> &'static str {
    match end {
        "txt" | "log" => "text/plain",
        "htm" | "html" => "text/html",
        "css" => "text/css",
        "csv" => "text/csv",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "xml" => "text/xml",
        "md" => "text/markdown",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "",
    }
}

/// The files a list of addresses names, when all of them are files here.
fn local_files(list: &str) -> Vec<PathBuf> {
    let lines = list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    let paths: Option<Vec<PathBuf>> = lines
        .map(|l| url::Url::parse(l).ok().filter(|u| u.scheme() == "file")?.to_file_path().ok())
        .collect();
    paths.unwrap_or_default()
}
