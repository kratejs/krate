//! What the packages for Linux have in common: where files go, the launcher, and
//! what the desktop learns of the app and its files.

use std::fmt::Write as _;
use std::path::Path;

use krate_native_embed::resources::xml;

use super::icons::{self, Icon};
use super::meta::{Meta, one_line};
use super::tree::{Tree, day};
use super::{Artifact, Making, Payload, Result, deb, problem, rpm, sandbox, wrote};

/// The categories of a menu, for those of Apple that the config has.
fn categories(category: &str) -> &'static str {
    match category {
        "productivity" | "business" => "Office;",
        "developer-tools" => "Development;",
        "games" => "Game;",
        "graphics-design" => "Graphics;",
        "music" => "AudioVideo;Audio;",
        "video" => "AudioVideo;Video;",
        "social-networking" => "Network;",
        "finance" => "Office;Finance;",
        "education" => "Education;",
        "news" => "Network;News;",
        _ => "Utility;",
    }
}

/// A value of a desktop entry.
fn escaped(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\n', "\\n")
}

/// The launcher. `exec` is the program and `icon` the name of an icon.
pub fn desktop_entry(m: &Meta, exec: &str, icon: &str, comment: &str) -> String {
    let links = &m.native.deep_links;
    let mimes = m.mimes();
    // What the app is given: files, links, or either.
    let given = match (links.is_empty(), mimes.is_empty()) {
        (true, true) => "",
        (false, true) => " %u",
        (true, false) => " %F",
        (false, false) => " %U",
    };
    let special = |c: char| c.is_whitespace() || "\"'\\<>~|&;$*?#()`".contains(c);
    let exec = if exec.contains(special) {
        let mut quoted = String::from("\"");
        for c in exec.chars() {
            if "\\\"`$".contains(c) {
                quoted.push('\\');
            }
            quoted.push(c);
        }
        quoted + "\""
    } else {
        exec.into()
    };
    let mut out = format!(
        "[Desktop Entry]\nType=Application\nVersion=1.0\nName={}\nComment={}\nExec={exec}{given}\nIcon={}\nCategories={}\nStartupWMClass={}\n",
        escaped(&one_line(&m.product)),
        escaped(comment),
        escaped(icon),
        categories(&m.category()),
        escaped(&m.app_id),
    );
    if !given.is_empty() {
        let mut links: Vec<String> = links
            .iter()
            .map(|l| format!("x-scheme-handler/{}", l.to_lowercase()))
            .collect();
        links.sort_unstable();
        links.extend(mimes.into_iter().map(str::to_owned));
        let _ = writeln!(out, "MimeType={};", links.join(";"));
    }
    out + "Terminal=false\n"
}

/// Teaches the desktop the kinds of files that only this app has.
pub fn mime_types(m: &Meta) -> Option<String> {
    if m.files.is_empty() {
        return None;
    }
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<mime-info xmlns=\"http://www.freedesktop.org/standards/shared-mime-info\">\n",
    );
    for f in &m.files {
        let (mime, name) = (xml(&f.mime), xml(&f.name));
        let _ = write!(
            out,
            "  <mime-type type=\"{mime}\">\n    <comment>{name}</comment>\n"
        );
        for ending in &f.endings {
            let _ = writeln!(out, "    <glob pattern=\"*.{}\"/>", xml(ending));
        }
        out.push_str("  </mime-type>\n");
    }
    Some(out + "</mime-info>\n")
}

impl Meta {
    /// One line about the app.
    pub fn summary(&self) -> String {
        match one_line(&self.native.bundle.linux.summary) {
            empty if empty.is_empty() => one_line(&self.product),
            summary => summary,
        }
    }

    /// More about the app, in paragraphs.
    pub fn description(&self) -> String {
        match self.native.bundle.linux.description.trim() {
            "" => self.summary(),
            text => text.replace("\r\n", "\n"),
        }
    }

    pub fn license(&self) -> &str {
        match &*self.native.bundle.linux.license {
            "" => "LicenseRef-proprietary",
            license => license,
        }
    }
}

