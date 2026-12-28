//! Diagnostics as a person reads them, the same in every command:
//!
//! ```text
//!   x KR8013  Island module used outside a tag
//!     src/pages/pricing.tsx:12:17
//!
//!       10 |  import { usePlan } from '../islands/plan';
//!       11 |  export default function Pricing() {
//!     > 12 |    const plan = usePlan();
//!          |                 ^^^^^^^
//!       13 |    return <h1>{plan.name}</h1>;
//!
//!     hint  Hooks of React packages run inside islands only.
//!     docs  https://krate.js.org/docs/reference/diagnostics/#kr8013
//! ```
//!
//! The text is coloured; [`crate::console`] removes that where it has to.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

use serde::Serialize;

use crate::text::{char_width, cut, width, wrap};
use crate::{Diagnostic, Severity, lookup};

/// Where the codes are explained, before the anchor.
pub const DOCS: &str = "https://krate.js.org/docs/reference/diagnostics/";

const RED: &str = "\x1b[31m";
const BOLD_RED: &str = "\x1b[1;31m";
const YELLOW: &str = "\x1b[33m";
const BOLD_YELLOW: &str = "\x1b[1;33m";
const GREEN: &str = "\x1b[32m";
const CYAN: &str = "\x1b[36m";
const DIM: &str = "\x1b[90m";
const BOLD: &str = "\x1b[1m";
const RESET: &str = "\x1b[0m";

/// Lines of code before and after the one with the error.
const AROUND: usize = 2;
/// Columns a tab takes in a frame.
const TAB: &str = "  ";
/// The largest file a frame is read from.
const LARGEST: u64 = 16 << 20;

/// The docs page entry of a code.
pub fn docs_url(code: &str) -> Option<String> {
    lookup(code).map(|c| format!("{DOCS}#{}", c.code.to_ascii_lowercase()))
}

/// The lines of code around a position.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Frame {
    /// The number of the first line.
    pub start: usize,
    pub lines: Vec<String>,
    /// The line of the error, counted from 1 like `start`.
    pub line: usize,
    /// Where the marker begins in the line, and its length, in UTF-16 units
    /// (what an editor and a browser count), from 1.
    pub col: usize,
    pub len: usize,
}

/// The frame of a diagnostic, from `text`, the contents of its file. When
/// the file changed since, only the line the diagnostic carries is shown.
pub fn frame(d: &Diagnostic, text: Option<&str>) -> Option<Frame> {
    let line = usize::try_from(d.line).ok().filter(|l| *l > 0)?;
    let col = usize::try_from(d.col).unwrap_or(0).max(1);
    let all: Vec<&str> = text.map(|t| t.lines().collect()).unwrap_or_default();
    let known = d.source.trim_end();
    let (start, lines) = match all
        .get(line - 1)
        .filter(|l| known.is_empty() || l.trim_end() == known)
    {
        Some(_) => {
            let from = line.saturating_sub(AROUND + 1);
            let to = (line + AROUND).min(all.len());
            (
                from + 1,
                all[from..to].iter().map(|l| (*l).to_owned()).collect(),
            )
        }
        None if known.is_empty() => return None,
        None => (line, vec![d.source.lines().next().unwrap_or("").to_owned()]),
    };
    let at: &String = &lines[line - start];
    let len = span(at, col);
    Some(Frame {
        start,
        lines,
        line,
        col,
        len,
    })
}

/// How much of the line a marker at `col` covers: the string, name or call
/// that starts there, else one character. UTF-16 units.
fn span(line: &str, col: usize) -> usize {
    let mut units = 1;
    let rest = line
        .char_indices()
        .find(|(_, c)| {
            let here = units >= col;
            units += c.len_utf16();
            here
        })
        .map_or("", |(i, _)| &line[i..]);
    let name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    let first = rest.chars().next();
    let covered = match first {
        Some(q @ ('"' | '\'' | '`')) => rest[1..].find(q).map_or(1, |i| i + 2),
        Some('<') => {
            let n = rest[1..].find(|c: char| !name(c) && c != '.' && c != '-');
            1 + n.unwrap_or(rest.len() - 1)
        }
        Some(c) if name(c) => rest.find(|c: char| !name(c)).unwrap_or(rest.len()),
        Some(c) => c.len_utf8(),
        None => 0,
    };
    rest[..covered].encode_utf16().count().max(1)
}

