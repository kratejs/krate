//! Packages for Debian and Ubuntu: an `ar` archive with two tar archives.

use std::fmt::Write as _;
use std::io;

use krate_native_proto::libraries;

use super::meta::{Meta, one_line};
use super::tree::{Entry, Tree, seconds};

/// The name of a package file.
pub fn file_name(m: &Meta, arch: &str) -> String {
    format!("{}_{}_{arch}.deb", m.slug(), m.version.debian())
}

fn control(m: &Meta, arch: &str, size: u64) -> String {
    // A line of a description that starts with a space goes on; an empty one is
    // a dot.
    let more = m.description();
    let more = more.lines().map(|l| match l.trim() {
        "" => " .\n".to_owned(),
        line => format!(" {line}\n"),
    });
    let homepage = one_line(&m.native.bundle.linux.homepage);
    let homepage = if homepage.is_empty() {
        homepage
    } else {
        format!("Homepage: {homepage}\n")
    };
    let (depends, recommends) = if m.app.renderer == "native" {
        let linked = libraries::RENDERER_LINKED.iter().copied();
        let opened = libraries::RENDERER.iter().map(|l| l.deb);
        let depends: Vec<&str> = linked.chain(opened).collect();
        // A file dialog is that of the portal, or of one of the two programs.
        let dialogs = "Recommends: xdg-desktop-portal | zenity | kdialog\n";
        (depends.join(", "), dialogs)
    } else {
        ("libwebkit2gtk-4.1-0, libgtk-3-0".to_owned(), "")
    };
    format!(
        "Package: {}\nVersion: {}\nArchitecture: {arch}\nMaintainer: {}\nInstalled-Size: {}\nDepends: {depends}\n{recommends}Section: utils\nPriority: optional\n{homepage}Description: {}\n{}",
        m.slug(),
        m.version.debian(),
        m.maintainer(),
        size.div_ceil(1024),
        m.summary(),
        more.collect::<String>(),
    )
}

pub fn write(m: &Meta, arch: &str, files: &Tree) -> io::Result<Vec<u8>> {
    let (mut size, mut sums) = (0, String::new());
    for (name, entry) in files.all() {
        if matches!(entry, Entry::Data(..) | Entry::File(..)) {
            let data = entry.read()?;
            size += data.len() as u64;
            let _ = writeln!(sums, "{}  {name}", super::md5::hex(&data));
        }
    }
    let mut about = Tree::default();
    about.data("control", control(m, arch, size));
    about.data("md5sums", sums);
    let packed = |tree: &Tree| {
        let mut out = Vec::new();
        tree.tar_gz(&mut out, true).map(|()| out)
    };
    let mut out = b"!<arch>\n".to_vec();
    for (name, data) in [
        ("debian-binary", b"2.0\n".to_vec()),
        ("control.tar.gz", packed(&about)?),
        ("data.tar.gz", packed(files)?),
    ] {
        let (time, len) = (seconds(), data.len());
        let head = format!(
            "{name:<16}{time:<12}{:<6}{:<6}{:<8}{len:<10}`\n",
            0, 0, "100644"
        );
        out.extend(head.into_bytes());
        out.extend(data);
        if len % 2 == 1 {
            out.push(b'\n');
        }
    }
    Ok(out)
}
