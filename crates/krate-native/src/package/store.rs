//! The variants for the stores of Apple and Microsoft. A store delivers updates
//! by itself, so its variant has no updater, and it says who the app is.

use std::path::Path;

use krate_native_embed::resources::xml;

use super::meta::Meta;
use super::msix::{self, Identity};
use super::sign::{AD_HOC, JIT, devices, has_jit, indented, nested};
use super::tree::Tree;
use super::{Artifact, Making, Payload, Result, macos, problem, wrote};

const CONFIG: &str = "KR7301";
const APP_IDENTITY: &str = "KRATE_MAS_APP_IDENTITY";
const INSTALLER_IDENTITY: &str = "KRATE_MAS_INSTALLER_IDENTITY";

/// Tells the running app that a store updates it.
const MICROSOFT: &str = "{ \"store\": \"msstore\" }\n";
const APPLE: &str = "{ \"store\": \"mas\" }\n";

fn config(at: &str, message: impl Into<String>, hint: &str) -> Vec<krate_diag::Diagnostic> {
    problem(CONFIG, at, message, hint)
}

/// `CN=` and a name, and then other parts of a distinguished name.
fn is_subject(text: &str) -> bool {
    let mut parts = text.split(',');
    let name = parts.next().and_then(|p| p.strip_prefix("CN="));
    name.is_some_and(|n| !n.is_empty() && !n.contains('='))
        && parts.all(|p| {
            p.trim_start().split_once('=').is_some_and(|(kind, value)| {
                !value.is_empty()
                    && !kind.is_empty()
                    && kind.bytes().all(|b| b.is_ascii_alphabetic())
            })
        })
}

/// The names that Partner Center gave the app.
fn microsoft(m: &Meta) -> Result<Identity> {
    let s = &m.native.bundle.windows.store;
    for (key, value, what) in [
        (
            "identityName",
            &s.identity_name,
            "the package identity name",
        ),
        ("publisherId", &s.publisher_id, "the publisher id"),
        (
            "publisherDisplayName",
            &s.publisher_display_name,
            "the publisher display name",
        ),
    ] {
        if value.is_empty() {
            return Err(config(
                &format!("native.bundle.windows.store.{key}"),
                format!("a Microsoft Store build needs {what}"),
                "copy it from Partner Center: your app, Product management, Product identity",
            ));
        }
    }
    if !is_subject(&s.publisher_id) {
        return Err(config(
            "native.bundle.windows.store.publisherId",
            format!("{:?} is not a publisher distinguished name", s.publisher_id),
            "Partner Center shows it as \"CN=\" followed by a GUID",
        ));
    }
    Ok(Identity {
        name: s.identity_name.clone(),
        publisher: s.publisher_id.clone(),
        publisher_name: s.publisher_display_name.clone(),
    })
}

fn no_updater(making: &mut Making<'_>, store: &str) {
    if making.meta.native.updater.is_some() {
        making.note(format!("native.updater is not used in a {store} build: the store delivers updates, so the packaged app has no updater"));
    }
}