/// How to show diagnostics.
#[derive(Clone, Copy, Debug)]
pub struct Style<'a> {
    /// Paths are shown relative to it.
    pub root: &'a Path,
    /// Marks beyond ASCII.
    pub unicode: bool,
    /// Columns of the terminal, or what a file is read in.
    pub width: usize,
}

/// The widest a report gets: long lines are hard to read.
const WIDEST: usize = 110;

/// [`render`] for stderr as it is now. Print it with `krate_diag::err!`.
pub fn for_terminal(root: &Path, diags: &[Diagnostic]) -> String {
    let caps = crate::term::caps().err;
    let columns = caps.terminal.then(crate::term::size).flatten();
    render(
        diags,
        Style {
            root,
            unicode: caps.unicode,
            width: columns.map_or(100, |(cols, _)| cols).clamp(40, WIDEST),
        },
    )
}

/// The most diagnostics of one kind printed.
const MOST: usize = 50;

/// All diagnostics, each once, errors after warnings so that they are what
/// is left on the screen.
pub fn render(diags: &[Diagnostic], style: Style<'_>) -> String {
    let mut seen = HashSet::new();
    let unique: Vec<&Diagnostic> = diags.iter().filter(|d| seen.insert(*d)).collect();
    let mut files: HashMap<&str, Option<String>> = HashMap::new();
    let mut out = String::new();
    for severity in [Severity::Warning, Severity::Error] {
        let of: Vec<&&Diagnostic> = unique.iter().filter(|d| d.severity == severity).collect();
        for d in of.iter().take(MOST) {
            let text = files
                .entry(d.file.as_str())
                .or_insert_with(|| read(style.root, &d.file));
            one(&mut out, d, text.as_deref(), style);
        }
        if of.len() > MOST {
            let what = if severity == Severity::Error {
                "error"
            } else {
                "warning"
            };
            let _ = writeln!(
                out,
                "  {DIM}... and {} more {what}s{RESET}\n",
                of.len() - MOST
            );
        }
    }
    out
}

fn read(root: &Path, file: &str) -> Option<String> {
    if file.is_empty() {
        return None;
    }
    let path = root.join(file);
    let meta = std::fs::metadata(&path).ok()?;
    (meta.is_file() && meta.len() <= LARGEST)
        .then(|| std::fs::read_to_string(&path).ok())
        .flatten()
}

/// The file as shown: relative to the project, with "/".
pub fn shown_path(root: &Path, file: &str) -> String {
    let rel = Path::new(file).strip_prefix(root).ok();
    let shown = rel.map_or(file.into(), |r| r.to_string_lossy().into_owned());
    if cfg!(windows) {
        shown.replace('\\', "/")
    } else {
        shown
    }
}

fn one(out: &mut String, d: &Diagnostic, text: Option<&str>, style: Style<'_>) {
    let error = d.severity == Severity::Error;
    let (mark, loud) = match (error, style.unicode) {
        (true, true) => ("\u{2717}", BOLD_RED),
        (true, false) => ("x", BOLD_RED),
        (false, _) => ("!", BOLD_YELLOW),
    };
    let info = lookup(d.code.as_str());
    let room = style.width.saturating_sub(5).max(20);
    let mut message = wrap(&d.message, room).into_iter();
    let head = match info {
        Some(i) => i.title.to_owned(),
        None => message.next().unwrap_or_default(),
    };
    let code = match d.code.is_empty() {
        true => String::new(),
        false => format!(" {}{RESET} ", d.code),
    };
    let _ = writeln!(out, "  {loud}{mark}{code}{RESET} {BOLD}{head}{RESET}");
    for line in message.filter(|l| *l != head) {
        let _ = writeln!(out, "    {line}");
    }
    if !d.file.is_empty() {
        let mut at = shown_path(style.root, &d.file);
        if d.line > 0 {
            let _ = write!(at, ":{}", d.line);
            if d.col > 0 {
                let _ = write!(at, ":{}", d.col);
            }
        }
        let _ = writeln!(out, "    {CYAN}{at}{RESET}");
    }
    if let Some(f) = frame(d, text) {
        out.push('\n');
        code_lines(out, &f, if error { RED } else { YELLOW }, style);
    }
    let docs = docs_url(d.code.as_str());
    if d.hint.is_empty() && docs.is_none() {
        out.push('\n');
        return;
    }
    out.push('\n');
    for (i, line) in wrap(&d.hint, room.saturating_sub(6)).iter().enumerate() {
        let label = if i == 0 { "hint" } else { "    " };
        let _ = writeln!(out, "    {GREEN}{label}{RESET}  {line}");
    }
    if let Some(url) = docs {
        let _ = writeln!(out, "    {DIM}docs{RESET}  {CYAN}{url}{RESET}");
    }
    out.push('\n');
}

