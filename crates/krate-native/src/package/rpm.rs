//! Packages for Fedora, openSUSE and their relatives.
//!
//! A package is a lead that only names it, a header with the digests of the
//! rest, a header about the package and its files, and a `cpio` archive of the
//! files. All numbers in it are big-endian. This is version 4 of the format, as
//! rpm 4.6 and later read it.

use std::io::{self, Write as _};

use flate2::Compression;
use flate2::write::GzEncoder;

use krate_native_proto::libraries;
use super::md5;
use super::meta::{Meta, one_line};
use super::tree::{Entry, Tree, seconds};

/// The architecture as rpm has it.
pub fn arch(arch: &str) -> &'static str {
    if arch == "arm64" { "aarch64" } else { "x86_64" }
}

pub fn file_name(m: &Meta, of: &str) -> String {
    format!("{}-{}-1.{}.rpm", m.slug(), m.version.debian(), arch(of))
}

/// A value in a header.
enum Value {
    Text(String),
    /// Text that may be translated, which this never is.
    Translated(String),
    List(Vec<String>),
    U16(Vec<u16>),
    U32(Vec<u32>),
    Bytes(Vec<u8>),
}

/// Writes a header. `region` is the tag for the header as a whole, whose entry
/// comes first and points at a copy of itself behind all data.
fn header(region: u32, mut entries: Vec<(u32, Value)>) -> Vec<u8> {
    entries.sort_by_key(|(tag, _)| *tag);
    let (mut index, mut data) = (Vec::new(), Vec::new());
    let mut add = |index: &mut Vec<u8>, tag: u32, value: &Value| {
        let (kind, align, count, bytes): (u32, usize, usize, Vec<u8>) = match value {
            Value::Text(t) => (6, 1, 1, [t.as_bytes(), b"\0"].concat()),
            Value::Translated(t) => (9, 1, 1, [t.as_bytes(), b"\0"].concat()),
            Value::List(all) => {
                let each = all.iter().map(|t| [t.as_bytes(), b"\0"].concat());
                (8, 1, all.len(), each.collect::<Vec<_>>().concat())
            }
            Value::U16(all) => {
                let bytes = all.iter().flat_map(|n| n.to_be_bytes()).collect();
                (3, 2, all.len(), bytes)
            }
            Value::U32(all) => {
                let bytes = all.iter().flat_map(|n| n.to_be_bytes()).collect();
                (4, 4, all.len(), bytes)
            }
            Value::Bytes(b) => (7, 1, b.len(), b.clone()),
        };
        data.resize(data.len().next_multiple_of(align), 0);
        for n in [tag, kind, number(data.len()), number(count)] {
            index.extend(n.to_be_bytes());
        }
        data.extend(bytes);
    };
    for (tag, value) in &entries {
        add(&mut index, *tag, value);
    }
    let entries = number(entries.len() + 1);
    let size = i64::from(entries) * 16;
    // The copy counts backwards from its place to the first entry.
    let mut copy = Vec::new();
    for n in [region, 7] {
        copy.extend(n.to_be_bytes());
    }
    copy.extend(i32::try_from(-size).unwrap_or(0).to_be_bytes());
    copy.extend(16_u32.to_be_bytes());
    let mut first = Vec::new();
    add(&mut first, region, &Value::Bytes(copy));

    let mut out = vec![0x8e, 0xad, 0xe8, 1, 0, 0, 0, 0];
    out.extend(entries.to_be_bytes());
    out.extend(number(data.len()).to_be_bytes());
    out.extend(first);
    out.extend(index);
    out.extend(data);
    out
}

fn number(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

const DIRECTORY: u16 = 0o040_755;
const LINK: u16 = 0o120_777;
const PROGRAM: u16 = 0o100_755;
const FILE: u16 = 0o100_644;

struct File<'f> {
    /// With the leading slash.
    path: String,
    mode: u16,
    data: Vec<u8>,
    link: &'f str,
}

