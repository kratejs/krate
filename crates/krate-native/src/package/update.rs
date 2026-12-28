//! What an app updates itself from: signed files, patches between versions, and
//! the feed that names them.

use std::fs::File;
use std::path::{Path, PathBuf};

use krate_diag::Diagnostic;
use krate_native_proto::wire::Date;
use krate_native_update::patch;
use krate_native_update::{Artifact as Update, Feed, FeedPatch, Key, PublicKey, Version, digest};

pub use krate_native_update::patch::Kind;
pub use krate_native_update::{PatchOf, Rollout, is_channel};

use super::sign::Keys;
use super::{Artifact, Making, Result, problem, tree, wrote};

pub const KEY: &str = "KRATE_UPDATER_PRIVATE_KEY";
const KEY_FILE: &str = "KRATE_UPDATER_PRIVATE_KEY_FILE";
const CODE: &str = "KR7227";

/// How a release is offered.
#[derive(Debug, Clone, Default)]
pub struct Release {
    /// Files, or directories with files, of earlier releases to make patches
    /// from.
    pub from: Vec<PathBuf>,
    /// How many of them, at most.
    pub patches: usize,
    pub channel: String,
    pub notes: String,
    pub rollout: Option<Rollout>,
    pub critical: bool,
    pub min_version: String,
}

fn bad(at: &str, why: impl ToString, hint: impl Into<String>) -> Vec<Diagnostic> {
    problem(CODE, at, why.to_string(), hint)
}

/// The private key of the environment, itself or in a file.
pub fn key(keys: &Keys) -> Result<Option<Key>> {
    let (at, text) = match (keys.var(KEY), keys.var(KEY_FILE)) {
        (Some(text), _) => (KEY, text),
        (None, Some(path)) => {
            let read = std::fs::read_to_string(&path).map_err(|e| {
                let hint = format!("check the path in {KEY_FILE}");
                bad(KEY_FILE, format!("cannot read {path}: {e}"), hint)
            })?;
            (KEY_FILE, read)
        }
        (None, None) => return Ok(None),
    };
    let hint = "create a key with krate native keygen";
    Key::parse(&text).map(Some).map_err(|e| bad(at, e, hint))
}

/// The key of a command that cannot do without one.
pub fn need_key(keys: &Keys) -> Result<Key> {
    key(keys)?.ok_or_else(|| {
        let hint = format!("set {KEY} or {KEY_FILE}; krate native keygen makes a key");
        bad(KEY, "there is no key to sign with", hint)
    })
}

