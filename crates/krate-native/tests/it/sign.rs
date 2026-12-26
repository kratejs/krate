//! Signatures and the variants for the stores. Programs that write down how they
//! were called stand in for the tools of Apple, Microsoft and GnuPG.

use std::collections::BTreeMap;
use std::io::Read;

use krate_config::native::{NativeUpdater, NativeWindowsStore};
use krate_native_embed::Archive;

use crate::package::{app, made};

fn unzip(data: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(data)).expect("a zip");
    (0..zip.len())
        .map(|i| {
            let mut f = zip.by_index(i).expect("a file");
            let mut data = Vec::new();
            f.read_to_end(&mut data).expect("read");
            (f.name().expect("a name").into_owned(), data)
        })
        .collect()
}

fn attribute<'t>(xml: &'t str, name: &str) -> &'t str {
    let at = xml
        .find(&format!(" {name}=\""))
        .unwrap_or_else(|| panic!("no {name}"));
    xml[at..].split('"').nth(1).expect("a value")
}

/// What the packaged program says of itself.
fn manifest(program: &[u8]) -> String {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join("program");
    std::fs::write(&path, program).expect("written");
    let archive = Archive::of_program(&path).expect("read").expect("an app");
    String::from_utf8(archive.read("app.json").expect("there")).expect("a text")
}

#[test]
fn a_bundle_for_the_microsoft_store() {
    let mut app = app();
    app.updater = true;
    app.native.updater = Some(NativeUpdater::default());
    app.built("windows", "amd64");
    app.built("windows", "arm64");
    std::fs::remove_file(app.root.join("out/report.json")).expect("removed");
    let refused = app.package_with("windows", "amd64", &["msix-store"], None);
    assert_eq!(refused.expect_err("no names")[0].code.as_str(), "KR7301");
    app.native.bundle.windows.store = NativeWindowsStore {
        identity_name: "12345Acme.AcmeNotes".into(),
        publisher_id: "CN=01234567-89AB-CDEF-0123-456789ABCDEF".into(),
        publisher_display_name: "Acme & Co".into(),
    };
    let one = app.package("windows", "amd64", &["msix-store"]);
    assert!(
        one.notes.iter().any(|n| n.contains("no updater")),
        "{:?}",
        one.notes
    );
    assert!(!one.artifacts.iter().any(|a| a.update));
    let upload = unzip(&std::fs::read(made(&one, "msixupload")).expect("there"));
    let name = "acme-notes-1.2.0-beta.1-windows-amd64-store.msix";
    let files = unzip(&upload[name]);
    let info = String::from_utf8(files["AppxManifest.xml"].clone()).expect("a text");
    let identity = &info[info.find("<Identity").expect("one")..];
    assert_eq!(attribute(identity, "Name"), "12345Acme.AcmeNotes");
    assert_eq!(attribute(identity, "Version"), "1.2.0.0");
    assert!(info.contains("<PublisherDisplayName>Acme &amp; Co<"));
    assert!(String::from_utf8_lossy(&files["krate-dist.json"]).contains("msstore"));
    let json = manifest(&files["Acme%20&%20Notes.exe"]);
    assert!(
        json.contains("\"notify\"") && !json.contains("updater"),
        "{json}"
    );

    let refused = app.package_with("windows", "universal", &["nsis"], None);
    assert_eq!(
        refused.expect_err("only for the store")[0].code.as_str(),
        "KR7222"
    );
    let both = app.package("windows", "universal", &[]);
    let bundle = std::fs::read(made(&both, "msixbundle")).expect("there");
    let list = String::from_utf8(unzip(&bundle)["AppxMetaData/AppxBundleManifest.xml"].clone());
    let list = list.expect("a text");
    let packages: Vec<&str> = list.split("<Package ").skip(1).collect();
    assert_eq!(packages.len(), 2);
    for (package, arch) in packages.into_iter().zip(["x64", "arm64"]) {
        let package = format!(" {package}");
        assert_eq!(attribute(&package, "Architecture"), arch);
        let number = |name| {
            attribute(&package, name)
                .parse::<usize>()
                .expect("a number")
        };
        let inside = &bundle[number("Offset")..][..number("Size")];
        let info = unzip(inside)["AppxManifest.xml"].clone();
        let want = format!("ProcessorArchitecture=\"{arch}\"");
        assert!(String::from_utf8(info).expect("a text").contains(&want));
    }
    made(&both, "msixupload");
}