/// The files that the package has. Directories of the system are not its own.
fn files(tree: &Tree) -> io::Result<Vec<File<'_>>> {
    let mut out = Vec::new();
    for (name, entry) in tree.all() {
        let (mode, link) = match entry {
            Entry::Dir if !name.starts_with("usr/lib/") => continue,
            Entry::Dir => (DIRECTORY, ""),
            Entry::Link(to) => (LINK, &**to),
            Entry::Data(_, true) | Entry::File(_, true) => (PROGRAM, ""),
            Entry::Data(..) | Entry::File(..) => (FILE, ""),
        };
        let data = match entry {
            Entry::Link(to) => to.clone().into_bytes(),
            other => other.read()?,
        };
        out.push(File {
            path: format!("/{name}"),
            mode,
            data,
            link,
        });
    }
    Ok(out)
}

/// The archive of the files, in the format `newc`.
fn cpio(files: &[File<'_>], time: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut add = |inode: usize, mode: u16, name: &str, data: &[u8]| {
        let links = 1;
        let mut head = String::from("070701");
        for n in [
            number(inode),
            mode.into(),
            0,
            0,
            links,
            time,
            number(data.len()),
            0,
            0,
            0,
            0,
            number(name.len() + 1),
            0,
        ] {
            head += &format!("{n:08x}");
        }
        out.extend(head.into_bytes());
        out.extend(name.as_bytes());
        out.push(0);
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    };
    for (i, f) in files.iter().enumerate() {
        add(i + 1, f.mode, &format!(".{}", f.path), &f.data);
    }
    add(0, 0, "TRAILER!!!", &[]);
    out
}

