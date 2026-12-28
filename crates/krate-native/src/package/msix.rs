//! MSIX packages, which Windows installs itself: a zip archive with a manifest
//! and a list of the hashes of all blocks of its files.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use krate_native_embed::resources::xml;
use krate_native_proto::toast;

use super::icons::Icon;
use super::meta::{FileType, Meta};
use super::tree::{Entry, Tree};
use super::{Result, problem};

const BLOCK: usize = 64 << 10;
const MANIFEST: &str = "AppxManifest.xml";
const BLOCKS: &str = "AppxBlockMap.xml";
const TYPES: &str = "[Content_Types].xml";
const LOGOS: [(&str, u32); 3] = [
    ("Assets/StoreLogo.png", 50),
    ("Assets/Square44x44Logo.png", 44),
    ("Assets/Square150x150Logo.png", 150),
];

/// Who the package says it is. The Microsoft Store gives an app its own names.
pub struct Identity {
    pub name: String,
    pub publisher: String,
    pub publisher_name: String,
}

impl Identity {
    /// For packages that people download, signed with a certificate whose
    /// subject is the publisher.
    pub fn of(m: &Meta) -> Result<Self> {
        if m.native.bundle.windows.publisher.is_empty() {
            let hint = "set native.bundle.windows.publisher to the subject of your signing certificate, for example \"CN=Acme Inc\"";
            let message = "an MSIX package needs a publisher";
            let at = "native.bundle.windows.publisher";
            return Err(problem("KR7229", at, message, hint));
        }
        let mut name = m.app_id.replace('_', "-");
        name.truncate(50);
        let name = name.trim_end_matches(['.', '-']);
        Ok(Self {
            name: format!("{name:x<3}"),
            publisher: m.publisher_subject(),
            publisher_name: m.publisher_name(),
        })
    }
}

fn logo_of(f: &FileType) -> Option<String> {
    let icon = f.icon.as_ref();
    icon.map(|_| format!("Assets/FileType-{}.png", f.id))
}

fn manifest(m: &Meta, who: &Identity, arch: &str) -> String {
    let (product, program) = (xml(&m.product), xml(&format!("{}.exe", m.file_name())));
    let arch = if arch == "arm64" { "arm64" } else { "x64" };
    let mut more = String::new();
    // Links of the app, and the one that a click on a notification opens.
    let own = toast::scheme(&m.app_id);
    for scheme in m.native.deep_links.iter().chain([&own]) {
        let _ = write!(
            more,
            r#"        <uap3:Extension Category="windows.protocol" EntryPoint="Windows.FullTrustApplication" Executable="{program}">
          <uap3:Protocol Name="{}" Parameters="&quot;%1&quot;">
            <uap:DisplayName>{product}</uap:DisplayName>
          </uap3:Protocol>
        </uap3:Extension>
"#,
            xml(scheme)
        );
    }
    for f in &m.files {
        let logo = logo_of(f).map(|l| {
            let path = l.replace('/', "\\");
            format!("            <uap:Logo>{path}</uap:Logo>\n")
        });
        let endings = f.endings.iter().map(|e| {
            let (mime, ending) = (xml(&f.mime), xml(e));
            format!("              <uap:FileType ContentType=\"{mime}\">.{ending}</uap:FileType>\n")
        });
        let _ = write!(
            more,
            r#"        <uap:Extension Category="windows.fileTypeAssociation">
          <uap:FileTypeAssociation Name="{}">
            <uap:DisplayName>{}</uap:DisplayName>
{}            <uap:SupportedFileTypes>
{}            </uap:SupportedFileTypes>
          </uap:FileTypeAssociation>
        </uap:Extension>
"#,
            f.id.chars().take(50).collect::<String>(),
            xml(&f.name),
            logo.unwrap_or_default(),
            endings.collect::<String>()
        );
    }
    let devices = [
        ("camera", "webcam"),
        ("microphone", "microphone"),
        ("location", "location"),
    ];
    let devices = devices.iter().filter(|(kind, _)| m.uses(kind));
    let devices = devices.map(|(_, name)| format!("    <DeviceCapability Name=\"{name}\"/>\n"));
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
         xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
         xmlns:uap3="http://schemas.microsoft.com/appx/manifest/uap/windows10/3"
         xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
         IgnorableNamespaces="uap uap3 rescap">
  <Identity Name="{name}" Publisher="{publisher}" Version="{version}" ProcessorArchitecture="{arch}"/>
  <Properties>
    <DisplayName>{product}</DisplayName>
    <PublisherDisplayName>{publisher_name}</PublisherDisplayName>
    <Logo>Assets\StoreLogo.png</Logo>
  </Properties>
  <Dependencies>
    <TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.17763.0" MaxVersionTested="10.0.22631.0"/>
  </Dependencies>
  <Resources>
    <Resource Language="en-us"/>
  </Resources>
  <Applications>
    <Application Id="App" Executable="{program}" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="{product}" Description="{product}" BackgroundColor="transparent"
                          Square150x150Logo="Assets\Square150x150Logo.png" Square44x44Logo="Assets\Square44x44Logo.png"/>
      <Extensions>
{more}      </Extensions>
    </Application>
  </Applications>
  <Capabilities>
    <rescap:Capability Name="runFullTrust"/>
{devices}  </Capabilities>
</Package>
"#,
        name = xml(&who.name),
        publisher = xml(&who.publisher),
        version = m.version.windows().map(|n| n.to_string()).join("."),
        publisher_name = xml(&who.publisher_name),
        devices = devices.collect::<String>(),
    )
}