/// What software centers show of the app.
pub fn metainfo(m: &Meta) -> String {
    let mut parts = m.app_id.split('.');
    let developer: Vec<&str> = parts.by_ref().take(2).collect();
    let paragraphs = m.description();
    let paragraphs = paragraphs.split("\n\n").filter_map(|p| {
        let words: Vec<&str> = p.split_whitespace().collect();
        (!words.is_empty()).then(|| format!("    <p>{}</p>\n", xml(&words.join(" "))))
    });
    let homepage = &m.native.bundle.linux.homepage;
    let homepage = if homepage.is_empty() {
        String::new()
    } else {
        format!("  <url type=\"homepage\">{}</url>\n", xml(homepage))
    };
    let (year, month, day) = day();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<component type="desktop-application">
  <id>{id}</id>
  <metadata_license>CC0-1.0</metadata_license>
  <project_license>{license}</project_license>
  <name>{name}</name>
  <summary>{summary}</summary>
  <developer id="{developer}">
    <name>{publisher}</name>
  </developer>
  <description>
{paragraphs}  </description>
  <launchable type="desktop-id">{id}.desktop</launchable>
{homepage}  <releases>
    <release version="{version}" date="{year:04}-{month:02}-{day:02}"/>
  </releases>
  <content_rating type="oars-1.1"/>
</component>
"#,
        id = xml(&m.app_id),
        license = xml(m.license()),
        name = xml(&one_line(&m.product)),
        summary = xml(&m.summary()),
        developer = xml(&developer.join(".")),
        publisher = xml(&one_line(&m.publisher_name())),
        paragraphs = paragraphs.collect::<String>(),
        version = xml(&m.version.text),
    )
}

/// Adds the icon in all sizes of a theme.
pub fn theme(tree: &mut Tree, below: &str, icon: &Icon, name: &str) -> Result<()> {
    for size in icons::LINUX {
        let png = icon
            .png(size)
            .map_err(|e| problem("KR7223", "native.icons", e, ""))?;
        tree.data(
            &format!("{below}/hicolor/{size}x{size}/apps/{name}.png"),
            png,
        );
    }
    Ok(())
}

/// The program and what stays beside it, as the updater puts it into the
/// directory of an installed app.
pub fn flat(m: &Meta, payload: &Payload) -> Tree {
    let mut tree = payload.beside.clone();
    tree.program(&m.slug(), payload.program.clone());
    tree
}

/// The files of an app that the system's package manager installs: one program
/// in `/usr/bin`, or a directory in `/usr/lib` with a link to the program.
pub fn installed(m: &Meta, payload: &Payload, icon: &Icon) -> Result<Tree> {
    let slug = m.slug();
    let mut tree = Tree::default();
    if payload.beside.is_empty() {
        tree.program(&format!("usr/bin/{slug}"), payload.program.clone());
    } else {
        tree.graft(&format!("usr/lib/{slug}"), &flat(m, payload));
        tree.link(&format!("usr/bin/{slug}"), &format!("../lib/{slug}/{slug}"));
    }
    let entry = desktop_entry(m, &format!("/usr/bin/{slug}"), &slug, &m.summary());
    let id = &m.app_id;
    tree.data(&format!("usr/share/applications/{id}.desktop"), entry);
    tree.data(
        &format!("usr/share/metainfo/{id}.metainfo.xml"),
        metainfo(m),
    );
    if let Some(types) = mime_types(m) {
        tree.data(&format!("usr/share/mime/packages/{id}.xml"), types);
    }
    theme(&mut tree, "usr/share/icons", icon, &slug)?;
    Ok(tree)
}

/// The architecture as the kernel has it.
pub fn arch(arch: &str) -> &'static str {
    if arch == "arm64" { "aarch64" } else { "x86_64" }
}

