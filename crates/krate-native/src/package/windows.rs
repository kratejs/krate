//! Packages for Windows: an archive to unpack, an installer made with NSIS, and
//! MSIX.

use std::fmt::Write as _;
use std::path::Path;

use krate_native_proto::toast;

use super::icons::Icon;
use super::meta::Meta;
use super::msix::{self, Identity};
use super::tree::Tree;
use super::{Artifact, INPUT, Making, Payload, Result, problem, wrote};

/// Where the shell looks for a runtime of its own beside it.
const RUNTIME: &str = "WebView2Runtime";

/// A text in a script of NSIS.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '$' => out.push_str("$$"),
            '"' => out.push_str("$\\\""),
            '\n' => out.push_str("$\\n"),
            '\t' => out.push_str("$\\t"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out + "\""
}

/// How the app gets the runtime of its webview. One with the native renderer has
/// none.
fn mode(m: &Meta) -> &str {
    if m.app.renderer == "native" {
        return "none";
    }
    match &*m.native.bundle.windows.web_view2 {
        "" => "download",
        mode => mode,
    }
}

fn runtime(making: &Making<'_>, tree: &mut Tree) -> Result<()> {
    let m = making.meta;
    let given = &m.native.bundle.windows.web_view2_path;
    let path = krate_diag::paths::native(making.root.join(given));
    let at = "native.bundle.windows.webview2Path";
    let page = "https://developer.microsoft.com/microsoft-edge/webview2/";
    let shown = path.display();
    match mode(m) {
        "fixed" => {
            if !path.join("msedgewebview2.exe").is_file() {
                let message = format!(
                    "{shown} is not an extracted Fixed Version runtime (msedgewebview2.exe is missing)"
                );
                let hint = format!(
                    "download the Fixed Version cab from {page} for the architecture you build, extract it and point webview2Path at the folder"
                );
                return Err(problem(INPUT, at, message, hint));
            }
            tree.disk(RUNTIME, &path)
                .map_err(|e| problem(INPUT, at, format!("{shown}: {e}"), ""))
        }
        "embed" if !std::fs::read(&path).is_ok_and(|b| b.starts_with(b"MZ")) => {
            let message = format!(
                "{shown} is not the WebView2 bootstrapper (MicrosoftEdgeWebview2Setup.exe)"
            );
            let hint = format!("download the Evergreen Bootstrapper from {page}");
            Err(problem(INPUT, at, message, hint))
        }
        _ => Ok(()),
    }
}

/// The files of the installed app.
pub(super) fn files(making: &Making<'_>, payload: &Payload) -> Result<Tree> {
    let m = making.meta;
    let mut app = payload.beside.clone();
    app.program(&format!("{}.exe", m.file_name()), payload.program.clone());
    let bad = |e: String| problem("KR7223", "native.icons", e, "");
    app.data("icon.ico", making.icon.ico().map_err(bad)?);
    for f in &m.files {
        if let Some(name) = f.icon_name() {
            let icon = Icon::read(f.icon.as_deref(), &f.id).map_err(bad)?;
            app.data(&format!("{name}.ico"), icon.ico().map_err(bad)?);
        }
    }
    runtime(making, &mut app)?;
    Ok(app)
}

pub(super) fn package(making: &mut Making<'_>, payload: &Payload) -> Result<()> {
    let app = files(making, payload)?;
    let dir = making.stage("windows")?.join(making.meta.file_name());
    app.write(&dir).map_err(|e| wrote(&dir, &e))?;
    packages(making, &dir)
}

/// Signs the programs of the app, but not those of a runtime, which have the
/// signature of who made them.
fn sign(making: &Making<'_>, app: &Tree, dir: &Path) -> Result<()> {
    for name in app.all().into_keys() {
        let ending = name.rsplit('.').next().unwrap_or_default();
        let ours = !name.starts_with(&format!("{RUNTIME}/"));
        if ours
            && ["exe", "dll"]
                .iter()
                .any(|e| ending.eq_ignore_ascii_case(e))
        {
            making.authenticode(&dir.join(name))?;
        }
    }
    Ok(())
}

