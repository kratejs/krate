//! Signatures that systems ask for: codesign and the notary service of Apple,
//! Authenticode, and detached ones for Linux. The tools of the systems make
//! them. What is secret comes from the environment only and is never shown.

use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::meta::Meta;
use super::{Artifact, INPUT, Making, Result, macos, problem, wrote};

const NO_TOOL: &str = "KR7224";
const FAILED: &str = "KR7225";
const NO_LOGIN: &str = "KR7226";

const MAC_IDENTITY: &str = "KRATE_MACOS_IDENTITY";
const MAC_TIMESTAMP: &str = "KRATE_MACOS_TIMESTAMP_URL";
const PFX: &str = "KRATE_WINDOWS_PFX";
const PFX_PASSWORD: &str = "KRATE_WINDOWS_PFX_PASSWORD";
const THUMBPRINT: &str = "KRATE_WINDOWS_CERT_SHA1";
const TIMESTAMP: &str = "KRATE_WINDOWS_TIMESTAMP_URL";
const GPG_KEY: &str = "KRATE_GPG_KEY";
const PROFILE: &str = "KRATE_NOTARY_PROFILE";
const API_KEY: &str = "KRATE_NOTARY_KEY";
const API_KEY_ID: &str = "KRATE_NOTARY_KEY_ID";
const API_ISSUER: &str = "KRATE_NOTARY_ISSUER";
const APPLE_ID: &str = "KRATE_NOTARY_APPLE_ID";
const TEAM: &str = "KRATE_NOTARY_TEAM_ID";
const APPLE_PASSWORD: &str = "KRATE_NOTARY_PASSWORD";

/// Stands for no certificate at all.
pub(super) const AD_HOC: &str = "-";
/// In place of the address of a timestamp server.
const NONE: &str = "none";
const DIGICERT: &str = "http://timestamp.digicert.com";

/// Which certificates and keys to use. Empty fields are looked up in `vars`.
#[derive(Debug, Clone, Default)]
pub struct Keys {
    /// The identity of `codesign`, for the store too.
    pub identity: String,
    /// The identity that signs the package for the Mac App Store.
    pub installer_identity: String,
    /// A property list in place of the one made for the app.
    pub entitlements: String,
    pub pfx: String,
    pub thumbprint: String,
    pub timestamp_url: String,
    pub gpg_key: String,
    /// What `notarytool store-credentials` saved.
    pub keychain_profile: String,
    /// The variables of the environment that begin with `KRATE_`.
    pub vars: HashMap<String, String>,
}

impl Keys {
    /// The variables of this process.
    pub fn environment() -> HashMap<String, String> {
        std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .filter(|(k, v)| k.starts_with("KRATE_") && !v.is_empty())
            .collect()
    }

    pub(super) fn var(&self, name: &str) -> Option<String> {
        self.vars.get(name).filter(|v| !v.is_empty()).cloned()
    }

    pub(super) fn or(&self, given: &str, name: &str) -> Option<String> {
        if given.is_empty() {
            self.var(name)
        } else {
            Some(given.into())
        }
    }
}

/// A command line without its passwords.
pub(super) fn shown(command: &Command) -> String {
    let line = crate::step::line_of(command);
    let secret = ["/p", "--password"];
    let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy()).collect();
    let after = args.windows(2).filter(|w| secret.contains(&&*w[0]));
    after.fold(line, |line, w| {
        line.replace(&format!("{} {}", w[0], w[1]), &format!("{} ***", w[0]))
    })
}

/// signtool of the newest SDK of Windows, whose installer does not put it on
/// PATH.
fn sdk_tool() -> Option<Command> {
    let root = PathBuf::from(std::env::var_os("ProgramFiles(x86)")?);
    let versions = std::fs::read_dir(root.join(r"Windows Kits\10\bin")).ok()?;
    let number = |p: &PathBuf| -> Vec<u32> {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        name.split('.').filter_map(|n| n.parse().ok()).collect()
    };
    let mut versions: Vec<PathBuf> = versions.flatten().map(|e| e.path()).collect();
    versions.sort_by_key(number);
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let tools = versions
        .iter()
        .rev()
        .flat_map(|v| [arch, "x64"].map(|a| v.join(a).join("signtool.exe")));
    tools.into_iter().find(|t| t.is_file()).map(Command::new)
}

