//! Files a page downloads, by the engine and from the app origin.

use std::path::PathBuf;
use std::sync::Arc;

use http::{HeaderValue, StatusCode, header};
use krate_native_platform::download::{ChooseDownload, Download, DownloadState, free_path};
use krate_native_platform::{Event, Response, ViewRef};

use crate::{Test, soon};

fn dir() -> PathBuf {
    std::env::temp_dir().join(format!("krate downloads \u{e9} {}", std::process::id()))
}

/// Puts every file into one directory, but refuses one name.
pub fn chooser() -> ChooseDownload {
    Arc::new(|r| {
        let place = (r.name != "refused.txt").then(|| free_path(&dir(), &r.name));
        Box::pin(async move { place })
    })
}

/// A page that wants to be a file.
pub fn file() -> Response {
    let named = HeaderValue::from_static("attachment; filename=\"from server.txt\"");
    Response::text(StatusCode::OK, "served").header(header::CONTENT_DISPOSITION, named)
}

impl Test {
    /// Follows a download from its start to its end.
    async fn downloaded(&mut self, view: ViewRef) -> Download {
        loop {
            match soon("a download", self.events.recv()).await {
                Event::Download(d) if d.state.is_over() => {
                    assert_eq!(d.view, Some(view), "it names the view");
                    return d;
                }
                _ => {}
            }
        }
    }

    pub async fn downloads(&mut self) {
        // Another process may have had this number and not come to its end.
        let _ = std::fs::remove_dir_all(dir());
        std::fs::create_dir_all(dir()).expect("a directory");
        let (window, view) = self.open("/blank").await;
        let click = |href: &str, name: &str| {
            format!(
                "(() => {{ const a = document.createElement('a'); a.href = {href}; \
                 a.download = '{name}'; document.body.append(a); a.click(); }})()"
            )
        };
        let blob = "URL.createObjectURL(new Blob(['made here']))";
        for (js, name, content) in [
            (click("'/ctype'", "from link.txt"), "from link.txt", "{}"),
            // The server has the last word.
            (
                click("'/file'", "from link.txt"),
                "from server.txt",
                "served",
            ),
            (click(blob, "made.txt"), "made.txt", "made here"),
            (
                "location.href = '/file'".into(),
                "from server (1).txt",
                "served",
            ),
            (click(blob, "made.txt"), "made (1).txt", "made here"),
        ] {
            self.eval(view, &js).await;
            let d = self.downloaded(view).await;
            assert_eq!((d.state, &*d.error), (DownloadState::Completed, ""), "{js}");
            assert_eq!(d.path, dir().join(name));
            assert_eq!(d.received, content.len() as u64);
            let written = std::fs::read_to_string(&d.path).expect("the file");
            assert_eq!(written, content);
        }
        // Another address: the page finds the name by the first link to it.
        for href in ["'/ctype?again'", blob] {
            self.eval(view, &click(href, "refused.txt")).await;
            assert_eq!(self.downloaded(view).await.state, DownloadState::Cancelled);
        }
        let gone = self.app.call(|d| d.cancel_download(1)).await;
        assert_eq!(gone, Ok(false), "it is over");
        self.close(window).await;
        std::fs::remove_dir_all(dir()).expect("removed");
    }
}
