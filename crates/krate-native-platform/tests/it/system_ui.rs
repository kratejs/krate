//! Dialogs, menus and the clipboard, used with real key presses through
//! `xdotool`. Ported from `gui_test.go`, `gui_contextmenu_test.go` and the
//! clipboard tests of `platform/linux`.

use std::path::PathBuf;
use std::time::Duration;

use bytes::Bytes;
use krate_native_platform::clipboard::{self, Entry, FILES, HTML, PNG, TEXT};
use krate_native_platform::dialog::{Answer, FileDialog, FileFilter, FileMode, MessageDialog};
use krate_native_platform::menu::{
    ContextMode, ContextOf, ContextPolicy, ItemKind, MenuItem, PageCommand,
};
use krate_native_platform::{Desktop, Event, Result, ViewRef, WindowRef};
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::time::sleep;

use crate::{Test, soon};

/// A PNG file of one red pixel.
const PIXEL: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x02\0\0\0\x90wS\xde\0\0\0\x0cIDATx\x9cc\xf8\xcf\xc0\0\0\x03\x01\x01\0\xc9\xfe\x92\xef\0\0\0\0IEND\xaeB`\x82";

async fn xdotool(args: &[&str]) -> bool {
    let run = Command::new("xdotool")
        .args(args)
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(Duration::from_secs(10), run).await {
        Ok(Ok(out)) => out.status.success(),
        _ => false,
    }
}

/// Presses keys once a window with this title has the focus.
async fn press(title: &str, keys: &[&str]) {
    let found = xdotool(&[
        "search",
        "--sync",
        "--onlyvisible",
        "--name",
        title,
        "windowfocus",
        "--sync",
    ])
    .await;
    assert!(found, "no window {title:?}");
    // The dialog is mapped before it takes keys.
    sleep(Duration::from_millis(400)).await;
    for key in keys {
        assert!(xdotool(&["key", "--clearmodifiers", key]).await, "{key}");
        sleep(Duration::from_millis(80)).await;
    }
}

fn item(id: &str, label: &str) -> MenuItem {
    MenuItem {
        id: id.into(),
        label: label.into(),
        ..MenuItem::default()
    }
}

impl Test {
    async fn ask<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Desktop, Answer<T>) -> Result<()> + Send + 'static,
    ) -> oneshot::Receiver<T> {
        let (tx, rx) = oneshot::channel();
        self.app
            .call(move |d| f(d, Box::new(move |v| drop(tx.send(v)))))
            .await
            .expect("running")
            .expect("asked");
        rx
    }

    async fn paste(&self, format: &'static str) -> Option<Bytes> {
        let answer = self.ask(move |d, a| d.read_clipboard(format, a)).await;
        soon(format, async { answer.await.ok() }).await
    }

    async fn copy(&self, entries: Vec<Entry>) {
        let done = self.app.call(move |d| d.write_clipboard(entries)).await;
        done.expect("running").expect("copied");
    }

    pub async fn clipboard(&mut self) {
        let files = [PathBuf::from("/tmp/a b.txt"), "/tmp/caf\u{e9}#1".into()];
        self.copy(vec![
            Entry::new(TEXT, "caf\u{e9}"),
            Entry::new(HTML, "<b>x</b>"),
            Entry::new(PNG, PIXEL),
            Entry::new(FILES, clipboard::uri_list(&files)),
            Entry::new("application/x-krate", "own"),
        ])
        .await;
        assert_eq!(
            self.paste(TEXT).await.as_deref(),
            Some("caf\u{e9}".as_bytes())
        );
        assert_eq!(self.paste(HTML).await.as_deref(), Some(&b"<b>x</b>"[..]));
        assert_eq!(self.paste(PNG).await.as_deref(), Some(PIXEL));
        assert_eq!(
            self.paste("application/x-krate").await.as_deref(),
            Some(&b"own"[..])
        );
        let list = self.paste(FILES).await.expect("files");
        assert_eq!(
            clipboard::local_paths(&clipboard::decode_text(&list)),
            files
        );
        let answer = self.ask(|d, a| d.clipboard_formats(a)).await;
        let formats = answer.await.expect("formats");
        for want in [TEXT, HTML, PNG, FILES, "application/x-krate"] {
            assert_eq!(
                formats.iter().filter(|f| *f == want).count(),
                1,
                "{formats:?}"
            );
        }
        assert!(!formats.iter().any(|f| f == "TARGETS"), "{formats:?}");
        // Whatever other images are offered can be had.
        for f in formats
            .iter()
            .filter(|f| f.starts_with("image/") && *f != PNG)
        {
            let image = self.paste(f.clone().leak()).await;
            assert!(image.is_some(), "no {f} in {formats:?}");
        }
        self.copy(vec![Entry::new(TEXT, "later")]).await;
        assert_eq!(self.paste(HTML).await, None, "a write replaces everything");
        self.copy(Vec::new()).await;
        assert_eq!(self.paste(TEXT).await, None);
    }

    pub async fn dialogs(&mut self) {
        let (w, _) = self.open("/blank").await;
        let message = |title: &str| MessageDialog {
            title: title.into(),
            message: "100% sure? %s".into(),
            detail: "Really".into(),
            buttons: vec!["No".into(), "Yes".into()],
            default: 1,
            ..MessageDialog::default()
        };
        let (first, second) = (message("krate-ask-one"), message("krate-ask-two"));
        let answer = self
            .ask(move |d, a| d.message_dialog(Some(w), first, a))
            .await;
        press("krate-ask-one", &["Return"]).await;
        assert_eq!(
            soon("the default", async { answer.await.ok() }).await,
            Some(1)
        );
        let answer = self
            .ask(move |d, a| d.message_dialog(None, second, a))
            .await;
        press("krate-ask-two", &["Escape"]).await;
        assert_eq!(soon("no answer", async { answer.await.ok() }).await, None);

        let dir = std::env::temp_dir().join(format!("krate-dialog-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("picked file.TXT");
        std::fs::write(&file, "x").expect("a file");
        let open = FileDialog {
            title: "krate-open".into(),
            dir: dir.to_string_lossy().into_owned(),
            filters: vec![FileFilter {
                name: "Text".into(),
                patterns: vec!["*.txt".into()],
            }],
            ..FileDialog::default()
        };
        let canceled = FileDialog {
            title: "krate-cancel".into(),
            ..open.clone()
        };
        let answer = self.ask(move |d, a| d.file_dialog(Some(w), open, a)).await;
        // A slash starts typing a path.
        press("krate-open", &["slash"]).await;
        assert!(xdotool(&["key", "ctrl+a"]).await);
        assert!(xdotool(&["type", "--delay", "15", &file.to_string_lossy()]).await);
        sleep(Duration::from_millis(300)).await;
        assert!(xdotool(&["key", "Return"]).await);
        let chosen = soon("the file", async { answer.await.ok() }).await;
        assert_eq!(chosen, [file.clone()]);

        let answer = self
            .ask(move |d, a| d.file_dialog(Some(w), canceled, a))
            .await;
        press("krate-cancel", &["Escape"]).await;
        assert_eq!(
            soon("nothing", async { answer.await.ok() }).await,
            [PathBuf::new(); 0]
        );

        let save = FileDialog {
            mode: FileMode::Save,
            title: "krate-save".into(),
            dir: dir.to_string_lossy().into_owned(),
            name: "new.txt".into(),
            confirm_overwrite: true,
            ..FileDialog::default()
        };
        let answer = self.ask(move |d, a| d.file_dialog(Some(w), save, a)).await;
        press("krate-save", &["Return"]).await;
        let chosen = soon("the new file", async { answer.await.ok() }).await;
        assert_eq!(chosen, [dir.join("new.txt")]);
        std::fs::remove_dir_all(&dir).expect("removed");
        self.close(w).await;
    }

    async fn clicked(&mut self, id: &str, window: WindowRef, checked: bool) {
        self.wait(&Event::Menu {
            id: id.into(),
            window: Some(window),
            checked,
        })
        .await;
    }

    pub async fn menus(&mut self) {
        let (w, _) = self.open("/blank").await;
        let key = |id: &str, keys: &str, kind: ItemKind| MenuItem {
            accelerator: keys.into(),
            kind,
            ..item(id, id)
        };
        let bar = vec![
            MenuItem {
                submenu: vec![
                    key("open", "CmdOrCtrl+Shift+K", ItemKind::Normal),
                    MenuItem {
                        kind: ItemKind::Separator,
                        ..MenuItem::default()
                    },
                    key("wrap", "Ctrl+Alt+W", ItemKind::Check),
                    MenuItem {
                        disabled: true,
                        ..key("off", "Ctrl+Alt+Q", ItemKind::Normal)
                    },
                ],
                ..item("", "&File")
            },
            MenuItem {
                submenu: vec![
                    MenuItem {
                        checked: true,
                        ..key("small", "", ItemKind::Radio)
                    },
                    key("large", "Ctrl+Alt+L", ItemKind::Radio),
                ],
                ..item("", "&Size")
            },
        ];
        let set = self.app.call(move |d| d.set_app_menu(bar)).await;
        set.expect("running").expect("a menu bar");
        // The bar takes space from the page of an open window.
        press("test /blank", &["ctrl+shift+k"]).await;
        self.clicked("open", w, false).await;
        press("test /blank", &["ctrl+alt+w"]).await;
        self.clicked("wrap", w, true).await;
        press("test /blank", &["ctrl+alt+q", "ctrl+alt+w"]).await;
        self.clicked("wrap", w, false).await;
        press("test /blank", &["ctrl+alt+l"]).await;
        self.clicked("large", w, true).await;

        let items = vec![
            item("one", "One"),
            MenuItem {
                submenu: vec![item("deep", "Deep")],
                ..item("", "More")
            },
        ];
        let again = items.clone();
        let shown = self
            .app
            .call(move |d| d.popup_menu(w, items, Some((40, 60))))
            .await;
        shown.expect("running").expect("a menu");
        sleep(Duration::from_millis(400)).await;
        for key in ["Down", "Return"] {
            assert!(xdotool(&["key", key]).await);
        }
        self.clicked("one", w, false).await;
        let shown = self.app.call(move |d| d.popup_menu(w, again, None)).await;
        shown.expect("running").expect("a menu at the pointer");
        sleep(Duration::from_millis(400)).await;
        for key in ["Down", "Down", "Right", "Return"] {
            assert!(xdotool(&["key", key]).await);
            sleep(Duration::from_millis(80)).await;
        }
        self.clicked("deep", w, false).await;
        let empty = self.app.call(|d| d.set_app_menu(Vec::new())).await;
        empty.expect("running").expect("no menu bar");
        self.close(w).await;
    }

    async fn right_click(&self, x: i32, y: i32) {
        // The window has no decoration of its own size here, so the click
        // goes to a place in the window.
        let (x, y) = (x.to_string(), y.to_string());
        let done = xdotool(&[
            "search",
            "--sync",
            "--onlyvisible",
            "--name",
            "test /blank",
            "mousemove",
            "--window",
            "%1",
            &x,
            &y,
            "click",
            "3",
        ])
        .await;
        assert!(done, "no right click");
    }

    async fn context_mode(&self, of: ContextOf, mode: ContextMode, items: Vec<MenuItem>) {
        let policy = ContextPolicy { mode, items };
        let set = self.app.call(move |d| d.set_context_menu(of, policy)).await;
        set.expect("running").expect("alive");
    }

    pub async fn context_menus(&mut self) {
        let (w, view) = self.open("/blank").await;
        self.eval(
            view,
            "document.body.innerHTML = '<a href=\"/there\" style=\"position:fixed;left:0;top:0;width:200px;height:100px\">go</a><textarea id=t style=\"position:fixed;left:0;top:200px;width:200px;height:100px\">hello</textarea>'; fetch('/report', {method: 'POST', body: '1'})",
        )
        .await;
        self.report(view).await;
        self.context_mode(ContextOf::App, ContextMode::None, Vec::new())
            .await;
        self.context_mode(ContextOf::Window(w), ContextMode::Custom, Vec::new())
            .await;
        self.right_click(50, 50).await;
        let click = self.context_click(view).await;
        assert_eq!(click.kinds, ["page", "link"]);
        assert!(click.link_url.ends_with("/there"), "{click:?}");
        assert_eq!(
            (click.x, click.y, click.window_x, click.window_y),
            (50, 50, 50, 50)
        );
        assert!(click.inspectable);

        self.eval(
            view,
            "t.focus(); t.select(); fetch('/report', {method: 'POST', body: '2'})",
        )
        .await;
        self.report(view).await;
        self.right_click(20, 210).await;
        let click = self.context_click(view).await;
        assert!(click.kinds.contains(&"editable"), "{click:?}");
        // Commands go to the page that was clicked.
        self.copy(vec![Entry::new(TEXT, "pasted")]).await;
        for command in [
            PageCommand::SelectAll,
            PageCommand::Paste,
            PageCommand::Replace("!".into()),
        ] {
            let done = self.app.call(move |d| d.page_command(w, command)).await;
            done.expect("running").expect("done");
            sleep(Duration::from_millis(150)).await;
        }
        self.eval(
            view,
            "fetch('/report', {method: 'POST', body: JSON.stringify(t.value)})",
        )
        .await;
        assert_eq!(self.report(view).await, "pasted!");

        // The view's own policy wins, and its items are in WebKit's menu.
        let extra = vec![item("mine", "Mine")];
        self.context_mode(ContextOf::View(view), ContextMode::Extend, extra)
            .await;
        self.right_click(300, 150).await;
        sleep(Duration::from_millis(500)).await;
        for key in ["Up", "Return"] {
            assert!(xdotool(&["key", key]).await);
            sleep(Duration::from_millis(100)).await;
        }
        self.clicked("mine", w, false).await;
        self.close(w).await;
        self.context_mode(ContextOf::App, ContextMode::Default, Vec::new())
            .await;
    }

    async fn context_click(&mut self, on: ViewRef) -> krate_native_platform::menu::ContextClick {
        loop {
            if let Event::ContextMenu { view, click } =
                soon("a right click", self.events.recv()).await
            {
                assert_eq!(view, on);
                return click;
            }
        }
    }
}