fn code_lines(out: &mut String, f: &Frame, color: &str, style: Style<'_>) {
    let (bar, pointer) = if style.unicode {
        ("\u{2502}", "\u{203a}")
    } else {
        ("|", ">")
    };
    let last = f.start + f.lines.len() - 1;
    let digits = last.to_string().len();
    let room = style.width.saturating_sub(digits + 11).max(20);
    let marked = &f.lines[f.line - f.start];
    let (_, at, len) = expand(marked, f.col, f.len);
    // A minified line is shown around the marker, and the others with it.
    let from = if at + len.min(room / 2) > room {
        at.saturating_sub(room / 3)
    } else {
        0
    };
    for (i, line) in f.lines.iter().enumerate() {
        let n = f.start + i;
        let code = window(&expand(line, 1, 0).0, from, room);
        if n == f.line {
            let _ = writeln!(
                out,
                "    {color}{pointer}{RESET} {BOLD}{n:>digits$}{RESET} {DIM}{bar}{RESET}  {code}"
            );
            let pad = " ".repeat(at - from);
            let carets = "^".repeat(len.min(room.saturating_sub(at - from)).max(1));
            let blank = " ".repeat(digits);
            let _ = writeln!(
                out,
                "      {blank} {DIM}{bar}{RESET}  {pad}{color}{carets}{RESET}"
            );
        } else {
            let row = format!("      {DIM}{n:>digits$} {bar}{RESET}  {code}");
            let _ = writeln!(out, "{}", row.trim_end());
        }
    }
}

/// The line with tabs as spaces, and the column and width of the marker in
/// it (from UTF-16 units to terminal columns).
fn expand(line: &str, col: usize, len: usize) -> (String, usize, usize) {
    let mut out = String::new();
    let (mut unit, mut column) = (1, 0);
    let (mut start, mut end) = (None, None);
    for c in line.chars() {
        if unit >= col && start.is_none() {
            start = Some(column);
        }
        if unit >= col + len && end.is_none() {
            end = Some(column);
        }
        unit += c.len_utf16();
        if c == '\t' {
            out.push_str(TAB);
            column += TAB.len();
        } else if !c.is_control() {
            out.push(c);
            column += char_width(c);
        }
    }
    // A position past the end of the line: an unexpected end of file.
    let start = start.unwrap_or(column);
    (out, start, end.unwrap_or(column).max(start + 1) - start)
}

