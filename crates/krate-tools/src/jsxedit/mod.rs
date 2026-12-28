//! Structural JSX editing (Go: internal/jsxedit): inspect and edit the JSX
//! element whose opening `<` is at a source location (the line:col that
//! data-krate-src names). Edits splice the source text, so everything
//! outside the changed spans stays byte-identical (CRLF files keep their
//! line ends), and the result must parse before it is returned.

mod components;
mod edit;
mod extract;
pub(crate) mod index;
mod inspect;

use serde::Serialize;

pub use components::{ComponentInfo, Prop, components};
pub use edit::{AttrValue, EditResult, Env, ImportSpec, Loc, Op, decode_ops, edit};
pub use index::{ChildNode, El, Owner, Value};
pub use inspect::{
    Attr, Child, ClassInfo, Component, Import, ImportName, Inspection, ParentInfo, SiblingRef,
    StyleEntry, StyleInfo, inspect,
};

/// A position: 1-based line, 1-based column in UTF-16 units, byte offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub struct Point {
    pub line: usize,
    pub col: usize,
    pub offset: usize,
}

/// The span [start, end) of a piece of source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub struct Range {
    pub start: Point,
    pub end: Point,
}

/// 1-based line and UTF-16 column of a byte offset.
pub(crate) fn line_col_utf16(src: &str, off: usize) -> (usize, usize) {
    let starts = line_starts(src);
    let off = off.min(src.len());
    let ln = starts.partition_point(|&s| s <= off) - 1;
    let col = src[starts[ln]..off]
        .chars()
        .map(char::len_utf16)
        .sum::<usize>()
        + 1;
    (ln + 1, col)
}

/// Byte offset of each line, splitting at \r\n, \n, \r, U+2028, U+2029.
fn line_starts(src: &str) -> Vec<usize> {
    let mut starts = vec![0];
    let b = src.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\n' => {
                i += 1;
                starts.push(i);
            }
            b'\r' => {
                i += 1;
                if b.get(i) == Some(&b'\n') {
                    i += 1;
                }
                starts.push(i);
            }
            c if c >= 0x80 => {
                let ch = src[i..].chars().next().unwrap_or('\0');
                i += ch.len_utf8();
                if ch == '\u{2028}' || ch == '\u{2029}' {
                    starts.push(i);
                }
            }
            _ => i += 1,
        }
    }
    starts
}

/// A parsed source file and its JSX index.
#[derive(Debug, Clone)]
pub struct File {
    pub path: String,
    pub src: String,
    starts: Vec<usize>,
    pub(crate) idx: index::Index,
}

impl File {
    /// Parses `src`; a file with parse errors is refused (its offsets are
    /// not reliable).
    pub fn parse(path: &str, src: &str) -> Result<File, String> {
        let idx = index::build(path, src).map_err(|errs| parse_error(path, &errs))?;
        Ok(File {
            path: path.to_owned(),
            src: src.to_owned(),
            starts: line_starts(src),
            idx,
        })
    }

    pub fn point(&self, off: usize) -> Point {
        let off = off.min(self.src.len());
        let ln = self.starts.partition_point(|&s| s <= off) - 1;
        let col = self.src[self.starts[ln]..off]
            .chars()
            .map(char::len_utf16)
            .sum::<usize>()
            + 1;
        Point {
            line: ln + 1,
            col,
            offset: off,
        }
    }

    pub fn range(&self, start: usize, end: usize) -> Range {
        Range {
            start: self.point(start),
            end: self.point(end),
        }
    }

    pub(crate) fn line_start(&self, off: usize) -> usize {
        self.starts[self.starts.partition_point(|&s| s <= off) - 1]
    }

    pub(crate) fn line_end(&self, off: usize) -> usize {
        self.src[off..]
            .find(['\n', '\r'])
            .map_or(self.src.len(), |i| off + i)
    }