pub(super) fn package(making: &mut Making<'_>, payload: &Payload) -> Result<()> {
    let m = making.meta;
    let app = flat(m, payload);
    let stage = making.stage("linux")?;
    app.write(&stage).map_err(|e| wrote(&stage, &e))?;
    let to = making.named(".tar.gz");
    let mut packed = Vec::new();
    app.tar_gz(&mut packed, false)
        .and_then(|()| std::fs::write(&to, packed))
        .map_err(|e| wrote(&to, &e))?;
    making.made(Artifact::new(&to, "tar.gz").update());

    if making.wants("deb") || making.wants("rpm") {
        let files = installed(m, payload, making.icon)?;
        type Write = fn(&Meta, &str, &Tree) -> std::io::Result<Vec<u8>>;
        let all: [(&'static str, Write, String); 2] = [
            ("deb", deb::write, deb::file_name(m, &making.arch)),
            ("rpm", rpm::write, rpm::file_name(m, &making.arch)),
        ];
        for (format, write, name) in all {
            if making.wants(format) {
                let to = making.out.join(name);
                write(m, &making.arch, &files)
                    .and_then(|data| std::fs::write(&to, data))
                    .map_err(|e| wrote(&to, &e))?;
                making.made(Artifact::new(&to, format));
            }
        }
    }
    if making.wants("flatpak") {
        sandbox::flatpak(making, &app)?;
    }
    if making.wants("snap") {
        sandbox::snap(making, &app)?;
    }
    if making.wants("appimage") {
        app_image(making, payload, &stage)?;
    }
    if making.sign {
        let signed = ["tar.gz", "deb", "rpm", "appimage"];
        let files = making.done.artifacts.iter();
        let files = files.filter(|a| signed.contains(&a.format));
        let files: Vec<_> = files.map(|a| a.path.clone()).collect();
        files.iter().try_for_each(|f| making.sign_detached(f))?;
    }
    Ok(())
}

/// One file that starts everywhere. Its content is a file system of its own,
/// which only the tool of the format writes.
fn app_image(making: &mut Making<'_>, payload: &Payload, stage: &Path) -> Result<()> {
    let hint = "download appimagetool from https://github.com/AppImage/appimagetool/releases (chmod +x, put it in PATH), or drop appimage from native.bundle.linux.formats";
    let mut tool = making.need("appimagetool", "appimage", hint)?;
    let m = making.meta;
    let slug = m.slug();
    let mut tree = Tree::default();
    tree.graft(&format!("usr/lib/{slug}"), &flat(m, payload));
    tree.link(&format!("usr/bin/{slug}"), &format!("../lib/{slug}/{slug}"));
    let run = format!(
        "#!/bin/sh\nHERE=\"$(dirname \"$(readlink -f \"$0\")\")\"\nexec \"$HERE/usr/lib/{slug}/{slug}\" \"$@\"\n"
    );
    tree.program("AppRun", run);
    tree.data(
        &format!("{slug}.desktop"),
        desktop_entry(m, &slug, &slug, &m.summary()),
    );
    if let Some(types) = mime_types(m) {
        tree.data(&format!("usr/share/mime/packages/{}.xml", m.app_id), types);
    }
    theme(&mut tree, "usr/share/icons", making.icon, &slug)?;
    let png = making.icon.png(256);
    let png = png.map_err(|e| problem("KR7223", "native.icons", e, ""))?;
    tree.data(&format!("{slug}.png"), png.clone());
    tree.data(".DirIcon", png);
    let dir = stage.join(format!("{slug}.AppDir"));
    tree.write(&dir).map_err(|e| wrote(&dir, &e))?;
    let out = making.named(".AppImage");
    let _ = std::fs::remove_file(&out);
    tool.env("ARCH", arch(&making.arch)).arg(&dir).arg(&out);
    making.run(&mut tool).map_err(|said| {
        let hint = format!("the AppDir is kept at {}", dir.display());
        let message = format!("appimagetool failed:\n{}", said.trim());
        problem("KR7225", &out.to_string_lossy(), message, hint)
    })?;
    making.made(Artifact::new(&out, "appimage"));
    Ok(())
}
