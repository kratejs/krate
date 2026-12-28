use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use krate_native_proto::wire::Date;
use ureq::ResponseExt;
use ureq::http::{Response, StatusCode, header};
use url::Url;

use crate::archive::{MAX_SIZE, extract, is_archive};
use crate::feed::{Feed, FeedPatch, expand_url};
use crate::install::{Place, Rename, rename};
use crate::rollout::{DEFAULT_CHANNEL, is_channel};
use crate::sign::{Artifact, PatchOf, PublicKey, digest};
use crate::state::{Phase, StateDir};
use crate::version::Version;
use crate::{Error, Result, patch, safe_name};

const MAX_FEED: u64 = 1 << 20;
const FEED_WITHIN: Duration = Duration::from_secs(30);
/// One download. The next one goes on where this ended.
const FILE_WITHIN: Duration = Duration::from_secs(3600);

/// The app, and where its updates come from.
#[derive(Clone)]
pub struct Config {
    /// The feed; see [`expand_url`].
    pub url: String,
    pub public_key: String,
    pub app_id: String,
    /// The one that runs.
    pub version: String,
    /// See [`crate::this_target`].
    pub target: String,
    /// Unless the user chose another one.
    pub channel: String,
    pub state: StateDir,
    /// Downloads are kept here.
    pub cache: PathBuf,
    /// The program that runs, and what an update of it replaces.
    pub program: PathBuf,
    pub place: Place,
    pub agent: ureq::Agent,
    /// Allows addresses without TLS, for tests.
    pub insecure: bool,
    pub log: Arc<dyn Fn(&str) + Send + Sync>,
}

impl Config {
    /// The channel the user chose, or that of the app.
    pub fn channel(&self) -> String {
        let chosen = self.state.load().channel;
        let mut names = [chosen, self.channel.clone()].into_iter();
        let name = names.find(|n| is_channel(n));
        name.unwrap_or_else(|| DEFAULT_CHANNEL.into())
    }

    fn check_scheme(&self, url: &Url) -> Result<()> {
        if url.scheme() == "https" || (self.insecure && url.scheme() == "http") {
            return Ok(());
        }
        Err(Error::failed(format!("{url} is no https address")))
    }

    fn get(&self, url: &str, within: Duration, from: u64) -> Result<Response<ureq::Body>> {
        let request = self
            .agent
            .get(url)
            .config()
            // Also after a redirect.
            .https_only(!self.insecure)
            .http_status_as_error(false)
            .timeout_global(Some(within))
            .build()
            // What is signed is the file as it is stored.
            .header(header::ACCEPT_ENCODING, "identity");
        let request = if from > 0 {
            request.header(header::RANGE, format!("bytes={from}-"))
        } else {
            request
        };
        let fetching = |e| Error::failed(format!("fetching {url}: {e}"));
        request.call().map_err(fetching)
    }
}

/// A newer version.
pub struct Update {
    pub version: String,
    pub notes: String,
    pub pub_date: String,
    /// Of the whole file, zero when it is not known.
    pub size: u64,
    pub critical: bool,
    /// The running version is older than the feed allows.
    pub required: bool,
    /// Why a patch was not used.
    pub patch_error: Option<Error>,
    config: Config,
    key: PublicKey,
    url: String,
    signature: String,
    patch: Option<(FeedPatch, String)>,
    ready: Option<Ready>,
}

/// What can be installed.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ready {
    /// The file that was downloaded and checked.
    File(PathBuf),
    /// The new files, made with a patch.
    Stage(PathBuf),
}

