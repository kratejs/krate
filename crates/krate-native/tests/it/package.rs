//! Every format is opened again here, on every system. The programs are samples
//! that can carry an app and do not run.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use krate_config::gotype::NilVec;
use krate_config::native::{NativeConfig, NativeFileAssociation};
use krate_native::package::{Package, Packaged};
use krate_native_embed::{Archive, Packer, exe, samples, sha256};

const GO: &[u8] = b"the program of the Go host";

/// The program of the Go host, which begins as those of the system do.
fn go(os: &str) -> Vec<u8> {
    let begin: &[u8] = match os {
        "darwin" => b"\xcf\xfa\xed\xfe",
        "windows" => b"MZ",
        _ => b"\x7fELF",
    };
    [begin, GO].concat()
}

pub struct App {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub native: NativeConfig,
    /// The app may update itself.
    pub updater: bool,
    /// The app has a Rust host too.
    pub rust: bool,
    /// The app shows its pages in the native renderer.
    pub renderer: bool,
    /// A file of the app.
    pub data: Vec<u8>,
    /// The targets whose release has compiled page scripts.
    pub logic: Vec<&'static str>,
}

/// What a release for a target leaves in `out`.
pub fn app() -> App {
    let dir = tempfile::Builder::new().prefix("p\u{e4}ck #1 ").tempdir();
    let dir = dir.expect("a directory");
    let root = dir.path().to_owned();
    let mut native = NativeConfig {
        app_id: "com.acme.notes".into(),
        product_name: "Acme & Notes".into(),
        version: "1.2.0-beta.1".into(),
        deep_links: vec!["acme".into()],
        file_associations: vec![NativeFileAssociation {
            ext: NilVec(Some(vec!["note".into()])),
            name: "Acme <Note>".into(),
            ..NativeFileAssociation::default()
        }],
        ..NativeConfig::default()
    };
    native.bundle.windows.publisher = "CN=Acme Inc, C=DE".into();
    native.bundle.linux.homepage = "https://acme.example".into();
    native.bundle.linux.description = "Notes for all.\n\nAnd more.".into();
    App {
        _dir: dir,
        root,
        native,
        updater: false,
        rust: false,
        renderer: false,
        data: Vec::new(),
        logic: Vec::new(),
    }
}

impl App {
    /// Writes a release for a target.
    pub fn version(&mut self, version: &str) {
        self.native.version = version.into();
    }

    pub fn built(&self, os: &str, arch: &str) {
        let ending = if os == "windows" { ".exe" } else { "" };
        let mut pack = Packer::default();
        let manifest = format!(
            r#"{{{}"appId":"com.acme.notes","productName":"Acme & Notes","version":"{}",
            "gohost":{{"binary":"gohost/krate-gohost{ending}","sha256":"{}"}},
            "permissions":["notify","net"{}],{}"strictPermissions":true,"media":{{"uses":["camera"]}}}}"#,
            if self.renderer {
                r#""renderer":"native","#
            } else {
                ""
            },
            self.native.version,
            sha256(&go(os)),
            if self.updater { ",\"updater\"" } else { "" },
            if self.updater {
                r#""updater":{"url":"https://a.example","publicKey":"k"},"#
            } else {
                ""
            },
        );
        let manifest = if self.rust {
            let hash = sha256(&go(os));
            let host = format!(
                r#"{{"rusthost":{{"binary":"rusthost/krate-rusthost{ending}","sha256":"{hash}"}},"#
            );
            let name = format!("rusthost/krate-rusthost{ending}");
            pack.add(&name, &go(os)).expect("packed");
            manifest.replacen('{', &host, 1)
        } else {
            manifest
        };
        pack.add("app.json", manifest.as_bytes()).expect("packed");
        pack.add(&format!("gohost/krate-gohost{ending}"), &go(os))
            .expect("packed");
        pack.add("dist/data.bin", &self.data).expect("packed");
        pack.add("dist/index.html", b"<h1>hi</h1>").expect("packed");
        if self.logic.contains(&arch) {
            pack.add("logic.json", b"{}").expect("packed");
            let ending = match os {
                "windows" => "krate_app_logic.dll",
                "darwin" => "libkrate_app_logic.dylib",
                _ => "libkrate_app_logic.so",
            };
            pack.add(&format!("logic/{ending}"), &samples::program(os, arch))
                .expect("packed");
        }
        let mut program = samples::program(os, arch);
        let archive = pack.finish().expect("an archive");
        exe::attach(&mut program, &archive, "com.acme.notes").expect("attached");
        let dir = self.root.join(format!("out/{os}-{arch}"));
        std::fs::create_dir_all(&dir).expect("a directory");
        std::fs::write(dir.join(format!("Acme & Notes{ending}")), program).expect("written");
        // As the report of a build would name it.
        let report = format!(
            r#"{{"targets":[{{"target":"{os}/{arch}","binary":"{os}-{arch}/Acme & Notes{ending}","size":1}}]}}"#
        );
        std::fs::write(self.root.join("out/report.json"), report).expect("written");
    }

    pub fn package(&self, os: &str, arch: &str, formats: &[&str]) -> Packaged {
        self.package_with(os, arch, formats, None)
            .unwrap_or_else(|e| panic!("{e:#?}"))
    }

    pub fn package_with(
        &self,
        os: &str,
        arch: &str,
        formats: &[&str],
        tools: Option<&Path>,
    ) -> Result<Packaged, Vec<krate_diag::Diagnostic>> {
        let package = Package {
            out: self.root.join("out"),
            os: os.into(),
            arch: arch.into(),
            formats: formats.iter().map(|f| (*f).to_owned()).collect(),
            base_url: String::new(),
            tools: Some(tools.map(Into::into).unwrap_or_default()),
            ..Package::default()
        };
        package.run(&self.root, &self.native)
    }
}

