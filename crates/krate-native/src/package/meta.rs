//! What packages say of an app: its names, its version, the files it opens and
//! what it asks of the system.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use krate_config::native::NativeConfig;
use krate_diag::Diagnostic;
use krate_native_proto::manifest::Manifest;

use super::{Result, problem};

const META: &str = "KR7229";

/// `MAJOR.MINOR.PATCH` with what may follow.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Version {
    pub text: String,
    pub numbers: [u32; 3],
    /// What stands behind the dash, as `beta.1`.
    pub early: String,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let (rest, build) = text.split_once('+').unwrap_or((text, "0"));
        let (core, early) = rest.split_once('-').unwrap_or((rest, "0"));
        let word = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b))
        };
        let number = |s: &str| {
            let digits = s.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| s.parse().ok()).flatten()
        };
        let mut parts = core.split('.');
        let mut next = || parts.next().and_then(number);
        let numbers = [next()?, next()?, next()?];
        if parts.next().is_some() || !word(early) || !word(build) {
            return None;
        }
        Some(Self {
            text: text.into(),
            numbers,
            early: if rest == core { "" } else { early }.into(),
        })
    }

    /// Only the three numbers.
    pub fn core(&self) -> String {
        self.numbers.map(|n| n.to_string()).join(".")
    }

    /// For dpkg and rpm, where a tilde sorts before the release.
    pub fn debian(&self) -> String {
        match &*self.early {
            "" => self.core(),
            early => format!("{}~{early}", self.core()),
        }
    }

    /// Four numbers, as Windows has them. The Microsoft Store wants a zero last.
    pub fn windows(&self) -> [u16; 4] {
        let [a, b, c] = self.numbers.map(|n| u16::try_from(n).unwrap_or(u16::MAX));
        [a, b, c, 0]
    }
}

/// A kind of file that the app opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileType {
    /// Letters and digits that no other kind of the app has.
    pub id: String,
    /// Without the dot, in lower case.
    pub endings: Vec<String>,
    pub name: String,
    pub mime: String,
    /// It changes the files, and does not only show them.
    pub editor: bool,
    pub icon: Option<PathBuf>,
}

impl FileType {
    /// The name of its own icon, without an ending.
    pub fn icon_name(&self) -> Option<String> {
        self.icon.as_ref().map(|_| format!("filetype-{}", self.id))
    }
}

pub struct Meta {
    pub app_id: String,
    pub product: String,
    pub version: Version,
    pub icon: Option<PathBuf>,
    pub files: Vec<FileType>,
    /// The block of the config with its defaults.
    pub native: NativeConfig,
    /// What the build found out, from the `app.json` of the app.
    pub app: Manifest,
}

pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "app".into()
    } else {
        out.into()
    }
}

/// A text without line breaks, for formats that go by lines.
pub fn one_line(text: &str) -> String {
    let words = text.split(char::is_control).filter(|w| !w.is_empty());
    words.collect::<Vec<_>>().join(" ")
}