/// Makes the archive and the installers of the files in a directory.
pub(super) fn packages(making: &mut Making<'_>, dir: &Path) -> Result<()> {
    let m = making.meta;
    let mut app = Tree::default();
    app.disk("", dir).map_err(|e| wrote(dir, &e))?;
    if making.sign {
        sign(making, &app, dir)?;
    }
    let mut portable = Tree::default();
    portable.graft(&m.file_name(), &app);
    let zip = making.named(".zip");
    let mut packed = std::io::Cursor::new(Vec::new());
    portable
        .zip(&mut packed)
        .and_then(|()| std::fs::write(&zip, packed.into_inner()))
        .map_err(|e| wrote(&zip, &e))?;
    making.made(Artifact::new(&zip, "zip").update());

    if making.wants("nsis") {
        nsis(making, dir.parent().unwrap_or(dir), dir)?;
    }
    if making.wants("msix") {
        let who = Identity::of(m)?;
        let to = making.named(".msix");
        let package = msix::write(m, &who, &making.arch, making.icon, &app)?;
        std::fs::write(&to, package).map_err(|e| wrote(&to, &e))?;
        if making.sign {
            making.authenticode(&to)?;
        }
        making.made(Artifact::new(&to, "msix"));
        let unsigned = !making.sign;
        if unsigned {
            making.note(format!("the .msix is unsigned; Windows installs only signed packages: sign it (krate native sign) with a certificate whose subject is exactly {:?}", who.publisher));
        }
    }
    Ok(())
}

fn nsis(making: &mut Making<'_>, stage: &Path, dir: &Path) -> Result<()> {
    let hint = "install NSIS (https://nsis.sourceforge.io; apt install nsis, brew install makensis, choco install nsis) or use native.bundle.windows.installer \"msix\"";
    let mut tool = making.need("makensis", "nsis", hint)?;
    let out = making.named("-setup.exe");
    let file = stage.join("installer.nsi");
    let text = script(making.meta, dir, &out, &making.root);
    // The tool reads a file as Unicode when it begins with this mark.
    std::fs::write(&file, format!("\u{feff}{text}")).map_err(|e| wrote(&file, &e))?;
    let quiet = if cfg!(windows) { "/V2" } else { "-V2" };
    tool.current_dir(stage).arg(quiet).arg(&file);
    making.run(&mut tool).map_err(|said| {
        let hint = format!("the generated script is kept at {}", file.display());
        let message = format!("makensis failed:\n{}", said.trim());
        problem("KR7225", &file.to_string_lossy(), message, hint)
    })?;
    if making.sign {
        making.authenticode(&out)?;
    }
    making.made(Artifact::new(&out, "nsis"));
    Ok(())
}

fn script(m: &Meta, dir: &Path, out: &Path, root: &Path) -> String {
    let path = |p: &Path| quoted(&p.to_string_lossy());
    let get = match mode(m) {
        "download" => Some(include_str!("webview2-get.nsi").to_owned()),
        "embed" => {
            let from =
                krate_diag::paths::native(root.join(&m.native.bundle.windows.web_view2_path));
            Some(format!(
                "  File \"/oname=$PLUGINSDIR\\MicrosoftEdgeWebview2Setup.exe\" {}\n",
                path(&from)
            ))
        }
        _ => None,
    };
    let webview = match &get {
        Some(get) => include_str!("webview2.nsi").replace("@get@", get),
        None if m.app.renderer == "native" => {
            "; The app draws its pages itself and needs no WebView2 runtime.\n".into()
        }
        None => format!(
            "; native.bundle.windows.webview2 is {:?}: the installer does not install the runtime.\n",
            mode(m)
        ),
    };
    let ensure = if get.is_some() {
        "  Call EnsureWebView2\n"
    } else {
        ""
    };
    let (register, forget) = registry(m);
    let fields = [
        ("@product@", quoted(&m.product)),
        ("@directory@", quoted(&m.file_name())),
        ("@id@", quoted(&m.app_id)),
        ("@program@", quoted(&format!("{}.exe", m.file_name()))),
        ("@version@", quoted(&m.version.core())),
        ("@publisher@", quoted(&m.publisher_name())),
        ("@out@", path(out)),
        ("@icon@", path(&dir.join("icon.ico"))),
        ("@files@", path(&dir.join("*"))),
        ("@webview@", webview),
        ("@ensure@", ensure.into()),
        ("@register@", register),
        ("@forget@", forget),
    ];
    // In one pass: a name of the app may look like a field.
    let mut text = include_str!("installer.nsi");
    let mut done = String::new();
    while let Some(at) = text.find('@') {
        done.push_str(&text[..at]);
        let rest = &text[at..];
        if let Some((name, value)) = fields.iter().find(|(name, _)| rest.starts_with(name)) {
            done.push_str(value);
            text = &rest[name.len()..];
        } else {
            done.push('@');
            text = &rest[1..];
        }
    }
    done + text
}