pub fn made(done: &Packaged, format: &str) -> PathBuf {
    let found = done.artifacts.iter().find(|a| a.format == format);
    found.unwrap_or_else(|| panic!("no {format}")).path.clone()
}

/// What this machine's programs are for.
pub fn here() -> (String, String) {
    let t = krate_native::app::Target::default();
    (t.os, t.arch)
}

type Files = BTreeMap<String, (u32, Vec<u8>)>;

fn untar(data: &[u8]) -> Files {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(data));
    let entries = tar.entries().expect("a tar").map(|e| {
        let mut e = e.expect("an entry");
        let mode = e.header().mode().expect("a mode");
        let link = e.link_name().expect("a name");
        let mut data =
            link.map_or_else(Vec::new, |l| l.to_string_lossy().into_owned().into_bytes());
        e.read_to_end(&mut data).expect("read");
        let name = e.path().expect("a path").to_string_lossy().into_owned();
        let name = name.trim_start_matches("./").trim_end_matches('/');
        (name.to_owned(), (mode, data))
    });
    entries.collect()
}

fn text(files: &Files, name: &str) -> String {
    let (_, data) = files.get(name).unwrap_or_else(|| panic!("no {name}"));
    String::from_utf8(data.clone()).expect("a text")
}

/// The program of a package has its app, but the Go host is beside it.
fn check_program(program: &[u8], beside: &[u8]) {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join("program");
    std::fs::write(&path, program).expect("written");
    let app = Archive::of_program(&path)
        .expect("readable")
        .expect("an app");
    assert!(app.has("dist/index.html"));
    assert!(!app.names().any(|n| n.starts_with("gohost")));
    let json: serde_json::Value =
        serde_json::from_slice(&app.read("app.json").expect("there")).expect("JSON");
    let binary = json["gohost"]["binary"].as_str().expect("a path");
    assert!(binary.starts_with("host/krate-gohost"));
    assert!(json["gohost"]["sha256"].is_null());
    assert!(beside.ends_with(GO));
}

mod linux {
    use super::*;

    #[test]
    fn a_rust_host_is_beside_the_program_too() {
        let mut app = app();
        app.rust = true;
        app.built("linux", "amd64");
        let done = app.package("linux", "amd64", &["tgz"]);
        let files = untar(&std::fs::read(made(&done, "tar.gz")).expect("there"));
        check_program(&files["acme-notes"].1, &files["host/krate-gohost"].1);
        let (mode, rust) = &files["host/krate-rusthost"];
        assert!(rust.ends_with(GO) && mode & 0o111 != 0);
        let program = app.root.join("program");
        std::fs::write(&program, &files["acme-notes"].1).expect("written");
        let inside = Archive::of_program(&program).expect("readable");
        let inside = inside.expect("an app");
        assert!(!inside.names().any(|n| n.starts_with("rusthost")));
        let json = inside.read("app.json").expect("there");
        let json: serde_json::Value = serde_json::from_slice(&json).expect("JSON");
        assert_eq!(json["rusthost"]["binary"], "host/krate-rusthost");
    }

