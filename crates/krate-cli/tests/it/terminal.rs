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

/// How long to wait for what has to happen. Only a broken krate takes it.
const WAIT: Duration = Duration::from_secs(120);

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
    let end = Instant::now() + WAIT * 3;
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

/// Replaces a file in one step, from where `krate dev` does not look: one
/// save is one change.
fn save(root: &Path, rel: &str, body: &str) {
    write(root, ".krate/saved", body);
    std::fs::rename(root.join(".krate/saved"), root.join(rel)).unwrap();
}

/// Lets the build of a [`slow_site`] go on.
fn go_on(root: &Path) {
    write(root, "go", "");
}

/// A site whose build takes long enough for a tree: a route lists its pages
/// when [`go_on`] says so. None when the runtime is not built.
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
        "import { existsSync } from 'node:fs';\nexport function generateStaticParams() { while (!existsSync('go')) {} return [{ id: 'a' }, { id: 'b' }]; }\nexport default function P({ params }: any) { return <h1>{params.id}</h1>; }\n",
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
    // It is there, with the route that takes so long.
    let run = on_terminal(dir.path(), &["build"], &[], (220, 30), |raw, _| {
        let plain = krate_diag::term::plain(raw);
        let there = plain.contains("] build") && plain.contains("/item/[id]");
        if there {
            go_on(dir.path());
        }
        there
    });
    assert_eq!(run.code, 0, "{}", run.raw);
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
    go_on(dir.path());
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

/// The port the dev server took, by its header.
fn port_of(plain: &str) -> String {
    let (_, after) = plain.split_once("http://localhost:").expect("the address");
    after.chars().take_while(char::is_ascii_digit).collect()
}

/// One request to the dev server.
fn get(port: &str, path: &str) -> String {
    let mut s = std::net::TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nhost: localhost:{port}\r\nconnection: close\r\n\r\n"
    )
    .unwrap();
    let mut answer = Vec::new();
    s.read_to_end(&mut answer).unwrap();
    String::from_utf8_lossy(&answer).into_owned()
}