fn is_app_id(id: &str) -> bool {
    let part = |p: &str| {
        p.starts_with(|c: char| c.is_ascii_alphabetic())
            && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    id.contains('.') && id.split('.').all(part)
}

fn file_types(root: &Path, native: &NativeConfig, slug: &str) -> Vec<FileType> {
    let mut used = HashSet::new();
    let listed = native
        .file_associations
        .iter()
        .filter(|f| !f.ext.is_empty());
    let one = |f: &krate_config::native::NativeFileAssociation| {
        let endings: Vec<String> = f.ext.iter().map(|e| e.to_lowercase()).collect();
        let first = &endings[0];
        let or = |text: &str, other: String| if text.is_empty() { other } else { text.into() };
        let letters: String = first.chars().filter(char::is_ascii_alphanumeric).collect();
        let base = or(&letters, "type".into());
        let mut id = base.clone();
        for n in 2.. {
            if used.insert(id.clone()) {
                break;
            }
            id = format!("{base}{n}");
        }
        let icon = (!f.icon.is_empty()).then(|| krate_diag::paths::native(root.join(&f.icon)));
        FileType {
            id,
            name: or(&one_line(&f.name), format!("{} file", first.to_uppercase())),
            mime: or(&f.mime, format!("application/x-{slug}-{first}")),
            editor: f.role != "viewer",
            endings,
            icon,
        }
    };
    listed.map(one).collect()
}

impl Meta {
    /// Reads the config, for an app that a build made.
    pub fn read(root: &Path, native: &NativeConfig, app: Manifest) -> Result<Self> {
        if !is_app_id(&app.app_id) {
            let message = format!("app id {:?} is not a reverse-DNS identifier", app.app_id);
            let hint = "use dot-separated segments such as \"com.acme.app\"";
            return Err(problem(META, "native.appId", message, hint));
        }
        let version = Version::parse(&app.version).ok_or_else(|| {
            let message = format!("version {:?} is not MAJOR.MINOR.PATCH", app.version);
            let hint = "use a semantic version such as \"1.2.0\"";
            problem(META, "native.version", message, hint)
        })?;
        let icon = &native.icons;
        Ok(Self {
            app_id: app.app_id.clone(),
            product: app.product_name.clone(),
            version,
            icon: (!icon.is_empty()).then(|| krate_diag::paths::native(root.join(icon))),
            files: file_types(root, native, &slug(&app.product_name)),
            native: native.clone(),
            app,
        })
    }

    pub fn slug(&self) -> String {
        slug(&self.product)
    }

    /// The name of a folder or a program of the app.
    pub fn file_name(&self) -> String {
        crate::app::shell::file_safe(&self.product)
    }

    /// The publisher of the config, as a certificate has it or as a name.
    fn publisher(&self) -> &str {
        &self.native.bundle.windows.publisher
    }

    /// The subject of the certificate that signs a Windows package.
    pub fn publisher_subject(&self) -> String {
        match self.publisher() {
            p if p.contains('=') => p.into(),
            "" => format!("CN={}", self.product),
            p => format!("CN={p}"),
        }
    }

    /// The name of the publisher for people.
    pub fn publisher_name(&self) -> String {
        let subject = self.publisher_subject();
        let parts = subject.split(',').map(str::trim);
        let mut names = parts.filter_map(|p| {
            let (kind, name) = p.split_once('=')?;
            kind.eq_ignore_ascii_case("cn")
                .then(|| name.trim_matches('"').to_owned())
        });
        names.next().unwrap_or(subject.clone())
    }

    /// Who packages for Linux name, with an address that nobody has.
    pub fn maintainer(&self) -> String {
        let name = one_line(&self.publisher_name());
        let mut parts = self.app_id.split('.');
        let (Some(top), Some(name_of)) = (parts.next(), parts.next()) else {
            return format!("{name} <noreply@example.invalid>");
        };
        format!("{name} <noreply@{name_of}.{top}>")
    }

    /// A kind of device or data that the UI asks the webview for.
    pub fn uses(&self, kind: &str) -> bool {
        let media = self.app.media.as_ref();
        media.is_some_and(|m| m.uses.iter().any(|u| u == kind))
    }

    pub fn permits(&self, permission: &str) -> bool {
        crate::capability::covers(&self.app.permissions, permission)
    }

    /// Whether host code of the app runs in a process of its own, or in the VM.
    pub fn has_host(&self) -> bool {
        self.app.host_js.is_some()
            || self.app.go_host.is_some()
            || self.app.rust_host.is_some()
            || !self.app.host_children.is_empty()
    }

    /// The category as Apple writes it, without what all of them begin with.
    pub fn category(&self) -> String {
        let category = self.native.bundle.macos.category.trim().to_lowercase();
        let short = category.strip_prefix("public.app-category.");
        match short.unwrap_or(&category) {
            "" => "utilities".into(),
            short => short.into(),
        }
    }

    /// The media types of the files, once each.
    pub fn mimes(&self) -> Vec<&str> {
        let mut all: Vec<&str> = self.files.iter().map(|f| &*f.mime).collect();
        all.sort_unstable();
        all.dedup();
        all
    }
}

/// The error for a picture that cannot be used.
pub fn icon_error(at: &Path, why: String) -> Vec<Diagnostic> {
    let hint = "native.icons should be a PNG of 1024x1024 pixels";
    problem("KR7223", &at.to_string_lossy(), why, hint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        let v = |s: &str| Version::parse(s).map(|v| (v.core(), v.debian(), v.windows()));
        assert_eq!(
            v("1.2.3"),
            Some(("1.2.3".into(), "1.2.3".into(), [1, 2, 3, 0]))
        );
        let early = v("1.2.70000-beta.1+build.5").expect("valid");
        assert_eq!(early.1, "1.2.70000~beta.1");
        assert_eq!(early.2, [1, 2, u16::MAX, 0]);
        for bad in [
            "", "1", "1.2", "1.2.3.4", "1.2.x", "1.2.3-", "1.2.3+", "+1.2.3", "v1.2.3",
        ] {
            assert_eq!(v(bad), None, "{bad}");
        }
    }

    #[test]
    fn names() {
        assert_eq!(slug("My App!  2"), "my-app-2");
        assert_eq!(slug("\u{e4}\u{f6}"), "app");
        assert_eq!(one_line("a\nb\t\tc"), "a b c");
        assert!(is_app_id("com.acme.my-app") && !is_app_id("acme") && !is_app_id("com.1acme"));
    }

    fn meta(native: NativeConfig) -> Meta {
        let app = Manifest {
            app_id: "com.acme.notes".into(),
            product_name: "Acme Notes".into(),
            version: "1.0.0".into(),
            ..Manifest::default()
        };
        Meta::read(Path::new("/p"), &native, app).expect("valid")
    }

    #[test]
    fn the_publisher_is_a_name_or_a_subject() {
        let with = |publisher: &str| {
            let mut native = NativeConfig::default();
            native.bundle.windows.publisher = publisher.into();
            let m = meta(native);
            (m.publisher_subject(), m.publisher_name(), m.maintainer())
        };
        let of = |a: &str, b: &str, c: &str| (a.to_owned(), b.to_owned(), c.to_owned());
        assert_eq!(
            with("Acme Inc."),
            of("CN=Acme Inc.", "Acme Inc.", "Acme Inc. <noreply@acme.com>")
        );
        let subject = "O=X, cn=\"Acme\", C=DE";
        assert_eq!(
            with(subject),
            of(subject, "Acme", "Acme <noreply@acme.com>")
        );
        assert_eq!(with("").1, "Acme Notes");
    }

    #[test]
    fn kinds_of_files_have_defaults_and_ids_of_their_own() {
        let association = |ext: &[&str]| krate_config::native::NativeFileAssociation {
            ext: krate_config::gotype::NilVec(Some(ext.iter().map(|e| (*e).to_owned()).collect())),
            ..Default::default()
        };
        let native = NativeConfig {
            file_associations: vec![
                association(&["NOTE", "nt"]),
                association(&[]),
                association(&["no.te"]),
            ],
            ..NativeConfig::default()
        };
        let m = meta(native);
        let ids: Vec<&str> = m.files.iter().map(|f| &*f.id).collect();
        assert_eq!(ids, ["note", "note2"]);
        let first = &m.files[0];
        assert_eq!((&*first.name, first.editor), ("NOTE file", true));
        assert_eq!(m.mimes().len(), 2);
        assert_eq!(first.mime, "application/x-acme-notes-note");
    }
}
