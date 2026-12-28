//! Packages for macOS: the bundle of the app, an archive of it, and what needs
//! the tools of a Mac, a disk image and an installer.

use std::path::Path;

use krate_native_embed::resources::xml;

use super::icons::Icon;
use super::meta::{FileType, Meta};
use super::tree::Tree;
use super::{Artifact, Making, Payload, Result, UNIVERSAL, problem, wrote};

const INSTALLER: &str = "KRATE_MACOS_INSTALLER_IDENTITY";
const OLDEST: &str = "12.0";
/// Tells the running app which updates are for it.
pub(super) const MARKER: &str = "krate-dist.json";

/// A value of a property list.
enum Value {
    Yes,
    Text(String),
    List(Vec<Value>),
    Dict(Vec<(&'static str, Value)>),
    /// With keys that come from a file.
    Free(Vec<(String, Value)>),
}

fn text(s: impl Into<String>) -> Value {
    Value::Text(s.into())
}

fn texts<S: Into<String> + Clone>(all: &[S]) -> Value {
    Value::List(all.iter().cloned().map(text).collect())
}

impl Value {
    fn write(&self, depth: usize, out: &mut String) {
        let tabs = "\t".repeat(depth);
        match self {
            Self::Yes => *out += &format!("{tabs}<true/>\n"),
            Self::Text(s) => *out += &format!("{tabs}<string>{}</string>\n", xml(s)),
            Self::List(all) => {
                *out += &format!("{tabs}<array>\n");
                all.iter().for_each(|v| v.write(depth + 1, out));
                *out += &format!("{tabs}</array>\n");
            }
            Self::Dict(all) => dict(all.iter().map(|(k, v)| (*k, v)), depth, out),
            Self::Free(all) => dict(all.iter().map(|(k, v)| (&**k, v)), depth, out),
        }
    }

    fn plist(&self) -> String {
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n",
        );
        self.write(0, &mut out);
        out + "</plist>\n"
    }
}

fn dict<'v>(all: impl Iterator<Item = (&'v str, &'v Value)>, depth: usize, out: &mut String) {
    let tabs = "\t".repeat(depth);
    *out += &format!("{tabs}<dict>\n");
    for (key, value) in all {
        *out += &format!("{tabs}\t<key>{}</key>\n", xml(key));
        value.write(depth + 1, out);
    }
    *out += &format!("{tabs}</dict>\n");
}

/// Entitlements, each of which is true or has a text.
pub(super) fn entitlements(all: &[(String, Option<String>)]) -> String {
    let all = all.iter().map(|(key, value)| {
        let value = value.as_ref().map_or(Value::Yes, text);
        (key.clone(), value)
    });
    Value::Free(all.collect()).plist()
}

/// The kinds of files that macOS knows by itself.
fn known(ending: &str) -> Option<&'static str> {
    Some(match ending {
        "txt" | "text" => "public.plain-text",
        "json" => "public.json",
        "xml" => "public.xml",
        "html" | "htm" => "public.html",
        "css" => "public.css",
        "js" => "com.netscape.javascript-source",
        "csv" => "public.comma-separated-values-text",
        "tsv" => "public.tab-separated-values-text",
        "rtf" => "public.rtf",
        "pdf" => "com.adobe.pdf",
        "png" => "public.png",
        "jpg" | "jpeg" => "public.jpeg",
        "gif" => "com.compuserve.gif",
        "tif" | "tiff" => "public.tiff",
        "bmp" => "com.microsoft.bmp",
        "svg" => "public.svg-image",
        "mp3" => "public.mp3",
        "wav" => "com.microsoft.waveform-audio",
        "m4a" => "public.mpeg-4-audio",
        "mp4" => "public.mpeg-4",
        "mov" => "com.apple.quicktime-movie",
        "zip" => "public.zip-archive",
        "yaml" | "yml" => "public.yaml",
        "ics" => "public.calendar-event",
        "vcf" => "public.vcard",
        _ => return None,
    })
}

/// The identifier of macOS for a kind of file, when all its endings have the
/// same.
fn known_type(f: &FileType) -> Option<&'static str> {
    let mut all = f.endings.iter().map(|e| known(e));
    let first = all.next()??;
    all.all(|k| k == Some(first)).then_some(first)
}

