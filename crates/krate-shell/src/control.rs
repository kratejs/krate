//! The dev control channel: commands on stdin, one reply line for each.

use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::sync::Arc;

use krate_native_platform::{AppHandle, Error, ViewRef};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

use crate::query::TIMEOUT;
use crate::registry::BoxFuture;
use crate::shell::Shell;

const MAX_LINE: u64 = 16 << 20;

pub(crate) struct Control {
    shell: Arc<Shell>,
    /// `None` in browser mode, which has no windows of its own.
    app: Option<AppHandle>,
    out: Arc<dyn Fn(&str) + Send + Sync>,
    quit: Box<dyn Fn() + Send + Sync>,
}

/// Reads commands on a thread of their own, because reading stdin blocks.
pub(crate) fn read_commands(input: impl Read + Send + 'static) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel(16);
    std::thread::spawn(move || {
        let mut input = BufReader::new(input);
        loop {
            let mut line = Vec::new();
            match input.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) {
                Ok(n) if n > 0 => {}
                _ => return,
            }
            let line = String::from_utf8_lossy(&line)
                .trim_end_matches(['\r', '\n'])
                .to_owned();
            if tx.blocking_send(line).is_err() {
                return;
            }
        }
    });
    rx
}

fn one_line(s: &str) -> String {
    s.replace("\r\n", " | ")
        .replace('\n', " | ")
        .replace('\r', " ")
}

/// The script of a query: the text itself, or the string of
/// `@json "<source>"`, which can hold line breaks.
fn script(arg: &str) -> Result<String, String> {
    let source = match arg.strip_prefix("@json ") {
        Some(json) => {
            serde_json::from_str(json).map_err(|e| format!("@json needs a JSON string: {e}"))?
        }
        None => arg.to_owned(),
    };
    if source.trim().is_empty() {
        return Err("query needs a JavaScript expression".into());
    }
    Ok(source)
}

impl Control {
    pub fn new(
        shell: Arc<Shell>,
        app: Option<AppHandle>,
        out: Arc<dyn Fn(&str) + Send + Sync>,
        quit: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            shell,
            app,
            out,
            quit: Box::new(quit),
        }
    }

    pub fn reply(&self, line: &str) {
        (self.out)(line);
    }

    /// Answers commands in order until `quit` or the end of the input.
    pub async fn serve(self, mut commands: mpsc::Receiver<String>) {
        while let Some(line) = commands.recv().await {
            if line.is_empty() {
                continue;
            }
            if line == "quit" {
                self.reply("ok");
                break;
            }
            match self.command(&line).await {
                Ok(value) if value.is_empty() => self.reply("ok"),
                Ok(value) => self.reply(&format!("ok {}", one_line(&value))),
                Err(e) => self.reply(&format!("error {}", one_line(&e))),
            }
        }
        (self.quit)();
    }

    async fn command(&self, line: &str) -> Result<String, String> {
        let (name, arg) = line.split_once(' ').unwrap_or((line, ""));
        let given = |what: &str| {
            if arg.trim().is_empty() {
                Err(format!("{name} needs {what}"))
            } else {
                Ok(arg)
            }
        };
        let done = |()| String::new();
        match name {
            "reload-hostjs" => self.shell.reload_js().await.map(done),
            "restart-gohost" => self.shell.restart_go().await.map(done),
            "restart-rusthost" => self.shell.restart_rust().await.map(done),
            "eval" => self
                .eval(self.every_view(), given("JavaScript")?.to_owned())
                .await
                .map(done),
            "query" => {
                let js = script(given("a JavaScript expression")?)?;
                let views = self.every_view();
                if let Some(first) = views.first()
                    && let Some(answer) = self.ask(*first, &js).await
                {
                    return answer;
                }
                let eval = |js| self.eval(self.every_view(), js);
                self.shell.queries.run(&js, false, eval).await
            }
            "query-in" => {
                let (view, js) = arg
                    .trim()
                    .split_once(' ')
                    .ok_or("query-in needs a view id and a JavaScript expression")?;
                let (view, js) = (self.view(view)?, script(js)?);
                if let Some(answer) = self.ask(view, &js).await {
                    return answer;
                }
                let eval = |js| self.eval(vec![view], js);
                self.shell.queries.run(&js, true, eval).await
            }
            "views" => {
                serde_json::to_string(&self.shell.windows.listed()).map_err(|e| e.to_string())
            }
            "hmr" => {
                let dev = self.shell.dev.as_ref().ok_or("hmr needs dev mode")?;
                dev.publish(given("a JSON message")?).map(done)
            }
            "drop" => {
                // Separated by the unit separator, which no path has.
                let paths: Vec<PathBuf> = given("file paths")?
                    .split('\u{1f}')
                    .map(PathBuf::from)
                    .collect();
                let main = self.shell.desk.window("").map_err(|e| e.message)?;
                self.shell.desk.dropped(&main, &paths, 0, 0);
                Ok(String::new())
            }
            "emit" => {
                let (area, payload) = arg.trim().split_once(' ').unwrap_or((arg.trim(), ""));
                match area {
                    "" => Err("emit needs an area and a JSON payload".into()),
                    "menu" => self.shell.desk.inject_menu(payload).map(done),
                    "tray" => self.shell.desk.inject_tray(payload).map(done),
                    "shortcut" => self.shell.desk.inject_shortcut(payload).await.map(done),
                    other => Err(format!("emit: no events of {other:?} here")),
                }
            }
            "memory" => {
                let report = self.shell.memory(self.app.as_ref()).await?;
                serde_json::to_string(&report).map_err(|e| e.to_string())
            }
            _ => Err(format!("unknown command {name:?}")),
        }
    }

    /// Asks a backend that evaluates by itself. `None` for a webview.
    async fn ask(&self, view: ViewRef, js: &str) -> Option<Result<String, String>> {
        let app = self.app.as_ref()?;
        let (tx, answer) = oneshot::channel();
        let js = js.to_owned();
        let asked = app.call(move |d| d.query(view, &js, Box::new(move |v| drop(tx.send(v)))));
        match asked.await {
            Ok(Ok(())) => {}
            Ok(Err(Error::Unsupported(_))) => return None,
            Ok(Err(e)) => return Some(Err(e.to_string())),
            Err(e) => return Some(Err(e.to_string())),
        }
        Some(match timeout(TIMEOUT, answer).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err("query: the page unloaded before it answered".into()),
            Err(_) => Err(format!(
                "query: no answer from the page after {}s",
                TIMEOUT.as_secs()
            )),
        })
    }

    fn every_view(&self) -> Vec<ViewRef> {
        // A page of the web runs nothing of the app.
        let views = self.shell.windows.views().into_iter();
        views.filter(|v| !v.remote).map(|v| v.view).collect()
    }

    fn view(&self, id: &str) -> Result<ViewRef, String> {
        self.shell.windows.find(id).map(|v| v.view).ok_or_else(|| {
            let views = self.shell.windows.views();
            let open: Vec<_> = views.iter().map(|v| &*v.id).collect();
            format!("no view {id:?} (open views: {})", open.join(", "))
        })
    }

    fn eval(&self, views: Vec<ViewRef>, js: String) -> BoxFuture<Result<(), String>> {
        let app = self.app.clone();
        Box::pin(async move {
            let app = app.ok_or("browser mode has no native windows")?;
            if views.is_empty() {
                return Err("no open window".into());
            }
            app.call(move |desktop| views.into_iter().try_for_each(|v| desktop.eval(v, &js)))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())
        })
    }
}
