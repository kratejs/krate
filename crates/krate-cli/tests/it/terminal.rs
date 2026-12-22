//! The binary on a pseudo terminal (ConPTY on Windows): the progress tree is
//! gone when a build ends, and plain output stays plain.

use std::io::{Read as _, Write as _};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};

/// What a terminal would show: enough of one for what krate writes.
struct Screen {
    cols: usize,
    rows: usize,
    cells: Vec<Vec<char>>,
    at: (usize, usize),
    cursor: bool,
}

impl Screen {
    fn new(cols: usize, rows: usize) -> Screen {
        Screen {
            cols,
            rows,
            cells: vec![vec![' '; cols]],
            at: (0, 0),
            cursor: true,
        }
    }

    fn put(&mut self, text: &str) {
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            match c {
                '\n' => self.down(),
                '\r' => self.at.1 = 0,
                '\x07' => {}
                '\x08' => self.at.1 = self.at.1.saturating_sub(1),
                '\x1b' => match chars.next() {
                    Some('[') => {
                        let mut args = String::new();
                        for c in chars.by_ref() {
                            if ('@'..='~').contains(&c) {
                                self.control(&args, c);
                                break;
                            }
                            args.push(c);
                        }
                    }
                    Some(']') => {
                        // A title: up to BEL or ST.
                        while let Some(c) = chars.next() {
                            if c == '\x07' || (c == '\x1b' && chars.next().is_some()) {
                                break;
                            }
                        }
                    }
                    _ => {}
                },
                c => {
                    if self.at.1 >= self.cols {
                        self.at.1 = 0;
                        self.down();
                    }
                    let (r, col) = self.at;
                    self.cells[r][col] = c;
                    self.at.1 += 1;
                }
            }
        }
    }

    fn down(&mut self) {
        self.at.0 += 1;
        while self.cells.len() <= self.at.0 {
            self.cells.push(vec![' '; self.cols]);
        }
    }

    /// The first row on the screen: older ones have scrolled off.
    fn top(&self) -> usize {
        self.cells.len().saturating_sub(self.rows)
    }

    fn control(&mut self, args: &str, c: char) {
        let n = |i: usize| -> usize {
            let v = args.split(';').nth(i).and_then(|a| a.parse().ok());
            v.unwrap_or(0)
        };
        let (row, col) = self.at;
        match c {
            'A' => self.at.0 = row.saturating_sub(n(0).max(1)).max(self.top()),
            'B' => (0..n(0).max(1)).for_each(|_| self.down()),
            'C' => self.at.1 = (col + n(0).max(1)).min(self.cols - 1),
            'D' => self.at.1 = col.saturating_sub(n(0).max(1)),
            'G' => self.at.1 = n(0).max(1) - 1,
            'H' => {
                let to = self.top() + n(0).max(1) - 1;
                while self.cells.len() <= to {
                    self.cells.push(vec![' '; self.cols]);
                }
                self.at = (to, n(1).max(1) - 1);
            }
            'J' | 'K' => {
                let from = if args == "2" { 0 } else { col.min(self.cols) };
                self.cells[row][from..].fill(' ');
                if c == 'J' {
                    let first = if args == "2" { self.top() } else { row + 1 };
                    for r in self.cells.iter_mut().skip(first) {
                        r.fill(' ');
                    }
                }
            }
            'X' => {
                let end = (col + n(0).max(1)).min(self.cols);
                self.cells[row][col.min(end)..end].fill(' ');
            }
            'h' | 'l' if args == "?25" => self.cursor = c == 'h',
            _ => {}
        }
    }

    fn text(&self) -> String {
        let lines: Vec<String> = self
            .cells
            .iter()
            .map(|r| r.iter().collect::<String>().trim_end().to_owned())
            .collect();
        lines.join("\n").trim_end().to_owned()
    }
}

struct Run {
    /// Everything written to the terminal.
    raw: String,
    code: u32,
}