fn content_type(ending: &str) -> &'static str {
    match ending {
        "png" => "image/png",
        "exe" | "dll" => "application/x-msdownload",
        "json" | "map" => "application/json",
        "js" | "mjs" => "text/javascript",
        "html" => "text/html",
        "css" => "text/css",
        "svg" => "image/svg+xml",
        "xml" => "application/xml",
        "txt" => "text/plain",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn content_types<'n>(names: impl Iterator<Item = &'n str>) -> String {
    let (mut endings, mut whole) = (BTreeSet::new(), Vec::new());
    for name in names {
        let file = name.rsplit('/').next().unwrap_or(name);
        match file.rsplit_once('.') {
            Some((_, ending)) if !ending.is_empty() => {
                endings.insert(ending.to_lowercase());
            }
            _ => whole.push(name),
        }
    }
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\n",
    );
    for e in &endings {
        let (ending, kind) = (xml(e), content_type(e));
        let _ = writeln!(
            out,
            "  <Default Extension=\"{ending}\" ContentType=\"{kind}\"/>"
        );
    }
    let mut set = |name: &str, kind: &str| {
        let name = xml(&encoded(name));
        let _ = writeln!(
            out,
            "  <Override PartName=\"/{name}\" ContentType=\"{kind}\"/>"
        );
    };
    for name in whole {
        set(name, "application/octet-stream");
    }
    set(MANIFEST, "application/vnd.ms-appx.manifest+xml");
    set(BLOCKS, "application/vnd.ms-appx.blockmap+xml");
    out + "</Types>\n"
}

/// The name of a file in the archive, where most signs stand as `%20`.
fn encoded(name: &str) -> String {
    if name == TYPES {
        return name.into();
    }
    let mut out = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/!$&'()*+,;=@".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

const LOCAL: usize = 30;

/// The hashes of all blocks of the files.
fn block_map<'f>(files: impl Iterator<Item = (&'f str, &'f [u8])>) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<BlockMap xmlns=\"http://schemas.microsoft.com/appx/2010/blockmap\" HashMethod=\"http://www.w3.org/2001/04/xmlenc#sha256\">\n",
    );
    for (name, data) in files {
        let head = LOCAL + encoded(name).len();
        let name = xml(&name.replace('/', "\\"));
        let size = data.len();
        let _ = writeln!(
            out,
            "  <File Name=\"{name}\" Size=\"{size}\" LfhSize=\"{head}\">"
        );
        for block in data.chunks(BLOCK) {
            let hash = ring::digest::digest(&ring::digest::SHA256, block);
            let _ = writeln!(out, "    <Block Hash=\"{}\"/>", STANDARD.encode(hash));
        }
        out.push_str("  </File>\n");
    }
    out + "</BlockMap>\n"
}