fn own_type(m: &Meta, f: &FileType) -> String {
    format!("{}.filetype.{}", m.app_id, f.id)
}

fn document(m: &Meta, f: &FileType) -> Value {
    let known = known_type(f);
    let (role, rank) = match (f.editor, known) {
        (false, _) => ("Viewer", "Alternate"),
        (true, Some(_)) => ("Editor", "Default"),
        (true, None) => ("Editor", "Owner"),
    };
    let id = known.map_or_else(|| own_type(m, f), str::to_owned);
    let mut out = vec![
        ("CFBundleTypeName", text(&f.name)),
        ("CFBundleTypeRole", text(role)),
        ("LSHandlerRank", text(rank)),
        ("LSItemContentTypes", texts(&[id])),
        ("CFBundleTypeExtensions", texts(&f.endings)),
        ("CFBundleTypeMIMETypes", texts(&[&*f.mime])),
    ];
    out.extend(f.icon_name().map(|i| ("CFBundleTypeIconFile", text(i))));
    Value::Dict(out)
}

/// Tells macOS of a kind of file that only this app has.
fn exported(m: &Meta, f: &FileType) -> Value {
    let mut out = vec![
        ("UTTypeIdentifier", text(own_type(m, f))),
        ("UTTypeDescription", text(&f.name)),
        ("UTTypeConformsTo", texts(&["public.data"])),
    ];
    out.extend(f.icon_name().map(|i| ("UTTypeIconFile", text(i))));
    let tags = vec![
        ("public.filename-extension", texts(&f.endings)),
        ("public.mime-type", texts(&[&*f.mime])),
    ];
    out.push(("UTTypeTagSpecification", Value::Dict(tags)));
    Value::Dict(out)
}