#[cfg(unix)]
mod with_tools {
    use std::path::{Path, PathBuf};

    use krate_native::package::sign::Keys;
    use krate_native::package::{Package, Packaged};

    use super::*;
    use crate::package::App;

    struct Tools(PathBuf);

    impl Tools {
        fn new(app: &App, tools: &[(&str, &str)]) -> Self {
            let dir = app.root.join("tools");
            std::fs::create_dir_all(&dir).expect("a directory");
            for (name, body) in tools {
                let log = dir.join("log");
                let path = dir.join(name);
                let text = format!(
                    "#!/bin/sh\necho \"{name} $*\" >>\"{}\"\nfor last; do :; done\n{body}\n",
                    log.display()
                );
                crate::common::script(&path, &text);
            }
            Self(dir)
        }

        /// The calls since the last time, without the path of the project.
        fn calls(&self) -> Vec<String> {
            let log = self.0.join("log");
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            let _ = std::fs::remove_file(log);
            let root = format!("{}/", self.0.parent().expect("a parent").display());
            text.replace(&root, "").lines().map(str::to_owned).collect()
        }
    }

    fn package(app: &App, os: &str, formats: &[&str], tools: &Tools) -> Package {
        Package {
            out: app.root.join("out"),
            os: os.into(),
            arch: "arm64".into(),
            formats: formats.iter().map(|f| (*f).to_owned()).collect(),
            tools: Some(tools.0.clone().into()),
            sign: true,
            ..Package::default()
        }
    }