/// Waits until the server has handled every change made so far, and built
/// what they ask for: it is told of changes in their order, so of a file
/// written now as the last.
fn settle(root: &Path, port: &str) {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let file = format!("src/settle-{n}.txt");
    write(root, &file, "");
    let end = Instant::now() + WAIT;
    let mut handled = false;
    loop {
        let state = get(port, "/__krate/state");
        handled |= state.contains(&file);
        if handled && state.contains("\"busy\":0,") {
            return;
        }
        assert!(Instant::now() < end, "{file}: {state}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn dev_site() -> Option<tempfile::TempDir> {
    let dir = slow_site()?;
    let root = dir.path();
    std::fs::remove_file(root.join("krate.config.ts")).unwrap();
    std::fs::remove_dir_all(root.join("src/pages/item")).unwrap();
    write(
        root,
        "src/api/ping.ts",
        "export function GET() { return new Response('pong'); }\n",
    );
    write(root, ".env.local", "A=1\n");
    Some(dir)
}

/// A text to wait for, and what to do then with the server's port and the
/// keyboard.
type Step<'a> = (&'a str, &'a mut dyn FnMut(&str, &mut dyn std::io::Write));

/// Runs `krate dev` on a port of its own choice and does the next step once its text is on the screen.
fn dev_steps(dir: &Path, args: &[&str], steps: &mut [Step<'_>]) -> Run {
    let mut at = 0;
    let mut from = 0;
    let run = on_terminal(dir, args, &[], (120, 40), |raw, keys| {
        let text = krate_diag::term::plain(raw);
        if let Some((want, act)) = steps.get_mut(at)
            && let Some(i) = text.get(from..).and_then(|t| t.find(*want))
        {
            from += i + want.len();
            act(&port_of(&text), keys);
            at += 1;
        }
        at == steps.len()
    });
    assert_eq!(at, steps.len(), "step {at} did not come: {}", run.raw);
    run
}

#[test]
fn dev_has_a_header_events_and_keys() {
    let Some(dir) = dev_site() else { return };
    let root = dir.path().to_path_buf();
    let page = |body: &str| format!("export default function P() {{ return <h1>{body}</h1>; }}\n");
    let run = dev_steps(
        dir.path(),
        &["dev", "--port", "0"],
        &mut [
            ("press o open", &mut |port, _| {
                get(port, "/");
            }),
            // The page was built; now it breaks.
            ("ssg", &mut |port, _| {
                settle(&root, port);
                let broken = "export default function P() { return <h1>; }\n";
                save(&root, "src/pages/index.tsx", broken);
            }),
            ("KR1001", &mut |port, _| {
                settle(&root, port);
                save(&root, "src/pages/index.tsx", &page("again"));
            }),
            ("/ fixed", &mut |_, keys| keys.write_all(b"?").unwrap()),
            ("clear the screen", &mut |_, keys| {
                keys.write_all(b"r").unwrap()
            }),
            ("server restarted", &mut |_, keys| {
                keys.write_all(b"q").unwrap()
            }),
        ],
    );
    assert_eq!(run.code, 0, "{}", run.raw);
    let text = krate_diag::term::plain(&run.raw);
    for want in [
        &format!("krate {}", env!("CARGO_PKG_VERSION")),
        &format!("Local     http://localhost:{}/", port_of(&text)),
        "Project   1 page, 1 API route, .env.local",
    ] {
        assert!(text.contains(want), "{want}\n{text}");
    }
    // One header, however often the server starts.
    assert_eq!(text.matches("press o open").count(), 1, "{text}");
    // The time stands before every event.
    let event = text.lines().find(|l| l.contains("/ fixed")).unwrap();
    let clock = event.trim_start().split(' ').next().unwrap();
    assert!(clock.len() == 8 && clock.split(':').count() == 3, "{event}");
}

/// Built pages that no tab shows are built again after each save, without
/// lines of their own.
#[test]
fn saves_of_one_file_share_a_line() {
    let Some(dir) = dev_site() else { return };
    let root = dir.path().to_path_buf();
    let save = |n: usize| {
        save(
            &root,
            "src/lib/n.ts",
            &format!("export const n = 'save {n}';\n"),
        );
    };
    write(&root, "src/lib/n.ts", "export const n = 'save 0';\n");
    for page in ["index", "other"] {
        write(
            &root,
            &format!("src/pages/{page}.tsx"),
            "import { n } from '../lib/n';\nexport default function P() { return <h1>{n}</h1>; }\n",
        );
    }
    let run = dev_steps(
        dir.path(),
        &["dev", "--port", "0"],
        &mut [
            // Each save comes when both pages are built.
            ("press o open", &mut |port, _| {
                get(port, "/");
                get(port, "/other/");
                settle(&root, port);
                save(1);
            }),
            ("src/lib/n.ts", &mut |port, _| {
                settle(&root, port);
                save(2);
            }),
            ("\u{d7}2", &mut |port, _| {
                settle(&root, port);
                save(3);
            }),
            ("\u{d7}3", &mut |_, keys| keys.write_all(b"q").unwrap()),
        ],
    );
    let text = krate_diag::term::plain(&run.raw);
    assert_eq!(text.matches("2 pages, no tab open").count(), 3, "{text}");
}

#[test]
fn a_broken_config_edit_does_not_end_dev() {
    let Some(dir) = dev_site() else { return };
    let root = dir.path().to_path_buf();
    let run = dev_steps(
        dir.path(),
        &["dev", "--port", "0"],
        &mut [
            ("press o open", &mut |_, _| {
                write(&root, "krate.config.ts", "export default { site: {\n")
            }),
            ("still using the previous settings", &mut |_, _| {
                write(&root, "krate.config.ts", "export default {};\n")
            }),
            ("server restarted", &mut |_, _| {
                write(&root, "krate.config.ts", "export default {\n")
            }),
            // Undone: nothing to restart for.
            ("still using the previous settings", &mut |_, _| {
                write(&root, "krate.config.ts", "export default {};\n")
            }),
            ("krate.config.ts fixed", &mut |_, keys| {
                keys.write_all(b"q").unwrap()
            }),
        ],
    );
    assert_eq!(run.code, 0, "{}", run.raw);
}

/// Ctrl+C while one server ends and the next one starts, when none takes it.
#[test]
fn ctrl_c_during_a_restart_ends_dev() {
    let Some(dir) = dev_site() else { return };
    let run = dev_steps(
        dir.path(),
        &["dev", "--port", "0"],
        &mut [("press o open", &mut |port, keys| {
            keys.write_all(b"r").unwrap();
            // Until the first one is gone. Missing that moment does no harm: it
            // has to work at any other too.
            let end = Instant::now() + Duration::from_secs(2);
            while Instant::now() < end
                && std::net::TcpStream::connect(format!("127.0.0.1:{port}")).is_ok()
            {}
            keys.write_all(b"\x03").unwrap();
        })],
    );
    assert_eq!(run.code, 0, "{}", run.raw);
}

#[test]
fn simple_dev_prints_lines_and_reads_no_keys() {
    let Some(dir) = dev_site() else { return };
    let run = dev_steps(
        dir.path(),
        &["dev", "--simple", "--port", "0"],
        &mut [
            // Not a key here: the server goes on. Ctrl+C ends it.
            ("Project: 1 page", &mut |port, keys| {
                keys.write_all(b"q").unwrap();
                assert!(get(port, "/").contains("home"));
            }),
            ("ssg", &mut |_, keys| keys.write_all(b"\x03").unwrap()),
        ],
    );
    let text = krate_diag::term::plain(&run.raw);
    assert!(!text.contains("press o open"), "{text}");
    assert!(text.contains("Shutting down"), "{text}");
}

/// The modes of the terminal after krate ended, on every way out.
#[cfg(unix)]
#[test]
fn the_terminal_gets_its_modes_back() {
    use rustix::process::{Pid, Signal, kill_process};
    let Some(dir) = dev_site() else { return };
    for how in ["q", "ctrl-c", "TERM", "HUP", "QUIT", "TSTP"] {
        let pty = native_pty_system()
            .openpty(PtySize {
                cols: 120,
                rows: 40,
                ..Default::default()
            })
            .unwrap();
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_krate-rs"));
        cmd.args(["dev", "--port", "0"]);
        cmd.cwd(dir.path());
        cmd.env_remove("CI");
        cmd.env("TERM", "xterm-256color");
        // Kept open: the modes belong to the terminal, not to krate.
        let slave = pty.slave;
        let mut child = slave.spawn_command(cmd).unwrap();
        let mut keys = pty.master.take_writer().unwrap();
        let mut from = pty.master.try_clone_reader().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n) = from.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        // Whether the terminal collects lines and shows what is typed.
        let modes = || {
            let t = format!("{:?}", pty.master.get_termios().unwrap().local_flags);
            t.contains("ICANON") && t.contains("ECHO")
        };
        assert!(modes(), "{how}: before");
        let mut raw = Vec::new();
        let end = Instant::now() + WAIT;
        while !krate_diag::term::plain(&String::from_utf8_lossy(&raw)).contains("press o open") {
            assert!(
                Instant::now() < end,
                "{how}: {}",
                String::from_utf8_lossy(&raw)
            );
            if let Ok(more) = rx.recv_timeout(Duration::from_millis(100)) {
                raw.extend(more);
            }
        }
        let pid = Pid::from_raw(child.process_id().unwrap() as i32).unwrap();
        let until = |want: bool, what: &str| {
            let end = Instant::now() + WAIT;
            while modes() != want {
                assert!(Instant::now() < end, "{how}: {what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        until(false, "keys are read one by one");
        match how {
            "q" => keys.write_all(b"q").unwrap(),
            "ctrl-c" => keys.write_all(b"\x03").unwrap(),
            "TERM" => kill_process(pid, Signal::TERM).unwrap(),
            "HUP" => kill_process(pid, Signal::HUP).unwrap(),
            "QUIT" => kill_process(pid, Signal::QUIT).unwrap(),
            _ => {
                kill_process(pid, Signal::TSTP).unwrap();
                until(true, "stopped");
                kill_process(pid, Signal::CONT).unwrap();
                until(false, "running again");
                keys.write_all(b"q").unwrap();
            }
        }
        let end = Instant::now() + WAIT;
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < end, "{how}: still running");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(modes(), "{how}: after");
        drop(slave);
    }
}

/// `KRATE_DEV_SOURCE_LOCATIONS=1 krate dev`, without the config option: the
/// elements of a page name their JSX, at positions the visual editing tools
/// (`jsx_inspect`, `jsx_edit`) find.
#[test]
fn the_environment_turns_source_locations_on() {
    let Some(dir) = dev_site() else { return };
    let rel = "src/pages/index.tsx";
    let source = "export default function P() { return <main><h1>hi</h1></main>; }\n";
    write(dir.path(), rel, source);
    let mut html = String::new();
    on_terminal(
        dir.path(),
        &["dev", "--port", "0"],
        &[("KRATE_DEV_SOURCE_LOCATIONS", "1")],
        (120, 40),
        |raw, keys| {
            let text = krate_diag::term::plain(raw);
            if html.is_empty() && text.contains("press o open") {
                html = get(&port_of(&text), "/");
                keys.write_all(b"q").unwrap();
            }
            !html.is_empty()
        },
    );
    let file = krate_tools::jsxedit::File::parse(rel, source).unwrap();
    for (tag, line, col) in [("main", 1, 38), ("h1", 1, 44)] {
        assert!(
            html.contains(&format!("<{tag} data-krate-src=\"{rel}:{line}:{col}\"")),
            "{tag}: {html}"
        );
        let seen = krate_tools::jsxedit::inspect(&file, line, col);
        assert_eq!(seen.unwrap().tag, tag);
    }
}