fn failed(at: &Path, said: &str) -> Vec<krate_diag::Diagnostic> {
    let message = format!("signing failed:\n{}", indented(said));
    let hint = "run the command above by hand to see the full error";
    problem(FAILED, &at.to_string_lossy(), message, hint)
}

pub(super) fn indented(text: &str) -> String {
    let lines = text.trim().lines().map(|l| format!("    {l}"));
    lines.collect::<Vec<_>>().join("\n")
}

/// Runtimes that compile while they run, which a Mac allows only by name.
pub(super) fn has_jit(m: &Meta) -> bool {
    let compiles = |r: &str| matches!(r, "node" | "bun" | "deno");
    compiles(&m.native.host.runtime) || m.app.host_children.iter().any(|h| compiles(&h.runtime))
}

pub(super) const JIT: [&str; 2] = [
    "com.apple.security.cs.allow-jit",
    "com.apple.security.cs.allow-unsigned-executable-memory",
];

/// The entitlements for devices, which an app gets nothing from otherwise, not
/// even a prompt.
pub(super) fn devices(m: &Meta) -> Vec<&'static str> {
    let said = &m.native.media.usage;
    [
        ("camera", &said.camera, "com.apple.security.device.camera"),
        (
            "microphone",
            &said.microphone,
            "com.apple.security.device.audio-input",
        ),
        (
            "location",
            &said.location,
            "com.apple.security.personal-information.location",
        ),
    ]
    .into_iter()
    .filter(|(kind, said, _)| m.uses(kind) || !said.trim().is_empty())
    .map(|(_, _, key)| key)
    .collect()
}

/// The entitlements of an app outside of the store. The page and its compiler
/// run in processes of WebKit, so an app without a runtime of its own and
/// without devices needs none.
fn entitlements(m: &Meta, extra: Option<&str>) -> String {
    let jit = JIT.into_iter().filter(|_| has_jit(m));
    let keys = jit
        .chain(devices(m))
        .chain(extra)
        .map(|k| (k.to_owned(), None));
    macos::entitlements(&keys.collect::<Vec<_>>())
}

fn is_mach_o(path: &Path) -> bool {
    let mut head = [0; 4];
    let read = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head));
    read.is_ok()
        && matches!(
            u32::from_be_bytes(head),
            0xfeed_face
                | 0xfeed_facf
                | 0xcefa_edfe
                | 0xcffa_edfe
                | 0xcafe_babe
                | 0xcafe_babf
                | 0xbeba_feca
        )
}