pub fn write(m: &Meta, of: &str, tree: &Tree) -> io::Result<Vec<u8>> {
    let time = u32::try_from(seconds()).unwrap_or(0);
    let files = files(tree)?;
    let archive = cpio(&files, time);
    let mut gz = GzEncoder::new(Vec::new(), Compression::best());
    gz.write_all(&archive)?;
    let payload = gz.finish()?;

    let (name, version) = (m.slug(), m.version.debian());
    let text = |t: &str| Value::Text(t.into());
    let list = |l: &[&str]| Value::List(l.iter().map(|t| (*t).to_owned()).collect());
    let each = |f: &dyn Fn(&File<'_>) -> String| Value::List(files.iter().map(f).collect());
    let numbers = |f: &dyn Fn(&File<'_>) -> u32| Value::U32(files.iter().map(f).collect());
    // Directories once each, and the names in them.
    let split = |f: &File<'_>| {
        let at = f.path.rfind('/').map_or(0, |i| i + 1);
        (f.path[..at].to_owned(), f.path[at..].to_owned())
    };
    let mut dirs: Vec<String> = files.iter().map(|f| split(f).0).collect();
    dirs.sort_unstable();
    dirs.dedup();
    let dir_of = |f: &File<'_>| number(dirs.binary_search(&split(f).0).unwrap_or(0));
    let size: usize = files.iter().map(|f| f.data.len()).sum();
    // rpm refuses to install a package that needs what it does not know.
    // The native renderer names its libraries as they are loaded, which every
    // distribution provides under these names.
    let libraries: Vec<String> = if m.app.renderer == "native" {
        let each = libraries::RENDERER.iter();
        each.map(|l| format!("{}()(64bit)", l.soname)).collect()
    } else {
        vec!["webkit2gtk4.1".into(), "gtk3".into()]
    };
    let libraries = libraries.iter().map(|l| (&**l, "", 0));
    let needs = [
        ("rpmlib(CompressedFileNames)", "3.0.4-1", 0x0100_000a),
        ("rpmlib(PayloadFilesHavePrefix)", "4.0-1", 0x0100_000a),
        ("rpmlib(FileDigests)", "4.6.0-1", 0x0100_000a),
        ("rpmlib(TildeInVersions)", "4.10.0-1", 0x0100_000a),
    ];
    let needs: Vec<_> = libraries
        .chain(needs)
        .filter(|(n, ..)| !n.contains("Tilde") || version.contains('~'))
        .collect();
    let release = format!("{version}-1");
    let mut entries = vec![
        (100, list(&["C"])),
        (1000, text(&name)),
        (1001, text(&version)),
        (1002, text("1")),
        (1004, Value::Translated(m.summary())),
        (1005, Value::Translated(m.description())),
        (1006, Value::U32(vec![time])),
        (1007, text("localhost")),
        (1009, Value::U32(vec![number(size)])),
        (1011, text(&one_line(&m.publisher_name()))),
        (1014, text(license(m))),
        (1015, text(&m.maintainer())),
        (1016, Value::Translated("Applications/Productivity".into())),
        (1021, text("linux")),
        (1022, text(arch(of))),
        (1028, numbers(&|f| number(f.data.len()))),
        (1030, Value::U16(files.iter().map(|f| f.mode).collect())),
        (1033, Value::U16(vec![0; files.len()])),
        (1034, Value::U32(vec![time; files.len()])),
        (
            1035,
            each(&|f| match f.mode {
                PROGRAM | FILE => krate_native_embed::sha256(&f.data),
                _ => String::new(),
            }),
        ),
        (1036, each(&|f| f.link.to_owned())),
        (1037, Value::U32(vec![0; files.len()])),
        (1039, each(&|_| "root".into())),
        (1040, each(&|_| "root".into())),
        (1044, text(&format!("{name}-{release}.src.rpm"))),
        (1045, Value::U32(vec![u32::MAX; files.len()])),
        (1047, list(&[&name])),
        (1048, Value::U32(needs.iter().map(|n| n.2).collect())),
        (1049, list(&needs.iter().map(|n| n.0).collect::<Vec<_>>())),
        (1050, list(&needs.iter().map(|n| n.1).collect::<Vec<_>>())),
        (1064, text("4.18.0")),
        (1095, Value::U32(vec![1; files.len()])),
        (1096, Value::U32((1..=number(files.len())).collect())),
        (1097, each(&|_| String::new())),
        // Provides itself in exactly this version.
        (1112, Value::U32(vec![8])),
        (1113, list(&[&release])),
        (1116, numbers(&dir_of)),
        (1117, each(&|f| split(f).1)),
        (1118, Value::List(dirs.clone())),
        (1124, text("cpio")),
        (1125, text("gzip")),
        (1126, text("9")),
        // The digests of the files are SHA-256.
        (5011, Value::U32(vec![8])),
        (
            5092,
            Value::List(vec![krate_native_embed::sha256(&payload)]),
        ),
        (5093, Value::U32(vec![8])),
    ];
    let homepage = one_line(&m.native.bundle.linux.homepage);
    if !homepage.is_empty() {
        entries.push((1020, text(&homepage)));
    }
    let about = header(63, entries);

    let signed = [&*about, &*payload].concat();
    let digests = header(
        62,
        vec![
            // Of the header; of both; the size of both, and of what is unpacked.
            (269, text(&sha1(&about))),
            (273, text(&krate_native_embed::sha256(&about))),
            (1000, Value::U32(vec![number(signed.len())])),
            (1004, Value::Bytes(md5::digest(&signed).to_vec())),
            (1007, Value::U32(vec![number(archive.len())])),
        ],
    );

    let mut out = vec![0xed, 0xab, 0xee, 0xdb, 3, 0, 0, 0];
    out.extend(if of == "arm64" { [0, 19] } else { [0, 1] });
    let mut title = format!("{name}-{release}").into_bytes();
    title.truncate(65);
    title.resize(66, 0);
    out.extend(title);
    // Linux, and headers with digests before the one about the package.
    out.extend([0, 1, 0, 5]);
    out.resize(96, 0);
    out.extend(digests);
    out.resize(out.len().next_multiple_of(8), 0);
    out.extend(signed);
    Ok(out)
}

fn license(m: &Meta) -> &str {
    match m.license() {
        "LicenseRef-proprietary" => "Proprietary",
        license => license,
    }
}

fn sha1(data: &[u8]) -> String {
    let hash = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, data);
    hash.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}