    fn vars(all: &[(&str, &str)]) -> Keys {
        let all = all.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned()));
        Keys {
            vars: all.collect(),
            ..Keys::default()
        }
    }

    fn code(done: Result<Packaged, Vec<krate_diag::Diagnostic>>) -> (String, String) {
        let e = done.expect_err("refused").remove(0);
        (
            e.code.as_str().to_owned(),
            format!("{} {}", e.message, e.hint),
        )
    }

    const CODESIGN: &str = "case \"$last\" in *.app) case \"$*\" in *--verify*) ;; *) mkdir -p \"$last/Contents/_CodeSignature\"; echo s >\"$last/Contents/_CodeSignature/CodeResources\";; esac;; esac";
    const MAC: [(&str, &str); 4] = [
        ("codesign", CODESIGN),
        // Busy once, as on a Mac whose Spotlight looks at the new volume.
        (
            "hdiutil",
            "if [ ! -e \"$0.once\" ]; then : >\"$0.once\"; echo 'hdiutil: create failed - Resource busy' >&2; exit 1; fi; echo image >\"$last\"",
        ),
        ("ditto", "echo zip >\"$last\""),
        (
            "xcrun",
            "case \"$1 $2\" in 'notarytool submit') echo '  id: 12-ab'; echo '  status: Accepted';; 'stapler staple') echo ticket >\"$last/Contents/CodeResources\";; esac",
        ),
    ];
    const STAGE: &str = "out/packages/darwin-arm64";
    const APP: &str = "out/packages/darwin-arm64/Acme & Notes.app";

    #[test]
    fn an_app_for_macs_is_signed_from_the_inside() {
        let app = app();
        app.built("darwin", "arm64");
        let tools = Tools::new(&app, &MAC);
        let mut p = package(&app, "darwin", &["dmg"], &tools);
        p.notarize = true;
        p.keys.identity = "Developer ID Application: Acme (T)".into();
        assert_eq!(code(p.run(&app.root, &app.native)).0, "KR7226", "no login");
        tools.calls();
        p.keys.vars = vars(&[
            ("KRATE_NOTARY_APPLE_ID", "a@acme.example"),
            ("KRATE_NOTARY_TEAM_ID", "T"),
            ("KRATE_NOTARY_PASSWORD", "secret"),
        ])
        .vars;
        let done = p.run(&app.root, &app.native).expect("packaged");
        let calls = tools.calls();
        let sign = format!(
            "codesign --force --options runtime --timestamp --entitlements {STAGE}/entitlements.plist --sign Developer ID Application: Acme (T) "
        );
        assert_eq!(
            calls[0],
            format!("{sign}{APP}/Contents/Resources/host/krate-gohost")
        );
        assert_eq!(calls[1], format!("{sign}{APP}"));
        assert_eq!(
            calls[2],
            format!("codesign --verify --deep --strict --verbose=2 {APP}")
        );
        assert!(
            calls[3].starts_with("ditto -c -k --keepParent "),
            "{calls:#?}"
        );
        assert!(calls[4].starts_with("xcrun notarytool submit out/packages/.notarize-"));
        assert!(
            calls[4].ends_with(" --wait --apple-id a@acme.example --team-id T --password secret")
        );
        assert_eq!(calls[5], format!("xcrun stapler staple {APP}"));
        assert_eq!(calls[6], format!("xcrun stapler validate {APP}"));
        assert!(calls[7].starts_with("hdiutil create "));
        // The volume has room for the files, whatever hdiutil makes of them.
        let size = calls[7].split(" -size ").nth(1).expect("a size");
        let size: u64 = size.split('k').next().unwrap().parse().expect("in KB");
        let files = |dir: &Path| -> u64 {
            let mut dirs = vec![dir.to_owned()];
            let mut sum = 0;
            while let Some(dir) = dirs.pop() {
                for e in std::fs::read_dir(dir).unwrap().flatten() {
                    match e.metadata().unwrap() {
                        m if m.is_dir() => dirs.push(e.path()),
                        m => sum += m.len(),
                    }
                }
            }
            sum
        };
        assert!(size * 1024 > files(&app.root.join(APP)) + (32 << 20));
        assert_eq!(calls[7], calls[8], "once more when it was busy");
        assert!(calls[9].starts_with("codesign --force --sign Developer ID Application: Acme (T) --timestamp out/packages/acme-notes-"));
        assert_eq!(calls.len(), 10, "{calls:#?}");
        let plist = std::fs::read_to_string(app.root.join(STAGE).join("entitlements.plist"));
        let plist = plist.expect("there");
        assert!(plist.contains("<key>com.apple.security.device.camera</key>\n\t<true/>"));
        assert!(!plist.contains("jit"), "{plist}");
        let zip = unzip(&std::fs::read(made(&done, "zip")).expect("there"));
        for name in ["_CodeSignature/CodeResources", "CodeResources"] {
            assert!(
                zip.contains_key(&format!("Acme & Notes.app/Contents/{name}")),
                "{name}"
            );
        }

        // The steps one by one, without the build.
        app.package("darwin", "arm64", &["app"]);
        std::fs::remove_file(app.root.join("out/darwin-arm64/Acme & Notes")).expect("removed");
        p.notarize = false;
        p.sign = false;
        p.sign(&app.root, &app.native).expect("signed");
        assert_eq!(
            tools.calls().len(),
            5,
            "two signatures, a check, an image and its signature"
        );
        let done = p.notarize(&app.root, &app.native).expect("notarized");
        assert_eq!(
            tools.calls().len(),
            6,
            "an archive, three calls of Apple and the image"
        );
        let zip = unzip(&std::fs::read(made(&done, "zip")).expect("there"));
        assert!(zip.contains_key("Acme & Notes.app/Contents/CodeResources"));

        let no = "echo '  id: 12-ab'; echo '  status: Invalid'";
        Tools::new(&app, &[("xcrun", no)]);
        let (code_, text) = code(p.notarize(&app.root, &app.native));
        assert_eq!(code_, "KR7225");
        assert!(
            text.contains("notarytool log 12-ab") && !text.contains("secret"),
            "{text}"
        );
        std::fs::remove_dir_all(app.root.join(STAGE)).expect("removed");
        assert_eq!(code(p.sign(&app.root, &app.native)).0, "KR7220");
    }

    #[test]
    fn an_app_for_the_mac_app_store() {
        let mut app = app();
        app.updater = true;
        app.built("darwin", "arm64");
        let tools = Tools::new(&app, &[MAC[0], ("productbuild", "echo pkg >\"$last\"")]);
        let mut p = package(&app, "darwin", &["mas"], &tools);
        // For this machine: in the sandbox, but not for the store.
        let done = p.run(&app.root, &app.native).expect("packaged");
        assert!(
            done.notes
                .iter()
                .any(|n| n.contains("no provisioning profile"))
        );
        tools.calls();

        p.keys.identity = "Developer ID Application: Acme (T)".into();
        assert_eq!(code(p.run(&app.root, &app.native)).0, "KR7301");
        p.keys.identity = "Apple Distribution: Acme (T)".into();
        p.keys.installer_identity = "3rd Party Mac Developer Installer: Acme (T)".into();
        let refused = code(p.run(&app.root, &app.native));
        assert!(refused.1.contains("team id"), "{refused:?}");
        let mas = &mut app.native.bundle.macos.mas;
        mas.team_id = "T".into();
        mas.provisioning_profile = "a.provisionprofile".into();
        mas.entitlements = "more.plist".into();
        let file = |name: &str, text: &str| {
            std::fs::write(app.root.join(name), text).expect("written");
        };
        file("more.plist", "<key>com.apple.security.print</key><true/>");
        file(
            "a.provisionprofile",
            "0\u{1}<plist><string>T.com.acme.other</string>",
        );
        let refused = code(p.run(&app.root, &app.native));
        assert!(refused.1.contains("T.com.acme.notes"), "{refused:?}");
        file(
            "a.provisionprofile",
            "0\u{1}<plist><string>T.com.acme.notes</string>",
        );
        tools.calls();
        let done = p.run(&app.root, &app.native).expect("packaged");
        let stage = "out/packages/mas-arm64";
        let sign = "--sign Apple Distribution: Acme (T)";
        let bundle = format!("{stage}/Acme & Notes.app");
        let calls = tools.calls();
        assert_eq!(
            calls[0],
            format!(
                "codesign --force --timestamp --entitlements {stage}/child.entitlements {sign} {bundle}/Contents/Resources/host/krate-gohost"
            )
        );
        assert_eq!(
            calls[1],
            format!(
                "codesign --force --timestamp --entitlements {stage}/app.entitlements {sign} {bundle}"
            )
        );
        assert_eq!(
            calls[3],
            format!(
                "productbuild --component {bundle} /Applications --sign 3rd Party Mac Developer Installer: Acme (T) out/packages/acme-notes-1.2.0-beta.1-darwin-arm64-mas.pkg"
            )
        );
        let text = |name: &str| {
            let read = std::fs::read_to_string(app.root.join(stage).join(name));
            read.unwrap_or_else(|e| panic!("{name}: {e}"))
        };
        let main = text("app.entitlements");
        for key in [
            "<key>com.apple.security.app-sandbox</key>\n\t<true/>",
            "<key>com.apple.security.network.client</key>",
            "<key>com.apple.security.files.user-selected.read-write</key>",
            "<key>com.apple.security.device.camera</key>",
            "<key>com.apple.security.print</key>\n\t<true/>",
            "<key>com.apple.application-identifier</key>\n\t<string>T.com.acme.notes</string>",
        ] {
            assert!(main.contains(key), "{key}\n{main}");
        }
        assert!(text("child.entitlements").contains("com.apple.security.inherit"));
        let contents = "Acme & Notes.app/Contents";
        assert!(text(&format!("{contents}/embedded.provisionprofile")).contains("<plist"));
        assert!(text(&format!("{contents}/Resources/krate-dist.json")).contains("mas"));
        let program = std::fs::read(
            app.root
                .join(stage)
                .join(contents)
                .join("MacOS/Acme & Notes"),
        );
        assert!(!manifest(&program.expect("there")).contains("updater"));
        assert!(made(&done, "mas").is_file());
    }

    fn windows(tools: &[(&str, &str)]) -> (App, Tools, Package) {
        let app = app();
        app.built("windows", "arm64");
        let tools = Tools::new(&app, tools);
        let p = package(&app, "windows", &["msix"], &tools);
        (app, tools, p)
    }

    #[test]
    fn programs_for_windows_are_signed_before_they_are_packed() {
        let (app, tools, mut p) = windows(&[("signtool", "printf signed >>\"$last\"")]);
        assert_eq!(
            code(p.run(&app.root, &app.native)).0,
            "KR7224",
            "no certificate"
        );
        p.keys.vars = vars(&[
            ("KRATE_WINDOWS_PFX", "a.pfx"),
            ("KRATE_WINDOWS_PFX_PASSWORD", "secret"),
        ])
        .vars;
        let done = p.run(&app.root, &app.native).expect("packaged");
        let calls = tools.calls();
        let sign = "signtool sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 /f a.pfx /p secret out/packages/";
        let dir = "windows-arm64/Acme & Notes";
        assert_eq!(
            calls,
            [
                format!("{sign}{dir}/Acme & Notes.exe"),
                format!("{sign}{dir}/host/krate-gohost.exe"),
                format!("{sign}acme-notes-1.2.0-beta.1-windows-arm64.msix"),
            ]
        );
        for (format, name) in [
            ("zip", "Acme & Notes/Acme & Notes.exe"),
            ("msix", "Acme%20&%20Notes.exe"),
        ] {
            let data = std::fs::read(made(&done, format)).expect("there");
            // The stand-in wrote behind the end of the package.
            let data = data.strip_suffix(b"signed").unwrap_or(&data);
            assert!(unzip(data)[name].ends_with(b"signed"), "{format}");
        }

        // Later, with a certificate of the system and without a timestamp.
        p.keys = vars(&[("KRATE_WINDOWS_TIMESTAMP_URL", "none")]);
        p.keys.thumbprint = "AB12".into();
        p.formats = vec!["zip".into()];
        p.sign(&app.root, &app.native).expect("signed");
        let calls = tools.calls();
        assert_eq!(calls.len(), 2);
        assert!(
            calls[0].starts_with("signtool sign /fd SHA256 /sha1 AB12 "),
            "{calls:?}"
        );
    }

    #[test]
    fn other_systems_sign_for_windows_too() {
        // -out is last, and -in stands three words before it.
        let copy = "for a; do [ \"$b\" = -in ] && from=$a; [ \"$b\" = -readpass ] && p=$(cat \"$a\"); b=$a; done; { cat \"$from\"; printf \"signed $p\"; } >\"$last\"";
        let (app, tools, mut p) = windows(&[("osslsigncode", copy)]);
        p.formats = vec!["zip".into()];
        p.keys = vars(&[("KRATE_WINDOWS_PFX_PASSWORD", "secret")]);
        p.keys.thumbprint = "AB12".into();
        assert!(
            code(p.run(&app.root, &app.native))
                .1
                .contains("KRATE_WINDOWS_PFX")
        );
        p.keys.pfx = "a.pfx".into();
        let done = p.run(&app.root, &app.native).expect("packaged");
        let calls = tools.calls();
        assert!(calls.iter().all(|c| !c.contains("secret")), "{calls:?}");
        let zip = unzip(&std::fs::read(made(&done, "zip")).expect("there"));
        assert!(zip["Acme & Notes/Acme & Notes.exe"].ends_with(b"signed secret"));
        let left = std::fs::read_dir(app.root.join("out/packages/windows-arm64/Acme & Notes"));
        let hidden = |n: std::ffi::OsString| n.to_string_lossy().starts_with('.');
        assert!(
            !left
                .expect("there")
                .flatten()
                .any(|e| hidden(e.file_name()))
        );
    }

    #[test]
    fn packages_for_linux_get_signatures_beside_them() {
        let app = app();
        app.built("linux", "arm64");
        let body = "for a; do [ \"$b\" = --output ] && echo s >\"$a\"; b=$a; done";
        let tools = Tools::new(&app, &[("gpg", body)]);
        let mut p = package(&app, "linux", &["deb"], &tools);
        p.keys.gpg_key = "AB12".into();
        let done = p.run(&app.root, &app.native).expect("packaged");
        let signed = done.artifacts.iter().filter(|a| a.format == "signature");
        let signed: Vec<&Path> = signed.map(|a| &*a.path).collect();
        assert_eq!(signed.len(), 2);
        assert!(signed.iter().all(|p| p.is_file()), "{signed:?}");
        let calls = tools.calls();
        assert!(
            calls[0].starts_with(
                "gpg --batch --yes --armor --detach-sign --local-user AB12 --output out/packages/"
            ),
            "{calls:?}"
        );
        std::fs::remove_file(signed[0]).expect("removed");
        let again = p.sign(&app.root, &app.native).expect("signed");
        assert_eq!(again.artifacts.len(), 2);
        assert!(signed[0].is_file());
    }
}
