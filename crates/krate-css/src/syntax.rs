//! Go `syntax.go`: brace, comment and string checks, and `Balance`.

// Mirrors the Go control flow case by case, so nested ifs stay as in Go.
#![allow(clippy::collapsible_match, clippy::collapsible_if)]
use crate::goutil::{find, into_string};

/// A structural problem in authored CSS that browsers would silently recover
/// from in a way that changes what the sheet means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxProblem {
    /// 1-based line.
    pub line: usize,
    /// 1-based column, in runes.
    pub col: usize,
    pub message: String,
}

#[derive(Default)]
struct CssScan {
    problems: Vec<SyntaxProblem>,
    stray: Vec<usize>,
    open: usize,
    unterminated_comment: bool,
}

struct Pos {
    line: usize,
    col: usize,
}

fn scan_css(src: &[u8]) -> CssScan {
    let mut sc = CssScan::default();
    let mut stack: Vec<Pos> = Vec::new();
    let (mut line, mut col) = (1usize, 1usize);
    let advance = |r: u8, line: &mut usize, col: &mut usize| {
        if r == b'\n' {
            *line += 1;
            *col = 1;
        } else if r & 0xC0 != 0x80 {
            *col += 1;
        }
    };
    let n = src.len();
    let mut i = 0;
    while i < n {
        let c = src[i];
        if c == b'/' && i + 1 < n && src[i + 1] == b'*' {
            let start = Pos { line, col };
            match find(&src[i + 2..], b"*/") {
                None => {
                    sc.unterminated_comment = true;
                    sc.problems.push(SyntaxProblem {
                        line: start.line,
                        col: start.col,
                        message: "comment is never closed; everything after it, including later stylesheets, is ignored"
                            .into(),
                    });
                    while i < n {
                        advance(src[i], &mut line, &mut col);
                        i += 1;
                    }
                    continue;
                }
                Some(end) => {
                    let stop = i + 2 + end + 2;
                    while i < stop {
                        advance(src[i], &mut line, &mut col);
                        i += 1;
                    }
                    continue;
                }
            }
        }
        if c == b'"' || c == b'\'' {
            let start = Pos { line, col };
            advance(c, &mut line, &mut col);
            i += 1;
            let mut closed = false;
            while i < n {
                let d = src[i];
                if d == b'\\' && i + 1 < n {
                    advance(d, &mut line, &mut col);
                    advance(src[i + 1], &mut line, &mut col);
                    i += 2;
                    continue;
                }
                if d == b'\n' {
                    break;
                }
                advance(d, &mut line, &mut col);
                i += 1;
                if d == c {
                    closed = true;
                    break;
                }
            }
            if !closed {
                sc.problems.push(SyntaxProblem {
                    line: start.line,
                    col: start.col,
                    message: "string is not closed before the end of the line".into(),
                });
            }
            continue;
        }
        if c == b'\\' && i + 1 < n {
            advance(c, &mut line, &mut col);
            advance(src[i + 1], &mut line, &mut col);
            i += 2;
            continue;
        }
        if (c == b'u' || c == b'U')
            && i + 4 <= n
            && src[i..i + 4].eq_ignore_ascii_case(b"url(")
            && is_url_start(src, i)
        {
            let mut j = i + 4;
            while j < n && (src[j] == b' ' || src[j] == b'\t') {
                j += 1;
            }
            if j < n && src[j] != b'"' && src[j] != b'\'' {
                while i < n {
                    advance(src[i], &mut line, &mut col);
                    if src[i] == b')' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
        } else if c == b'{' {
            stack.push(Pos { line, col });
        } else if c == b'}' {
            if stack.pop().is_none() {
                sc.stray.push(i);
                sc.problems.push(SyntaxProblem {
                    line,
                    col,
                    message: "`}` has no matching `{`; the rule after it is dropped by browsers"
                        .into(),
                });
            }
        }
        advance(c, &mut line, &mut col);
        i += 1;
    }
    sc.open = stack.len();
    for p in stack {
        sc.problems.push(SyntaxProblem {
            line: p.line,
            col: p.col,
            message: "`{` is never closed; the rules after it are swallowed into this block".into(),
        });
    }
    sc
}

fn is_url_start(src: &[u8], i: usize) -> bool {
    if i == 0 {
        return true;
    }
    let p = src[i - 1];
    !(p == b'-' || p == b'_' || p.is_ascii_alphanumeric() || p >= 0x80)
}

/// CheckSyntax on bytes.
pub fn check_syntax_bytes(src: &[u8]) -> Vec<SyntaxProblem> {
    scan_css(src).problems
}

/// CheckSyntax reports unbalanced braces, unclosed comments and strings, each
/// with its line and column.
pub fn check_syntax(src: &str) -> Vec<SyntaxProblem> {
    check_syntax_bytes(src.as_bytes())
}

/// Balance on bytes.
pub fn balance_bytes(src: &[u8]) -> Vec<u8> {
    let sc = scan_css(src);
    if sc.stray.is_empty() && sc.open == 0 && !sc.unterminated_comment {
        return src.to_vec();
    }
    let mut b = Vec::with_capacity(src.len() + sc.open + 3);
    let mut last = 0;
    for &off in &sc.stray {
        b.extend_from_slice(&src[last..off]);
        last = off + 1;
    }
    b.extend_from_slice(&src[last..]);
    if sc.unterminated_comment {
        b.extend_from_slice(b"*/");
    }
    b.extend(std::iter::repeat_n(b'}', sc.open));
    b.push(b'\n');
    b
}

/// Balance repairs the brace structure of one stylesheet: stray `}` are
/// removed, and unclosed comments and blocks are closed at the end. A
/// balanced sheet is returned unchanged.
pub fn balance(src: &str) -> String {
    into_string(balance_bytes(src.as_bytes()))
}