/// The sentences of the prompts. Without one macOS ends an app that asks for a
/// device, so what the UI uses has at least a plain one.
fn usage(m: &Meta) -> Vec<(&'static str, Value)> {
    let said = &m.native.media.usage;
    let mut out = Vec::new();
    let camera: &[&'static str] = &["NSCameraUsageDescription"];
    for (kind, said, plain, keys) in [
        ("camera", &said.camera, "uses the camera.", camera),
        (
            "microphone",
            &said.microphone,
            "uses the microphone.",
            &["NSMicrophoneUsageDescription"],
        ),
        (
            "location",
            &said.location,
            "uses your location.",
            &[
                "NSLocationUsageDescription",
                "NSLocationWhenInUseUsageDescription",
            ],
        ),
        (
            "screen",
            &said.screen_capture,
            "captures the screen.",
            &["NSScreenCaptureUsageDescription"],
        ),
    ] {
        if said.trim().is_empty() && !m.uses(kind) {
            continue;
        }
        let sentence = if said.trim().is_empty() {
            format!("{} {plain}", m.product)
        } else {
            said.clone()
        };
        out.extend(keys.iter().map(|k| (*k, text(&sentence))));
    }
    out
}

pub fn info(m: &Meta) -> String {
    let version = m.version.core();
    let category = &m.native.bundle.macos.category;
    let category = match category.trim() {
        full if full.contains('.') => full.to_owned(),
        _ => format!("public.app-category.{}", m.category()),
    };
    let mut out = vec![
        ("CFBundleDevelopmentRegion", text("en")),
        ("CFBundleExecutable", text(m.file_name())),
        ("CFBundleIconFile", text("icon")),
        ("CFBundleIdentifier", text(&m.app_id)),
        ("CFBundleInfoDictionaryVersion", text("6.0")),
        ("CFBundleName", text(&m.product)),
        ("CFBundleDisplayName", text(&m.product)),
        ("CFBundlePackageType", text("APPL")),
        ("CFBundleShortVersionString", text(&version)),
        ("CFBundleVersion", text(&version)),
        ("LSApplicationCategoryType", text(category)),
        ("LSMinimumSystemVersion", text(OLDEST)),
        ("NSHighResolutionCapable", Value::Yes),
        ("NSPrincipalClass", text("NSApplication")),
        ("NSSupportsAutomaticGraphicsSwitching", Value::Yes),
    ];
    if m.native.bundle.macos.agent {
        out.push(("LSUIElement", Value::Yes));
    }
    out.extend(usage(m));
    let mut links = m.native.deep_links.clone();
    links.sort_unstable();
    if !links.is_empty() {
        let kind = Value::Dict(vec![
            ("CFBundleTypeRole", text("Viewer")),
            ("CFBundleURLName", text(&m.app_id)),
            ("CFBundleURLSchemes", texts(&links)),
        ]);
        out.push(("CFBundleURLTypes", Value::List(vec![kind])));
    }
    if !m.files.is_empty() {
        let all = m.files.iter().map(|f| document(m, f)).collect();
        out.push(("CFBundleDocumentTypes", Value::List(all)));
        let own = m.files.iter().filter(|f| known_type(f).is_none());
        let own: Vec<Value> = own.map(|f| exported(m, f)).collect();
        if !own.is_empty() {
            out.push(("UTExportedTypeDeclarations", Value::List(own)));
        }
    }
    Value::Dict(out).plist()
}

/// `Info.plist` for a dev run, which is only there for the identifier.
pub(crate) fn info_of_dev(id: &str, name: &str) -> String {
    Value::Dict(vec![
        ("CFBundleDevelopmentRegion", text("en")),
        ("CFBundleExecutable", text(name)),
        ("CFBundleIdentifier", text(id)),
        ("CFBundleInfoDictionaryVersion", text("6.0")),
        ("CFBundleName", text(name)),
        ("CFBundleDisplayName", text(name)),
        ("CFBundlePackageType", text("APPL")),
        ("CFBundleShortVersionString", text("0.0.0")),
        ("CFBundleVersion", text("0.0.0")),
        ("LSMinimumSystemVersion", text(OLDEST)),
        ("NSHighResolutionCapable", Value::Yes),
        ("NSPrincipalClass", text("NSApplication")),
    ])
    .plist()
}

/// The bundle, with its own name first in every path.
pub(super) fn bundle(making: &Making<'_>, payload: &Payload) -> Result<Tree> {
    let m = making.meta;
    let bad = |e: String| problem("KR7223", "native.icons", e, "");
    let mut tree = Tree::default();
    let contents = format!("{}.app/Contents", m.file_name());
    let resources = format!("{contents}/Resources");
    tree.program(
        &format!("{contents}/MacOS/{}", m.file_name()),
        payload.program.clone(),
    );
    tree.data(&format!("{contents}/Info.plist"), info(m));
    tree.data(&format!("{contents}/PkgInfo"), "APPL????");
    tree.data(
        &format!("{resources}/icon.icns"),
        making.icon.icns().map_err(bad)?,
    );
    for f in &m.files {
        if let Some(name) = f.icon_name() {
            let icon = Icon::read(f.icon.as_deref(), &f.id).map_err(bad)?;
            let icns = icon.icns().map_err(bad)?;
            tree.data(&format!("{resources}/{name}.icns"), icns);
        }
    }
    if making.arch == UNIVERSAL {
        let marker = "{ \"target\": \"darwin-universal\" }\n";
        tree.data(&format!("{resources}/{MARKER}"), marker);
    }
    tree.graft(&resources, &payload.beside);
    Ok(tree)
}

pub(super) fn package(making: &mut Making<'_>, payload: &Payload) -> Result<()> {
    let m = making.meta;
    let tree = bundle(making, payload)?;
    let stage = making.stage("darwin")?;
    tree.write(&stage).map_err(|e| wrote(&stage, &e))?;
    let app = stage.join(format!("{}.app", m.file_name()));
    if !making.sign {
        making.note("the .app has an ad hoc signature on its programs only; sign it on a Mac (krate native sign) for Gatekeeper");
        return archives(making, &app, Some(tree));
    }
    making.sign_app(&app)?;
    if making.notarize {
        making.notarize(&app)?;
    }
    archives(making, &app, None)
}

/// Makes the archives and installers of a bundle. A signature is only on the
/// disk, and in no `tree`.
pub(super) fn archives(making: &mut Making<'_>, app: &Path, tree: Option<Tree>) -> Result<()> {
    let tree = match tree {
        Some(tree) => tree,
        None => {
            let mut tree = Tree::default();
            let name = app.file_name().unwrap_or_default().to_string_lossy();
            tree.disk(&name, app).map_err(|e| wrote(app, &e))?;
            tree
        }
    };
    making.made(Artifact::new(app, "app"));
    let zip = making.named(".zip");
    let mut packed = std::io::Cursor::new(Vec::new());
    tree.zip(&mut packed)
        .and_then(|()| std::fs::write(&zip, packed.into_inner()))
        .map_err(|e| wrote(&zip, &e))?;
    making.made(Artifact::new(&zip, "zip").update());
    if making.wants("dmg") {
        disk_image(making, app)?;
    }
    if making.wants("pkg") {
        installer(making, app)?;
    }
    Ok(())
}

/// What needs a Mac is left out elsewhere, with a note: the archive has the
/// same app.
fn on_a_mac(making: &mut Making<'_>, format: &str, tool: &str) -> bool {
    let here = making.on_mac();
    if !here {
        making.note(format!("no .{format}: it can only be made on macOS ({tool}); package on a Mac, or distribute the .zip"));
    }
    here
}

fn disk_image(making: &mut Making<'_>, app: &Path) -> Result<()> {
    if !on_a_mac(making, "dmg", "hdiutil") {
        return Ok(());
    }
    let mut tool = making.need("hdiutil", "dmg", "hdiutil ships with macOS")?;
    let out = making.named(".dmg");
    let work = tempfile::Builder::new()
        .prefix(".dmg-")
        .tempdir_in(&making.out)
        .map_err(|e| wrote(&out, &e))?;
    let mut tree = Tree::default();
    let name = app.file_name().unwrap_or_default().to_string_lossy();
    tree.disk(&name, app).map_err(|e| wrote(app, &e))?;
    tree.link("Applications", "/Applications");
    tree.write(work.path()).map_err(|e| wrote(&out, &e))?;
    // hdiutil guesses the size of the volume from the blocks of the files, which
    // new ones may not have yet: it then ran out of space. What stays free takes
    // next to nothing in the compressed image.
    let space = tree.space().map_err(|e| wrote(&out, &e))?;
    let size = format!("{}k", (space + space / 4) / 1024 + 32 * 1024);
    tool.args(["create", "-volname", &making.meta.product, "-srcfolder"]);
    tool.arg(work.path())
        .args(["-size", &size, "-ov", "-format", "UDZO"])
        .arg(&out);
    // Another program of the system (Spotlight, a virus scanner) may look at the
    // volume while hdiutil makes it.
    let mut tries = 1;
    let done = loop {
        match making.run(&mut tool) {
            Err(said) if said.contains("Resource busy") && tries < 6 => {
                std::thread::sleep(std::time::Duration::from_secs(tries));
                tries += 1;
            }
            done => break done,
        }
    };
    done.map_err(|said| {
        let message = format!("hdiutil failed: {}", said.trim());
        let hint = "run the command by hand to see the error";
        problem("KR7225", &out.to_string_lossy(), message, hint)
    })?;
    if making.sign {
        making.sign_image(&out)?;
    }
    making.made(Artifact::new(&out, "dmg"));
    Ok(())
}

/// An installer that puts the app into `/Applications`, for managed Macs.
fn installer(making: &mut Making<'_>, app: &Path) -> Result<()> {
    if !on_a_mac(making, "pkg", "pkgbuild") {
        return Ok(());
    }
    let mut tool = making.need("pkgbuild", "pkg", "pkgbuild ships with macOS")?;
    let out = making.named(".pkg");
    let m = making.meta;
    tool.arg("--component").arg(app);
    tool.args(["--install-location", "/Applications"]);
    tool.args(["--identifier", &m.app_id, "--version", &m.version.core()]);
    if making.sign {
        match making.keys.or(&making.keys.installer_identity, INSTALLER) {
            Some(id) => {
                tool.args(["--sign", &id]);
            }
            None => making.note(format!("the .pkg has no signature: pass --installer-identity \"Developer ID Installer: Name (TEAMID)\" or set {INSTALLER}")),
        }
    }
    tool.arg(&out);
    making.run(&mut tool).map_err(|said| {
        let message = format!("pkgbuild failed: {}", said.trim());
        let hint = "run the command by hand to see the error";
        problem("KR7225", &out.to_string_lossy(), message, hint)
    })?;
    making.made(Artifact::new(&out, "pkg"));
    Ok(())
}
