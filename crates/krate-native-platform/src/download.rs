//! Files a page downloads: a link with the `download` attribute, a document
//! the page made, or a response that is no page.
//!
//! WebKit cannot download from the app origin, because its scheme is served in
//! this process and downloads run in another. Those files are fetched here,
//! from the handler of the app, as a request of the view that asked.

use std::collections::HashMap;
use std::fs::File;
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use http::{HeaderMap, Method, StatusCode, header};
use serde::Serialize;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use crate::{Body, Handler, Request, Response, ViewRef, percent_decode};

/// How often a download tells its progress.
pub(crate) const TELL_EVERY: Duration = Duration::from_millis(100);
const MAX_NAME: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadState {
    /// It has a place and is being written.
    Started,
    Progress,
    Completed,
    Cancelled,
    Failed,
}

impl DownloadState {
    pub fn is_over(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled | Self::Failed)
    }
}

/// A download that has no place yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRequest {
    pub id: u64,
    pub view: Option<ViewRef>,
    pub url: String,
    /// What the page or the server calls the file. It can be anything; see
    /// [`safe_name`].
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    pub id: u64,
    pub view: Option<ViewRef>,
    pub url: String,
    /// Empty before it has one.
    pub path: PathBuf,
    pub state: DownloadState,
    pub received: u64,
    /// The size in bytes, if it is known.
    pub total: Option<u64>,
    /// Why it failed.
    pub error: String,
}

/// Finds the place for a download, an absolute path. `None` cancels it.
pub type ChooseDownload = Arc<
    dyn Fn(DownloadRequest) -> Pin<Box<dyn Future<Output = Option<PathBuf>> + Send>> + Send + Sync,
>;

/// A name that can be put behind any directory on every system.
pub fn safe_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .filter(|c| !c.is_ascii_control())
        .map(|c| if r#"/\:*?"<>|"#.contains(c) { '_' } else { c })
        .collect();
    let mut clean = clean.trim_matches(['.', ' ']);
    while clean.len() > MAX_NAME {
        let mut end = MAX_NAME;
        while !clean.is_char_boundary(end) {
            end -= 1;
        }
        clean = clean[..end].trim_end_matches(['.', ' ']);
    }
    if clean.is_empty() { "download" } else { clean }.to_owned()
}

/// A path in `dir` that nothing has: `a.txt`, `a (1).txt` and so on.
pub fn free_path(dir: &Path, name: &str) -> PathBuf {
    let name = safe_name(name);
    let (base, end) = match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (&*name, ""),
    };
    let taken = |p: &Path| p.symlink_metadata().is_ok();
    let first = dir.join(&name);
    if !taken(&first) {
        return first;
    }
    (1u64..)
        .map(|n| dir.join(format!("{base} ({n}){end}")))
        .find(|p| !taken(p))
        .unwrap_or(first)
}

/// The parameters of a header such as `attachment; filename="a b.txt"`.
fn parameters(value: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = value.split_once(';').map_or("", |(_, r)| r);
    while let Some((name, after)) = rest.split_once('=') {
        let name = name.trim_matches([' ', ';', '\t']).to_ascii_lowercase();
        let after = after.trim_start();
        let mut value = String::new();
        if let Some(quoted) = after.strip_prefix('"') {
            let mut chars = quoted.char_indices();
            rest = "";
            while let Some((at, c)) = chars.next() {
                match c {
                    '"' => {
                        rest = &quoted[at + 1..];
                        break;
                    }
                    '\\' => value.extend(chars.next().map(|(_, c)| c)),
                    c => value.push(c),
                }
            }
        } else {
            let (plain, more) = after.split_once(';').unwrap_or((after, ""));
            plain.trim().clone_into(&mut value);
            rest = more;
        }
        out.push((name, value));
    }
    out
}