/// A zip archive of files that are not compressed. `signtool` writes its list
/// again with exactly these versions and no more fields, and Windows refuses a
/// package whose two descriptions of a file differ.
pub fn stored(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut list) = (Vec::new(), Vec::new());
    let number = |n: usize| u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes();
    let short = |n: usize| u16::try_from(n).unwrap_or(u16::MAX).to_le_bytes();
    for (name, data) in files {
        let name = encoded(name);
        let at = out.len();
        let mut crc = flate2::Crc::new();
        crc.update(data);
        // Needs version 2.0, no flags, stored, midnight of 1980-01-01.
        let mut head = vec![20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0];
        head.extend(crc.sum().to_le_bytes());
        head.extend(number(data.len()));
        head.extend(number(data.len()));
        head.extend(short(name.len()));
        head.extend([0, 0]);
        out.extend(b"PK\x03\x04");
        out.extend(&head);
        out.extend(name.as_bytes());
        out.extend(*data);
        // Made by version 4.5.
        list.extend(b"PK\x01\x02\x2d\0");
        list.extend(&head);
        list.extend([0; 10]);
        list.extend(number(at));
        list.extend(name.as_bytes());
    }
    let at = out.len();
    out.extend(&list);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(short(files.len()));
    out.extend(short(files.len()));
    out.extend(number(list.len()));
    out.extend(number(at));
    out.extend([0, 0]);
    out
}

/// Puts packages of one app for several processors into a bundle, which says
/// where in it each package begins.
pub fn bundle(m: &Meta, who: &Identity, packages: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let version = m.version.windows().map(|n| n.to_string()).join(".");
    let types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="msix" ContentType="application/vnd.ms-appx"/>
  <Override PartName="/AppxMetaData/AppxBundleManifest.xml" ContentType="application/vnd.ms-appx.bundlemanifest+xml"/>
  <Override PartName="/AppxBlockMap.xml" ContentType="application/vnd.ms-appx.blockmap+xml"/>
</Types>
"#;
    let named = packages.iter().map(|(arch, data)| {
        let name = format!("{}_{version}_{arch}.msix", who.name);
        (*arch, name, data)
    });
    let named: Vec<_> = named.collect();
    let mut manifest = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Bundle xmlns=\"http://schemas.microsoft.com/appx/2013/bundle\" SchemaVersion=\"6.0.0.0\">\n  <Identity Name=\"{}\" Publisher=\"{}\" Version=\"{version}\"/>\n  <Packages>\n",
        xml(&who.name),
        xml(&who.publisher)
    );
    let mut at = LOCAL + TYPES.len() + types.len();
    for (arch, name, data) in &named {
        at += LOCAL + encoded(name).len();
        let _ = write!(
            manifest,
            "    <Package Type=\"application\" Version=\"{version}\" Architecture=\"{arch}\" FileName=\"{}\" Offset=\"{at}\" Size=\"{}\">\n      <Resources>\n        <Resource Language=\"en-us\"/>\n      </Resources>\n    </Package>\n",
            xml(name),
            data.len()
        );
        at += data.len();
    }
    manifest.push_str("  </Packages>\n</Bundle>\n");
    let blocks = block_map(named.iter().map(|(_, n, d)| (&**n, &***d)));
    let mut all: Vec<(&str, &[u8])> = vec![(TYPES, types.as_bytes())];
    all.extend(named.iter().map(|(_, n, d)| (&**n, &***d)));
    all.push(("AppxMetaData/AppxBundleManifest.xml", manifest.as_bytes()));
    all.push((BLOCKS, blocks.as_bytes()));
    stored(&all)
}

/// Makes a package of the files of an installed app. It has no signature.
pub fn write(m: &Meta, who: &Identity, arch: &str, icon: &Icon, app: &Tree) -> Result<Vec<u8>> {
    let mut files = BTreeMap::new();
    for (name, entry) in app.all() {
        if !matches!(entry, Entry::Dir) {
            let data = entry
                .read()
                .map_err(|e| problem("KR7220", name, e.to_string(), ""))?;
            files.insert(name.to_owned(), data);
        }
    }
    let bad = |e: String| problem("KR7223", "native.icons", e, "");
    for (name, size) in LOGOS {
        files.insert(name.into(), icon.png(size).map_err(bad)?);
    }
    for f in &m.files {
        if let Some(name) = logo_of(f) {
            let icon = Icon::read(f.icon.as_deref(), &f.id).map_err(bad)?;
            files.insert(name, icon.png(44).map_err(bad)?);
        }
    }
    files.insert(MANIFEST.into(), manifest(m, who, arch).into_bytes());
    let types = content_types(files.keys().map(String::as_str)).into_bytes();
    let blocks = block_map(files.iter().map(|(n, d)| (&**n, &**d))).into_bytes();
    let mut all: Vec<(&str, &[u8])> = vec![(TYPES, &types)];
    all.extend(files.iter().map(|(n, d)| (&**n, &**d)));
    all.push((BLOCKS, &blocks));
    Ok(stored(&all))
}