/// `room` columns of a line from column `from`, with "..." where it goes on.
fn window(line: &str, from: usize, room: usize) -> String {
    if from == 0 {
        return cut(line, room);
    }
    let mut column = 0;
    let mut out = String::new();
    for c in line.chars() {
        let next = column + char_width(c);
        if column >= from + 3 {
            out.push(c);
        } else if next > from + 3 {
            // Half of a wide character.
            out.push(' ');
        }
        column = next;
    }
    if width(line) <= from {
        return String::new();
    }
    cut(&format!("...{out}"), room)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(diags: &[Diagnostic], root: &Path, width: usize) -> String {
        crate::term::plain(&render(
            diags,
            Style {
                root,
                unicode: false,
                width,
            },
        ))
    }

    fn file(text: &str) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("src")).unwrap();
        std::fs::write(t.path().join("src/a.tsx"), text).unwrap();
        t
    }

    fn at(line: i64, col: i64, message: &str) -> Diagnostic {
        Diagnostic::error(message).with_span("src/a.tsx", line, col)
    }

    #[test]
    fn a_coded_error_has_a_frame_a_hint_and_a_link() {
        let t = file(
            "import { usePlan } from '../plan';\n\nexport default function P() {\n\tconst plan = usePlan();\n\treturn <h1>{plan}</h1>;\n}\n",
        );
        let mut d = at(4, 15, "usePlan is called while the page renders").with_hint(
            "Hooks of React packages run inside islands only. Move this into a component and render it as a tag.",
        );
        d.code = "KR8013".into();
        d.file = t.path().join("src/a.tsx").to_string_lossy().into_owned();
        let title = lookup("KR8013").unwrap().title;
        assert_eq!(
            show(&[d.clone(), d], t.path(), 70),
            format!(
                "  x KR8013  {title}
    usePlan is called while the page renders
    src/a.tsx:4:15

      2 |
      3 |  export default function P() {{
    > 4 |    const plan = usePlan();
        |                 ^^^^^^^
      5 |    return <h1>{{plan}}</h1>;
      6 |  }}

    hint  Hooks of React packages run inside islands only. Move this
          into a component and render it as a tag.
    docs  https://krate.js.org/docs/reference/diagnostics/#kr8013

"
            )
        );
    }

    #[test]
    fn what_is_not_known_is_left_out() {
        let none = Path::new("/nowhere");
        assert_eq!(
            show(&[Diagnostic::error("no pages")], none, 80),
            "  x no pages\n\n"
        );
        let mut d = Diagnostic::error("bad").with_span("gone.ts", 3, 0);
        assert_eq!(show(&[d.clone()], none, 80), "  x bad\n    gone.ts:3\n\n");
        d.source = "let a = ;".into();
        d.col = 9;
        assert_eq!(
            show(&[d.clone()], none, 80),
            "  x bad\n    gone.ts:3:9\n\n    > 3 |  let a = ;\n        |          ^\n\n"
        );
        d.severity = Severity::Warning;
        assert!(show(&[d], none, 80).starts_with("  ! bad\n"));
    }

    #[test]
    fn a_changed_file_shows_the_line_the_error_saw() {
        let t = file("one\ntwo\nthree\n");
        let mut d = at(2, 1, "m");
        d.source = "old text".into();
        let text = show(&[d], t.path(), 80);
        assert!(
            text.contains("> 2 |  old text\n") && !text.contains("three"),
            "{text}"
        );
    }

    #[test]
    fn carets_stand_under_wide_and_long_text() {
        // Two wide characters and one outside the basic plane before it.
        let t = file("const s = '\u{65e5}\u{672c}\u{1f600}', x = wrong;\n");
        let text = show(&[at(1, 23, "m")], t.path(), 80);
        let lines: Vec<&str> = text.lines().filter(|l| l.contains('|')).collect();
        let under = |code: &str, carets: &str| {
            let from = width(&carets[..carets.find('^').unwrap()]);
            let mut column = 0;
            code.chars()
                .skip_while(|c| {
                    let before = column < from;
                    column += char_width(*c);
                    before
                })
                .take(carets.matches('^').count())
                .collect::<String>()
        };
        assert_eq!(under(lines[0], lines[1]), "wrong", "{text}");
        // A minified line.
        let long = format!("{}wrong{}\n", "abc();".repeat(5000), ";def()".repeat(5000));
        let t = file(&long);
        let text = show(&[at(1, 30001, "m")], t.path(), 80);
        let lines: Vec<&str> = text.lines().filter(|l| l.contains('|')).collect();
        assert!(lines.iter().all(|l| width(l) < 80), "{text}");
        assert_eq!(under(lines[0], lines[1]), "wrong", "{text}");
        // Past the end of the last line.
        let t = file("{\n");
        assert!(show(&[at(1, 2, "end")], t.path(), 80).contains("|  {\n        |   ^\n"));
    }

    #[test]
    fn long_lists_end() {
        let many: Vec<Diagnostic> = (1..=60).map(|i| at(i, 1, &format!("e{i}"))).collect();
        let text = show(&many, Path::new("/none"), 80);
        assert_eq!(text.matches("  x ").count(), MOST);
        assert!(text.contains("... and 10 more errors"), "{text}");
    }
}