/// Runs krate on a terminal of this size. `act` gets what it wrote so far
/// and the keyboard until it returns true.
fn on_terminal(
    dir: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    size: (u16, u16),
    mut act: impl FnMut(&str, &mut dyn std::io::Write) -> bool,
) -> Run {
    let pty = native_pty_system()
        .openpty(PtySize {
            cols: size.0,
            rows: size.1,
            ..Default::default()
        })
        .unwrap();
    let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_krate-rs"));
    cmd.args(args);
    cmd.cwd(dir);
    for k in [
        "CI",
        "NO_COLOR",
        "KRATE_NO_COLOR",
        "FORCE_COLOR",
        "LC_ALL",
        "LC_CTYPE",
    ] {
        cmd.env_remove(k);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("LANG", "en_US.UTF-8");
    cmd.env("KRATE_NO_UPDATE_NOTIFIER", "1");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = pty.slave.spawn_command(cmd).unwrap();
    drop(pty.slave);
    let mut keys = pty.master.take_writer().unwrap();
    let raw: Arc<Mutex<Vec<u8>>> = Arc::default();
    let mut from = pty.master.try_clone_reader().unwrap();
    let to = raw.clone();
    let reader = std::thread::spawn(move || {
        let mut buf = [0; 4096];
        while let Ok(n) = from.read(&mut buf) {
            if n == 0 {
                break;
            }
            to.lock().unwrap().extend_from_slice(&buf[..n]);
        }
    });
    let seen = || String::from_utf8_lossy(&raw.lock().unwrap()).into_owned();
    // ConPTY asks where the cursor is and waits for the answer.
    let mut asked = false;
    let end = Instant::now() + Duration::from_secs(120);
    let mut acting = true;
    let code = loop {
        let text = seen();
        if !asked && text.contains("\x1b[6n") {
            asked = true;
            let _ = keys.write_all(b"\x1b[1;1R");
        }
        if acting {
            acting = !act(&text, &mut keys);
        }
        if let Some(status) = child.try_wait().unwrap() {
            break status.exit_code();
        }
        if Instant::now() > end {
            let _ = child.kill();
            panic!("krate {args:?} did not end:\n{text}");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // The reader ends with the terminal.
    drop(keys);
    drop(pty.master);
    let _ = reader.join();
    Run { raw: seen(), code }
}

fn write(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

/// A site whose build takes long enough for a tree: a route takes its time
/// to list its pages. None when the runtime is not built.
fn slow_site() -> Option<tempfile::TempDir> {
    let runtime = krate_diag::paths::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/runtime"),
    )
    .unwrap();
    if !runtime.join("dist/krate-features.json").is_file() {
        assert!(std::env::var_os("KRATE_REQUIRE_E2E").is_none());
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("node_modules/@krate")).unwrap();
    krate_diag::paths::link_dir(runtime, root.join("node_modules/@krate/runtime")).unwrap();
    write(root, "package.json", r#"{"type":"module"}"#);
    write(
        root,
        "src/pages/index.tsx",
        "export default function P() { return <h1>home</h1>; }\n",
    );
    write(
        root,
        "src/pages/item/[id].tsx",
        "export function generateStaticParams() { const t = Date.now(); while (Date.now() - t < 700) {} return [{ id: 'a' }, { id: 'b' }]; }\nexport default function P({ params }: any) { return <h1>{params.id}</h1>; }\n",
    );
    write(
        root,
        "plugins/talk.ts",
        "export default function talk() { return { name: 'talk', module: import.meta.url }; }\nexport const hooks = { BeforeBuild() { const t = Date.now(); while (Date.now() - t < 400) {} console.warn('a line from a plugin'); while (Date.now() - t < 500) {} } };\n",
    );
    write(
        root,
        "krate.config.ts",
        "import talk from './plugins/talk';\nexport default { plugins: [talk()] };\n",
    );
    Some(dir)
}

fn has_live(raw: &str) -> bool {
    ["\x1b[?2026h", "\x1b[?25l", "\x1b[J"]
        .iter()
        .any(|s| raw.contains(s))
}

#[test]
fn the_tree_is_gone_after_a_build() {
    let Some(dir) = slow_site() else { return };
    let run = on_terminal(dir.path(), &["build"], &[], (220, 30), |_, _| true);
    assert_eq!(run.code, 0, "{}", run.raw);
    // It was there, with the routes that took so long.
    let plain = krate_diag::term::plain(&run.raw);
    assert!(plain.contains("] build"), "{:?}", run.raw);
    assert!(plain.contains("/item/[id]"), "{:?}", run.raw);
    let mut screen = Screen::new(220, 30);
    screen.put(&run.raw);
    let text = screen.text();
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(lines[0].starts_with("Building "), "{text}");
    assert!(lines[1].contains("a line from a plugin"), "{text}");
    assert!(lines[2].starts_with("Done! 3 pages (built in "), "{text}");
    assert!(screen.cursor, "the cursor is back");
}

#[test]
fn without_a_tree_the_output_is_plain() {
    let Some(dir) = slow_site() else { return };
    for (args, env) in [
        (&["build", "--simple"][..], ("X", "")),
        (&["build"], ("CI", "1")),
        #[cfg(unix)]
        (&["build"], ("TERM", "dumb")),
    ] {
        let run = on_terminal(dir.path(), args, &[env], (100, 30), |_, _| true);
        assert_eq!(run.code, 0, "{}", run.raw);
        // ConPTY adds sequences of its own.
        assert!(
            cfg!(windows) || !has_live(&run.raw),
            "{env:?}: {:?}",
            run.raw
        );
        let plain = krate_diag::term::plain(&run.raw);
        assert!(!plain.contains("] build"), "{env:?}: {:?}", run.raw);
        assert!(plain.contains("a line from a plugin"), "{}", run.raw);
        assert!(plain.contains("Done! 3 pages"), "{}", run.raw);
    }
}

#[test]
fn ctrl_c_leaves_a_clean_terminal() {
    let Some(dir) = slow_site() else { return };
    let mut sent = false;
    let run = on_terminal(dir.path(), &["build"], &[], (100, 30), |raw, keys| {
        if krate_diag::term::plain(raw).contains("] build") {
            keys.write_all(b"\x03").unwrap();
            sent = true;
        }
        sent
    });
    assert!(sent && run.code != 0, "{:?}", run.raw);
    let mut screen = Screen::new(100, 30);
    screen.put(&run.raw);
    let text = screen.text();
    assert!(screen.cursor, "{:?}", run.raw);
    assert!(
        !text.contains("] build") && !text.contains("routes"),
        "{text}"
    );
    assert!(text.trim_start().starts_with("Building "), "{text}");
}