    #[test]
    fn a_debian_package() {
        let app = app();
        let (os, arch) = (
            "linux",
            std::env::consts::ARCH
                .replace("x86_64", "amd64")
                .replace("aarch64", "arm64"),
        );
        app.built(os, &arch);
        let done = app.package(os, &arch, &["deb"]);
        let deb = made(&done, "deb");
        assert!(deb.ends_with(format!("acme-notes_1.2.0~beta.1_{arch}.deb")));
        let data = std::fs::read(&deb).expect("there");
        assert!(data.starts_with(b"!<arch>\ndebian-binary   "));
        let mut parts = Vec::new();
        let mut at = 8;
        while at < data.len() {
            let head = std::str::from_utf8(&data[at..at + 60]).expect("a head");
            assert!(head.ends_with("`\n"));
            let len: usize = head[48..58].trim().parse().expect("a size");
            parts.push((head[..16].trim().to_owned(), &data[at + 60..at + 60 + len]));
            at += 60 + len + len % 2;
        }
        let names: Vec<&str> = parts.iter().map(|(n, _)| &**n).collect();
        assert_eq!(names, ["debian-binary", "control.tar.gz", "data.tar.gz"]);
        assert_eq!(parts[0].1, b"2.0\n");
        let (about, files) = (untar(parts[1].1), untar(parts[2].1));
        let control = text(&about, "control");
        for line in [
            "Package: acme-notes",
            "Version: 1.2.0~beta.1",
            "Maintainer: Acme Inc <noreply@acme.com>",
            "Depends: libwebkit2gtk-4.1-0, libgtk-3-0",
            "Description: Acme & Notes",
            " .",
            " And more.",
        ] {
            assert!(control.lines().any(|l| l == line), "{line}\n{control}");
        }
        let sums = text(&about, "md5sums");
        assert!(sums.contains("  usr/lib/acme-notes/acme-notes\n"));
        let (mode, program) = &files["usr/lib/acme-notes/acme-notes"];
        let (host_mode, host) = &files["usr/lib/acme-notes/host/krate-gohost"];
        assert_eq!((*mode, *host_mode), (0o755, 0o755));
        check_program(program, host);
        assert_eq!(
            text(&files, "usr/bin/acme-notes"),
            "../lib/acme-notes/acme-notes"
        );
        let entry = text(&files, "usr/share/applications/com.acme.notes.desktop");
        assert!(entry.contains("\nExec=/usr/bin/acme-notes %U\n"), "{entry}");
        assert!(
            entry.contains("\nMimeType=x-scheme-handler/acme;application/x-acme-notes-note;\n")
        );
        let mime = text(&files, "usr/share/mime/packages/com.acme.notes.xml");
        assert!(mime.contains("<comment>Acme &lt;Note&gt;</comment>"));
        let info = text(&files, "usr/share/metainfo/com.acme.notes.metainfo.xml");
        assert!(info.contains("<p>And more.</p>") && info.contains("version=\"1.2.0-beta.1\""));
        assert!(files.contains_key("usr/share/icons/hicolor/512x512/apps/acme-notes.png"));

        // The tools of the system, where they are.
        if let Ok(out) = Command::new("dpkg-deb").arg("--info").arg(&deb).output() {
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let to = app.root.join("unpacked");
            let out = Command::new("dpkg-deb")
                .arg("-x")
                .arg(&deb)
                .arg(&to)
                .output();
            assert!(out.expect("runs").status.success());
            let program = std::fs::read(to.join("usr/bin/acme-notes")).expect("the link works");
            check_program(&program, &go(os));
        }
        for (tool, file) in [
            (
                "desktop-file-validate",
                "applications/com.acme.notes.desktop",
            ),
            ("xmllint", "metainfo/com.acme.notes.metainfo.xml"),
        ] {
            let file = app.root.join("unpacked/usr/share").join(file);
            if let Ok(out) = Command::new(tool).arg(&file).output()
                && file.is_file()
            {
                let said = String::from_utf8_lossy(&out.stdout);
                assert!(out.status.success(), "{tool}: {said}");
            }
        }
    }