    /// The element whose opening `<` is at line:col.
    pub fn element(&self, line: usize, col: usize) -> Result<usize, String> {
        let mut near = Vec::new();
        for (i, e) in self.idx.els.iter().enumerate() {
            let p = self.point(e.start);
            if p.line == line && p.col == col {
                return Ok(i);
            }
            if p.line == line {
                near.push(format!("<{}> at {}:{}", e.name, p.line, p.col));
            }
        }
        if !near.is_empty() {
            return Err(format!(
                "no JSX element starts at {}:{line}:{col}; on that line: {}",
                self.path,
                near.join(", ")
            ));
        }
        Err(format!(
            "no JSX element starts at {}:{line}:{col} (give the line and column of the opening tag's `<`, as data-krate-src does)",
            self.path
        ))
    }

    pub(crate) fn element_at_offset(&self, off: usize) -> Option<usize> {
        self.idx.els.iter().position(|e| e.start == off)
    }

    pub(crate) fn el(&self, i: usize) -> &El {
        &self.idx.els[i]
    }

    /// The children of the owner of element `i` and its index among them.
    pub(crate) fn parent(&self, i: usize) -> Option<(Owner, &[ChildNode], usize)> {
        let (owner, k) = self.el(i).parent?;
        let kids = match owner {
            Owner::Element(o) => &self.idx.els[o].children,
            Owner::Fragment(f) => &self.idx.frags[f].children,
        };
        Some((owner, kids.as_slice(), k))
    }

    pub(crate) fn is_crlf(&self) -> bool {
        self.src.contains("\r\n")
    }

    pub(crate) fn eol(&self) -> &'static str {
        if self.is_crlf() { "\r\n" } else { "\n" }
    }

    pub(crate) fn indent_of(&self, off: usize) -> &str {
        let ls = self.line_start(off);
        let rest = &self.src[ls..];
        let n = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        &self.src[ls..ls + n]
    }

    pub(crate) fn starts_line(&self, off: usize) -> bool {
        self.src[self.line_start(off)..off]
            .trim_start_matches([' ', '\t'])
            .is_empty()
    }

    pub(crate) fn ends_line(&self, end: usize) -> bool {
        self.src[end..self.line_end(end)]
            .trim_end_matches([' ', '\t'])
            .is_empty()
    }

    /// The file's indentation step (two spaces by default).
    pub(crate) fn indent_unit(&self) -> String {
        let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
        let mut prev = String::new();
        for &s in &self.starts {
            let ind = self.indent_of(s).to_owned();
            if ind.starts_with(&prev) && ind.len() > prev.len() {
                *counts.entry(ind[prev.len()..].to_owned()).or_default() += 1;
            }
            prev = ind;
        }
        let mut best = "  ".to_owned();
        let mut n = 0;
        for (k, v) in counts {
            if v > n || v == n && k < best {
                best = k;
                n = v;
            }
        }
        best
    }

    /// The end of the top-level statement that starts at `pos`: the start
    /// of the next one, trimmed of trailing whitespace.
    pub(crate) fn top_stmt_end(&self, pos: isize) -> isize {
        if pos < 0 {
            return -1;
        }
        let pos = pos as usize;
        let next = self
            .idx
            .top_starts
            .iter()
            .copied()
            .filter(|&o| o > pos)
            .min()
            .unwrap_or(self.src.len());
        self.src[..next]
            .trim_end_matches([' ', '\t', '\r', '\n'])
            .len() as isize
    }
}

fn parse_error(path: &str, errs: &[(usize, usize, String)]) -> String {
    let mut msgs = Vec::new();
    for (i, (l, c, m)) in errs.iter().enumerate() {
        if i == 3 {
            msgs.push(format!("({} more)", errs.len() - 3));
            break;
        }
        msgs.push(format!("{l}:{c}: {m}"));
    }
    format!(
        "{path} does not parse with the Krate parser: {}",
        msgs.join("; ")
    )
}

/// Whether a tag names a DOM element (`div`, `my-el`, `svg:rect`).
pub fn is_intrinsic(name: &str) -> bool {
    !name.contains('.') && name.starts_with(|c: char| c.is_ascii_lowercase())
}

#[cfg(test)]
mod tests;