/// Asks the feed. `None` when the app is up to date, or not among those who
/// get the update yet.
pub fn check(c: &Config, now: Date) -> Result<Option<Update>> {
    if c.url.is_empty() || c.public_key.is_empty() {
        return Err(Error::NotConfigured);
    }
    let key = PublicKey::parse(&c.public_key)?;
    let running = Version::parse(&c.version).ok_or_else(|| {
        Error::failed(format!(
            "the version {:?} of the app is not a semantic one",
            c.version
        ))
    })?;
    let address = expand_url(&c.url, &c.target, &c.version, &c.channel());
    let parse = |e| Error::failed(format!("the address {address:?} of the feed: {e}"));
    c.check_scheme(&Url::parse(&address).map_err(parse)?)?;
    let mut answer = c.get(&address, FEED_WITHIN, 0)?;
    match answer.status() {
        StatusCode::OK => {}
        StatusCode::NO_CONTENT | StatusCode::NOT_FOUND => return Ok(None),
        status => return Err(Error::failed(format!("the feed answered with {status}"))),
    }
    let json = answer
        .body_mut()
        .with_config()
        .limit(MAX_FEED)
        .read_to_vec();
    let feed = Feed::parse(&json.map_err(|e| Error::failed(format!("reading the feed: {e}")))?)?;
    let version = |text| Version::parse(text).ok_or_else(|| Error::failed("no version"));
    // Never the same one again, and never an older one.
    if version(&feed.version)? <= running {
        return Ok(None);
    }
    let here = Url::parse(&answer.get_uri().to_string()).map_err(parse)?;
    let resolve = |url: &str| {
        let url = here.join(url);
        let url = url.map_err(|e| Error::failed(format!("the address of a file: {e}")))?;
        c.check_scheme(&url).map(|()| url.to_string())
    };
    let url = resolve(&feed.url)?;
    let required = !feed.min_version.is_empty() && running < version(&feed.min_version)?;
    if c.state.load().failed.contains(&feed.version) {
        (c.log)(&format!(
            "version {} did not start here before",
            feed.version
        ));
        return Ok(None);
    }
    if let Some(rollout) = &feed.rollout
        && !feed.critical
        && !required
        && !rollout.includes(&c.state.install_id(), &feed.version, now)
    {
        (c.log)(&format!(
            "version {} is not for this install yet",
            feed.version
        ));
        return Ok(None);
    }
    let patch = feed.patches.iter().find_map(|p| {
        let fits = Version::parse(&p.from).is_some_and(|from| from == running);
        // One that is not smaller is of no use.
        let small = p.size == 0 || feed.size == 0 || p.size < feed.size;
        let usable = fits && small && !p.url.is_empty() && !p.signature.is_empty();
        let url = usable.then(|| resolve(&p.url).ok())??;
        Some((p.clone(), url))
    });
    Ok(Some(Update {
        version: feed.version,
        notes: feed.notes,
        pub_date: feed.pub_date,
        size: feed.size,
        critical: feed.critical,
        required,
        patch_error: None,
        config: c.clone(),
        key,
        url,
        signature: feed.signature,
        patch,
        ready: None,
    }))
}

/// The name a download has in the cache.
fn file_name(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let name = safe_name(path.rsplit('/').next().unwrap_or_default());
    match name.trim_matches('.') {
        "" => "update".into(),
        name => name.into(),
    }
}

/// Hears how much is there of how much, zero when that is not known. The
/// download ends when it returns false.
pub(crate) type Progress<'a> = &'a mut dyn FnMut(u64, u64) -> bool;

/// Appends to what is there of a file, or starts again.
fn fetch(c: &Config, url: &str, to: &Path, size: u64, progress: Progress) -> Result<()> {
    let at = || Error::at(to.display().to_string());
    let mut have = fs::metadata(to).map_or(0, |m| m.len());
    if size > 0 && have > size {
        have = 0;
    }
    let mut answer = c.get(url, FILE_WITHIN, have)?;
    if answer.status() == StatusCode::RANGE_NOT_SATISFIABLE && have > 0 {
        // What is there does not belong to this file.
        have = 0;
        answer = c.get(url, FILE_WITHIN, 0)?;
    }
    let number = |name| {
        let value = answer.headers().get(name)?;
        value.to_str().ok()
    };
    let total = match answer.status() {
        StatusCode::OK => {
            have = 0;
            number(header::CONTENT_LENGTH).and_then(|n| n.parse().ok())
        }
        StatusCode::PARTIAL_CONTENT => {
            let range = number(header::CONTENT_RANGE).and_then(|r| r.strip_prefix("bytes "));
            let range = range.and_then(|r| {
                let (part, total) = r.split_once('/')?;
                let start: u64 = part.split_once('-')?.0.parse().ok()?;
                (start == have).then(|| total.parse().ok())
            });
            range.ok_or_else(|| Error::failed("the server sent another part of the file"))?
        }
        status => {
            return Err(Error::failed(format!(
                "the download was answered with {status}"
            )));
        }
    };
    let total = total.filter(|n| *n > 0).unwrap_or(size);
    let limit = if total > 0 { total } else { MAX_SIZE };
    let mut options = OpenOptions::new();
    let options = if have > 0 {
        options.append(true)
    } else {
        options.write(true).truncate(true)
    };
    let mut file = options.create(true).open(to).map_err(at())?;
    let mut body = answer
        .into_body()
        .into_with_config()
        .limit(u64::MAX)
        .reader();
    let mut buffer = vec![0; 128 << 10];
    let mut done = have;
    loop {
        if !progress(done, total) {
            return Err(Error::Canceled);
        }
        let n = match body.read(&mut buffer) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Error::failed(format!("downloading: {e}"))),
        };
        if n == 0 {
            break;
        }
        done += n as u64;
        if done > limit {
            return Err(Error::failed(format!(
                "the download has more than {limit} bytes"
            )));
        }
        file.write_all(&buffer[..n]).map_err(at())?;
    }
    if total > 0 && done != total {
        return Err(Error::failed(format!(
            "the download ended after {done} of {total} bytes"
        )));
    }
    file.sync_all().map_err(at())
}