/// Writes what Partner Center takes: an archive with the package or the bundle.
fn upload(making: &mut Making<'_>, name: &str, package: &[u8]) -> Result<()> {
    let to = making.named(".msixupload");
    std::fs::write(&to, msix::stored(&[(name, package)])).map_err(|e| wrote(&to, &e))?;
    let what = "upload in Partner Center, Packages";
    making.made(Artifact::new(&to, "msixupload").detail(what));
    Ok(())
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// Makes the package for the Microsoft Store of the files of the app. It has no
/// signature: the store gives it one.
pub(super) fn windows(making: &mut Making<'_>, app: &Tree) -> Result<Vec<u8>> {
    let who = microsoft(making.meta)?;
    no_updater(making, "Microsoft Store");
    let mut app = app.clone();
    app.data(macos::MARKER, MICROSOFT);
    let package = msix::write(making.meta, &who, &making.arch, making.icon, &app)?;
    let to = making.named("-store.msix");
    std::fs::write(&to, &package).map_err(|e| wrote(&to, &e))?;
    let what = "unsigned; the Store signs it";
    making.made(Artifact::new(&to, "msix-store").detail(what));
    Ok(package)
}

pub(super) fn windows_upload(making: &mut Making<'_>, package: &[u8]) -> Result<()> {
    let name = file_name(&making.named("-store.msix"));
    upload(making, &name, package)
}

/// One bundle of the packages for the processors, given as `x64` and `arm64`.
pub(super) fn windows_bundle(making: &mut Making<'_>, packages: &[(&str, Vec<u8>)]) -> Result<()> {
    let who = microsoft(making.meta)?;
    let bundle = msix::bundle(making.meta, &who, packages);
    let to = making.named(".msixbundle");
    std::fs::write(&to, &bundle).map_err(|e| wrote(&to, &e))?;
    let what = "x64 and arm64; unsigned, the Store signs it";
    making.made(Artifact::new(&to, "msixbundle").detail(what));
    upload(making, &file_name(&to), &bundle)
}

type Entitlement = (String, Option<String>);

/// What the sandbox of the app lets it do.
fn sandbox(m: &Meta, ad_hoc: bool) -> Vec<Entitlement> {
    let mas = &m.native.bundle.macos.mas;
    let mut out = vec!["com.apple.security.app-sandbox".to_owned()];
    if mas.network.is_empty() {
        out.push("com.apple.security.network.client".into());
    }
    let network = mas.network.iter();
    out.extend(network.map(|n| format!("com.apple.security.network.{n}")));
    match &*mas.files {
        "none" => {}
        "read-only" => out.push("com.apple.security.files.user-selected.read-only".into()),
        _ => out.push("com.apple.security.files.user-selected.read-write".into()),
    }
    out.extend(devices(m).into_iter().map(str::to_owned));
    if has_jit(m) {
        out.extend(JIT.map(str::to_owned));
    }
    let mut out: Vec<Entitlement> = out.into_iter().map(|k| (k, None)).collect();
    // These need a provisioning profile, which an ad hoc signature cannot have.
    if !ad_hoc && !mas.team_id.is_empty() {
        let id = format!("{}.{}", mas.team_id, m.app_id);
        out.push(("com.apple.application-identifier".into(), Some(id)));
        let team = "com.apple.developer.team-identifier".to_owned();
        out.push((team, Some(mas.team_id.clone())));
    }
    out
}

/// A program inside the app has the sandbox of the app.
fn child(jit: bool) -> Vec<Entitlement> {
    let mut out = vec![
        "com.apple.security.app-sandbox",
        "com.apple.security.inherit",
    ];
    if jit {
        out.extend(JIT);
    }
    out.into_iter().map(|k| (k.to_owned(), None)).collect()
}

/// The keys of a property list that are true or have a text.
fn more(plist: &str) -> Vec<Entitlement> {
    let mut out = Vec::new();
    for part in plist.split("<key>").skip(1) {
        let Some((key, rest)) = part.split_once("</key>") else {
            break;
        };
        let (key, rest) = (key.trim().to_owned(), rest.trim_start());
        if rest.starts_with("<true/>") {
            out.push((key, None));
        } else if let Some((text, _)) = rest
            .strip_prefix("<string>")
            .and_then(|r| r.split_once("</string>"))
        {
            out.push((key, Some(unescaped(text))));
        }
    }
    out
}

fn unescaped(text: &str) -> String {
    let plain = text.replace("&lt;", "<").replace("&gt;", ">");
    plain.replace("&quot;", "\"").replace("&amp;", "&")
}

/// The hash of a certificate says nothing about its kind; codesign decides.
fn is_hash(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_one_of(id: &str, kinds: &[&str]) -> bool {
    let id = id.to_lowercase();
    is_hash(&id) || kinds.iter().any(|k| id.contains(k))
}

/// Who signs the app and the package. No name for the app is an ad hoc
/// signature: such an app runs here, in the sandbox, but no store takes it.
struct Apple {
    app: String,
    installer: Option<String>,
}

impl Apple {
    fn of(making: &Making<'_>) -> Result<Self> {
        let keys = making.keys;
        let app = keys.or(&keys.identity, APP_IDENTITY);
        let app = app.unwrap_or_else(|| AD_HOC.into());
        let installer = keys.or(&keys.installer_identity, INSTALLER_IDENTITY);
        let kinds = [
            "3rd party mac developer application",
            "apple distribution",
            "mac app distribution",
        ];
        if app != AD_HOC && !is_one_of(&app, &kinds) {
            return Err(config(
                APP_IDENTITY,
                format!("{app:?} cannot sign for the Mac App Store"),
                "use a \"3rd Party Mac Developer Application: Name (TEAMID)\" or \"Apple Distribution: Name (TEAMID)\" identity; Developer ID identities are for apps outside the store",
            ));
        }
        let kinds = [
            "3rd party mac developer installer",
            "mac installer distribution",
        ];
        if let Some(id) = installer.as_deref().filter(|id| !is_one_of(id, &kinds)) {
            return Err(config(
                INSTALLER_IDENTITY,
                format!("{id:?} cannot sign a Mac App Store package"),
                "use a \"3rd Party Mac Developer Installer: Name (TEAMID)\" or \"Mac Installer Distribution: Name (TEAMID)\" identity",
            ));
        }
        Ok(Self { app, installer })
    }

    fn ad_hoc(&self) -> bool {
        self.app == AD_HOC
    }
}

/// Reads a profile, a signed message whose text is a plain property list, and
/// checks that it is for this app.
fn profile(making: &Making<'_>, ad_hoc: bool) -> Result<Option<Vec<u8>>> {
    let m = making.meta;
    let mas = &m.native.bundle.macos.mas;
    let page = "developer.apple.com/account/resources/profiles";
    if mas.team_id.is_empty() && !ad_hoc {
        return Err(config(
            "native.bundle.macos.mas.teamId",
            "a Mac App Store build needs the Apple team id",
            "set native.bundle.macos.mas.teamId (developer.apple.com/account, Membership details)",
        ));
    }
    let at = "native.bundle.macos.mas.provisioningProfile";
    if mas.provisioning_profile.is_empty() {
        if ad_hoc {
            return Ok(None);
        }
        let hint = format!(
            "create a Mac App Store profile for {} at {page} and set {at}",
            m.app_id
        );
        let message = "a Mac App Store build needs a provisioning profile";
        return Err(config(at, message, &hint));
    }
    let path = krate_diag::paths::native(making.root.join(&mas.provisioning_profile));
    let shown = path.display();
    let data = std::fs::read(&path).map_err(|e| {
        let hint = format!(
            "download a Mac App Store profile for {} from {page}",
            m.app_id
        );
        config(at, format!("cannot read {shown}: {e}"), &hint)
    })?;
    let has = |text: &str| data.windows(text.len()).any(|w| w == text.as_bytes());
    if !has("<plist") {
        let hint = "use the .provisionprofile file downloaded from the developer portal";
        let message = format!("{shown} is not a provisioning profile");
        return Err(config(at, message, hint));
    }
    let id = format!("{}.{}", mas.team_id, m.app_id);
    if !mas.team_id.is_empty() && !has(&format!("<string>{}</string>", xml(&id))) {
        let hint = format!(
            "create the profile for the App ID {} in team {}, or fix native.appId or native.bundle.macos.mas.teamId",
            m.app_id, mas.team_id
        );
        let message =
            format!("the provisioning profile does not name the application identifier {id}");
        return Err(config(at, message, &hint));
    }
    Ok(Some(data))
}

/// Makes the app for the Mac App Store, signs it for the sandbox and puts it
/// into the package that App Store Connect takes.
pub(super) fn mac(making: &mut Making<'_>, payload: &Payload) -> Result<()> {
    let m = making.meta;
    let who = Apple::of(making)?;
    let profile = profile(making, who.ad_hoc())?;
    if profile.is_none() {
        making.note("no provisioning profile: this app runs here in the sandbox but cannot be uploaded to App Store Connect");
    }
    no_updater(making, "Mac App Store");
    let mut tree = macos::bundle(making, payload)?;
    let contents = format!("{}.app/Contents", m.file_name());
    tree.data(&format!("{contents}/Resources/{}", macos::MARKER), APPLE);
    if let Some(profile) = profile {
        tree.data(&format!("{contents}/embedded.provisionprofile"), profile);
    }
    let stage = making.stage("mas")?;
    tree.write(&stage).map_err(|e| wrote(&stage, &e))?;
    let app = stage.join(format!("{}.app", m.file_name()));
    making.made(Artifact::new(&app, "app").detail("Mac App Store variant"));
    if !making.on_mac() {
        making.note("the app for the Mac App Store has no signature and no .pkg: codesign and productbuild only run on macOS");
        return Ok(());
    }
    sign(making, &app, &who)?;

    let out = making.named("-mas.pkg");
    let hint = "productbuild ships with the Xcode command line tools (xcode-select --install)";
    let mut tool = making.need("productbuild", "mas", hint)?;
    tool.arg("--component").arg(&app).arg("/Applications");
    match &who.installer {
        Some(id) => {
            tool.args(["--sign", id]);
        }
        None => making.note(format!("the .pkg is unsigned: set {INSTALLER_IDENTITY} (or --installer-identity) to the \"3rd Party Mac Developer Installer\" identity to upload it")),
    }
    tool.arg(&out);
    making.run(&mut tool).map_err(|said| {
        let message = format!("productbuild failed:\n{}", indented(&said));
        let hint = "run the command above by hand to see the full error";
        problem("KR7225", &out.to_string_lossy(), message, hint)
    })?;
    let what = "upload with Transporter or xcrun altool";
    making.made(Artifact::new(&out, "mas").detail(what));
    Ok(())
}

/// Signs without the hardened runtime: the store has checks of its own.
fn sign(making: &Making<'_>, app: &Path, who: &Apple) -> Result<()> {
    let m = making.meta;
    let mut main = sandbox(m, who.ad_hoc());
    let extra = &m.native.bundle.macos.mas.entitlements;
    if !extra.is_empty() {
        let path = krate_diag::paths::native(making.root.join(extra));
        let text = std::fs::read_to_string(&path).map_err(|e| {
            let at = "native.bundle.macos.mas.entitlements";
            let message = format!("cannot read {}: {e}", path.display());
            config(at, message, "name a property list of entitlements")
        })?;
        for (key, value) in more(&text) {
            main.retain(|(k, _)| *k != key);
            main.push((key, value));
        }
    }
    let list = |name: &str, all: &[Entitlement]| {
        let path = app.with_file_name(name);
        std::fs::write(&path, macos::entitlements(all)).map_err(|e| wrote(&path, &e))?;
        Ok::<_, Vec<krate_diag::Diagnostic>>(path)
    };
    let main = list("app.entitlements", &main)?;
    let plain = list("child.entitlements", &child(false))?;
    let jit = list("child-jit.entitlements", &child(true))?;
    let stamp = if who.ad_hoc() {
        "--timestamp=none"
    } else {
        "--timestamp"
    };
    let program = app.join("Contents/MacOS").join(m.file_name());
    let inside = nested(app, &program).map_err(|e| wrote(app, &e))?;
    let inside = inside.iter().map(|p| {
        let compiles = ["node", "bun", "deno"].map(|r| format!("krate-host-{r}"));
        let jits = compiles.contains(&file_name(p));
        (p.as_path(), if jits { &jit } else { &plain })
    });
    for (code, plist) in inside.chain([(app, &main)]) {
        let mut tool = making.codesign()?;
        tool.args(["--force", stamp, "--entitlements"]).arg(plist);
        tool.args(["--sign", &who.app]).arg(code);
        making.run(&mut tool).map_err(|said| {
            let message = format!("signing failed:\n{}", indented(&said));
            let hint = "run the command above by hand to see the full error";
            problem("KR7225", &code.to_string_lossy(), message, hint)
        })?;
    }
    making.check_app(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_publishers() {
        for good in ["CN=0123-AB", "CN=A, O=B C,L=D"] {
            assert!(is_subject(good), "{good}");
        }
        for bad in [
            "",
            "CN=",
            "0123-AB",
            "O=A",
            "CN=A, B",
            "CN=A=B",
            "CN=A, 1=B",
        ] {
            assert!(!is_subject(bad), "{bad}");
        }
    }

    #[test]
    fn entitlements_of_a_file() {
        let plist = "<plist><dict>\n<key>a.b</key>\n<true/><key>c</key><false/>\n<key>d</key> <string>x &amp; y</string></dict></plist>";
        let want = [("a.b".to_owned(), None), ("d".into(), Some("x & y".into()))];
        assert_eq!(more(plist), want);
    }

    #[test]
    fn kinds_of_identities() {
        let kinds = ["apple distribution"];
        assert!(is_one_of("Apple Distribution: Acme (T)", &kinds));
        assert!(is_one_of(&"0aF9".repeat(10), &kinds));
        assert!(!is_one_of("Developer ID Application: Acme (T)", &kinds));
    }
}