/// Makes a pair of keys, writes the private one for its owner only and returns
/// the public one.
pub fn keygen(path: &Path, replace: bool) -> Result<String> {
    let at = path.to_string_lossy();
    if path.exists() && !replace {
        let hint = "pass --force to replace it (updates signed with the old key stop verifying), or choose another path with --key-out";
        return Err(bad(&at, "the key file already exists", hint));
    }
    let key = Key::generate().map_err(|e| bad(&at, e, ""))?;
    let write = || {
        use std::io::Write as _;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // An old file could be open to others.
        if replace && path.exists() {
            std::fs::remove_file(path)?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        writeln!(options.open(path)?, "{}", key.private())
    };
    write().map_err(|e| wrote(path, &e))?;
    Ok(key.public())
}

fn hosted(base: &str, name: &str) -> String {
    match base.trim_end_matches('/') {
        "" => name.into(),
        base => format!("{base}/{name}"),
    }
}

/// Signs a patch and describes it for a feed.
fn describe(key: &Key, of: &PatchOf<'_>, data: &[u8], url: String) -> Result<FeedPatch> {
    let failed = |e: &dyn ToString| bad("patch", e.to_string(), "");
    let (sha512, size) = digest(data).map_err(|e| failed(&e))?;
    Ok(FeedPatch {
        from: of.from.into(),
        url,
        signature: key.sign(of, data).map_err(|e| failed(&e))?,
        size,
        sha512,
    })
}

/// Makes one patch between two files by hand and returns its entry in a feed.
pub fn write_patch(
    old: &Path,
    new: &Path,
    kind: Kind<'_>,
    of: &PatchOf<'_>,
    key: &Key,
    to: &Path,
    url: &str,
) -> Result<FeedPatch> {
    let hint = "name the .zip, .tar.gz or AppImage files of the two versions";
    let data = patch::make(old, new, kind, of.from, of.to)
        .map_err(|e| problem("KR7220", &to.to_string_lossy(), e.to_string(), hint))?;
    std::fs::write(to, &data).map_err(|e| wrote(to, &e))?;
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let url = if url.is_empty() { &*name } else { url };
    describe(key, of, &data, url.into())
}

/// What to change in the open part of a feed. The signatures are of the files,
/// and stay right.
#[derive(Debug, Clone, Default)]
pub struct Edit {
    pub rollout: Option<Rollout>,
    pub critical: Option<bool>,
    /// An empty one takes it out.
    pub min_version: Option<String>,
}

/// Changes a feed. What this version does not know of stays in it.
pub fn edit(path: &Path, edit: &Edit) -> Result<()> {
    let at = path.to_string_lossy();
    let text = std::fs::read(path).map_err(|e| wrote(path, &e))?;
    let feed: serde_json::Result<serde_json::Map<_, _>> = serde_json::from_slice(&text);
    let mut feed = feed.map_err(|e| bad(&at, format!("not a feed: {e}"), ""))?;
    if let Some(rollout) = &edit.rollout {
        let rollout = serde_json::to_value(rollout).map_err(|e| bad(&at, e, ""))?;
        feed.insert("rollout".into(), rollout);
    }
    match edit.critical {
        Some(true) => drop(feed.insert("critical".into(), true.into())),
        Some(false) => drop(feed.remove("critical")),
        None => {}
    }
    match edit.min_version.as_deref() {
        Some("") => drop(feed.remove("min_version")),
        Some(v) => drop(feed.insert("min_version".into(), v.into())),
        None => {}
    }
    let json = serde_json::to_string_pretty(&feed).map_err(|e| bad(&at, e, ""))?;
    let hint = "check --rollout, --rollout-start, --rollout-ramp-hours and --min-version";
    Feed::parse(json.as_bytes()).map_err(|e| bad(&at, e, hint))?;
    std::fs::write(path, json + "\n").map_err(|e| wrote(path, &e))
}

impl Making<'_> {
    /// Signs the files that the updater downloads and writes their feed.
    pub(super) fn updates(&mut self) -> Result<()> {
        let config = self.meta.native.updater.as_ref();
        let Some(key) = key(self.keys)? else {
            if config.is_some() {
                self.note(format!(
                    "native.updater is configured but {KEY} is not set: update files are not signed, and there is no {}",
                    self.feed_name()
                ));
            }
            return Ok(());
        };
        if let Some(public) = config.map(|c| &c.public_key).filter(|k| !k.is_empty()) {
            let hint = "copy the public key printed by krate native keygen";
            PublicKey::parse(public).map_err(|e| bad("native.updater.publicKey", e, hint))?;
            if public.trim() != key.public() {
                let hint = "use the private key that krate native keygen wrote together with that public key";
                let why = "the private key does not match native.updater.publicKey";
                return Err(bad(KEY, why, hint));
            }
        }
        let files = self.done.artifacts.iter().filter(|a| a.update);
        for path in files.map(|a| a.path.clone()).collect::<Vec<_>>() {
            self.feed(&key, &path)?;
        }
        Ok(())
    }

    fn feed_name(&self) -> String {
        let channel = match &*self.release.channel {
            "" => String::new(),
            channel => format!("{channel}-"),
        };
        format!("latest-{channel}{}-{}.json", self.os, self.arch)
    }

    fn feed(&mut self, key: &Key, path: &Path) -> Result<()> {
        let (version, target) = (
            &self.meta.version.text,
            format!("{}-{}", self.os, self.arch),
        );
        let of = Update {
            app_id: &self.meta.app_id,
            target: &target,
            version,
        };
        let open = || File::open(path).map_err(|e| wrote(path, &e));
        let size = open()?.metadata().map_err(|e| wrote(path, &e))?.len();
        let signature = key.sign(&of, open()?);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let release = self.release;
        let made = i64::try_from(tree::seconds()).unwrap_or(0);
        let mut feed = Feed {
            version: version.clone(),
            notes: release.notes.clone(),
            pub_date: Date(made * 1000).to_string(),
            url: hosted(&self.base_url, &name),
            signature: signature.map_err(|e| bad(&name, e, ""))?,
            size,
            patches: Vec::new(),
            rollout: release.rollout.clone(),
            critical: release.critical,
            min_version: release.min_version.clone(),
        };
        let hint = "check --rollout, --rollout-start, --rollout-ramp-hours and --min-version";
        feed.check().map_err(|e| bad("the feed", e, hint))?;
        feed.patches = self.patches(key, path, size, &target)?;
        let to = self.out.join(self.feed_name());
        let json = serde_json::to_string_pretty(&feed).map_err(|e| bad("the feed", e, ""))?;
        std::fs::write(&to, json + "\n").map_err(|e| wrote(&to, &e))?;
        self.made(Artifact::new(&to, "update-feed"));
        Ok(())
    }

    /// The files of earlier releases, the newest first.
    fn earlier(&self, current: &Path) -> Vec<(String, PathBuf)> {
        fn files(at: &Path, out: &mut Vec<PathBuf>) {
            if at.is_dir() {
                let inside = std::fs::read_dir(at).into_iter().flatten().flatten();
                inside.for_each(|e| files(&e.path(), out));
            } else {
                out.push(at.into());
            }
        }
        let name = current.file_name().unwrap_or_default().to_string_lossy();
        let version = &self.meta.version.text;
        let Some((before, after)) = name.split_once(&**version) else {
            return Vec::new();
        };
        let now = Version::parse(version);
        let mut all = Vec::new();
        for from in &self.release.from {
            files(&krate_diag::paths::native(self.root.join(from)), &mut all);
        }
        let mut found: Vec<(Version, String, PathBuf)> = Vec::new();
        for path in all {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let text = name
                .strip_prefix(before)
                .and_then(|n| n.strip_suffix(after));
            let Some(text) = text.map(str::to_owned) else {
                continue;
            };
            let Some(v) = Version::parse(&text) else {
                continue;
            };
            if now.as_ref().is_some_and(|now| v < *now) && found.iter().all(|f| f.1 != text) {
                found.push((v, text, path));
            }
        }
        found.sort_by(|a, b| b.0.cmp(&a.0));
        let count = match self.release.patches {
            0 => 3,
            n => n,
        };
        let found = found.into_iter().take(count);
        found.map(|(_, text, path)| (text, path)).collect()
    }

    /// Makes patches from earlier releases. One that cannot be made is left out:
    /// the whole file is always there.
    fn patches(
        &mut self,
        key: &Key,
        file: &Path,
        whole: u64,
        target: &str,
    ) -> Result<Vec<FeedPatch>> {
        if self.release.from.is_empty() {
            return Ok(Vec::new());
        }
        let earlier = self.earlier(file);
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        if earlier.is_empty() {
            self.note(format!(
                "--delta-from has no file of an earlier version with a name like {name}"
            ));
        }
        let m = self.meta;
        let program = match &*self.os {
            "windows" => format!("{}.exe", m.file_name()),
            _ => m.slug(),
        };
        let kind = match &*self.os {
            "darwin" => Kind::Bundle,
            _ => Kind::Tree(&program),
        };
        let mut out = Vec::new();
        for (from, old) in earlier {
            let of = PatchOf {
                app_id: &m.app_id,
                target,
                from: &from,
                to: &m.version.text,
            };
            krate_diag::outln!("  > Making the patch from {from}");
            let data = match patch::make(&old, file, kind, of.from, of.to) {
                Ok(data) => data,
                Err(e) => {
                    self.note(format!("no patch from {from}: {e}"));
                    continue;
                }
            };
            if data.len() as u64 >= whole {
                self.note(format!(
                    "no patch from {from}: it would not be smaller than the whole file"
                ));
                continue;
            }
            let name = format!("{}-{from}-to-{}-{target}.krpatch", m.slug(), of.to);
            let to = self.out.join(&name);
            std::fs::write(&to, &data).map_err(|e| wrote(&to, &e))?;
            out.push(describe(key, &of, &data, hosted(&self.base_url, &name))?);
            self.made(Artifact::new(&to, "patch"));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_made_once() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join("keys/a.key");
        let public = keygen(&path, false).expect("a key");
        let keys = |name: &str, value: String| Keys {
            vars: [(name.to_owned(), value)].into(),
            ..Keys::default()
        };
        let there = keys(KEY_FILE, path.to_string_lossy().into_owned());
        assert_eq!(need_key(&there).expect("a key").public(), public);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).expect("there").permissions();
            assert_eq!(mode.mode() & 0o777, 0o600);
        }
        keygen(&path, false).expect_err("not over another");
        assert_ne!(keygen(&path, true).expect("a new key"), public);
        let e = key(&keys(KEY, "AAAA".into())).err().expect("too short");
        assert_eq!(e[0].code.as_str(), CODE);
        assert!(key(&Keys::default()).expect("no error").is_none());
        need_key(&Keys::default()).err().expect("none");
    }
}