/// Opens a file and compares its size, zero being any.
fn open_sized(path: &Path, size: u64) -> Result<File> {
    let at = || Error::at(path.display().to_string());
    let file = File::open(path).map_err(at())?;
    let found = file.metadata().map_err(at())?.len();
    if size > 0 && size != found {
        let why = format!("the file has {found} bytes, and the feed says {size}");
        return Err(Error::Failed(why));
    }
    Ok(file)
}

impl Update {
    /// Whether the feed has a patch for the running version.
    pub fn has_patch(&self) -> bool {
        self.patch.is_some()
    }

    /// Whether a patch made what [`Self::apply`] installs.
    pub fn is_patched(&self) -> bool {
        matches!(self.ready, Some(Ready::Stage(_)))
    }

    /// How much there is to download, zero when it is not known.
    pub fn download_size(&self) -> u64 {
        let patch = self.patch.as_ref().map_or(0, |(p, _)| p.size);
        if patch > 0 { patch } else { self.size }
    }

    fn verify(&self, file: &Path) -> Result<()> {
        let of = Artifact {
            app_id: &self.config.app_id,
            target: &self.config.target,
            version: &self.version,
        };
        let data = open_sized(file, self.size)?;
        self.key.verify(&of, data, &self.signature)
    }

    fn verify_patch(&self, p: &FeedPatch, file: &Path) -> Result<()> {
        let of = PatchOf {
            app_id: &self.config.app_id,
            target: &self.config.target,
            from: &p.from,
            to: &self.version,
        };
        if !p.sha512.is_empty() {
            let (hash, _) = digest(open_sized(file, p.size)?).map_err(Error::failed)?;
            if !hash.eq_ignore_ascii_case(&p.sha512) {
                return Err(Error::failed("the patch is not the one the feed names"));
            }
        }
        self.key
            .verify(&of, open_sized(file, p.size)?, &p.signature)
    }

    /// Fetches a file into the cache, unless it is there. Whatever does not
    /// pass the check is removed.
    fn fetch(
        &self,
        url: &str,
        size: u64,
        progress: Progress,
        verify: &dyn Fn(&Path) -> Result<()>,
    ) -> Result<PathBuf> {
        let dir = self
            .config
            .cache
            .join("updates")
            .join(safe_name(&self.version));
        fs::create_dir_all(&dir).map_err(Error::at(dir.display()))?;
        let file = dir.join(file_name(url));
        if let Ok(there) = fs::metadata(&file) {
            if verify(&file).is_ok() {
                progress(there.len(), there.len());
                return Ok(file);
            }
            let _ = fs::remove_file(&file);
        }
        let part = dir.join(format!("{}.part", file_name(url)));
        fetch(&self.config, url, &part, size, progress)?;
        if let Err(e) = verify(&part) {
            let _ = fs::remove_file(&part);
            return Err(e);
        }
        fs::rename(&part, &file).map_err(Error::at(file.display()))?;
        Ok(file)
    }