/// The name a server gives a file.
fn sent_name(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::CONTENT_DISPOSITION)?;
    let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
    let all = parameters(&value);
    let find = |wanted: &str| all.iter().find(|(n, _)| n == wanted).map(|(_, v)| v);
    // `filename*=UTF-8''caf%C3%A9.txt` is the one with every letter.
    let extended = find("filename*").and_then(|v| {
        let (charset, rest) = v.split_once('\'')?;
        let (_, name) = rest.split_once('\'')?;
        charset
            .eq_ignore_ascii_case("utf-8")
            .then(|| percent_decode(name))?
    });
    extended.or_else(|| find("filename").cloned())
}

/// Whether a response wants to be a file and not a page.
pub fn is_attachment(disposition: &str) -> bool {
    let kind = disposition.split(';').next().unwrap_or_default();
    kind.trim().eq_ignore_ascii_case("attachment")
}

/// JavaScript that finds the name a link to `url` gives its file.
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn find_name(url: &str) -> String {
    let url = serde_json::to_string(url).unwrap_or_default();
    format!(
        "(() => {{ for (const a of document.querySelectorAll('a[download]')) \
         if (a.href === {url}) return a.getAttribute('download') || ''; return ''; }})()"
    )
}

type Emit = Arc<dyn Fn(Download) + Send + Sync>;

/// The downloads of an app: numbers for all of them, and those from the app
/// origin.
pub struct Downloads {
    handler: Arc<dyn Handler>,
    runtime: Handle,
    choose: ChooseDownload,
    emit: Emit,
    last: AtomicU64,
    /// Dropping one cancels the download.
    running: Mutex<HashMap<u64, oneshot::Sender<()>>>,
}

/// The file while it is written. It goes away unless it is finished.
struct Partial {
    file: Option<File>,
    path: PathBuf,
}

impl Partial {
    fn create(beside: &Path, id: u64) -> std::io::Result<Self> {
        let dir = beside.parent().unwrap_or(Path::new("/"));
        let path = dir.join(format!(".krate-download-{}-{id}", std::process::id()));
        // Not one that somebody else has put there.
        let file = File::options().write(true).create_new(true).open(&path)?;
        Ok(Self {
            file: Some(file),
            path,
        })
    }