/// The code inside a bundle that needs a signature before the bundle gets its
/// own, the deepest first.
pub(super) fn nested(app: &Path, main: &Path) -> std::io::Result<Vec<PathBuf>> {
    fn walk(dir: &Path, main: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let (path, kind) = (entry.path(), entry.file_type()?);
            if kind.is_dir() {
                walk(&path, main, out)?;
                let ending = path.extension().unwrap_or_default();
                if ["framework", "app", "xpc"].iter().any(|e| ending == *e) {
                    out.push(path);
                }
            } else if kind.is_file() && path != main && is_mach_o(&path) {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(app, main, &mut out)?;
    out.sort_by(|a, b| {
        let depth = |p: &PathBuf| p.components().count();
        depth(b).cmp(&depth(a)).then_with(|| a.cmp(b))
    });
    Ok(out)
}

/// The end of a program of a bundle that `notarytool` prints an id for.
fn submission(said: &str) -> Option<&str> {
    said.lines().find_map(|l| l.trim().strip_prefix("id: "))
}

impl Making<'_> {
    /// Whether the tools of a Mac are here. Tests have others in their place.
    pub(super) fn on_mac(&self) -> bool {
        match &self.tools {
            Some(_) => self.tool("codesign").is_some(),
            None => cfg!(target_os = "macos"),
        }
    }

    pub(super) fn signer(&self, name: &str, hint: &str) -> Result<Command> {
        self.tool(name).ok_or_else(|| {
            let message = format!("{name} was not found in PATH");
            problem(NO_TOOL, name, message, hint)
        })
    }

    pub(super) fn codesign(&self) -> Result<Command> {
        if !self.on_mac() {
            let message = "macOS code signing only runs on macOS (codesign is part of it)";
            let hint = "run krate native sign on a Mac, or ship the unsigned .zip for development";
            return Err(problem(NO_TOOL, "codesign", message, hint));
        }
        self.signer(
            "codesign",
            "install the Xcode command line tools: xcode-select --install",
        )
    }

    /// The identity, and what it says about a timestamp.
    fn mac_identity(&self) -> (String, String) {
        let keys = self.keys;
        let id = keys.or(&keys.identity, MAC_IDENTITY);
        let id = id.unwrap_or_else(|| AD_HOC.into());
        let stamp = match keys.or(&keys.timestamp_url, MAC_TIMESTAMP) {
            _ if id == AD_HOC => "--timestamp=none".into(),
            Some(url) => format!("--timestamp={url}"),
            None => "--timestamp".into(),
        };
        (id, stamp)
    }

    pub(super) fn has_identity(&self) -> bool {
        self.mac_identity().0 != AD_HOC
    }

    /// Signs a bundle for the hardened runtime, and checks the result.
    pub(super) fn sign_app(&mut self, app: &Path) -> Result<()> {
        let (id, stamp) = self.mac_identity();
        self.codesign()?;
        let main = app.join("Contents/MacOS").join(self.meta.file_name());
        let inside = nested(app, &main).map_err(|e| wrote(app, &e))?;
        let plist = if self.keys.entitlements.is_empty() {
            let path = app.with_file_name("entitlements.plist");
            std::fs::write(&path, {
                let library = (id == AD_HOC)
                    .then(|| crate::logic::entitlement_without_identity(&inside))
                    .flatten();
                entitlements(self.meta, library)
            })
            .map_err(|e| wrote(&path, &e))?;
            path
        } else {
            krate_diag::paths::native(self.root.join(&self.keys.entitlements))
        };
        for code in inside.iter().map(PathBuf::as_path).chain([app]) {
            let mut tool = self.codesign()?;
            tool.args(["--force", "--options", "runtime", &stamp, "--entitlements"]);
            tool.arg(&plist).args(["--sign", &id]).arg(code);
            self.run(&mut tool).map_err(|said| failed(code, &said))?;
        }
        self.check_app(app)?;
        if id == AD_HOC {
            self.note("the app has an ad hoc signature, which other Macs refuse: pass --identity \"Developer ID Application: Name (TEAMID)\"");
        }
        Ok(())
    }

    pub(super) fn check_app(&self, app: &Path) -> Result<()> {
        let mut tool = self.codesign()?;
        tool.args(["--verify", "--deep", "--strict", "--verbose=2"]);
        tool.arg(app);
        self.run(&mut tool).map_err(|said| failed(app, &said))?;
        Ok(())
    }

    pub(super) fn sign_image(&self, image: &Path) -> Result<()> {
        let (id, stamp) = self.mac_identity();
        let mut tool = self.codesign()?;
        tool.args(["--force", "--sign", &id, &stamp]).arg(image);
        self.run(&mut tool).map_err(|said| failed(image, &said))?;
        Ok(())
    }

    fn login(&self) -> Result<Vec<String>> {
        let keys = self.keys;
        let args = |all: &[(&str, String)]| {
            let all = all.iter().flat_map(|(k, v)| [(*k).to_owned(), v.clone()]);
            Ok(all.collect())
        };
        if let Some(profile) = keys.or(&keys.keychain_profile, PROFILE) {
            return args(&[("--keychain-profile", profile)]);
        }
        if let Some(key) = keys.var(API_KEY) {
            let id = keys.var(API_KEY_ID).ok_or_else(|| {
                let message = "an App Store Connect API key needs its key id";
                let hint = format!("set {API_KEY_ID} (and {API_ISSUER} for a team key)");
                problem(NO_LOGIN, API_KEY_ID, message, hint)
            })?;
            let mut all = vec![("--key", key), ("--key-id", id)];
            all.extend(keys.var(API_ISSUER).map(|i| ("--issuer", i)));
            return args(&all);
        }
        if let Some(who) = keys.var(APPLE_ID) {
            let (Some(team), Some(password)) = (keys.var(TEAM), keys.var(APPLE_PASSWORD)) else {
                let message = "an Apple ID needs a team id and an app-specific password";
                let hint = format!(
                    "set {TEAM} and {APPLE_PASSWORD}, or store a keychain profile with xcrun notarytool store-credentials"
                );
                return Err(problem(NO_LOGIN, APPLE_ID, message, hint));
            };
            return args(&[
                ("--apple-id", who),
                ("--team-id", team),
                ("--password", password),
            ]);
        }
        let hint = format!(
            "pass --keychain-profile <name> (xcrun notarytool store-credentials), or set {API_KEY} and {API_KEY_ID} for an API key"
        );
        let message = "no notarization credentials";
        Err(problem(NO_LOGIN, "notarize", message, hint))
    }

    /// Has Apple look at the app and puts its answer into the bundle, so that a
    /// Mac without a connection knows it too.
    pub(super) fn notarize(&self, app: &Path) -> Result<()> {
        if !self.on_mac() {
            let message = "notarization only runs on macOS (xcrun notarytool)";
            let hint = "run krate native notarize on a Mac";
            return Err(problem(NO_TOOL, "notarytool", message, hint));
        }
        let hint = "install the Xcode command line tools: xcode-select --install";
        let login = self.login()?;
        let work = tempfile::Builder::new()
            .prefix(".notarize-")
            .tempdir_in(&self.out)
            .map_err(|e| wrote(&self.out, &e))?;
        let zip = work.path().join("app.zip");
        let bad =
            |message: String, hint: &str| problem(FAILED, &app.to_string_lossy(), message, hint);
        let mut tool = self.signer("ditto", hint)?;
        tool.args(["-c", "-k", "--keepParent"]).arg(app).arg(&zip);
        self.run(&mut tool)
            .map_err(|said| bad(format!("ditto failed:\n{}", indented(&said)), ""))?;

        krate_diag::outln!("  > Waiting for Apple, which takes minutes");
        let mut tool = self.signer("xcrun", hint)?;
        tool.args(["notarytool", "submit"]).arg(&zip);
        tool.arg("--wait").args(login);
        let (ok, said) = match self.run(&mut tool) {
            Ok(said) => (said.contains("status: Accepted"), said),
            Err(said) => (false, said),
        };
        if !ok {
            let id = submission(&said).unwrap_or("<submission id>");
            let hint =
                format!("fetch Apple's log: xcrun notarytool log {id} (with your credentials)");
            let message = format!("Apple did not accept the submission:\n{}", indented(&said));
            return Err(bad(message, &hint));
        }
        for (what, hint) in [
            (
                "staple",
                "the app is notarized; stapling can be repeated with xcrun stapler staple",
            ),
            ("validate", ""),
        ] {
            let mut tool = self.signer("xcrun", hint)?;
            tool.args(["stapler", what]).arg(app);
            self.run(&mut tool).map_err(|said| {
                bad(format!("stapler {what} failed:\n{}", indented(&said)), hint)
            })?;
        }
        Ok(())
    }

    /// Signs a program or an installer of Windows.
    pub(super) fn authenticode(&self, file: &Path) -> Result<()> {
        let keys = self.keys;
        let pfx = keys.or(&keys.pfx, PFX);
        let print = keys.or(&keys.thumbprint, THUMBPRINT);
        let password = keys.var(PFX_PASSWORD);
        let stamp = keys.or(&keys.timestamp_url, TIMESTAMP);
        let stamp = stamp.unwrap_or_else(|| DIGICERT.into());
        let stamp = Some(stamp).filter(|s| s != NONE);
        if pfx.is_none() && print.is_none() {
            let hint = format!(
                "set {PFX} (and {PFX_PASSWORD}) for a .pfx file, or {THUMBPRINT} for a certificate in the store of Windows"
            );
            let message = "no signing certificate configured";
            return Err(problem(NO_TOOL, "windows signing", message, hint));
        }
        let tool = self.tool("signtool");
        let tool = tool.or_else(|| sdk_tool().filter(|_| self.tools.is_none()));
        if let Some(mut tool) = tool {
            tool.args(["sign", "/fd", "SHA256"]);
            if let Some(url) = &stamp {
                tool.args(["/tr", url, "/td", "SHA256"]);
            }
            match (&pfx, &print) {
                (Some(pfx), _) => {
                    tool.args(["/f", pfx]);
                    if let Some(password) = &password {
                        tool.args(["/p", password]);
                    }
                }
                (None, Some(print)) => {
                    tool.args(["/sha1", print]);
                }
                (None, None) => {}
            }
            tool.arg(file);
            self.run(&mut tool).map_err(|said| failed(file, &said))?;
            return Ok(());
        }
        let Some(mut tool) = self.tool("osslsigncode") else {
            let message = "neither signtool nor osslsigncode was found in PATH";
            let hint = "on Windows install the Windows SDK (signtool); elsewhere install osslsigncode (apt install osslsigncode, brew install osslsigncode)";
            return Err(problem(NO_TOOL, "signtool", message, hint));
        };
        let Some(pfx) = pfx else {
            let message =
                "osslsigncode signs with a .pfx file, not with a certificate of the Windows store";
            return Err(problem(
                NO_TOOL,
                "osslsigncode",
                message,
                format!("set {PFX}"),
            ));
        };
        let dir = file.parent().unwrap_or(&self.out);
        let work = tempfile::Builder::new().prefix(".sign-").tempdir_in(dir);
        let work = work.map_err(|e| wrote(dir, &e))?;
        let signed = work.path().join("signed");
        tool.args(["sign", "-h", "sha256"]);
        if let Some(url) = &stamp {
            tool.args(["-ts", url]);
        }
        tool.args(["-pkcs12", &pfx]);
        if let Some(password) = &password {
            // Everybody on the machine can read the arguments of a program.
            let path = work.path().join("password");
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            options
                .open(&path)
                .and_then(|mut f| f.write_all(password.as_bytes()))
                .map_err(|e| wrote(&path, &e))?;
            tool.arg("-readpass").arg(&path);
        }
        tool.arg("-in").arg(file).arg("-out").arg(&signed);
        self.run(&mut tool).map_err(|said| failed(file, &said))?;
        std::fs::rename(&signed, file).map_err(|e| wrote(file, &e))
    }

    /// Writes the signature of a package beside it.
    pub(super) fn sign_detached(&mut self, file: &Path) -> Result<()> {
        let hint = "install GnuPG, or package without --sign";
        let mut tool = self.signer("gpg", hint)?;
        let mut to = file.as_os_str().to_owned();
        to.push(".asc");
        let to = PathBuf::from(to);
        tool.args(["--batch", "--yes", "--armor", "--detach-sign"]);
        if let Some(key) = self.keys.or(&self.keys.gpg_key, GPG_KEY) {
            tool.args(["--local-user", &key]);
        }
        tool.arg("--output").arg(&to).arg(file);
        self.run(&mut tool).map_err(|said| failed(file, &said))?;
        self.made(Artifact::new(&to, "signature"));
        Ok(())
    }

    /// Signs the packages of an earlier run.
    pub(super) fn sign_packages(&mut self) -> Result<()> {
        let slug = self.meta.slug();
        let ours = |p: &PathBuf| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            let ours = name.strip_prefix(&slug);
            ours.is_some_and(|rest| rest.starts_with(['-', '_']))
                && [".deb", ".rpm", ".tar.gz", ".AppImage"]
                    .iter()
                    .any(|e| name.ends_with(e))
        };
        let files = std::fs::read_dir(&self.out).into_iter().flatten().flatten();
        let mut files: Vec<PathBuf> = files.map(|e| e.path()).filter(ours).collect();
        files.sort();
        if files.is_empty() {
            let hint = "run krate native package first";
            let at = self.out.to_string_lossy();
            return Err(problem(INPUT, &at, "no Linux packages to sign", hint));
        }
        files.iter().try_for_each(|f| self.sign_detached(f))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_are_not_shown() {
        let mut c = Command::new("/bin/signtool");
        c.args(["sign", "/p", "hunter2", "a.exe"]);
        assert_eq!(shown(&c), "signtool sign /p *** a.exe");
        let mut c = Command::new("xcrun");
        c.args(["notarytool", "--password", "a b", "--wait"]);
        assert_eq!(shown(&c), "xcrun notarytool --password *** --wait");
    }

    #[test]
    fn the_id_of_a_submission() {
        let said = "Conducting pre-submission checks\n  id: 2efe-1\n  status: Invalid\n";
        assert_eq!(submission(said), Some("2efe-1"));
        assert_eq!(submission("nothing"), None);
    }
}