    /// Fetches the update and checks its signature. An earlier download that
    /// was interrupted goes on. The installed files are not touched.
    pub fn download(&mut self, progress: Progress) -> Result<()> {
        // The version once more, whatever happened to this value.
        let newer = Version::parse(&self.version) > Version::parse(&self.config.version);
        if !newer {
            let (new, old) = (&self.version, &self.config.version);
            return Err(Error::failed(format!("{new} is not newer than {old}")));
        }
        if let Some(Ready::Stage(stage)) = &self.ready
            && stage.is_dir()
        {
            return Ok(());
        }
        self.ready = None;
        if let Some((patch, url)) = self.patch.clone() {
            match self.download_patch(&patch, &url, progress) {
                Ok(stage) => {
                    self.ready = Some(Ready::Stage(stage));
                    return Ok(());
                }
                Err(Error::Canceled) => return Err(Error::Canceled),
                Err(e) => {
                    (self.config.log)(&format!("the patch cannot be used: {e}"));
                    self.patch_error = Some(e);
                }
            }
        }
        let file = self.fetch(&self.url, self.size, progress, &|f| self.verify(f))?;
        self.ready = Some(Ready::File(file));
        Ok(())
    }

    fn download_patch(&self, p: &FeedPatch, url: &str, progress: Progress) -> Result<PathBuf> {
        let file = self.fetch(url, p.size, progress, &|f| self.verify_patch(p, f))?;
        let place = &self.config.place;
        let stage = place.stage(&self.version);
        self.staged(&stage, || {
            patch::build(&file, place, &stage, &p.from, &self.version)
        })?;
        Ok(stage)
    }

    /// Prepares new files in a directory, which goes away again if it fails.
    fn staged(&self, stage: &Path, fill: impl FnOnce() -> Result<()>) -> Result<()> {
        let _ = fs::remove_dir_all(stage);
        fill().inspect_err(|_| {
            let _ = fs::remove_dir_all(stage);
        })
    }

    /// Installs what was downloaded. If it fails, the app is as it was. The
    /// new version runs from the next start on.
    pub fn apply(&mut self, now: Date) -> Result<()> {
        self.apply_with(now, &rename)
    }

    pub(crate) fn apply_with(&mut self, now: Date, rename: Rename) -> Result<()> {
        let _lock = self.config.state.lock()?.ok_or_else(|| {
            Error::failed("a copy of the app is installing an update, or has just started with one")
        })?;
        let place = &self.config.place;
        let stage = match self.ready.as_ref().ok_or(Error::NotDownloaded)? {
            Ready::Stage(stage) => stage.clone(),
            Ready::File(file) => {
                // It may have been in the cache for a while.
                self.verify(file)?;
                let stage = place.stage(&self.version);
                self.staged(&stage, || self.unpack(file, &stage))?;
                stage
            }
        };
        let installed = place.install(&stage, &self.config.program, rename);
        let _ = fs::remove_dir_all(&stage);
        if installed.is_err() && self.is_patched() {
            self.ready = None;
        }
        let previous = installed?;
        self.ready = None;
        let recorded = self.config.state.change(|s| {
            s.settle();
            s.phase = Phase::Pending;
            s.from.clone_from(&self.config.version);
            s.to.clone_from(&self.version);
            s.applied_at = now.to_string();
            s.prev = Some(previous.clone());
        });
        if let Err(e) = recorded {
            // Nobody would know of the files that were kept.
            previous.discard();
            (self.config.log)(&format!("the update cannot be undone later: {e}"));
        }
        Ok(())
    }

    fn unpack(&self, file: &Path, stage: &Path) -> Result<()> {
        if is_archive(file) {
            return extract(file, stage);
        }
        let Place::File(target) = &self.config.place else {
            let name = file.display();
            return Err(Error::failed(format!("{name} is no .zip or .tar.gz file")));
        };
        fs::create_dir_all(stage).map_err(Error::at(stage.display()))?;
        let to = stage.join(target.file_name().unwrap_or_default());
        fs::copy(file, &to).map_err(Error::at(to.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_have_harmless_names() {
        for (url, name) in [
            (
                "https://a.test/x/app-1.0.0.tar.gz?token=a/b",
                "app-1.0.0.tar.gz",
            ),
            ("https://a.test/a%2Fb c.zip", "a_2Fb_c.zip"),
            ("https://a.test/..", "update"),
            ("https://a.test/", "update"),
        ] {
            assert_eq!(file_name(url), name);
        }
    }
}