/// The entries for links and kinds of files, and how to take them back.
fn registry(m: &Meta) -> (String, String) {
    let (mut add, mut remove) = (String::new(), String::new());
    let program = "$INSTDIR\\${APPEXE}";
    let run = format!("'\"{program}\" \"%1\"'");
    for link in &m.native.deep_links {
        let key = |below: &str| quoted(&format!("{link}{below}"));
        let name = quoted(&format!("URL:{}", m.product));
        let _ = write!(
            add,
            "  WriteRegStr HKCR {} \"\" {name}\n  WriteRegStr HKCR {} \"URL Protocol\" \"\"\n  WriteRegStr HKCR {} \"\" \"{program},0\"\n  WriteRegStr HKCR {} \"\" {run}\n",
            key(""),
            key(""),
            key("\\DefaultIcon"),
            key("\\shell\\open\\command"),
        );
        let _ = writeln!(remove, "  DeleteRegKey HKCR {}", key(""));
    }
    // A click on a notification starts the app again when it has ended.
    let scheme = toast::scheme(&m.app_id);
    for value in toast::registry_values(&scheme, &m.product, "@") {
        // A command has quotes of its own. The place of the program is a
        // variable, which stays as it is.
        let text = if value.value.contains('"') && !value.value.contains('\'') {
            format!("'{}'", value.value.replace('$', "$$"))
        } else {
            quoted(&value.value)
        };
        let _ = writeln!(
            add,
            "  WriteRegStr HKLM {} {} {}",
            quoted(&value.key),
            quoted(value.name),
            text.replace('@', program)
        );
    }
    let own = quoted(&format!("Software\\Classes\\{scheme}"));
    let _ = writeln!(remove, "  DeleteRegKey HKLM {own}");
    for f in &m.files {
        let id = format!("{}.file.{}", m.app_id, f.id);
        let key = |below: &str| quoted(&format!("{id}{below}"));
        let icon = f
            .icon_name()
            .map_or(format!("{program},0"), |i| format!("$INSTDIR\\{i}.ico"));
        let _ = write!(
            add,
            "  WriteRegStr HKCR {} \"\" {}\n  WriteRegStr HKCR {} \"\" \"{icon}\"\n  WriteRegStr HKCR {} \"\" {run}\n",
            key(""),
            quoted(&f.name),
            key("\\DefaultIcon"),
            key("\\shell\\open\\command"),
        );
        for ending in &f.endings {
            let (dot, mime) = (quoted(&format!(".{ending}")), quoted(&f.mime));
            let list = quoted(&format!(".{ending}\\OpenWithProgids"));
            let id = key("");
            // The app is offered for the file. It takes the kind over only when
            // no other program has it.
            let _ = writeln!(add, "  WriteRegStr HKCR {list} {id} \"\"");
            if f.editor {
                let _ = write!(
                    add,
                    "  ReadRegStr $0 HKCR {dot} \"\"\n  ${{If}} $0 == \"\"\n    WriteRegStr HKCR {dot} \"\" {id}\n    WriteRegStr HKCR {dot} \"Content Type\" {mime}\n  ${{EndIf}}\n"
                );
            }
            let _ = write!(
                remove,
                "  ReadRegStr $0 HKCR {dot} \"\"\n  ${{If}} $0 == {id}\n    DeleteRegValue HKCR {dot} \"\"\n    DeleteRegValue HKCR {dot} \"Content Type\"\n  ${{EndIf}}\n  DeleteRegValue HKCR {list} {id}\n"
            );
        }
        let _ = writeln!(remove, "  DeleteRegKey HKCR {}", key(""));
    }
    if !m.files.is_empty() {
        let told = "  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'\n";
        add.push_str(told);
        remove.push_str(told);
    }
    (add, remove)
}

#[cfg(test)]
mod tests {
    use krate_config::native::NativeConfig;
    use krate_native_proto::manifest::Manifest;

    use super::*;

    #[test]
    fn an_app_without_a_webview_installs_no_runtime() {
        let text = |renderer: &str| {
            let app = Manifest {
                app_id: "com.acme.notes".into(),
                product_name: "Notes".into(),
                version: "1.0.0".into(),
                renderer: renderer.into(),
                ..Manifest::default()
            };
            let root = Path::new("app");
            let m = Meta::read(root, &NativeConfig::default(), app).expect("an app");
            script(&m, &root.join("files"), &root.join("setup.exe"), root)
        };
        let webview = text("");
        assert!(webview.contains("Call EnsureWebView2") && webview.contains("Function HasWebView2"));
        let native = text("native");
        assert!(!native.contains("EnsureWebView2"), "{native}");
        assert!(native.contains("needs no WebView2 runtime"));
    }
}