    #[test]
    fn an_rpm_package() {
        let app = app();
        let (os, arch) = (
            "linux",
            std::env::consts::ARCH
                .replace("x86_64", "amd64")
                .replace("aarch64", "arm64"),
        );
        app.built(os, &arch);
        let rpm = made(&app.package(os, &arch, &["rpm"]), "rpm");
        let data = std::fs::read(&rpm).expect("there");
        assert!(data.starts_with(&[0xed, 0xab, 0xee, 0xdb]));
        let number =
            |at: usize| u32::from_be_bytes(data[at..at + 4].try_into().expect("four")) as usize;
        // The end of a header, and the values of its tags.
        let header = |at: usize| {
            assert_eq!(data[at..at + 4], [0x8e, 0xad, 0xe8, 1]);
            let (entries, size) = (number(at + 8), number(at + 12));
            let store = at + 16 + entries * 16;
            let mut tags = BTreeMap::new();
            for i in 0..entries {
                let e = at + 16 + i * 16;
                tags.insert(number(e), (store + number(e + 8), number(e + 12)));
            }
            (store + size, tags)
        };
        let (end, digests) = header(96);
        let start = end.next_multiple_of(8);
        let (payload, about) = header(start);
        let words = |tags: &BTreeMap<usize, (usize, usize)>, tag: usize| {
            let (at, count) = tags[&tag];
            let texts = data[at..].split(|b| *b == 0).take(count);
            texts
                .map(|t| String::from_utf8_lossy(t).into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(words(&digests, 273), [sha256(&data[start..payload])]);
        assert_eq!(words(&about, 5092), [sha256(&data[payload..])]);
        assert_eq!(number(digests[&1000].0), data.len() - start);
        assert_eq!(words(&about, 1000), ["acme-notes"]);
        assert_eq!(words(&about, 1001), ["1.2.0~beta.1"]);
        assert!(words(&about, 1049).contains(&"webkit2gtk4.1".to_owned()));
        let mut cpio = Vec::new();
        let mut gz = flate2::read::GzDecoder::new(&data[payload..]);
        gz.read_to_end(&mut cpio).expect("unpacked");
        assert_eq!(number(digests[&1007].0), cpio.len());
        assert!(cpio.starts_with(b"070701"));
        let find = |name: &[u8]| cpio.windows(name.len()).any(|w| w == name);
        assert!(find(b"./usr/lib/acme-notes/host/krate-gohost\0") && find(GO));
        assert!(find(b"TRAILER!!!"));
        if let Ok(out) = Command::new("rpm")
            .args(["-qlvp", "--nosignature"])
            .arg(&rpm)
            .output()
        {
            let said = String::from_utf8_lossy(&out.stdout).into_owned();
            let failed = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{failed}");
            assert!(
                said.contains("/usr/bin/acme-notes -> ../lib/acme-notes/acme-notes"),
                "{said}"
            );
            let out = Command::new("rpm")
                .args(["-K", "--nosignature"])
                .arg(&rpm)
                .output();
            let out = out.expect("runs");
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
        }
    }

    #[test]
    fn projects_for_flatpak_and_snap() {
        let app = app();
        let (os, arch) = (
            "linux",
            std::env::consts::ARCH
                .replace("x86_64", "amd64")
                .replace("aarch64", "arm64"),
        );
        app.built(os, &arch);
        let done = app.package(os, &arch, &["flatpak", "snap", "tgz"]);
        let manifest = std::fs::read_to_string(made(&done, "flatpak-manifest")).expect("there");
        for line in [
            "app-id: com.acme.notes",
            "command: acme-notes",
            "  - \"--share=network\"",
            "  - \"--talk-name=org.freedesktop.Notifications\"",
            "  - \"--filesystem=xdg-run/pipewire-0\"",
        ] {
            assert!(manifest.lines().any(|l| l == line), "{line}\n{manifest}");
        }
        assert!(!manifest.contains("StatusNotifier"));
        let sources = std::fs::read(made(&done, "flatpak-sources")).expect("there");
        let flathub = std::fs::read_to_string(made(&done, "flathub-manifest")).expect("there");
        assert!(flathub.contains(&sha256(&sources)));
        let files = untar(&sources);
        check_program(
            &files["files/acme-notes"].1,
            &files["files/host/krate-gohost"].1,
        );
        let snap = std::fs::read_to_string(made(&done, "snapcraft-yaml")).expect("there");
        assert!(
            snap.contains("name: acme-notes\n") && snap.contains("      - camera\n"),
            "{snap}"
        );
        assert!(done.notes.iter().any(|n| n.contains("flatpak-builder")));
        assert!(done.notes.iter().any(|n| n.contains("snapcraft")));
        let flat = untar(&std::fs::read(made(&done, "tar.gz")).expect("there"));
        check_program(&flat["acme-notes"].1, &flat["host/krate-gohost"].1);
        let update: Vec<_> = done.artifacts.iter().filter(|a| a.update).collect();
        assert_eq!(update.len(), 1);
    }

    /// What `readelf` and a trace of the loader name, and nothing of WebKit.
    #[test]
    fn an_app_of_the_native_renderer_depends_on_what_its_shell_loads() {
        let mut app = app();
        app.renderer = true;
        let (os, arch) = (
            "linux",
            std::env::consts::ARCH
                .replace("x86_64", "amd64")
                .replace("aarch64", "arm64"),
        );
        app.built(os, &arch);
        let done = app.package(os, &arch, &["deb", "rpm", "flatpak", "snap"]);
        let data = std::fs::read(made(&done, "deb")).expect("there");
        let start = data
            .windows(14)
            .position(|w| w == b"control.tar.gz")
            .expect("the control part");
        let len: usize = std::str::from_utf8(&data[start + 48..start + 58])
            .expect("a head")
            .trim()
            .parse()
            .expect("a size");
        let control = text(&untar(&data[start + 60..start + 60 + len]), "control");
        let depends = "Depends: libc6, libgcc-s1, libfontconfig1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon-x11-0";
        assert!(control.lines().any(|l| l == depends), "{control}");
        assert!(control.contains("Recommends: xdg-desktop-portal | zenity | kdialog\n"));
        let rpm = std::fs::read(made(&done, "rpm")).expect("there");
        let has = |name: &str| rpm.windows(name.len()).any(|w| w == name.as_bytes());
        assert!(has("libxkbcommon-x11.so.0()(64bit)\0") && has("libX11.so.6()(64bit)\0"));
        assert!(!has("webkit2gtk") && !has("gtk3"));
        let snap = std::fs::read_to_string(made(&done, "snapcraft-yaml")).expect("there");
        assert!(snap.contains("      - libxkbcommon-x11-0\n"), "{snap}");
        assert!(!snap.contains("webkit"), "{snap}");
        let flatpak = std::fs::read_to_string(made(&done, "flatpak-manifest")).expect("there");
        assert!(flatpak.contains("\"--socket=x11\""), "{flatpak}");
        for gone in ["wayland", "fallback-x11", "device=dri"] {
            assert!(!flatpak.contains(gone), "{gone}\n{flatpak}");
        }
    }

    #[cfg(unix)]
    /// The tool is a script that leaves its arguments in the file.
    #[test]
    fn an_app_image_needs_its_tool() {
        let app = app();
        let (os, arch) = (
            "linux",
            std::env::consts::ARCH
                .replace("x86_64", "amd64")
                .replace("aarch64", "arm64"),
        );
        app.built(os, &arch);
        let refused = app.package_with(os, &arch, &["appimage"], None).err();
        assert_eq!(refused.expect("refused")[0].code.as_str(), "KR7221");
        let tools = app.root.join("tools");
        std::fs::create_dir(&tools).expect("a directory");
        let tool = tools.join("appimagetool");
        crate::common::script(
            &tool,
            "#!/bin/sh\n[ -x \"$1/AppRun\" ] || exit 3\necho \"$ARCH\" > \"$2\"\n",
        );
        let done = app
            .package_with(os, &arch, &["appimage"], Some(&tools))
            .expect("made");
        let out = std::fs::read_to_string(made(&done, "appimage")).expect("there");
        assert_eq!(out.trim(), std::env::consts::ARCH);
    }
}

#[test]
fn packages_for_windows() {
    let app = app();
    app.built("windows", "amd64");
    let done = app.package("windows", "amd64", &["msix"]);
    check_msix(&std::fs::read(made(&done, "msix")).expect("there"));
    let zip = std::fs::File::open(made(&done, "zip")).expect("there");
    let mut zip = zip::ZipArchive::new(zip).expect("a zip");
    let mut read = |name: &str| {
        let mut data = Vec::new();
        let mut f = zip.by_name(name).expect(name);
        f.read_to_end(&mut data).expect("read");
        data
    };
    let program = read("Acme & Notes/Acme & Notes.exe");
    check_program(&program, &read("Acme & Notes/host/krate-gohost.exe"));
    assert!(read("Acme & Notes/icon.ico").starts_with(&[0, 0, 1, 0]));

    // The installer, where its tool is.
    let refused = app.package_with("windows", "amd64", &["nsis"], None).err();
    let script = app.root.join("out/packages/windows-amd64/installer.nsi");
    assert_eq!(refused.expect("refused")[0].code.as_str(), "KR7221");
    assert!(!script.exists());
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path).chain([r"C:\Program Files (x86)\NSIS".into()]);
    let tool = format!("makensis{}", std::env::consts::EXE_SUFFIX);
    let Some(tools) = found.into_iter().find(|d| d.join(&tool).is_file()) else {
        assert!(
            std::env::var_os("KRATE_REQUIRE_NSIS").is_none(),
            "no makensis"
        );
        return;
    };
    let done = app.package_with("windows", "amd64", &["nsis"], Some(&tools));
    let done = done.unwrap_or_else(|e| panic!("{e:#?}"));
    let setup = std::fs::read(made(&done, "nsis")).expect("there");
    assert!(setup.starts_with(b"MZ"));
    let script = std::fs::read_to_string(&script).expect("kept");
    for line in [
        r#"!define APPNAME "Acme & Notes""#,
        "  Call EnsureWebView2",
        r#"  WriteRegStr HKCR "acme" "URL Protocol" """#,
        r#"  WriteRegStr HKCR "com.acme.notes.file.note\shell\open\command" "" '"$INSTDIR\${APPEXE}" "%1"'"#,
    ] {
        assert!(script.lines().any(|l| l == line), "{line}\n{script}");
    }
}

#[test]
fn an_app_for_both_processors_of_macs() {
    let app = app();
    app.built("darwin", "arm64");
    let one = app.package_with("darwin", "universal", &[], None).err();
    assert!(one.expect("refused")[0].hint.contains("darwin/amd64"));
    app.built("darwin", "amd64");
    std::fs::remove_file(app.root.join("out/report.json")).expect("removed");
    let done = app.package("darwin", "universal", &["app"]);
    let contents = made(&done, "app").join("Contents");
    let read = |p: &str| std::fs::read(contents.join(p)).expect(p);
    let program = read("MacOS/Acme & Notes");
    assert!(program.starts_with(&[0xca, 0xfe, 0xba, 0xbe]));
    check_program(&program, &read("Resources/host/krate-gohost"));
    let marker = String::from_utf8(read("Resources/krate-dist.json")).expect("a text");
    assert!(marker.contains("darwin-universal"));
    let info = String::from_utf8(read("Info.plist")).expect("a text");
    for part in [
        "<string>Acme &amp; Notes</string>",
        "<key>NSCameraUsageDescription</key>",
        "<string>com.acme.notes.filetype.note</string>",
        "<key>CFBundleShortVersionString</key>\n\t<string>1.2.0</string>",
    ] {
        assert!(info.contains(part), "{part}\n{info}");
    }
    let zip = made(&done, "zip");
    assert!(zip.ends_with("acme-notes-1.2.0-beta.1-darwin-universal.zip"));
}

/// The block map has the hash of every block, and the archive has nothing that
/// `signtool` would write in another way.
fn check_msix(data: &[u8]) {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(data)).expect("a zip");
    let mut files = BTreeMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).expect("a file");
        assert_eq!(f.compression(), zip::CompressionMethod::Stored);
        let mut data = Vec::new();
        f.read_to_end(&mut data).expect("read, with its checksum");
        files.insert(f.name().expect("a name").into_owned(), data);
    }
    let text = |name: &str| String::from_utf8(files[name].clone()).expect("a text");
    let (map, manifest) = (text("AppxBlockMap.xml"), text("AppxManifest.xml"));
    assert!(
        manifest.contains("Publisher=\"CN=Acme Inc, C=DE\" Version=\"1.2.0.0\""),
        "{manifest}"
    );
    assert!(manifest.contains("Executable=\"Acme &amp; Notes.exe\""));
    assert!(manifest.contains("<DeviceCapability Name=\"webcam\"/>"));
    let program = &files["Acme%20&%20Notes.exe"];
    let part = &map[map.find("Name=\"Acme &amp; Notes.exe\"").expect("listed")..];
    let part = &part[..part.find("</File>").expect("an end")];
    let hashes: Vec<&str> = part
        .split("Hash=\"")
        .skip(1)
        .filter_map(|h| h.split('"').next())
        .collect();
    let want = program.chunks(1 << 16).map(|c| {
        let hash = sha256(c);
        let bytes = (0..32).map(|i| u8::from_str_radix(&hash[2 * i..2 * i + 2], 16).expect("hex"));
        STANDARD.encode(bytes.collect::<Vec<u8>>())
    });
    assert_eq!(hashes, want.collect::<Vec<_>>());
    check_program(program, &files["host/krate-gohost.exe"]);
    let types = text("[Content_Types].xml");
    assert!(
        types.contains("Extension=\"exe\"") && types.contains("PartName=\"/AppxManifest.xml\"")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_bundle_and_its_images() {
    let app = app();
    let (os, arch) = here();
    app.built(&os, &arch);
    let done = app
        .package_with(&os, &arch, &["dmg", "pkg"], Some(Path::new("/usr/bin")))
        .unwrap_or_else(|e| panic!("{e:#?}"));
    let bundle = made(&done, "app");
    let contents = bundle.join("Contents");
    let mut lint = Command::new("plutil");
    let lint = lint.arg("-lint").arg(contents.join("Info.plist")).output();
    let lint = lint.expect("plutil");
    assert!(
        lint.status.success(),
        "{}",
        String::from_utf8_lossy(&lint.stdout)
    );
    let read = |p: &str| std::fs::read(contents.join(p)).expect(p);
    check_program(
        &read("MacOS/Acme & Notes"),
        &read("Resources/host/krate-gohost"),
    );
    assert!(read("Resources/icon.icns").starts_with(b"icns"));
    let at = app.root.join("mounted");
    let run = |c: &mut Command| {
        let out = c.output().expect("runs");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    run(Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
        .arg(&at)
        .arg(made(&done, "dmg")));
    let there = at.join("Acme & Notes.app/Contents/Info.plist").is_file();
    run(Command::new("hdiutil").arg("detach").arg("-force").arg(&at));
    assert!(there);
    let files = run(Command::new("pkgutil")
        .arg("--payload-files")
        .arg(made(&done, "pkg")));
    assert!(
        files.contains("Acme & Notes.app/Contents/MacOS/Acme & Notes"),
        "{files}"
    );
}

#[test]
fn what_cannot_be_packaged_is_an_error() {
    let app = app();
    let (os, arch) = here();
    let code = |r: Result<Packaged, Vec<krate_diag::Diagnostic>>| {
        let d = r.err().expect("refused").remove(0);
        assert!(!d.hint.is_empty(), "{d:?}");
        d.code.as_str().to_owned()
    };
    assert_eq!(
        code(app.package_with(&os, &arch, &[], None)),
        "KR7220",
        "nothing built"
    );
    app.built(&os, &arch);
    assert_eq!(code(app.package_with(&os, &arch, &["exe"], None)), "KR7222");
    let other = if arch == "arm64" { "amd64" } else { "arm64" };
    let built = app.root.join("out").join(format!("{os}-{arch}"));
    std::fs::rename(&built, app.root.join("out").join(format!("{os}-{other}"))).expect("moved");
    std::fs::remove_file(app.root.join("out/report.json")).expect("removed");
    assert_eq!(
        code(app.package_with(&os, other, &[], None)),
        "KR7220",
        "for another processor"
    );
}