    fn finish(mut self, to: &Path) -> std::io::Result<()> {
        // Windows moves no open file.
        drop(self.file.take());
        std::fs::rename(&self.path, to)?;
        self.path.clear();
        Ok(())
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        drop(self.file.take());
        if !self.path.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

enum End {
    Cancelled,
    Failed(String),
}

impl From<std::io::Error> for End {
    fn from(e: std::io::Error) -> Self {
        Self::Failed(e.to_string())
    }
}

impl Downloads {
    pub fn new(
        handler: Arc<dyn Handler>,
        runtime: Handle,
        choose: ChooseDownload,
        emit: Emit,
    ) -> Arc<Self> {
        Arc::new(Self {
            handler,
            runtime,
            choose,
            emit,
            last: AtomicU64::new(0),
            running: Mutex::default(),
        })
    }

    fn running(&self) -> MutexGuard<'_, HashMap<u64, oneshot::Sender<()>>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn next_id(&self) -> u64 {
        self.last.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Asks where a download of the engine goes, and tells `then` on some
    /// thread.
    pub fn place(
        &self,
        request: DownloadRequest,
        then: impl FnOnce(Option<PathBuf>) + Send + 'static,
    ) {
        let place = (self.choose)(request);
        self.runtime.spawn(async move { then(place.await) });
    }

    /// Downloads an address of the app origin. `target` is its path and query,
    /// and `name` what the page calls the file.
    pub fn start(self: &Arc<Self>, view: ViewRef, url: String, target: &str, name: String) {
        let mut request = Request::new(Method::GET, target);
        request.view = Some(view);
        let handler = self.handler.clone();
        self.fetch(view, url, name, async move { handler.handle(request).await });
    }

    /// Saves what a page made itself (a `blob:` or `data:` URL).
    pub fn save(self: &Arc<Self>, view: ViewRef, url: String, name: String, bytes: Vec<u8>) {
        self.keep(view, url, name, Response::new(StatusCode::OK), bytes);
    }

    /// Saves an answer to a navigation that is a file and not a page. It is
    /// here already, so the app is not asked a second time.
    pub fn attached(
        self: &Arc<Self>,
        view: ViewRef,
        url: String,
        disposition: header::HeaderValue,
        bytes: Vec<u8>,
    ) {
        let mut response = Response::new(StatusCode::OK);
        let headers = &mut response.headers;
        headers.insert(header::CONTENT_DISPOSITION, disposition);
        self.keep(view, url, String::new(), response, bytes);
    }

    fn keep(
        self: &Arc<Self>,
        view: ViewRef,
        url: String,
        name: String,
        mut response: Response,
        bytes: Vec<u8>,
    ) {
        let length = header::HeaderValue::from(bytes.len());
        response.headers.insert(header::CONTENT_LENGTH, length);
        response.body = Body::Full(bytes.into());
        self.fetch(view, url, name, async { response });
    }

    fn fetch(
        self: &Arc<Self>,
        view: ViewRef,
        url: String,
        name: String,
        answer: impl Future<Output = Response> + Send + 'static,
    ) {
        let id = self.next_id();
        let (cancel, canceled) = oneshot::channel();
        self.running().insert(id, cancel);
        let this = self.clone();
        self.runtime.spawn(async move {
            let mut download = Download {
                id,
                view: Some(view),
                url,
                path: PathBuf::new(),
                state: DownloadState::Started,
                received: 0,
                total: None,
                error: String::new(),
            };
            let end = this.run(&mut download, answer, name, canceled).await;
            // Before the event: whoever hears it can no longer cancel.
            this.running().remove(&id);
            (download.state, download.error) = match end {
                Ok(()) => (DownloadState::Completed, String::new()),
                Err(End::Cancelled) => (DownloadState::Cancelled, String::new()),
                Err(End::Failed(why)) => (DownloadState::Failed, why),
            };
            (this.emit)(download);
        });
    }

    async fn run(
        self: &Arc<Self>,
        download: &mut Download,
        answer: impl Future<Output = Response> + Send + 'static,
        name: String,
        mut canceled: oneshot::Receiver<()>,
    ) -> Result<(), End> {
        // In a task of its own, which a handler that panics ends alone.
        let answer = tokio::spawn(answer);
        let stop = answer.abort_handle();
        let response = tokio::select! {
            r = answer => r.map_err(|_| End::Failed("the app did not answer".into()))?,
            _ = &mut canceled => {
                stop.abort();
                return Err(End::Cancelled);
            }
        };
        if !response.status.is_success() {
            let status = response.status;
            return Err(End::Failed(format!("the server answered {status}")));
        }
        let length = response.headers.get(header::CONTENT_LENGTH);
        download.total = length.and_then(|v| v.to_str().ok()?.parse().ok());
        let path = download.url.split(['?', '#']).next().unwrap_or_default();
        let last = path.rsplit('/').next().unwrap_or_default();
        // The server has the last word, as in every browser (the standard of
        // HTML, "getting the suggested filename").
        let name = sent_name(&response.headers)
            .or(Some(name))
            .filter(|n| !n.is_empty())
            .or_else(|| percent_decode(last))
            .unwrap_or_default();
        let place = (self.choose)(DownloadRequest {
            id: download.id,
            view: download.view,
            url: download.url.clone(),
            name: safe_name(&name),
        });
        let place = tokio::select! {
            place = place => place,
            _ = &mut canceled => None,
        };
        let place = place.ok_or(End::Cancelled)?;
        if !place.is_absolute() {
            let place = place.display();
            return Err(End::Failed(format!("{place} is not an absolute path")));
        }
        // Writing blocks, so it gets a thread for that.
        let (this, mut mine) = (self.clone(), download.clone());
        let write = move || {
            let end = this.write(&mut mine, response, &place, canceled);
            (mine, end)
        };
        let done = tokio::task::spawn_blocking(write).await;
        let (told, end) = done.map_err(|e| End::Failed(e.to_string()))?;
        *download = told;
        end
    }

    fn write(
        &self,
        download: &mut Download,
        mut response: Response,
        place: &Path,
        mut canceled: oneshot::Receiver<()>,
    ) -> Result<(), End> {
        let mut partial = Partial::create(place, download.id)?;
        download.path = place.to_owned();
        (self.emit)(download.clone());
        download.state = DownloadState::Progress;
        let mut told: Option<Instant> = None;
        loop {
            let chunk = self.runtime.block_on(async {
                tokio::select! {
                    biased;
                    _ = &mut canceled => Err(End::Cancelled),
                    chunk = response.body.chunk() => Ok(chunk),
                }
            })?;
            let Some(chunk) = chunk else { break };
            if let Some(file) = &mut partial.file {
                file.write_all(&chunk)?;
            }
            download.received += chunk.len() as u64;
            if told.is_none_or(|t| t.elapsed() >= TELL_EVERY) {
                told = Some(Instant::now());
                (self.emit)(download.clone());
            }
        }
        Ok(partial.finish(place)?)
    }

    /// Whether there was such a download from the app origin.
    pub fn cancel(&self, id: u64) -> bool {
        self.running().remove(&id).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ResponseFuture;
    use bytes::Bytes;
    use http::HeaderValue;
    use tokio::sync::mpsc;

    #[test]
    fn names_are_made_safe() {
        for (name, safe) in [
            ("a.txt", "a.txt"),
            ("../../etc/passwd", "_.._etc_passwd"),
            (r"C:\x\y.exe", "C__x_y.exe"),
            ("..", "download"),
            ("", "download"),
            (" .hidden. ", "hidden"),
            ("a\u{0}\nb\u{7f}", "ab"),
            ("caf\u{e9}?.pdf", "caf\u{e9}_.pdf"),
        ] {
            assert_eq!(safe_name(name), safe, "{name:?}");
        }
        let long = safe_name(&"\u{e9}".repeat(150));
        assert_eq!(long, "\u{e9}".repeat(100));
    }

    #[test]
    fn a_free_path_counts_up() {
        let dir = std::env::temp_dir().join(format!("krate-free-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let touch = |name: &str| drop(File::create(dir.join(name)).expect("a file"));
        assert_eq!(free_path(&dir, "a.tar.gz"), dir.join("a.tar.gz"));
        touch("a.tar.gz");
        assert_eq!(free_path(&dir, "a.tar.gz"), dir.join("a.tar (1).gz"));
        touch("a.tar (1).gz");
        assert_eq!(free_path(&dir, "a.tar.gz"), dir.join("a.tar (2).gz"));
        touch("plain");
        assert_eq!(free_path(&dir, "plain"), dir.join("plain (1)"));
        std::fs::remove_dir_all(&dir).expect("removed");
    }

    #[test]
    fn the_server_names_the_file() {
        let name = |value: &str| {
            let mut headers = HeaderMap::new();
            let value = HeaderValue::from_bytes(value.as_bytes()).expect("a value");
            headers.insert(header::CONTENT_DISPOSITION, value);
            sent_name(&headers)
        };
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(name("attachment; filename=a.txt"), some("a.txt"));
        assert_eq!(
            name(r#"attachment; filename="a \"b\"; c.txt"; x=1"#),
            some("a \"b\"; c.txt")
        );
        assert_eq!(
            name("attachment; filename=\"e.txt\"; filename*=UTF-8''caf%C3%A9.txt"),
            some("caf\u{e9}.txt")
        );
        assert_eq!(
            name("attachment; filename*=latin1''x; FileName=b"),
            some("b")
        );
        for none in ["attachment", "attachment; filename=\"\\", "inline; x"] {
            assert!(name(none).unwrap_or_default().is_empty(), "{none}");
        }
        assert!(is_attachment("Attachment; filename=x") && !is_attachment("inline"));
    }

    struct Site;

    impl Handler for Site {
        fn handle(self: Arc<Self>, r: Request) -> ResponseFuture {
            Box::pin(async move {
                assert_eq!(r.view, Some(ViewRef(7)), "a request of the view");
                let mut out = Response::text(StatusCode::OK, "0123456789");
                match r.path() {
                    "/missing" => return Response::text(StatusCode::NOT_FOUND, "no"),
                    "/panic" => panic!("expected in this test"),
                    "/slow" => {
                        let (tx, rx) = mpsc::channel(1);
                        tokio::spawn(async move {
                            let _ = tx.send(Bytes::from_static(b"part")).await;
                            tx.closed().await;
                        });
                        out.body = Body::Stream(rx);
                    }
                    _ => {
                        out.headers
                            .insert("content-length", HeaderValue::from_static("10"));
                    }
                }
                out
            })
        }
    }

    #[tokio::test]
    async fn files_of_the_app_origin() {
        let dir = std::env::temp_dir().join(format!("krate-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let (tx, mut events) = mpsc::unbounded_channel();
        let to = dir.clone();
        let choose: ChooseDownload = Arc::new(move |r| {
            let path = (r.name != "refused").then(|| free_path(&to, &r.name));
            Box::pin(async move { path })
        });
        let emit: Emit = Arc::new(move |d| drop(tx.send(d)));
        let all = Downloads::new(Arc::new(Site), Handle::current(), choose, emit);
        let mut next = async || {
            let next = tokio::time::timeout(Duration::from_secs(120), events.recv()).await;
            next.expect("in time").expect("open")
        };
        let start = |target: &str, name: &str| {
            let url = format!("{}{target}", crate::ORIGIN);
            all.start(ViewRef(7), url, target, name.into());
        };
        use DownloadState as S;

        start("/files/my%20file.txt?x=1", "");
        let first = next().await;
        assert_eq!((first.state, first.total), (S::Started, Some(10)));
        assert_eq!(first.path, dir.join("my file.txt"));
        assert_eq!(next().await.state, S::Progress);
        let last = next().await;
        assert_eq!(
            (last.state, last.received, last.id),
            (S::Completed, 10, first.id)
        );
        assert_eq!(std::fs::read(&last.path).expect("a file"), b"0123456789");
        assert!(!all.cancel(last.id), "it is over");

        let named = HeaderValue::from_static("attachment; filename=\"report.txt\"");
        let url = format!("{}/export", crate::ORIGIN);
        all.attached(ViewRef(7), url, named, b"rows".to_vec());
        assert_eq!(next().await.path, dir.join("report.txt"));
        assert_eq!(next().await.state, S::Progress);
        let end = next().await;
        assert_eq!((end.state, end.received), (S::Completed, 4));
        std::fs::remove_file(&end.path).expect("removed");

        for (target, name, state, error) in [
            ("/missing", "", S::Failed, "404"),
            ("/panic", "", S::Failed, "did not answer"),
            ("/x", "refused", S::Cancelled, ""),
        ] {
            start(target, name);
            let end = next().await;
            assert_eq!(end.state, state, "{target}");
            assert!(end.error.contains(error), "{target}: {}", end.error);
        }
        start("/slow", "slow");
        let id = next().await.id;
        assert_eq!(next().await.received, 4);
        assert!(all.cancel(id));
        assert_eq!(next().await.state, S::Cancelled);
        let left: Vec<_> = std::fs::read_dir(&dir)
            .expect("the directory")
            .map(|e| e.expect("an entry").file_name())
            .collect();
        assert_eq!(left, ["my file.txt"], "nothing half done stays");
        std::fs::remove_dir_all(&dir).expect("removed");
    }
}
